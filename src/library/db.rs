use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params};

use super::{Result, Snapshot, Track, covers, tags, title_from_path};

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
    let db = Connection::open(path)?;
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
               missing, tag_error, replay_gain, replay_peak, lufs, peak, analysis_error
        FROM tracks WHERE manual OR EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path)
        ORDER BY title COLLATE NOCASE, path
    ")?;
    let rows = statement.query_map([], |row| {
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
        })
    })?;
    let tracks = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut statement = db.prepare("SELECT path FROM favorites")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
    let favorites = rows.collect::<rusqlite::Result<HashSet<_>>>()?;
    let mut statement = db.prepare("SELECT glyph, pixels FROM glyph_covers")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let glyphs = rows.collect::<rusqlite::Result<_>>()?;
    Ok(Snapshot::new(tracks, folders(db)?, favorites, glyphs))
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
        UPDATE tracks SET manual = manual OR ?3, missing = 0 WHERE path = ?1 AND stamp = ?2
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
        INSERT INTO tracks(path, stamp, title, artist, album, year, duration, glyph, cover, manual,
                           tag_error, replay_gain, replay_peak)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
        ON CONFLICT(path) DO UPDATE SET
            lufs = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN lufs END,
            peak = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN peak END,
            analyzed = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN analyzed ELSE 0 END,
            analysis_error = CASE WHEN stamp = excluded.stamp AND NOT ?14 THEN analysis_error END,
            stamp = excluded.stamp, title = excluded.title, artist = excluded.artist,
            album = excluded.album, year = excluded.year, duration = excluded.duration,
            glyph = excluded.glyph, cover = excluded.cover, manual = manual OR excluded.manual,
            missing = 0, tag_error = excluded.tag_error,
            replay_gain = excluded.replay_gain, replay_peak = excluded.replay_peak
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
            force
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
    for (position, path) in paths.iter().enumerate() {
        tx.execute_cached(
            "INSERT INTO playlist_tracks VALUES (?1, ?2, ?3)",
            params![id, position, key(path)?],
        )?;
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
) -> Result<Option<(PathBuf, String)>> {
    if let Some(path) = preferred.and_then(Path::to_str)
        && let Some(stamp) = db.query_row("
            SELECT stamp FROM tracks WHERE path = ?1 AND NOT analyzed AND NOT missing AND stamp IS NOT NULL
              AND (manual OR EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path AND present))
        ", [path], |row| row.get(0)).optional()?
    {
        return Ok(Some((PathBuf::from(path), stamp)));
    }
    let job = db.query_row("
        SELECT path, stamp FROM tracks WHERE NOT analyzed AND NOT missing AND stamp IS NOT NULL
          AND (manual OR EXISTS (SELECT 1 FROM folder_tracks WHERE folder_tracks.path = tracks.path AND present))
        ORDER BY path LIMIT 1
    ", [], |row| Ok((PathBuf::from(row.get::<_, String>(0)?), row.get(1)?))).optional()?;
    Ok(job)
}
