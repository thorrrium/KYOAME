use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use image::codecs::jpeg::JpegEncoder;
use lofty::{
    config::WriteOptions,
    file::{AudioFile, TaggedFileExt},
    picture::{MimeType, Picture, PictureType},
    probe::Probe,
    tag::{Accessor, Tag},
};
use reqwest::blocking::Client;
use rusqlite::{Connection, params};
use serde_json::Value;

use super::Result;

const USER_AGENT: &str = "KYOAME/1.3.6 (https://github.com/kyoame-player)";
const MAX_COVER_SIDE: u32 = 600;

#[derive(Clone, Debug)]
pub struct EnrichOptions {
    pub embed_tags: bool,
    pub discogs_token: Option<String>,
}

#[derive(Clone, Debug)]
pub struct EnrichTarget {
    pub path: PathBuf,
    pub folder_root: PathBuf,
    pub artist: Option<String>,
    pub title: String,
    pub album: Option<String>,
    pub has_genre: bool,
    pub has_year: bool,
    pub has_cover: bool,
}

#[derive(Clone, Debug, Default)]
pub struct EnrichProgress {
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub enriched_tags: usize,
    pub embedded_covers: usize,
    pub artist_links: usize,
    pub errors: usize,
    pub current_track: String,
    pub finished_notice: Option<String>,
}

#[derive(Default)]
struct FoundMeta {
    genre: Option<String>,
    year: Option<u32>,
    cover_url: Option<String>,
    tags: Vec<(String, i64, &'static str)>,
    similar_artists: Vec<(String, f64, &'static str)>,
}

pub struct EnricherHandle {
    cancel: Arc<AtomicBool>,
    rx: Receiver<EnrichProgress>,
}

impl EnricherHandle {
    pub fn start(targets: Vec<EnrichTarget>, options: EnrichOptions) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("library-enricher".into())
            .spawn(move || run_worker(targets, options, worker_cancel, tx));
        Self { cancel, rx }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn poll(&self) -> Option<EnrichProgress> {
        let mut latest = None;
        while let Ok(p) = self.rx.try_recv() {
            latest = Some(p);
        }
        latest
    }
}

impl Drop for EnricherHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub fn clean_query_text(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    if let Some(open) = s.rfind('[')
        && s.ends_with(']')
    {
        let inside = &s[open + 1..s.len() - 1];
        if (8..=15).contains(&inside.len())
            && inside
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            s.truncate(open);
        }
    }
    for noise in [
        "(Official Music Video)",
        "(Official Video)",
        "(Official Audio)",
        "(Official Lyric Video)",
        "(Lyric Video)",
        "(Music Video)",
        "[Official Music Video]",
        "[Official Video]",
        "[Official Audio]",
        "(Audio)",
        "(HD)",
        "(HQ)",
    ] {
        let low = s.to_lowercase();
        let nlow = noise.to_lowercase();
        if let Some(idx) = low.find(&nlow) {
            s.replace_range(idx..idx + noise.len(), " ");
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        ('\u{3040}'..='\u{30FF}').contains(&c) || ('\u{4E00}'..='\u{9FFF}').contains(&c)
    })
}

fn parse_year(s: &str) -> Option<u32> {
    let year_str = s.trim().get(..4)?;
    let y: u32 = year_str.parse().ok()?;
    (1900..=2035).contains(&y).then_some(y)
}

fn open_metadata_db(folder: &Path) -> Result<Connection> {
    let path = folder.join("metadata.db");
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS tracks (
            path TEXT PRIMARY KEY,
            artist TEXT,
            title TEXT,
            album TEXT,
            duration REAL,
            date TEXT,
            genre TEXT,
            cover_url TEXT,
            cover_embedded INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT
        );
        CREATE TABLE IF NOT EXISTS track_tags (
            track_path TEXT NOT NULL,
            tag TEXT NOT NULL,
            weight INTEGER NOT NULL,
            source TEXT NOT NULL,
            PRIMARY KEY (track_path, tag, source)
        );
        CREATE TABLE IF NOT EXISTS similar_artists (
            artist TEXT NOT NULL,
            similar_artist TEXT NOT NULL,
            source TEXT NOT NULL,
            match_score REAL NOT NULL,
            PRIMARY KEY (artist, similar_artist, source)
        );
        CREATE TABLE IF NOT EXISTS similar_tracks (
            track_path TEXT NOT NULL,
            similar_artist TEXT NOT NULL,
            similar_title TEXT NOT NULL,
            source TEXT NOT NULL,
            match_score REAL NOT NULL,
            PRIMARY KEY (track_path, similar_artist, similar_title, source)
        );
    ",
    )?;
    Ok(conn)
}

fn store_metadata(conn: &Connection, target: &EnrichTarget, found: &FoundMeta) -> Result<()> {
    let p_str = target.path.to_string_lossy();
    let date_str = found.year.map(|y| y.to_string());
    conn.execute(
        "
        INSERT INTO tracks (path, artist, title, album, date, genre, cover_url, updated_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, datetime('now'))
        ON CONFLICT(path) DO UPDATE SET
            artist = COALESCE(excluded.artist, artist),
            title = COALESCE(excluded.title, title),
            album = COALESCE(excluded.album, album),
            date = COALESCE(date, excluded.date),
            genre = COALESCE(genre, excluded.genre),
            cover_url = COALESCE(cover_url, excluded.cover_url),
            updated_at = excluded.updated_at
    ",
        params![
            p_str.as_ref(),
            target.artist.as_deref(),
            &target.title,
            target.album.as_deref(),
            date_str.as_deref(),
            found.genre.as_deref(),
            found.cover_url.as_deref(),
        ],
    )?;

    for (tag, weight, source) in &found.tags {
        conn.execute(
            "
            INSERT INTO track_tags (track_path, tag, weight, source)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(track_path, tag, source) DO UPDATE SET weight = max(weight, excluded.weight)
        ",
            params![p_str.as_ref(), tag, *weight, *source],
        )?;
    }

    if let Some(artist) = target.artist.as_deref().filter(|a| !a.trim().is_empty()) {
        for (similar, score, source) in &found.similar_artists {
            conn.execute(
                "
                INSERT INTO similar_artists (artist, similar_artist, source, match_score)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(artist, similar_artist, source) DO UPDATE SET match_score = max(match_score, excluded.match_score)
            ",
                params![artist.trim(), similar.trim(), *source, *score],
            )?;
        }
    }
    Ok(())
}

fn fetch_deezer(client: &Client, query: &str, out: &mut FoundMeta) {
    let Ok(resp) = client
        .get("https://api.deezer.com/search")
        .query(&[("q", query), ("limit", "3")])
        .send()
    else {
        return;
    };
    let Ok(json) = resp.json::<Value>() else {
        return;
    };
    let Some(item) = json.get("data").and_then(|d| d.get(0)) else {
        return;
    };
    if out.cover_url.is_none() {
        out.cover_url = item
            .pointer("/album/cover_xl")
            .or_else(|| item.pointer("/album/cover_big"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    if let Some(album_id) = item.pointer("/album/id").and_then(Value::as_u64)
        && let Ok(alb_resp) = client
            .get(format!("https://api.deezer.com/album/{album_id}"))
            .send()
        && let Ok(alb) = alb_resp.json::<Value>()
    {
        if out.year.is_none()
            && let Some(date) = alb.get("release_date").and_then(Value::as_str)
        {
            out.year = parse_year(date);
        }
        if let Some(genres) = alb.pointer("/genres/data").and_then(Value::as_array) {
            for g in genres.iter().take(3) {
                if let Some(name) = g.get("name").and_then(Value::as_str) {
                    let clean = name.trim().to_owned();
                    if !clean.is_empty() {
                        if out.genre.is_none() {
                            out.genre = Some(clean.clone());
                        }
                        out.tags.push((clean.to_lowercase(), 70, "deezer"));
                    }
                }
            }
        }
    }
    if let Some(artist_id) = item.pointer("/artist/id").and_then(Value::as_u64)
        && let Ok(rel_resp) = client
            .get(format!("https://api.deezer.com/artist/{artist_id}/related"))
            .send()
        && let Ok(rel) = rel_resp.json::<Value>()
        && let Some(list) = rel.get("data").and_then(Value::as_array)
    {
        let n = list.len().clamp(1, 15);
        for (idx, a) in list.iter().take(15).enumerate() {
            if let Some(name) = a.get("name").and_then(Value::as_str) {
                let score = (0.90 - 0.55 * idx as f64 / (n.saturating_sub(1).max(1) as f64))
                    .clamp(0.35, 0.90);
                out.similar_artists.push((name.to_owned(), score, "deezer"));
            }
        }
    }
}

fn fetch_itunes(client: &Client, query: &str, out: &mut FoundMeta) {
    if out.genre.is_some() && out.year.is_some() && out.cover_url.is_some() {
        return;
    }
    let Ok(resp) = client
        .get("https://itunes.apple.com/search")
        .query(&[
            ("term", query),
            ("media", "music"),
            ("entity", "song"),
            ("limit", "3"),
        ])
        .send()
    else {
        return;
    };
    let Ok(json) = resp.json::<Value>() else {
        return;
    };
    let Some(item) = json.get("results").and_then(|r| r.get(0)) else {
        return;
    };
    if let Some(g) = item.get("primaryGenreName").and_then(Value::as_str) {
        let clean = g.trim().to_owned();
        if !clean.is_empty() {
            if out.genre.is_none() {
                out.genre = Some(clean.clone());
            }
            out.tags.push((clean.to_lowercase(), 45, "itunes"));
        }
    }
    if out.year.is_none()
        && let Some(d) = item.get("releaseDate").and_then(Value::as_str)
    {
        out.year = parse_year(d);
    }
    if out.cover_url.is_none()
        && let Some(art) = item.get("artworkUrl100").and_then(Value::as_str)
    {
        out.cover_url = Some(art.replace("100x100bb", "600x600bb"));
    }
}

fn fetch_vocadb(client: &Client, query: &str, out: &mut FoundMeta) {
    let Ok(resp) = client
        .get("https://vocadb.net/api/songs")
        .query(&[
            ("query", query),
            ("fields", "Tags,MainPicture"),
            ("maxResults", "3"),
        ])
        .send()
    else {
        return;
    };
    let Ok(json) = resp.json::<Value>() else {
        return;
    };
    let Some(item) = json.get("items").and_then(|i| i.get(0)) else {
        return;
    };
    if out.year.is_none()
        && let Some(d) = item.get("publishDate").and_then(Value::as_str)
    {
        out.year = parse_year(d);
    }
    if out.cover_url.is_none() {
        out.cover_url = item
            .pointer("/mainPicture/urlOriginal")
            .or_else(|| item.pointer("/mainPicture/urlThumb"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    if let Some(tags) = item.get("tags").and_then(Value::as_array) {
        for t in tags.iter().take(6) {
            if let Some(name) = t.pointer("/tag/name").and_then(Value::as_str) {
                let count = t.get("count").and_then(Value::as_i64).unwrap_or(1);
                let weight = (count * 12).clamp(15, 80);
                let clean = name.trim().to_owned();
                if !clean.is_empty() {
                    if out.genre.is_none() {
                        out.genre = Some(clean.clone());
                    }
                    out.tags.push((clean.to_lowercase(), weight, "vocadb"));
                }
            }
        }
    }
}

fn fetch_musicbrainz(
    client: &Client,
    artist: Option<&str>,
    title: &str,
    last_mb: &mut Instant,
    out: &mut FoundMeta,
) {
    if out.genre.is_some() && out.year.is_some() && out.cover_url.is_some() {
        return;
    }
    let elapsed = last_mb.elapsed();
    if elapsed < Duration::from_millis(1100) {
        thread::sleep(Duration::from_millis(1100) - elapsed);
    }
    *last_mb = Instant::now();
    let q = match artist {
        Some(a) if !a.is_empty() => format!("recording:\"{title}\" AND artist:\"{a}\""),
        _ => format!("recording:\"{title}\""),
    };
    let Ok(resp) = client
        .get("https://musicbrainz.org/ws/2/recording")
        .query(&[("query", q.as_str()), ("fmt", "json"), ("limit", "2")])
        .send()
    else {
        return;
    };
    let Ok(json) = resp.json::<Value>() else {
        return;
    };
    let Some(rec) = json.get("recordings").and_then(|r| r.get(0)) else {
        return;
    };
    if out.year.is_none()
        && let Some(d) = rec.get("first-release-date").and_then(Value::as_str)
    {
        out.year = parse_year(d);
    }
    if let Some(tags) = rec.get("tags").and_then(Value::as_array) {
        for t in tags.iter().take(5) {
            if let Some(name) = t.get("name").and_then(Value::as_str) {
                let count = t.get("count").and_then(Value::as_i64).unwrap_or(1);
                let weight = (count * 20).clamp(20, 85);
                let clean = name.trim().to_owned();
                if !clean.is_empty() {
                    if out.genre.is_none() {
                        out.genre = Some(clean.clone());
                    }
                    out.tags.push((clean.to_lowercase(), weight, "musicbrainz"));
                }
            }
        }
    }
    if out.cover_url.is_none()
        && let Some(rel_id) = rec
            .pointer("/releases/0/id")
            .and_then(Value::as_str)
    {
        out.cover_url = Some(format!(
            "https://coverartarchive.org/release/{rel_id}/front-500"
        ));
    }
}

fn fetch_discogs(client: &Client, query: &str, token: &str, out: &mut FoundMeta) {
    if out.genre.is_some() && out.year.is_some() {
        return;
    }
    let Ok(resp) = client
        .get("https://api.discogs.com/database/search")
        .header("Authorization", format!("Discogs token={token}"))
        .query(&[("q", query), ("type", "release"), ("per_page", "2")])
        .send()
    else {
        return;
    };
    let Ok(json) = resp.json::<Value>() else {
        return;
    };
    let Some(item) = json.get("results").and_then(|r| r.get(0)) else {
        return;
    };
    if out.year.is_none()
        && let Some(y) = item.get("year").and_then(Value::as_u64)
        && (1900..=2035).contains(&y)
    {
        out.year = Some(y as u32);
    }
    for key in ["style", "genre"] {
        if let Some(arr) = item.get(key).and_then(Value::as_array) {
            for val in arr.iter().take(4) {
                if let Some(s) = val.as_str() {
                    let clean = s.trim().to_owned();
                    if !clean.is_empty() {
                        if out.genre.is_none() {
                            out.genre = Some(clean.clone());
                        }
                        out.tags.push((
                            clean.to_lowercase(),
                            if key == "style" { 60 } else { 40 },
                            "discogs",
                        ));
                    }
                }
            }
        }
    }
}

fn download_and_resize_cover(client: &Client, url: &str) -> Option<Vec<u8>> {
    let resp = client.get(url).send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let resized = if img.width() > MAX_COVER_SIDE || img.height() > MAX_COVER_SIDE {
        img.resize(
            MAX_COVER_SIDE,
            MAX_COVER_SIDE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut out, 85);
    enc.encode(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .ok()?;
    Some(out)
}

fn embed_into_audio_file(
    path: &Path,
    target: &EnrichTarget,
    found: &FoundMeta,
    cover_jpeg: Option<Vec<u8>>,
) -> Result<bool> {
    let write_genre = !target.has_genre && found.genre.is_some();
    let write_year = !target.has_year && found.year.is_some();
    let write_cover = !target.has_cover && cover_jpeg.is_some();
    if !write_genre && !write_year && !write_cover {
        return Ok(false);
    }
    let mut tagged = Probe::open(path)?.guess_file_type()?.read()?;
    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag_mut().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }
    let Some(tag) = tagged.primary_tag_mut() else {
        return Ok(false);
    };
    if write_genre && let Some(g) = &found.genre {
        tag.set_genre(g.clone());
    }
    if write_year && let Some(y) = found.year {
        tag.set_year(y);
    }
    if write_cover && let Some(jpeg) = cover_jpeg {
        tag.push_picture(Picture::new_unchecked(
            PictureType::CoverFront,
            Some(MimeType::Jpeg),
            None,
            jpeg,
        ));
    }
    tagged.save_to_path(path, WriteOptions::default())?;
    Ok(write_cover)
}

fn run_worker(
    targets: Vec<EnrichTarget>,
    options: EnrichOptions,
    cancel: Arc<AtomicBool>,
    tx: Sender<EnrichProgress>,
) {
    let mut progress = EnrichProgress {
        running: true,
        total: targets.len(),
        ..Default::default()
    };
    let _ = tx.send(progress.clone());

    let client = match Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(12))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            progress.running = false;
            progress.finished_notice = Some(format!("Ошибка HTTP-клиента: {e}"));
            let _ = tx.send(progress);
            return;
        }
    };

    let mut dbs: HashMap<PathBuf, Connection> = HashMap::new();
    let mut last_mb = Instant::now() - Duration::from_secs(2);
    let token = options
        .discogs_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());

    for target in targets {
        if cancel.load(Ordering::Acquire) {
            progress.finished_notice = Some(format!(
                "ОБОГАЩЕНИЕ · ОСТАНОВЛЕНО ({} / {})",
                progress.done, progress.total
            ));
            break;
        }
        progress.current_track = match &target.artist {
            Some(a) => format!("{a} — {}", target.title),
            None => target.title.clone(),
        };
        let _ = tx.send(progress.clone());

        let title_q = clean_query_text(&target.title);
        let artist_q = target
            .artist
            .as_deref()
            .map(clean_query_text)
            .filter(|s| !s.is_empty());
        let query = match &artist_q {
            Some(a) => format!("{a} {title_q}"),
            None => title_q.clone(),
        };

        let mut found = FoundMeta::default();
        if !query.is_empty() {
            fetch_deezer(&client, &query, &mut found);
            if has_cjk(&query) || found.genre.is_none() {
                fetch_vocadb(&client, &query, &mut found);
            }
            fetch_itunes(&client, &query, &mut found);
            fetch_musicbrainz(&client, artist_q.as_deref(), &title_q, &mut last_mb, &mut found);
            if let Some(tok) = token {
                fetch_discogs(&client, &query, tok, &mut found);
            }
        }

        if found.genre.is_some() || !found.tags.is_empty() {
            progress.enriched_tags += 1;
        }
        progress.artist_links += found.similar_artists.len();

        let conn_res = match dbs.entry(target.folder_root.clone()) {
            std::collections::hash_map::Entry::Occupied(e) => Ok(e.into_mut()),
            std::collections::hash_map::Entry::Vacant(v) => {
                open_metadata_db(&target.folder_root).map(|c| v.insert(c))
            }
        };
        match conn_res {
            Ok(conn) => {
                if store_metadata(conn, &target, &found).is_err() {
                    progress.errors += 1;
                }
            }
            Err(_) => progress.errors += 1,
        }

        if options.embed_tags && !cancel.load(Ordering::Acquire) {
            let cover_bytes = if !target.has_cover
                && let Some(url) = found.cover_url.as_deref()
            {
                download_and_resize_cover(&client, url)
            } else {
                None
            };
            match embed_into_audio_file(&target.path, &target, &found, cover_bytes) {
                Ok(true) => progress.embedded_covers += 1,
                Ok(false) => {}
                Err(_) => progress.errors += 1,
            }
        }

        progress.done += 1;
        let _ = tx.send(progress.clone());
    }

    progress.running = false;
    if progress.finished_notice.is_none() {
        progress.finished_notice = Some(format!(
            "ОБОГАЩЕНИЕ · ГОТОВО · тегов: {} · обложек: {}",
            progress.enriched_tags, progress.embedded_covers
        ));
    }
    let _ = tx.send(progress);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_query_strips_youtube_noise() {
        assert_eq!(
            clean_query_text("Track Name (Official Music Video) [dQw4w9WgXcQ]"),
            "Track Name"
        );
        assert_eq!(clean_query_text("Song (Audio) [HD]"), "Song [HD]");
    }

    #[test]
    fn metadata_db_write_is_readable_by_enrichment_graph() {
        let dir = std::env::temp_dir().join("kyoame-enricher-roundtrip-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let conn = open_metadata_db(&dir).expect("open metadata.db");
        let target = EnrichTarget {
            path: dir.join("Alpha - Echo.flac"),
            folder_root: dir.clone(),
            artist: Some("Alpha".into()),
            title: "Echo".into(),
            album: Some("Signal".into()),
            has_genre: false,
            has_year: false,
            has_cover: false,
        };
        let found = FoundMeta {
            genre: Some("Shoegaze".into()),
            year: Some(2024),
            cover_url: Some("https://example.invalid/cover.jpg".into()),
            tags: vec![("shoegaze".into(), 80, "deezer")],
            similar_artists: vec![("Beta".into(), 0.85, "deezer")],
        };
        store_metadata(&conn, &target, &found).expect("store metadata");
        drop(conn);

        let artists: std::collections::HashSet<String> = ["alpha".into()].into_iter().collect();
        let graph = crate::library::enrichment::load_from_folders(std::slice::from_ref(&dir), &artists);
        assert_eq!(graph.loaded_dbs, 1);
        assert_eq!(graph.tagged_tracks, 1);
        assert_eq!(graph.similar_artist_links, 1);
        assert_eq!(graph.similar_artists_for("Alpha")[0].0, "beta");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
