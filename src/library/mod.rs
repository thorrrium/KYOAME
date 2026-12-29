use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

pub mod acoustics;
pub mod covers;
mod db;
pub mod dedupe;
pub mod enricher;
pub mod enrichment;
mod loudness;
pub mod lyrics;
mod playlist;
mod tags;
mod worker;

pub use tags::supported as supported_audio;

pub fn is_playlist(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("m3u") || ext.eq_ignore_ascii_case("m3u8"))
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn title_from_path(path: &Path) -> Cow<'_, str> {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

#[derive(Clone, Debug, Default)]
pub struct PlayEventRecord {
    pub path: PathBuf,
    pub played_sec: f64,
    pub duration_sec: f64,
    pub skipped: bool,
    pub organic: bool,
    pub hour: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TrackBehavior {
    pub plays: u32,
    pub completions: u32,
    pub early_skips: u32,
    pub avg_ratio: f32,
    pub last_played_at: i64,
    pub hour_hits: [u16; 4],
}

#[derive(Default)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub number: Option<u32>,
    pub bitrate: Option<u32>,
    pub duration: Option<f64>,
    pub glyph: String,
    pub embedded: bool,
    pub missing: bool,
    pub tag_error: Option<String>,
    pub replay_gain: Option<f64>,
    pub replay_peak: Option<f64>,
    pub lufs: Option<f64>,
    pub peak: Option<f64>,
    pub analysis_error: Option<String>,
    pub acoustics: Option<acoustics::AcousticVector>,
}

impl Track {
    pub fn gain(&self, preamp: f32) -> f32 {
        let Some(gain) = self
            .replay_gain
            .or_else(|| self.lufs.map(|lufs| -18.0 - lufs))
        else {
            return 0.0;
        };
        let gain = (gain + f64::from(preamp)).clamp(-12.0, 12.0);
        let peak = self
            .peak
            .into_iter()
            .chain(self.replay_peak)
            .fold(0.0, f64::max);
        if peak > 0.0 {
            gain.min(-20.0 * peak.log10()).max(-12.0) as f32
        } else {
            gain.min(0.0) as f32
        }
    }
}

#[derive(Default)]
pub struct Snapshot {
    pub tracks: Vec<Track>,
    pub folders: Vec<PathBuf>,
    pub favorites: HashSet<PathBuf>,
    pub glyphs: HashMap<String, Vec<u8>>,
    pub playlists: Vec<Playlist>,
    pub recent: Vec<PathBuf>,
    pub added: Vec<PathBuf>,
    pub dislikes: HashSet<PathBuf>,
    pub behavior: HashMap<PathBuf, TrackBehavior>,
    pub acoustic_done: usize,
    pub acoustic_total: usize,
    index: HashMap<PathBuf, usize>,
    search: Vec<String>,
}

pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub tracks: Vec<PathBuf>,
}

impl Snapshot {
    pub(crate) fn new(
        tracks: Vec<Track>,
        folders: Vec<PathBuf>,
        favorites: HashSet<PathBuf>,
        glyphs: HashMap<String, Vec<u8>>,
    ) -> Self {
        let index = tracks
            .iter()
            .enumerate()
            .map(|(i, track)| (track.path.clone(), i))
            .collect();
        let acoustic_total = tracks.iter().filter(|track| !track.missing).count();
        let acoustic_done = tracks
            .iter()
            .filter(|track| !track.missing && track.acoustics.is_some())
            .count();
        let search = tracks
            .iter()
            .map(|track| {
                format!(
                    "{}\n{}\n{}\n{}\n{}\n{}",
                    track.title,
                    track.artist.as_deref().unwrap_or_default(),
                    track.album.as_deref().unwrap_or_default(),
                    track.genre.as_deref().unwrap_or_default(),
                    track.path.display(),
                    track.year.map_or_else(String::new, |year| year.to_string())
                )
                .to_lowercase()
            })
            .collect();
        Self {
            tracks,
            folders,
            favorites,
            glyphs,
            acoustic_done,
            acoustic_total,
            index,
            search,
            ..Self::default()
        }
    }

    pub fn track(&self, path: &Path) -> Option<&Track> {
        self.index.get(path).map(|&i| &self.tracks[i])
    }

    pub fn search(&self, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        self.search
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                query
                    .split_whitespace()
                    .all(|term| row.contains(term))
                    .then_some(index)
            })
            .collect()
    }
}

pub enum Command {
    AddFolder(PathBuf),
    RemoveFolder(PathBuf),
    ImportFiles(Vec<PathBuf>),
    Scan { verify: bool },
    SetFavorite(PathBuf, bool),
    SetDislike(PathBuf, bool),
    ClearDislikes,
    RecordPlayEvent(PlayEventRecord),
    Played(PathBuf),
    ImportPlaylist(PathBuf),
    ExportPlaylist(PathBuf, Vec<PathBuf>),
    SavePlaylist(String, Vec<PathBuf>),
    AppendPlaylist(i64, Vec<PathBuf>),
    RenamePlaylist(i64, String),
    DeletePlaylist(i64),
    ReplacePlaylistPaths(Vec<(PathBuf, PathBuf)>),
    Cover(PathBuf),
}

pub enum Event {
    Index(Box<Snapshot>),
    Progress { done: usize, total: usize },
    ScanFinished,
    Measured(PathBuf, Option<f64>, Option<f64>, Option<String>),
    AcousticMeasured(PathBuf, Option<acoustics::AcousticVector>, Option<String>),
    FavoriteChanged(PathBuf, bool),
    DislikeChanged(PathBuf, bool),
    DislikesCleared,
    BehaviorUpdated(PathBuf, TrackBehavior),
    Enrichment(Arc<enrichment::EnrichmentGraph>),
    Playlists(Vec<Playlist>),
    Recent(PathBuf),
    Cover(PathBuf, Option<covers::RgbaImage>),
    Notice(String),
    Error(String),
}

pub struct Library {
    sender: Option<Sender<Command>>,
    receiver: Receiver<Event>,
    cancelled: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Library {
    pub fn start(queue: Vec<PathBuf>) -> Result<Self> {
        Self::open(crate::persist::library_path()?, queue)
    }

    fn open(path: PathBuf, queue: Vec<PathBuf>) -> Result<Self> {
        let (sender, commands) = mpsc::channel();
        let (events, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let worker = thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                if let Err(error) = worker::run(&path, queue, commands, &events, worker_cancelled)
                    && events
                        .send(Event::Error(format!("Библиотека: {error}")))
                        .is_err()
                {
                    eprintln!("Библиотека: {error}");
                }
            })?;
        Ok(Self {
            sender: Some(sender),
            receiver,
            cancelled,
            worker: Some(worker),
        })
    }

    pub fn send(&self, command: Command) -> bool {
        self.sender
            .as_ref()
            .is_some_and(|sender| sender.send(command).is_ok())
    }

    pub fn receive(&self) -> Option<Event> {
        self.receiver.try_recv().ok()
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        drop(self.sender.take());
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            eprintln!("Поток библиотеки завершился аварийно");
        }
    }
}

#[cfg(test)]
mod tests;

impl Snapshot {
    pub fn apply_measurement(
        &mut self,
        path: &Path,
        lufs: Option<f64>,
        peak: Option<f64>,
        error: Option<String>,
    ) {
        if let Some(&index) = self.index.get(path) {
            let track = &mut self.tracks[index];
            track.lufs = lufs;
            track.peak = peak;
            track.analysis_error = error;
        }
    }

    pub fn apply_acoustics(
        &mut self,
        path: &Path,
        acoustics: Option<acoustics::AcousticVector>,
        genre: Option<String>,
    ) {
        if let Some(&index) = self.index.get(path) {
            let track = &mut self.tracks[index];
            let was_none = track.acoustics.is_none();
            if let Some(vec) = acoustics {
                track.acoustics = Some(vec);
                if was_none && !track.missing {
                    self.acoustic_done = (self.acoustic_done + 1).min(self.acoustic_total);
                }
            }
            if track.genre.is_none()
                && let Some(g) = genre
            {
                track.genre = Some(g);
            }
        }
    }
}
