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
    pub optics: Optics,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
pub enum LibraryRain {
    #[default]
    Quiet,
    Full,
    Off,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
pub enum RainSet {
    #[default]
    Mixed,
    Kana,
    Kanji,
    Latin,
}

#[derive(Deserialize, Serialize)]
#[serde(default)]
pub struct Optics {
    pub grid: bool,
    pub rain: bool,
    pub rain_set: RainSet,
    pub rain_speed: u8,
    pub rain_density: u8,
    pub rain_brightness: u8,
    pub rain_trail: u8,
    pub scan: f32,
    pub grain: bool,
    pub vignette: bool,
    pub retrace: bool,
    pub film: u8,
    pub bands: u8,
    pub fps: u8,
    pub gravity: f32,
    pub smoothing_ms: u16,
    pub spread: u8,
    pub sensitivity: u16,
    pub depth: u8,
}

impl Default for Optics {
    fn default() -> Self {
        let spectrum = pslsvt_snd::audio::SpectrumSettings::default();
        Self {
            grid: true,
            rain: true,
            rain_set: RainSet::Mixed,
            rain_speed: 9,
            rain_density: 85,
            rain_brightness: 100,
            rain_trail: 12,
            scan: 1.0,
            grain: true,
            vignette: true,
            retrace: true,
            film: 1,
            bands: spectrum.bands,
            fps: spectrum.fps,
            gravity: spectrum.gravity,
            smoothing_ms: spectrum.smoothing_ms,
            spread: spectrum.spread,
            sensitivity: spectrum.sensitivity,
            depth: 34,
        }
    }
}

impl Optics {
    pub fn spectrum(&self) -> pslsvt_snd::audio::SpectrumSettings {
        pslsvt_snd::audio::SpectrumSettings {
            bands: self.bands,
            fps: self.fps,
            gravity: self.gravity,
            smoothing_ms: self.smoothing_ms,
            spread: self.spread,
            sensitivity: self.sensitivity,
        }
    }

    fn clamp(&mut self) {
        self.rain_speed = self.rain_speed.clamp(1, 20);
        self.rain_density = self.rain_density.clamp(10, 100);
        self.rain_brightness = self.rain_brightness.clamp(20, 100);
        self.rain_trail = self.rain_trail.clamp(4, 26);
        self.scan = self.scan.clamp(0.0, 2.0);
        self.film = self.film.min(100);
        self.bands = self.bands.clamp(16, 64);
        self.fps = self.fps.clamp(10, 120);
        self.gravity = self.gravity.clamp(0.0, 200.0);
        self.smoothing_ms = self.smoothing_ms.min(500);
        self.spread = self.spread.min(100);
        self.sensitivity = self.sensitivity.clamp(50, 200);
        self.depth = self.depth.clamp(12, 60);
    }
}

#[cfg(test)]
#[test]
fn spectrum_optics_load_old_and_new_values() -> serde_json::Result<()> {
    let old: Optics = serde_json::from_str(r#"{"fps":30,"gravity":25,"spread":47}"#)?;
    assert_eq!(old.fps, 30);
    assert_eq!(old.gravity, 25.0);
    assert_eq!(old.spread, 47);
    assert_eq!(old.smoothing_ms, 45);

    let mut configured: Optics =
        serde_json::from_str(r#"{"fps":120,"gravity":125.5,"smoothing_ms":501}"#)?;
    configured.clamp();
    assert_eq!(configured.fps, 120);
    assert_eq!(configured.gravity, 125.5);
    assert_eq!(configured.smoothing_ms, 500);
    let saved: Optics = serde_json::from_str(&serde_json::to_string(&configured)?)?;
    assert!(saved.spectrum() == configured.spectrum());
    Ok(())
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
            optics: Optics::default(),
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
    state.optics.clamp();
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
