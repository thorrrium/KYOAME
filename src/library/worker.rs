use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use notify::{EventKind, RecursiveMode, Watcher};
use rusqlite::{Connection, OptionalExtension, params};

use super::{
    Command, Event, Result,
    db::{self, ExecuteCached},
    loudness, playlist, tags,
};

struct Analysis {
    path: PathBuf,
    stamp: String,
    result: Result<(Option<f64>, f64)>,
}

fn publish(events: &Sender<Event>, event: Event) {
    // A closed UI can no longer observe progress.
    let _ = events.send(event);
}

fn walk(root: &Path, cancelled: &AtomicBool) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut directories = vec![root.to_owned()];
    while let Some(directory) = directories.pop() {
        if cancelled.load(Ordering::Acquire) {
            return Err("сканирование остановлено".into());
        }
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{}: {error}", directory.display()).into()),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                directories.push(entry.path());
            } else if kind.is_file() {
                let path = entry.path();
                if tags::supported(&path) {
                    files.push(path);
                }
            }
        }
    }
    Ok(files)
}

fn scan_root(
    db: &mut Connection,
    root: &Path,
    verify: bool,
    events: &Sender<Event>,
    cancelled: &AtomicBool,
) -> Result<()> {
    publish(events, Event::Progress { done: 0, total: 0 });
    let paths = walk(root, cancelled)?;
    let root_key = db::key(root)?;
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE folder_tracks SET present = 0 WHERE folder = ?1",
        [root_key],
    )?;
    let total = paths.len();
    for (index, path) in paths.into_iter().enumerate() {
        if cancelled.load(Ordering::Acquire) {
            return Err("сканирование остановлено".into());
        }
        if index.is_multiple_of(64) {
            publish(events, Event::Progress { done: index, total });
        }
        if let Err(error) = db::key(&path) {
            publish(events, Event::Error(error.to_string()));
            continue;
        }
        db::update_path(&tx, &path, false, verify)?;
        tx.execute_cached(
            "
            INSERT INTO folder_tracks(folder, path, present) VALUES (?1, ?2, 1)
            ON CONFLICT(folder, path) DO UPDATE SET present = 1
        ",
            params![root_key, db::key(&path)?],
        )?;
    }
    db::missing_after_scan(&tx, root)?;
    tx.commit()?;
    Ok(())
}

fn scan(
    db: &mut Connection,
    roots: Vec<PathBuf>,
    verify: bool,
    manual: bool,
    events: &Sender<Event>,
    cancelled: &AtomicBool,
) -> Result<()> {
    for root in roots {
        if let Err(error) = scan_root(db, &root, verify, events, cancelled) {
            publish(
                events,
                Event::Error(format!("Папка «{}»: {error}", root.display())),
            );
        }
    }
    if manual {
        let paths = db::manual_paths(db)?;
        update_manual(db, paths, verify, false, events, cancelled)?;
    }
    Ok(())
}

fn update_manual(
    db: &mut Connection,
    paths: Vec<PathBuf>,
    verify: bool,
    restore: bool,
    events: &Sender<Event>,
    cancelled: &AtomicBool,
) -> Result<()> {
    let tx = db.transaction()?;
    let total = paths.len();
    for (index, path) in paths.into_iter().enumerate() {
        if cancelled.load(Ordering::Acquire) {
            return Err("сканирование остановлено".into());
        }
        if index.is_multiple_of(64) {
            publish(events, Event::Progress { done: index, total });
        }
        if let Err(error) = db::key(&path) {
            publish(events, Event::Error(error.to_string()));
            continue;
        }
        if !restore || !db::known(&tx, &path)? {
            db::update_path(&tx, &path, true, verify)?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn complete_scan(db: &Connection, events: &Sender<Event>, result: Result<()>) -> Result<()> {
    publish(events, Event::ScanFinished);
    result?;
    publish(events, Event::Index(db::read_snapshot(db)?));
    Ok(())
}

fn command(
    db: &mut Connection,
    action: Command,
    events: &Sender<Event>,
    cancelled: &AtomicBool,
    preferred: &mut Option<PathBuf>,
) -> Result<()> {
    match action {
        Command::AddFolder(root) => {
            let root = std::path::absolute(root)?;
            if !root.is_dir() {
                return Err(format!("Папка недоступна: {}", root.display()).into());
            }
            db.execute(
                "INSERT OR IGNORE INTO folders VALUES (?1)",
                [db::key(&root)?],
            )?;
            let result = scan(db, vec![root], false, false, events, cancelled);
            complete_scan(db, events, result)?;
        }
        Command::RemoveFolder(root) => {
            db.execute("DELETE FROM folders WHERE path = ?1", [db::key(&root)?])?;
            publish(events, Event::Index(db::read_snapshot(db)?));
        }
        Command::ImportFiles(paths) => {
            let result = update_manual(db, paths, false, false, events, cancelled);
            complete_scan(db, events, result)?;
        }
        Command::Scan { verify } => {
            let roots = db::folders(db)?;
            let result = scan(db, roots, verify, true, events, cancelled);
            complete_scan(db, events, result)?;
        }
        Command::SetFavorite(path, favorite) => {
            let sql = if favorite {
                "INSERT OR IGNORE INTO favorites VALUES (?1)"
            } else {
                "DELETE FROM favorites WHERE path = ?1"
            };
            db.execute_cached(sql, [db::key(&path)?])?;
            publish(events, Event::FavoriteChanged(path, favorite));
        }
        Command::Played(path) => {
            db.execute_cached(
                "
                INSERT INTO recent VALUES (?1, unixepoch('subsec') * 1000)
                ON CONFLICT(path) DO UPDATE SET played = excluded.played
            ",
                [db::key(&path)?],
            )?;
            *preferred = Some(path.clone());
            publish(events, Event::Recent(path));
        }
        Command::ImportPlaylist(path) => {
            let tracks = playlist::read(&path)?;
            if tracks.is_empty() {
                return Err("В плейлисте нет поддерживаемых локальных треков".into());
            }
            let result = update_manual(db, tracks.clone(), false, true, events, cancelled);
            complete_scan(db, events, result)?;
            db::save_playlist(db, &super::title_from_path(&path), &tracks)?;
            publish(events, Event::Playlists(db::playlists(db)?));
            publish(
                events,
                Event::Notice(format!("Плейлист импортирован · {} треков", tracks.len())),
            );
        }
        Command::ExportPlaylist(path, tracks) => {
            playlist::write(&path, &tracks)?;
            publish(
                events,
                Event::Notice(format!("Плейлист сохранён · {} треков", tracks.len())),
            );
        }
        Command::SavePlaylist(name, tracks) => {
            db::save_playlist(db, &name, &tracks)?;
            publish(events, Event::Playlists(db::playlists(db)?));
            publish(events, Event::Notice("ПЛЕЙЛИСТ · СОХРАНЁН".into()));
        }
        Command::AppendPlaylist(id, tracks) => {
            db::append_playlist(db, id, &tracks)?;
            publish(events, Event::Playlists(db::playlists(db)?));
            publish(events, Event::Notice("ПЛЕЙЛИСТ · ТРЕКИ ДОБАВЛЕНЫ".into()));
        }
        Command::RenamePlaylist(id, name) => {
            db.execute(
                "UPDATE playlists SET name = ?2 WHERE id = ?1",
                params![id, name],
            )?;
            publish(events, Event::Playlists(db::playlists(db)?));
        }
        Command::DeletePlaylist(id) => {
            db.execute("DELETE FROM playlists WHERE id = ?1", [id])?;
            publish(events, Event::Playlists(db::playlists(db)?));
        }
        Command::Cover(path) => {
            let bytes: Option<Vec<u8>> = db
                .query_row(
                    "SELECT cover FROM tracks WHERE path = ?1 AND length(cover) <= 16777216",
                    [db::key(&path)?],
                    |row| row.get(0),
                )
                .optional()?;
            publish(
                events,
                Event::Cover(path, bytes.as_deref().and_then(super::covers::decode)),
            );
        }
    }
    Ok(())
}

fn store_analysis(db: &Connection, analysis: Analysis, events: &Sender<Event>) -> Result<()> {
    let (lufs, peak, error) = match analysis.result {
        Ok((lufs, peak)) => (lufs, Some(peak), None),
        Err(error) => (None, None, Some(error.to_string())),
    };
    if db.execute_cached(
        "
        UPDATE tracks SET analyzed = 1, lufs = ?3, peak = ?4, analysis_error = ?5
        WHERE path = ?1 AND stamp = ?2 AND NOT missing
    ",
        params![db::key(&analysis.path)?, analysis.stamp, lufs, peak, error],
    )? != 0
    {
        publish(events, Event::Measured(analysis.path, lufs, peak, error));
    }
    Ok(())
}

pub(super) fn run(
    database: &Path,
    queue: Vec<PathBuf>,
    commands: Receiver<Command>,
    events: &Sender<Event>,
    cancelled: Arc<AtomicBool>,
) -> Result<()> {
    let mut db = db::open(database)?;
    publish(events, Event::Index(db::read_snapshot(&db)?));

    let (watch_tx, watch_rx) = mpsc::sync_channel(1);
    let mut watcher =
        match notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let changed = match &event {
                Ok(event) => {
                    event.need_rescan()
                        || match event.kind {
                            EventKind::Access(_) => false,
                            EventKind::Modify(
                                notify::event::ModifyKind::Data(_)
                                | notify::event::ModifyKind::Metadata(_),
                            ) => event.paths.iter().any(|path| tags::supported(path)),
                            _ => {
                                event.paths.is_empty()
                                    || event.paths.iter().any(|path| {
                                        tags::supported(path)
                                            || path.extension().is_none()
                                            || path.is_dir()
                                    })
                            }
                        }
                }
                Err(_) => true,
            };
            if changed && watch_tx.try_send(()).is_err() {
                // A scan is already pending or the library has closed.
            }
        }) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                publish(
                    events,
                    Event::Error(format!("Наблюдение за папками: {error}")),
                );
                None
            }
        };

    let (job_tx, job_rx) = mpsc::channel::<(PathBuf, String)>();
    let (result_tx, result_rx) = mpsc::channel();
    let analysis_cancelled = cancelled.clone();
    thread::Builder::new()
        .name("library-loudness".into())
        .spawn(move || {
            while let Ok((path, stamp)) = job_rx.recv() {
                let result =
                    loudness::measure(&path, || analysis_cancelled.load(Ordering::Acquire));
                if analysis_cancelled.load(Ordering::Acquire)
                    || result_tx
                        .send(Analysis {
                            path,
                            stamp,
                            result,
                        })
                        .is_err()
                {
                    break;
                }
            }
        })?;

    let mut watch_roots = HashSet::new();
    let mut known_available = HashSet::new();
    let mut next_watch_check = Instant::now();
    let mut scan_at = Some(Instant::now());
    let mut startup_scan = true;
    let mut analysing = false;
    let mut work_available = true;
    let mut preferred = None;
    let result = update_manual(&mut db, queue, false, true, events, &cancelled);
    if !cancelled.load(Ordering::Acquire) {
        complete_scan(&db, events, result)?;
    }
    loop {
        match commands.recv_timeout(Duration::from_millis(75)) {
            Ok(action) => {
                if let Err(error) = command(&mut db, action, events, &cancelled, &mut preferred) {
                    publish(events, Event::Error(error.to_string()));
                }
                next_watch_check = Instant::now();
                work_available = true;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancelled.load(Ordering::Acquire) {
            continue;
        }
        let now = Instant::now();
        if now >= next_watch_check {
            next_watch_check = now + Duration::from_secs(2);
            let roots = db::folders(&db)?;
            let available: HashSet<_> =
                roots.iter().filter(|root| root.is_dir()).cloned().collect();
            if available != known_available {
                scan_at = Some(now + Duration::from_millis(300));
            }
            known_available = available;
            if let Some(watcher) = &mut watcher {
                for root in watch_roots.difference(&known_available) {
                    if let Err(error) = watcher.unwatch(root) {
                        eprintln!(
                            "Папка больше не отслеживается «{}»: {error}",
                            root.display()
                        );
                    }
                }
                watch_roots.retain(|root| known_available.contains(root));
                for root in known_available
                    .iter()
                    .filter(|root| !watch_roots.contains(*root))
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    match watcher.watch(&root, RecursiveMode::Recursive) {
                        Ok(()) => {
                            watch_roots.insert(root);
                        }
                        Err(error) => {
                            eprintln!("Не удалось отслеживать «{}»: {error}", root.display())
                        }
                    }
                }
            }
        }
        if watch_rx.try_recv().is_ok() {
            scan_at.get_or_insert(now + Duration::from_millis(300));
        }
        if scan_at.is_some_and(|deadline| now >= deadline) {
            scan_at = None;
            let roots = db::folders(&db)?;
            let result = scan(&mut db, roots, false, startup_scan, events, &cancelled);
            startup_scan = false;
            if let Err(error) = complete_scan(&db, events, result) {
                publish(events, Event::Error(error.to_string()));
            }
            work_available = true;
        }
        if let Ok(result) = result_rx.try_recv() {
            analysing = false;
            store_analysis(&db, result, events)?;
        }
        if work_available && !analysing {
            if let Some(job) = db::next_analysis(&db, preferred.as_deref())? {
                job_tx.send(job)?;
                analysing = true;
            } else {
                work_available = false;
            }
        }
    }
    Ok(())
}
