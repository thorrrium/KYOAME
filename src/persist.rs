use std::{fs, io, path::PathBuf};

use pslsvt_snd::audio::RepeatMode;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(default)]
pub struct PlayerState {
    pub queue: Vec<PathBuf>,
    pub track: usize,
    pub position: f64,
    pub volume: f32,
    pub device: Option<String>,
    pub palette: usize,
    pub scale: Option<u8>,
    pub eq_gains: [f32; 10],
    pub eq_enabled: bool,
    pub spectrum_mode: SpectrumMode,
    pub background_spectrum: BackgroundSpectrum,
    pub normalize_volume: bool,
    pub normalize_preamp: f32,
    pub repeat: RepeatMode,
    pub library_rain: LibraryRain,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
pub enum LibraryRain {
    #[default]
    Quiet,
    Full,
    Off,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
pub enum SpectrumMode {
    #[default]
    Bars,
    Glyphs,
    Step,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
pub enum BackgroundSpectrum {
    Off,
    #[default]
    NowPlaying,
    Everywhere,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            queue: Vec::new(),
            track: 0,
            position: 0.0,
            volume: 0.62,
            device: None,
            palette: 0,
            scale: None,
            eq_gains: [0.0; 10],
            eq_enabled: true,
            spectrum_mode: SpectrumMode::default(),
            background_spectrum: BackgroundSpectrum::default(),
            normalize_volume: false,
            normalize_preamp: 0.0,
            repeat: RepeatMode::Off,
            library_rain: LibraryRain::default(),
        }
    }
}

fn config_path() -> io::Result<PathBuf> {
    dirs::config_dir()
        .map(|directory| directory.join("pslsvt").join("config.json"))
        .ok_or_else(|| io::Error::other("не найдена папка настроек"))
}

pub fn load() -> io::Result<PlayerState> {
    let data = match fs::read(config_path()?) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(PlayerState::default()),
        Err(error) => return Err(error),
    };
    let mut state: PlayerState = serde_json::from_slice(&data)?;
    state.track = state.track.min(state.queue.len().saturating_sub(1));
    state.position = state.position.max(0.0);
    state.volume = state.volume.clamp(0.0, 1.0);
    state.eq_gains = state.eq_gains.map(|gain| gain.clamp(-12.0, 12.0));
    state.normalize_preamp = state.normalize_preamp.clamp(-6.0, 6.0);
    Ok(state)
}

pub fn save(state: &PlayerState) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(state)?;
    let path = config_path()?;
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("нет папки настроек"))?;
    fs::create_dir_all(directory)?;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, data)?;
    fs::rename(temporary, path)
}
