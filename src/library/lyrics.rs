use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use lofty::{file::TaggedFileExt, probe::Probe, tag::ItemKey};
use reqwest::blocking::Client;
use serde_json::Value;

use super::db;

const USER_AGENT: &str = "KYOAME/1.3.6 (local-desktop-player)";
const HTTP_TIMEOUT: Duration = Duration::from_secs(12);
const HTTP_PACE: Duration = Duration::from_millis(180);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricsRecord {
    pub path: PathBuf,
    pub source: String,
    pub instrumental: bool,
    pub synced_lrc: Option<String>,
    pub plain_text: Option<String>,
    pub romanized_text: Option<String>,
    pub translation_text: Option<String>,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LyricsLine {
    pub time_sec: f64,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct LyricsTarget {
    pub path: PathBuf,
    pub artist: Option<String>,
    pub title: String,
    pub album: Option<String>,
    pub duration: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct LyricsOptions {
    pub only_missing: bool,
    pub save_lrc_files: bool,
    pub fetch_online: bool,
}

impl Default for LyricsOptions {
    fn default() -> Self {
        Self {
            only_missing: true,
            save_lrc_files: false,
            fetch_online: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LyricsStats {
    pub total_cached: usize,
    pub with_text: usize,
    pub synced: usize,
    pub instrumental: usize,
}

#[derive(Clone, Debug, Default)]
pub struct LyricsProgress {
    pub running: bool,
    pub total: usize,
    pub processed: usize,
    pub found_synced: usize,
    pub found_plain: usize,
    pub found_instrumental: usize,
    pub skipped_cached: usize,
    pub failed: usize,
    pub current_label: String,
    pub finished_notice: Option<String>,
}

pub struct LyricsHandle {
    cancel: Arc<AtomicBool>,
    rx: Receiver<LyricsProgress>,
}

impl LyricsHandle {
    pub fn start(db_path: PathBuf, targets: Vec<LyricsTarget>, options: LyricsOptions) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("lyrics-downloader".into())
            .spawn(move || run_worker(db_path, targets, options, worker_cancel, tx));
        Self { cancel, rx }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn poll(&self) -> Option<LyricsProgress> {
        let mut latest = None;
        while let Ok(progress) = self.rx.try_recv() {
            latest = Some(progress);
        }
        latest
    }
}

impl Drop for LyricsHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub fn stats(db_path: &Path) -> LyricsStats {
    db::open(db_path)
        .and_then(|conn| db::lyrics_stats(&conn))
        .unwrap_or_default()
}

// Used by the upcoming lyrics viewer UI.
#[allow(dead_code)]
pub fn load_cached(db_path: &Path, path: &Path) -> Option<LyricsRecord> {
    let conn = db::open(db_path).ok()?;
    db::load_lyrics(&conn, path).ok()?
}

// Used by the upcoming lyrics viewer UI.
#[allow(dead_code)]
pub fn fetch_single(
    db_path: &Path,
    target: &LyricsTarget,
    allow_online: bool,
    save_lrc: bool,
) -> Option<LyricsRecord> {
    let client = allow_online.then(build_client).flatten();
    let cancel = AtomicBool::new(false);
    let record = resolve_track(target, client.as_ref(), allow_online, &cancel)?;
    if let Ok(conn) = db::open(db_path) {
        let _ = db::upsert_lyrics(&conn, &record);
    }
    if save_lrc && is_online_source(&record.source) {
        write_sidecar_lrc_if_missing(&target.path, &record);
    }
    Some(record)
}

pub fn parse_lrc(lrc: &str) -> Vec<LyricsLine> {
    let cleaned = lrc.strip_prefix('\u{feff}').unwrap_or(lrc);
    let mut lines = Vec::new();
    for raw_line in cleaned.lines() {
        let mut rest = raw_line.trim();
        let mut stamps = Vec::new();
        while rest.starts_with('[') {
            let Some(end) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..end];
            if let Some(sec) = parse_timestamp(tag) {
                stamps.push(sec);
                rest = &rest[end + 1..];
            } else {
                // Metadata tag like [ar:...], [ti:...], [offset:...].
                break;
            }
        }
        if stamps.is_empty() {
            continue;
        }
        let text = rest.trim().to_owned();
        for time_sec in stamps {
            lines.push(LyricsLine {
                time_sec,
                text: text.clone(),
            });
        }
    }
    lines.sort_by(|a, b| a.time_sec.total_cmp(&b.time_sec));
    lines
}

fn parse_timestamp(tag: &str) -> Option<f64> {
    let (mins_s, sec_s) = tag.split_once(':')?;
    if mins_s.is_empty() || !mins_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mins: f64 = mins_s.parse().ok()?;
    let (whole_s, frac) = match sec_s.split_once('.') {
        Some((w, f)) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
            let divisor = 10_f64.powi(f.len().min(6) as i32);
            let frac_val: f64 = f[..f.len().min(6)].parse().ok()?;
            (w, frac_val / divisor)
        }
        Some(_) => return None,
        None => (sec_s, 0.0),
    };
    if whole_s.is_empty() || !whole_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secs: f64 = whole_s.parse().ok()?;
    Some(mins * 60.0 + secs + frac)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn build_client() -> Option<Client> {
    Client::builder()
        .user_agent(USER_AGENT)
        .timeout(HTTP_TIMEOUT)
        .build()
        .ok()
}

fn is_online_source(source: &str) -> bool {
    !matches!(source, "local-lrc" | "embedded")
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.strip_prefix('\u{feff}').unwrap_or(&s).trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn build_local_record(path: &Path, source: &str, raw_text: String) -> Option<LyricsRecord> {
    let text = non_empty(Some(raw_text))?;
    let synced = parse_lrc(&text).len() >= 2;
    Some(LyricsRecord {
        path: path.to_owned(),
        source: source.to_owned(),
        instrumental: false,
        synced_lrc: synced.then(|| text.clone()),
        plain_text: (!synced).then_some(text),
        romanized_text: None,
        translation_text: None,
        updated_at: now_unix(),
    })
}

fn read_sidecar_lrc(audio_path: &Path) -> Option<LyricsRecord> {
    let lrc_path = audio_path.with_extension("lrc");
    if !lrc_path.is_file() {
        return None;
    }
    let text = fs::read_to_string(&lrc_path).ok()?;
    build_local_record(audio_path, "local-lrc", text)
}

fn read_embedded_lyrics(audio_path: &Path) -> Option<LyricsRecord> {
    let tagged = Probe::open(audio_path).ok()?.guess_file_type().ok()?.read().ok()?;
    let raw = tagged
        .primary_tag()
        .into_iter()
        .chain(tagged.tags().iter())
        .find_map(|tag| {
            tag.get_string(&ItemKey::Lyrics)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })?;
    build_local_record(audio_path, "embedded", raw)
}

fn write_sidecar_lrc_if_missing(audio_path: &Path, record: &LyricsRecord) {
    let lrc_path = audio_path.with_extension("lrc");
    if lrc_path.exists() {
        return;
    }
    let content = record
        .synced_lrc
        .as_deref()
        .or(record.plain_text.as_deref());
    if let Some(text) = content
        && !text.trim().is_empty()
    {
        let _ = fs::write(lrc_path, text);
    }
}

pub(crate) fn clean_query(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    // Strip common trailing/inline parenthetical or bracketed media tags.
    for (open, close) in [('(', ')'), ('[', ']')] {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.char_indices().peekable();
        while let Some((_, ch)) = chars.next() {
            if ch == open {
                let mut inner = String::new();
                let mut closed = false;
                for (_, next_ch) in chars.by_ref() {
                    if next_ch == close {
                        closed = true;
                        break;
                    }
                    inner.push(next_ch);
                }
                if !closed {
                    out.push(open);
                    out.push_str(&inner);
                } else if !is_noise_tag(&inner) {
                    out.push(open);
                    out.push_str(&inner);
                    out.push(close);
                }
            } else {
                out.push(ch);
            }
        }
        s = out;
    }
    let lower = s.to_ascii_lowercase();
    for marker in [" feat. ", " ft. ", " featuring "] {
        if let Some(idx) = lower.find(marker) {
            let candidate = s[..idx].trim();
            if !candidate.is_empty() {
                s = candidate.to_owned();
                break;
            }
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_noise_tag(tag: &str) -> bool {
    let lower = tag.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "mv" | "m/v" | "pv" | "audio" | "lyrics" | "lyric")
        || lower.contains("official")
        || lower.contains("music video")
        || lower.contains("lyric video")
        || lower.contains("visualizer")
        || lower.contains("audio only")
        || lower.starts_with("feat.")
        || lower.starts_with("ft.")
}

fn normalize_cmp(text: &str) -> String {
    clean_query(text)
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn has_niche_cues(artist: Option<&str>, title: &str) -> bool {
    let combined = format!("{} {title}", artist.unwrap_or(""));
    let has_cjk_or_hangul = combined.chars().any(|ch| {
        matches!(
            ch as u32,
            0x3040..=0x30FF | 0x3400..=0x9FFF | 0xAC00..=0xD7AF
        )
    });
    if has_cjk_or_hangul {
        return true;
    }
    let lower = combined.to_ascii_lowercase();
    ["touhou", "vocaloid", "utaite", "hatsune", "miku", "teto", "kaito", "rin", "len"]
        .iter()
        .any(|kw| lower.contains(kw))
}

fn fetch_lrclib(
    client: &Client,
    target: &LyricsTarget,
    cancel: &AtomicBool,
) -> Option<LyricsRecord> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let clean_title = clean_query(&target.title);
    let clean_artist = target.artist.as_deref().map(clean_query).filter(|s| !s.is_empty());
    let clean_album = target.album.as_deref().map(clean_query).filter(|s| !s.is_empty());

    // Exact lookup via /api/get when artist is known.
    if let Some(artist) = clean_artist.as_deref() {
        let mut params = vec![("artist_name", artist.to_owned()), ("track_name", clean_title.clone())];
        if let Some(album) = clean_album.as_deref() {
            params.push(("album_name", album.to_owned()));
        }
        if let Some(dur) = target.duration
            && dur.is_finite()
            && dur > 1.0
        {
            params.push(("duration", format!("{}", dur.round() as u64)));
        }
        if let Ok(resp) = client
            .get("https://lrclib.net/api/get")
            .query(&params)
            .send()
            && resp.status().is_success()
            && let Ok(json) = resp.json::<Value>()
            && let Some(rec) = record_from_lrclib_item(&target.path, &json)
        {
            return Some(rec);
        }
    }

    if cancel.load(Ordering::Acquire) {
        return None;
    }
    thread::sleep(HTTP_PACE);

    // Fallback search via /api/search.
    let search_params = if let Some(artist) = clean_artist.as_deref() {
        vec![("track_name", clean_title.clone()), ("artist_name", artist.to_owned())]
    } else {
        vec![("q", clean_title.clone())]
    };
    let resp = client
        .get("https://lrclib.net/api/search")
        .query(&search_params)
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let items = resp.json::<Value>().ok()?;
    let arr = items.as_array()?;
    pick_best_lrclib_candidate(&target.path, arr, &clean_title, target.duration)
}

fn pick_best_lrclib_candidate(
    path: &Path,
    candidates: &[Value],
    clean_title: &str,
    duration: Option<f64>,
) -> Option<LyricsRecord> {
    let want_title = normalize_cmp(clean_title);
    let mut best: Option<(i32, LyricsRecord)> = None;
    for item in candidates {
        let got_title = item
            .get("trackName")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let got_norm = normalize_cmp(got_title);
        if !want_title.is_empty() && got_norm != want_title {
            continue;
        }
        let dur_diff = match (duration, item.get("duration").and_then(Value::as_f64)) {
            (Some(want), Some(got)) if want > 1.0 && got > 1.0 => (want - got).abs(),
            _ => 0.0,
        };
        if duration.is_some() && dur_diff > 8.0 {
            continue;
        }
        let Some(rec) = record_from_lrclib_item(path, item) else {
            continue;
        };
        let mut score = if rec.synced_lrc.is_some() {
            100
        } else if rec.plain_text.is_some() {
            50
        } else {
            10
        };
        score -= (dur_diff * 3.0).round() as i32;
        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, rec));
        }
    }
    best.map(|(_, rec)| rec)
}

fn record_from_lrclib_item(path: &Path, item: &Value) -> Option<LyricsRecord> {
    let instrumental = item
        .get("instrumental")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let synced_lrc = non_empty(
        item.get("syncedLyrics")
            .and_then(Value::as_str)
            .map(str::to_owned),
    );
    let plain_text = non_empty(
        item.get("plainLyrics")
            .and_then(Value::as_str)
            .map(str::to_owned),
    );
    if !instrumental && synced_lrc.is_none() && plain_text.is_none() {
        return None;
    }
    Some(LyricsRecord {
        path: path.to_owned(),
        source: "lrclib".into(),
        instrumental,
        synced_lrc,
        plain_text,
        romanized_text: None,
        translation_text: None,
        updated_at: now_unix(),
    })
}

fn fetch_vocadb_family(
    client: &Client,
    target: &LyricsTarget,
    cancel: &AtomicBool,
) -> Option<LyricsRecord> {
    let query_title = clean_query(&target.title);
    let query = match target.artist.as_deref().map(clean_query) {
        Some(artist) if !artist.is_empty() => format!("{artist} {query_title}"),
        _ => query_title.clone(),
    };
    let endpoints: &[(&str, &str)] = if has_niche_cues(target.artist.as_deref(), &target.title) {
        &[
            ("vocadb", "https://vocadb.net/api/songs"),
            ("utaitedb", "https://utaitedb.net/api/songs"),
            ("touhoudb", "https://touhoudb.com/api/songs"),
        ]
    } else {
        &[("vocadb", "https://vocadb.net/api/songs")]
    };
    let want_title = normalize_cmp(&query_title);
    for (source_name, url) in endpoints {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        thread::sleep(HTTP_PACE);
        let Ok(resp) = client
            .get(*url)
            .query(&[
                ("query", query.as_str()),
                ("fields", "Lyrics,CultureCodes"),
                ("maxResults", "5"),
                ("nameMatchMode", "Auto"),
            ])
            .send()
        else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(json) = resp.json::<Value>() else {
            continue;
        };
        let Some(items) = json.get("items").and_then(Value::as_array) else {
            continue;
        };
        if let Some(rec) = pick_vocadb_lyrics(&target.path, source_name, items, &want_title) {
            return Some(rec);
        }
    }
    None
}

fn pick_vocadb_lyrics(
    path: &Path,
    source_name: &str,
    items: &[Value],
    want_title_norm: &str,
) -> Option<LyricsRecord> {
    for item in items {
        let item_name = item.get("name").and_then(Value::as_str).unwrap_or("");
        let default_name = item
            .get("defaultName")
            .and_then(Value::as_str)
            .unwrap_or("");
        let matches = want_title_norm.is_empty()
            || normalize_cmp(item_name) == want_title_norm
            || normalize_cmp(default_name) == want_title_norm;
        if !matches && items.len() > 1 {
            continue;
        }
        let Some(lyrics) = item.get("lyrics").and_then(Value::as_array) else {
            continue;
        };
        let mut original = None;
        let mut romanized = None;
        let mut translation_ru = None;
        let mut translation_en = None;
        let mut translation_any = None;

        for entry in lyrics {
            let value = non_empty(
                entry
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            );
            let Some(text) = value else {
                continue;
            };
            let ttype = entry
                .get("translationType")
                .and_then(Value::as_str)
                .unwrap_or("");
            let culture = entry
                .get("cultureCode")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            match ttype {
                "Original" if original.is_none() => original = Some(text),
                "Romanized" if romanized.is_none() => romanized = Some(text),
                "Translation" => {
                    if culture.starts_with("ru") && translation_ru.is_none() {
                        translation_ru = Some(text);
                    } else if culture.starts_with("en") && translation_en.is_none() {
                        translation_en = Some(text);
                    } else if translation_any.is_none() {
                        translation_any = Some(text);
                    }
                }
                _ => {
                    if original.is_none() {
                        original = Some(text);
                    }
                }
            }
        }

        let translation_text = translation_ru.or(translation_en).or(translation_any);
        let plain_text = original.or_else(|| translation_text.clone());
        if plain_text.is_some() || romanized.is_some() {
            return Some(LyricsRecord {
                path: path.to_owned(),
                source: source_name.to_owned(),
                instrumental: false,
                synced_lrc: None,
                plain_text,
                romanized_text: romanized,
                translation_text,
                updated_at: now_unix(),
            });
        }
    }
    None
}

fn resolve_track(
    target: &LyricsTarget,
    client: Option<&Client>,
    allow_online: bool,
    cancel: &AtomicBool,
) -> Option<LyricsRecord> {
    if let Some(local) = read_sidecar_lrc(&target.path) {
        return Some(local);
    }
    if let Some(embedded) = read_embedded_lyrics(&target.path) {
        return Some(embedded);
    }
    if allow_online && let Some(client) = client {
        if let Some(lrc) = fetch_lrclib(client, target, cancel) {
            return Some(lrc);
        }
        if !cancel.load(Ordering::Acquire) {
            return fetch_vocadb_family(client, target, cancel);
        }
    }
    None
}

fn run_worker(
    db_path: PathBuf,
    targets: Vec<LyricsTarget>,
    options: LyricsOptions,
    cancel: Arc<AtomicBool>,
    tx: Sender<LyricsProgress>,
) {
    let conn = db::open(&db_path).ok();
    let cached = if options.only_missing {
        conn.as_ref()
            .and_then(|c| db::cached_lyrics_paths(c).ok())
            .unwrap_or_default()
    } else {
        Default::default()
    };
    let client = if options.fetch_online {
        build_client()
    } else {
        None
    };

    let mut progress = LyricsProgress {
        running: true,
        total: targets.len(),
        ..Default::default()
    };
    let _ = tx.send(progress.clone());

    for target in &targets {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let label = match &target.artist {
            Some(artist) if !artist.trim().is_empty() => format!("{artist} - {}", target.title),
            _ => target.title.clone(),
        };
        progress.current_label = label;

        if options.only_missing && cached.contains(&target.path) {
            progress.skipped_cached += 1;
            progress.processed += 1;
            if progress.processed.is_multiple_of(10) || progress.processed == progress.total {
                let _ = tx.send(progress.clone());
            }
            continue;
        }

        let _ = tx.send(progress.clone());
        match resolve_track(target, client.as_ref(), options.fetch_online, &cancel) {
            Some(record) => {
                if record.instrumental && record.synced_lrc.is_none() && record.plain_text.is_none() {
                    progress.found_instrumental += 1;
                } else if record.synced_lrc.is_some() {
                    progress.found_synced += 1;
                } else {
                    progress.found_plain += 1;
                }
                if let Some(c) = &conn {
                    let _ = db::upsert_lyrics(c, &record);
                }
                if options.save_lrc_files && is_online_source(&record.source) {
                    write_sidecar_lrc_if_missing(&target.path, &record);
                }
            }
            None => {
                progress.failed += 1;
            }
        }
        progress.processed += 1;
        let _ = tx.send(progress.clone());
    }

    progress.running = false;
    progress.current_label.clear();
    progress.finished_notice = Some(if cancel.load(Ordering::Acquire) {
        format!(
            "Тексты остановлены: синхр. {}, обычных {}, инструм. {}",
            progress.found_synced, progress.found_plain, progress.found_instrumental
        )
    } else {
        format!(
            "Тексты: найдено синхр. {}, обычных {}, инструм. {}",
            progress.found_synced, progress.found_plain, progress.found_instrumental
        )
    });
    let _ = tx.send(progress);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_lrc_handles_multi_timestamps_and_sorting() {
        let raw = "\u{feff}[ar:Test]\n[00:12.50][00:30.00]Chorus line\n[00:05.125]Intro\n[01:02]End\n";
        let lines = parse_lrc(raw);
        assert_eq!(lines.len(), 4);
        assert!((lines[0].time_sec - 5.125).abs() < 1e-6);
        assert_eq!(lines[0].text, "Intro");
        assert!((lines[1].time_sec - 12.5).abs() < 1e-6);
        assert_eq!(lines[1].text, "Chorus line");
        assert!((lines[2].time_sec - 30.0).abs() < 1e-6);
        assert_eq!(lines[2].text, "Chorus line");
        assert!((lines[3].time_sec - 62.0).abs() < 1e-6);
        assert_eq!(lines[3].text, "End");
    }

    #[test]
    fn reads_local_sidecar_lrc_file() {
        let dir = std::env::temp_dir().join(format!("kyoame-lyrics-test-{}", now_unix()));
        let _ = fs::create_dir_all(&dir);
        let audio = dir.join("song.mp3");
        let lrc = dir.join("song.lrc");
        fs::write(&audio, b"").unwrap();
        fs::write(&lrc, "[00:01.00]Line one\n[00:04.00]Line two\n").unwrap();
        let rec = read_sidecar_lrc(&audio).expect("sidecar should load");
        assert_eq!(rec.source, "local-lrc");
        assert!(rec.synced_lrc.is_some());
        assert!(rec.plain_text.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn db_v3_migration_and_lyrics_roundtrip() {
        let dir = std::env::temp_dir().join(format!("kyoame-db-v3-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let db_path = dir.join("library.db");
        let conn = db::open(&db_path).expect("db opens");
        let rec = LyricsRecord {
            path: PathBuf::from("C:/music/test.opus"),
            source: "lrclib".into(),
            instrumental: false,
            synced_lrc: Some("[00:01.00]Hello\n[00:03.00]World".into()),
            plain_text: Some("Hello\nWorld".into()),
            romanized_text: None,
            translation_text: Some("Привет\nМир".into()),
            updated_at: 12345,
        };
        db::upsert_lyrics(&conn, &rec).unwrap();
        let loaded = db::load_lyrics(&conn, &rec.path).unwrap().unwrap();
        assert_eq!(loaded, rec);
        let st = db::lyrics_stats(&conn).unwrap();
        assert_eq!(
            st,
            LyricsStats {
                total_cached: 1,
                with_text: 1,
                synced: 1,
                instrumental: 0,
            }
        );
        drop(conn);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_query_strips_video_noise() {
        assert_eq!(
            clean_query("Song Name (Official Video) [4K] feat. Guest"),
            "Song Name [4K]"
        );
        assert_eq!(
            clean_query("Track Title [Official Lyric Video]"),
            "Track Title"
        );
    }

    #[test]
    fn vocadb_picker_selects_original_romanized_and_translation() {
        let items = vec![json!({
            "name": "Melt",
            "defaultName": "メルト",
            "lyrics": [
                {"translationType": "Original", "cultureCode": "ja", "value": "朝目がさめて"},
                {"translationType": "Romanized", "cultureCode": "", "value": "Asa me ga samete"},
                {"translationType": "Translation", "cultureCode": "en", "value": "When I wake up"},
                {"translationType": "Translation", "cultureCode": "ru", "value": "Просыпаясь утром"}
            ]
        })];
        let rec = pick_vocadb_lyrics(
            Path::new("melt.opus"),
            "vocadb",
            &items,
            &normalize_cmp("Melt"),
        )
        .expect("should pick lyrics");
        assert_eq!(rec.source, "vocadb");
        assert_eq!(rec.plain_text.as_deref(), Some("朝目がさめて"));
        assert_eq!(rec.romanized_text.as_deref(), Some("Asa me ga samete"));
        assert_eq!(rec.translation_text.as_deref(), Some("Просыпаясь утром"));
    }
}
