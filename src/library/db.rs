use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params};

use super::{
    PlayEventRecord, Playlist, Result, Snapshot, Track, TrackBehavior,
    acoustics::{self, ACOUSTIC_VERSION, AcousticVector},
    covers, tags, title_from_path,
};

pub(super) enum AnalysisKind {
    LoudnessAndAcoustics,
    AcousticsOnly,
}

pub(super) struct AnalysisJob {
    pub(super) path: PathBuf,
    pub(super) stamp: String,
    pub(super) kind: AnalysisKind,
    pub(super) need_genre: bool,
}

pub(super) trait ExecuteCached {
    fn execute_cached(&self, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<usize>;
}

impl ExecuteCached for Connection {
    fn execute_cached(&self, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<usize> {
        self.prepare_cached(sql)?.execute(params)
    }
}

pub(super) fn key(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| format!("имя файла не представимо в Unicode: {}", path.display()).into())
}

pub(super) fn open(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.execute_batch(
        "
        PRAGMA foreign_keys = ON;
        PRAGMA journal_mode = WAL;
        CREATE TABLE IF NOT EXISTS folders (path TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS glyph_covers (glyph TEXT PRIMARY KEY, pixels BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS tracks (
            path TEXT PRIMARY KEY, stamp TEXT, title TEXT NOT NULL, artist TEXT, album TEXT,
            year INTEGER, duration REAL, glyph TEXT NOT NULL, cover BLOB,
            manual INTEGER NOT NULL DEFAULT 0, missing INTEGER NOT NULL DEFAULT 0,
            tag_error TEXT, replay_gain REAL, replay_peak REAL,
            analyzed INTEGER NOT NULL DEFAULT 0, lufs REAL, peak REAL, analysis_error TEXT
        );
        CREATE TABLE IF NOT EXISTS folder_tracks (
            folder TEXT NOT NULL REFERENCES folders(path) ON DELETE CASCADE,
            path TEXT NOT NULL REFERENCES tracks(path),
            present INTEGER NOT NULL, PRIMARY KEY(folder, path)
        );
        CREATE INDEX IF NOT EXISTS folder_tracks_by_path ON folder_tracks(path);
        CREATE INDEX IF NOT EXISTS tracks_to_analyze ON tracks(path)
            WHERE NOT analyzed AND NOT missing AND stamp IS NOT NULL;
        CREATE TABLE IF NOT EXISTS favorites (path TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS recent (path TEXT PRIMARY KEY, played INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS playlists (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS playlist_tracks (
            playlist INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
            position INTEGER NOT NULL, path TEXT NOT NULL, PRIMARY KEY(playlist, position)
        );
    ",
    )?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let version = tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
    if version == 0 {
        tx.execute_batch(
            "
            ALTER TABLE tracks ADD COLUMN number INTEGER;
            ALTER TABLE tracks ADD COLUMN bitrate INTEGER;
            ALTER TABLE tracks ADD COLUMN added INTEGER NOT NULL DEFAULT 0;
            PRAGMA user_version = 1;
        ",
        )?;
    }
    if version < 2 {
        tx.execute_batch(
            "
            ALTER TABLE tracks ADD COLUMN genre TEXT;
            ALTER TABLE tracks ADD COLUMN acoustic_ver INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE tracks ADD COLUMN acoustic_blob BLOB;
            CREATE TABLE IF NOT EXISTS dislikes (
                path TEXT PRIMARY KEY,
                created INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS play_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL,
                played_at INTEGER NOT NULL,
                played_sec REAL NOT NULL,
                duration_sec REAL NOT NULL,
                played_ratio REAL NOT NULL,
                skipped INTEGER NOT NULL,
                organic INTEGER NOT NULL,
                hour INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS play_events_by_path ON play_events(path);
            CREATE INDEX IF NOT EXISTS play_events_by_time ON play_events(played_at DESC);
            CREATE INDEX IF NOT EXISTS tracks_to_acoustics ON tracks(path)
                WHERE acoustic_ver < 1 AND NOT missing AND stamp IS NOT NULL;
            PRAGMA user_version = 2;
        ",
        )?;
    }
    if version < 3 {
        tx.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS lyrics (
                path TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                instrumental INTEGER NOT NULL DEFAULT 0,
                synced_lrc TEXT,
                plain_text TEXT,
                romanized_text TEXT,
                translation_text TEXT,
                updated_at INTEGER NOT NULL
            );
            PRAGMA user_version = 3;
        ",
        )?;
    }
    tx.commit()?;
    Ok(db)
}

pub(super) fn folders(db: &Connection) -> Result<Vec<PathBuf>> {
    let mut statement = db.prepare("SELECT path FROM folders ORDER BY path")?;
    let results = statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    Ok(results.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn read_snapshot(db: &Connection) -> Result<Snapshot> {
    let mut statement = db.prepare("
        SELECT path, title, artist, album, year, duration, glyph, cover IS NOT NULL,
               missing, tag_error, replay_gain, replay_peak, lufs, peak, analysis_error,
               number, bitrate, genre, acoustic_blob
        FROM tracks WHERE manual OR EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path)
        ORDER BY title COLLATE NOCASE, path
    ")?;
    let rows = statement.query_map([], |row| {
        let blob: Option<Vec<u8>> = row.get(18)?;
        Ok(Track {
            path: PathBuf::from(row.get::<_, String>(0)?),
            title: row.get(1)?,
            artist: row.get(2)?,
            album: row.get(3)?,
            year: row.get(4)?,
            duration: row.get(5)?,
            glyph: row.get(6)?,
            embedded: row.get(7)?,
            missing: row.get(8)?,
            tag_error: row.get(9)?,
            replay_gain: row.get(10)?,
            replay_peak: row.get(11)?,
            lufs: row.get(12)?,
            peak: row.get(13)?,
            analysis_error: row.get(14)?,
            number: row.get(15)?,
            bitrate: row.get(16)?,
            genre: row.get(17)?,
            acoustics: blob.as_deref().and_then(acoustics::decode_blob),
        })
    })?;
    let tracks = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut statement = db.prepare("SELECT path FROM favorites")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    let favorites = rows.collect::<rusqlite::Result<HashSet<_>>>()?;
    let mut statement = db.prepare("SELECT path FROM dislikes")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    let dislikes = rows.collect::<rusqlite::Result<HashSet<_>>>()?;
    let mut statement = db.prepare("SELECT glyph, pixels FROM glyph_covers")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let glyphs = rows.collect::<rusqlite::Result<_>>()?;
    let mut snapshot = Snapshot::new(tracks, folders(db)?, favorites, glyphs);
    snapshot.dislikes = dislikes;
    snapshot.behavior = read_behavior(db)?;
    snapshot.playlists = playlists(db)?;
    snapshot.recent = paths(
        db,
        "SELECT path FROM recent ORDER BY played DESC, rowid DESC LIMIT 100",
    )?;
    snapshot.added = paths(
        db,
        "SELECT path FROM tracks
        WHERE manual OR EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path)
        ORDER BY added DESC, rowid DESC LIMIT 100",
    )?;
    Ok(snapshot)
}

fn read_behavior(db: &Connection) -> Result<HashMap<PathBuf, TrackBehavior>> {
    let mut map: HashMap<PathBuf, (TrackBehavior, f64)> = HashMap::new();
    let mut stmt = db.prepare(
        "SELECT path, played_at, played_ratio, skipped, hour FROM play_events ORDER BY played_at ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, f64>(2)?,
            row.get::<_, i64>(3)? != 0,
            row.get::<_, i64>(4)?,
        ))
    })?;
    for row in rows {
        let (path_str, played_at, ratio, skipped, hour) = row?;
        let entry = map.entry(PathBuf::from(path_str)).or_default();
        let b = &mut entry.0;
        b.plays += 1;
        if ratio >= 0.70 {
            b.completions += 1;
        }
        if skipped {
            b.early_skips += 1;
        }
        entry.1 += ratio.clamp(0.0, 1.0);
        b.avg_ratio = (entry.1 / f64::from(b.plays)) as f32;
        if played_at > b.last_played_at {
            b.last_played_at = played_at;
        }
        let bucket = ((hour.clamp(0, 23) as usize) / 6).min(3);
        b.hour_hits[bucket] = b.hour_hits[bucket].saturating_add(1);
    }
    Ok(map.into_iter().map(|(k, (b, _))| (k, b)).collect())
}

pub(super) fn record_play_event(db: &Connection, rec: &PlayEventRecord) -> Result<TrackBehavior> {
    let path_key = key(&rec.path)?;
    let ratio = if rec.duration_sec > 0.0 {
        (rec.played_sec / rec.duration_sec).clamp(0.0, 1.0)
    } else {
        0.0
    };
    db.execute_cached(
        "
        INSERT INTO play_events(path, played_at, played_sec, duration_sec, played_ratio, skipped, organic, hour)
        VALUES (?1, unixepoch('subsec') * 1000, ?2, ?3, ?4, ?5, ?6, ?7)
    ",
        params![
            path_key,
            rec.played_sec.max(0.0),
            rec.duration_sec.max(0.0),
            ratio,
            rec.skipped,
            rec.organic,
            i64::from(rec.hour.min(23))
        ],
    )?;
    let mut b = TrackBehavior::default();
    let mut ratio_sum = 0.0f64;
    let mut stmt = db.prepare_cached(
        "SELECT played_at, played_ratio, skipped, hour FROM play_events WHERE path = ?1",
    )?;
    let rows = stmt.query_map([path_key], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, f64>(1)?,
            row.get::<_, i64>(2)? != 0,
            row.get::<_, i64>(3)?,
        ))
    })?;
    for row in rows {
        let (played_at, r, skipped, hour) = row?;
        b.plays += 1;
        if r >= 0.70 {
            b.completions += 1;
        }
        if skipped {
            b.early_skips += 1;
        }
        ratio_sum += r.clamp(0.0, 1.0);
        if played_at > b.last_played_at {
            b.last_played_at = played_at;
        }
        let bucket = ((hour.clamp(0, 23) as usize) / 6).min(3);
        b.hour_hits[bucket] = b.hour_hits[bucket].saturating_add(1);
    }
    if b.plays > 0 {
        b.avg_ratio = (ratio_sum / f64::from(b.plays)) as f32;
    }
    Ok(b)
}

pub(super) fn set_dislike(db: &Connection, path: &Path, disliked: bool) -> Result<()> {
    let sql = if disliked {
        "INSERT OR REPLACE INTO dislikes(path, created) VALUES (?1, unixepoch('subsec') * 1000)"
    } else {
        "DELETE FROM dislikes WHERE path = ?1"
    };
    db.execute_cached(sql, [key(path)?])?;
    Ok(())
}

pub(super) fn clear_dislikes(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM dislikes", [])?;
    Ok(())
}

pub(super) fn save_acoustics(
    db: &Connection,
    path: &Path,
    stamp: &str,
    vec: Option<&AcousticVector>,
    genre: Option<&str>,
) -> Result<bool> {
    let blob = vec.map(acoustics::encode_blob);
    let updated = db.execute_cached(
        "
        UPDATE tracks
        SET acoustic_ver = ?3,
            acoustic_blob = COALESCE(?4, acoustic_blob),
            genre = COALESCE(genre, ?5)
        WHERE path = ?1 AND stamp = ?2 AND NOT missing
    ",
        params![
            key(path)?,
            stamp,
            ACOUSTIC_VERSION,
            blob.as_ref().map(|b| b.as_slice()),
            genre
        ],
    )?;
    Ok(updated != 0)
}

fn paths(db: &Connection, sql: &str) -> Result<Vec<PathBuf>> {
    let mut statement = db.prepare(sql)?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn playlists(db: &Connection) -> Result<Vec<Playlist>> {
    let mut statement = db.prepare("
        SELECT p.id, p.name, t.path FROM playlists p LEFT JOIN playlist_tracks t ON t.playlist = p.id
        ORDER BY p.name COLLATE NOCASE, p.id, t.position
    ")?;
    let mut rows = statement.query([])?;
    let mut playlists: Vec<Playlist> = Vec::new();
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        if playlists.last().is_none_or(|p| p.id != id) {
            playlists.push(Playlist {
                id,
                name: row.get(1)?,
                tracks: Vec::new(),
            });
        }
        if let (Some(playlist), Some(path)) =
            (playlists.last_mut(), row.get::<_, Option<String>>(2)?)
        {
            playlist.tracks.push(PathBuf::from(path));
        }
    }
    Ok(playlists)
}

fn cache_glyph(db: &Connection, glyph: &str) -> Result<()> {
    let exists = db
        .prepare_cached("SELECT 1 FROM glyph_covers WHERE glyph = ?1")?
        .exists([glyph])?;
    if !exists {
        let bitmap = covers::rasterize(glyph);
        db.execute_cached(
            "INSERT OR IGNORE INTO glyph_covers VALUES (?1, ?2)",
            params![glyph, bitmap.as_slice()],
        )?;
    }
    Ok(())
}

pub(super) fn update_path(db: &Connection, path: &Path, manual: bool, force: bool) -> Result<()> {
    let path_key = key(path)?;
    let file = fs::metadata(path).and_then(|meta| {
        if meta.is_file() {
            Ok(meta)
        } else {
            Err(std::io::ErrorKind::NotFound.into())
        }
    });
    let meta = match file {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let title = title_from_path(path);
            db.execute_cached(
                "
                INSERT INTO tracks(path, title, glyph, manual, missing) VALUES (?1, ?2, ?3, ?4, 1)
                ON CONFLICT(path) DO UPDATE SET missing = 1, manual = manual OR excluded.manual
            ",
                params![
                    path_key,
                    title.as_ref(),
                    title.chars().next().unwrap_or('無').to_string(),
                    manual
                ],
            )?;
            return Ok(());
        }
        Err(error) => {
            let title = title_from_path(path);
            db.execute_cached("
                INSERT INTO tracks(path, title, glyph, manual, tag_error) VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(path) DO UPDATE SET stamp = NULL, tag_error = excluded.tag_error,
                    manual = manual OR excluded.manual, lufs = NULL, peak = NULL, analyzed = 0
            ", params![path_key, title.as_ref(), title.chars().next().unwrap_or('無').to_string(), manual, error.to_string()])?;
            return Ok(());
        }
    };
    let stamp = tags::stamp(&meta)?;
    if !force
        && db.execute_cached(
            "
        UPDATE tracks SET manual = manual OR ?3, missing = 0 WHERE path = ?1 AND stamp = ?2 AND added != 0
    ",
            params![path_key, stamp, manual],
        )? > 0
    {
        return Ok(());
    }
    let (track, cover, failure) = match tags::read(path) {
        Ok((track, cover)) => (track, cover, None),
        Err(error) => {
            let title = title_from_path(path).into_owned();
            let glyph = title.chars().next().unwrap_or('無').to_string();
            (
                Track {
                    title,
                    glyph,
                    ..Track::default()
                },
                None,
                Some(error.to_string()),
            )
        }
    };
    cache_glyph(db, &track.glyph)?;
    db.execute_cached(
        "
        INSERT INTO tracks(path, stamp, title, artist, album, genre, year, duration, glyph, cover, manual,
                           tag_error, replay_gain, replay_peak, number, bitrate, added)
        VALUES (?1, ?2, ?3, ?4, ?5, ?17, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?15, ?16, unixepoch('subsec') * 1000)
        ON CONFLICT(path) DO UPDATE SET
            lufs = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN lufs END,
            peak = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN peak END,
            analyzed = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN analyzed ELSE 0 END,
            analysis_error = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN analysis_error END,
            acoustic_ver = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN acoustic_ver ELSE 0 END,
            acoustic_blob = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN acoustic_blob END,
            stamp = excluded.stamp, title = excluded.title, artist = excluded.artist,
            album = excluded.album, genre = COALESCE(excluded.genre, genre), year = excluded.year,
            duration = excluded.duration, glyph = excluded.glyph, cover = excluded.cover,
            manual = manual OR excluded.manual, missing = 0, tag_error = excluded.tag_error,
            replay_gain = excluded.replay_gain, replay_peak = excluded.replay_peak,
            number = excluded.number, bitrate = excluded.bitrate,
            added = CASE WHEN added = 0 THEN excluded.added ELSE added END
    ",
        params![
            path_key,
            stamp,
            track.title,
            track.artist,
            track.album,
            track.year,
            track.duration,
            track.glyph,
            cover,
            manual,
            failure,
            track.replay_gain,
            track.replay_peak,
            force,
            track.number,
            track.bitrate,
            track.genre
        ],
    )?;
    Ok(())
}

pub(super) fn missing_after_scan(db: &Connection, root: &Path) -> Result<()> {
    db.execute_cached("
        UPDATE tracks SET missing = 1 WHERE path IN (
            SELECT path FROM folder_tracks WHERE folder = ?1 AND NOT present
        ) AND NOT EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path AND present)
    ", [key(root)?])?;
    Ok(())
}

pub(super) fn manual_paths(db: &Connection) -> Result<Vec<PathBuf>> {
    let mut statement = db.prepare("SELECT path FROM tracks WHERE manual")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn save_playlist(db: &mut Connection, name: &str, paths: &[PathBuf]) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute("INSERT INTO playlists(name) VALUES (?1)", [name])?;
    let id = tx.last_insert_rowid();
    write_playlist_tracks(&tx, id, 0, paths)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn append_playlist(db: &mut Connection, id: i64, paths: &[PathBuf]) -> Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let start = tx.query_row(
        "SELECT coalesce(max(position) + 1, 0) FROM playlist_tracks WHERE playlist = ?1",
        [id],
        |row| row.get::<_, usize>(0),
    )?;
    write_playlist_tracks(&tx, id, start, paths)?;
    tx.commit()?;
    Ok(())
}

fn write_playlist_tracks(db: &Connection, id: i64, start: usize, paths: &[PathBuf]) -> Result<()> {
    for (position, path) in paths.iter().enumerate() {
        db.execute_cached(
            "INSERT INTO playlist_tracks VALUES (?1, ?2, ?3)",
            params![id, start + position, key(path)?],
        )?;
    }
    Ok(())
}

pub(super) fn replace_playlist_paths(
    db: &mut Connection,
    replacements: &[(PathBuf, PathBuf)],
) -> Result<()> {
    if replacements.is_empty() {
        return Ok(());
    }
    let map: HashMap<String, String> = replacements
        .iter()
        .filter_map(|(old, new)| Some((key(old).ok()?.to_owned(), key(new).ok()?.to_owned())))
        .collect();
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let ids: Vec<i64> = {
        let mut stmt = tx.prepare("SELECT id FROM playlists")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in ids {
        let current: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT path FROM playlist_tracks WHERE playlist = ?1 ORDER BY position",
            )?;
            let rows = stmt.query_map([id], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut changed = false;
        let mut updated: Vec<String> = Vec::with_capacity(current.len());
        let mut seen: HashSet<String> = HashSet::new();
        for p in current {
            let next = if let Some(target) = map.get(&p) {
                changed = true;
                target.clone()
            } else {
                p
            };
            if seen.insert(next.clone()) {
                updated.push(next);
            }
        }
        if changed {
            tx.execute("DELETE FROM playlist_tracks WHERE playlist = ?1", [id])?;
            for (pos, p) in updated.into_iter().enumerate() {
                tx.execute(
                    "INSERT INTO playlist_tracks VALUES (?1, ?2, ?3)",
                    params![id, pos, p],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn known(db: &Connection, path: &Path) -> Result<bool> {
    Ok(db
        .query_row("SELECT 1 FROM tracks WHERE path = ?1", [key(path)?], |_| {
            Ok(())
        })
        .optional()?
        .is_some())
}

pub(super) fn next_analysis(
    db: &Connection,
    preferred: Option<&Path>,
) -> Result<Option<AnalysisJob>> {
    if let Some(path) = preferred.and_then(Path::to_str)
        && let Some((stamp, analyzed, genre_missing)) = db
            .query_row(
                "
            SELECT stamp, analyzed, genre IS NULL FROM tracks
            WHERE path = ?1 AND (NOT analyzed OR acoustic_ver < ?2)
              AND NOT missing AND stamp IS NOT NULL
              AND (manual OR EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path AND present))
        ",
                params![path, ACOUSTIC_VERSION],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0, row.get::<_, i64>(2)? != 0)),
            )
            .optional()?
    {
        return Ok(Some(AnalysisJob {
            path: PathBuf::from(path),
            stamp,
            kind: if analyzed {
                AnalysisKind::AcousticsOnly
            } else {
                AnalysisKind::LoudnessAndAcoustics
            },
            need_genre: genre_missing,
        }));
    }
    if let Some((path, stamp, genre_missing)) = db
        .query_row(
            "
        SELECT path, stamp, genre IS NULL FROM tracks
        WHERE NOT analyzed AND NOT missing AND stamp IS NOT NULL
          AND (manual OR EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path AND present))
        ORDER BY path LIMIT 1
    ",
            [],
            |row| Ok((PathBuf::from(row.get::<_, String>(0)?), row.get::<_, String>(1)?, row.get::<_, i64>(2)? != 0)),
        )
        .optional()?
    {
        return Ok(Some(AnalysisJob {
            path,
            stamp,
            kind: AnalysisKind::LoudnessAndAcoustics,
            need_genre: genre_missing,
        }));
    }
    let job = db
        .query_row(
            "
        SELECT path, stamp, genre IS NULL FROM tracks
        WHERE acoustic_ver < ?1 AND NOT missing AND stamp IS NOT NULL
          AND (manual OR EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path AND present))
        ORDER BY path LIMIT 1
    ",
            [ACOUSTIC_VERSION],
            |row| Ok((PathBuf::from(row.get::<_, String>(0)?), row.get::<_, String>(1)?, row.get::<_, i64>(2)? != 0)),
        )
        .optional()?
        .map(|(path, stamp, need_genre)| AnalysisJob {
            path,
            stamp,
            kind: AnalysisKind::AcousticsOnly,
            need_genre,
        });
    Ok(job)
}

pub(super) fn upsert_lyrics(db: &Connection, rec: &super::lyrics::LyricsRecord) -> Result<()> {
    db.execute_cached(
        "
        INSERT INTO lyrics(path, source, instrumental, synced_lrc, plain_text, romanized_text, translation_text, updated_at)
        VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(path) DO UPDATE SET
            source = excluded.source,
            instrumental = excluded.instrumental,
            synced_lrc = excluded.synced_lrc,
            plain_text = excluded.plain_text,
            romanized_text = excluded.romanized_text,
            translation_text = excluded.translation_text,
            updated_at = excluded.updated_at
        ",
        params![
            key(&rec.path)?,
            rec.source,
            i64::from(rec.instrumental),
            rec.synced_lrc,
            rec.plain_text,
            rec.romanized_text,
            rec.translation_text,
            rec.updated_at,
        ],
    )?;
    Ok(())
}

// Used by the upcoming lyrics viewer UI (and lyrics tests).
#[allow(dead_code)]
pub(super) fn load_lyrics(db: &Connection, path: &Path) -> Result<Option<super::lyrics::LyricsRecord>> {
    let record = db
        .query_row(
            "
            SELECT path, source, instrumental, synced_lrc, plain_text, romanized_text, translation_text, updated_at
            FROM lyrics WHERE path = ?1
            ",
            [key(path)?],
            |row| {
                Ok(super::lyrics::LyricsRecord {
                    path: PathBuf::from(row.get::<_, String>(0)?),
                    source: row.get(1)?,
                    instrumental: row.get::<_, i64>(2)? != 0,
                    synced_lrc: row.get(3)?,
                    plain_text: row.get(4)?,
                    romanized_text: row.get(5)?,
                    translation_text: row.get(6)?,
                    updated_at: row.get(7)?,
                })
            },
        )
        .optional()?;
    Ok(record)
}

pub(super) fn cached_lyrics_paths(db: &Connection) -> Result<HashSet<PathBuf>> {
    let mut stmt = db.prepare("SELECT path FROM lyrics")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn lyrics_stats(db: &Connection) -> Result<super::lyrics::LyricsStats> {
    let stats = db.query_row(
        "
        SELECT
            COUNT(*),
            COALESCE(SUM(CASE WHEN synced_lrc IS NOT NULL OR plain_text IS NOT NULL THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN synced_lrc IS NOT NULL AND synced_lrc <> '' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN instrumental <> 0 THEN 1 ELSE 0 END), 0)
        FROM lyrics
        ",
        [],
        |row| {
            Ok(super::lyrics::LyricsStats {
                total_cached: row.get::<_, i64>(0)?.max(0) as usize,
                with_text: row.get::<_, i64>(1)?.max(0) as usize,
                synced: row.get::<_, i64>(2)?.max(0) as usize,
                instrumental: row.get::<_, i64>(3)?.max(0) as usize,
            })
        },
    )?;
    Ok(stats)
}
