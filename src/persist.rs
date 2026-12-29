use std::{
    fs, io,
    path::PathBuf,
    sync::mpsc,
    thread::{self, JoinHandle},
};

use pslsvt_snd::audio::RepeatMode;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct PlayerState {
    pub queue: Vec<PathBuf>,
    pub queue_start: usize,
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
    pub shuffle: bool,
    pub panels: Panels,
    pub library_rain: LibraryRain,
    pub optics: Optics,
    pub appearance: Appearance,
    pub wave: WavePrefs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum WaveSeed {
    #[default]
    All,
    Favorites,
    Added,
    Discovery,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum WaveMood {
    #[default]
    Any,
    Calm,
    Energetic,
    Nocturnal,
    Bright,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum WaveFreshness {
    #[default]
    Balanced,
    Familiar,
    Unexplored,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct WavePrefs {
    pub seed: WaveSeed,
    pub mood: WaveMood,
    pub freshness: WaveFreshness,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum FontChoice {
    #[default]
    Arisetsu,
    Classic,
    Dot,
    Plex,
    Pixel,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum DepthLevel {
    Flat,
    Medium,
    #[default]
    Deep,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum AmbientMode {
    #[default]
    Ant,
    Relief,
    Isolines,
    Caravan,
    Depth,
    Joints,
    Waves,
    Tapestry,
    Rain,
    Static,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum AmbientColorMode {
    Mono,
    #[default]
    Accent,
    Duotone,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum NoiseMode {
    Snow,
    Film,
    #[default]
    Both,
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct GlyphStyle {
    pub font: FontChoice,
    pub width: u16,
    pub gap: u8,
}

impl Default for GlyphStyle {
    fn default() -> Self {
        Self {
            font: FontChoice::Classic,
            width: 100,
            gap: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct CoverStyle {
    pub enabled: bool,
    pub matrix: u8,
    pub tones: u8,
    pub resolution: u16,
    pub use_art_color: bool,
    pub xerox_light: bool,
}

impl Default for CoverStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            matrix: 8,
            tones: 5,
            resolution: 320,
            use_art_color: false,
            xerox_light: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Appearance {
    pub interface_font: FontChoice,
    pub font_scale: u8,
    pub depth: DepthLevel,
    pub glyphs: GlyphStyle,
    pub cover: CoverStyle,
    pub fog: u8,
    pub taskbar_widget: bool,
    pub widget_position: Option<[f32; 2]>,
    pub custom_titlebar: bool,
    pub animations: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            interface_font: FontChoice::Arisetsu,
            font_scale: 100,
            depth: DepthLevel::Deep,
            glyphs: GlyphStyle::default(),
            cover: CoverStyle::default(),
            fog: 65,
            taskbar_widget: false,
            widget_position: None,
            custom_titlebar: false,
            animations: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Panels {
    pub menu_width: f32,
    pub queue_width: f32,
    pub menu_collapsed: bool,
    pub queue_collapsed: bool,
    pub spectrum_height: f32,
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            menu_width: 216.0,
            queue_width: 296.0,
            menu_collapsed: false,
            queue_collapsed: false,
            spectrum_height: 300.0,
        }
    }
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

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Optics {
    pub glow: f32,
    pub glitch: bool,
    pub ambient_mode: AmbientMode,
    pub ambient_color: AmbientColorMode,
    pub ambient_opacity: u8,
    pub ambient_contrast: u8,
    pub ambient_weight: f32,
    pub ambient_density: u8,
    pub ambient_speed: f32,
    pub glyph_drift: bool,
    pub grid: bool,
    pub grid_pitch: u16,
    pub grid_alpha: u8,
    pub rain_set: RainSet,
    pub noise_mode: NoiseMode,
    pub noise_intensity: u8,
    pub scan: f32,
    pub vignette: bool,
    pub rays: bool,
    pub creases: bool,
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
            glow: 5.0,
            glitch: true,
            ambient_mode: AmbientMode::Ant,
            ambient_color: AmbientColorMode::Accent,
            ambient_opacity: 82,
            ambient_contrast: 115,
            ambient_weight: 1.5,
            ambient_density: 100,
            ambient_speed: 1.0,
            glyph_drift: false,
            grid: true,
            grid_pitch: 64,
            grid_alpha: 26,
            rain_set: RainSet::Mixed,
            noise_mode: NoiseMode::Both,
            noise_intensity: 4,
            scan: 1.0,
            vignette: true,
            rays: true,
            creases: true,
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
        self.glow = self.glow.clamp(0.0, 14.0);
        self.ambient_opacity = self.ambient_opacity.min(100);
        self.ambient_contrast = self.ambient_contrast.clamp(50, 180);
        self.ambient_weight = self.ambient_weight.clamp(0.6, 3.0);
        self.ambient_density = self.ambient_density.clamp(30, 180);
        self.ambient_speed = self.ambient_speed.clamp(0.2, 2.5);
        self.grid_pitch = match self.grid_pitch {
            48 | 64 | 96 => self.grid_pitch,
            _ => 64,
        };
        self.grid_alpha = self.grid_alpha.min(100);
        self.noise_intensity = self.noise_intensity.min(25);
        self.scan = self.scan.clamp(0.0, 2.0);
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
            queue_start: 0,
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
            shuffle: false,
            panels: Panels::default(),
            library_rain: LibraryRain::default(),
            optics: Optics::default(),
            appearance: Appearance::default(),
            wave: WavePrefs::default(),
        }
    }
}

fn data_file(file: &str, system_dir: fn() -> Option<PathBuf>) -> io::Result<PathBuf> {
    if cfg!(feature = "portable") {
        let executable = std::env::current_exe()?;
        let directory = executable
            .parent()
            .ok_or_else(|| io::Error::other("не найдена папка плеера"))?;
        return Ok(directory.join("PSLSVT-SND-Data").join(file));
    }
    system_dir()
        .map(|directory| directory.join("pslsvt").join(file))
        .ok_or_else(|| io::Error::other("не найдена системная папка для данных плеера"))
}

fn config_path() -> io::Result<PathBuf> {
    data_file("config.json", dirs::config_dir)
}

pub fn library_path() -> io::Result<PathBuf> {
    data_file("library.db", dirs::data_dir)
}

pub fn quarantine_dir() -> io::Result<PathBuf> {
    data_file("quarantine", dirs::data_dir)
}

pub fn load() -> io::Result<PlayerState> {
    let data = match fs::read(config_path()?) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(PlayerState::default()),
        Err(error) => return Err(error),
    };
    decode(&data)
}

fn decode(data: &[u8]) -> io::Result<PlayerState> {
    let mut state: PlayerState = serde_json::from_slice(data)?;
    if state.palette >= 20 {
        state.palette = 0;
    }
    state.track = state.track.min(state.queue.len().saturating_sub(1));
    if state.queue_start >= state.queue.len() {
        state.queue_start = 0;
    }
    state.panels.menu_width = state.panels.menu_width.clamp(150.0, 560.0);
    state.panels.queue_width = state.panels.queue_width.clamp(170.0, 640.0);
    state.panels.spectrum_height = state.panels.spectrum_height.clamp(150.0, 1000.0);
    state.position = state.position.max(0.0);
    state.volume = state.volume.clamp(0.0, 1.0);
    state.eq_gains = state.eq_gains.map(|gain| gain.clamp(-12.0, 12.0));
    state.normalize_preamp = state.normalize_preamp.clamp(-6.0, 6.0);
    state.optics.clamp();
    let appearance = &mut state.appearance;
    appearance.font_scale = appearance.font_scale.clamp(80, 150);
    appearance.cover.matrix = if appearance.cover.matrix == 4 { 4 } else { 8 };
    appearance.cover.tones = if appearance.cover.tones == 3 { 3 } else { 5 };
    appearance.cover.resolution = appearance.cover.resolution.clamp(48, 480);
    appearance.glyphs.width = appearance.glyphs.width.clamp(60, 180);
    appearance.glyphs.gap = appearance.glyphs.gap.min(65);
    appearance.fog = appearance.fog.min(100);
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

pub struct Saver {
    sender: Option<mpsc::Sender<PlayerState>>,
    errors: mpsc::Receiver<String>,
    worker: Option<JoinHandle<()>>,
}

impl Saver {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<PlayerState>();
        let (err_tx, errors) = mpsc::channel::<String>();
        let worker = thread::Builder::new()
            .name("persist-save".into())
            .spawn(move || {
                while let Ok(mut state) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        state = newer;
                    }
                    if let Err(error) = save(&state) {
                        let _ = err_tx.send(error.to_string());
                    }
                }
            })
            .ok();
        Self {
            sender: worker.is_some().then_some(tx),
            errors,
            worker,
        }
    }

    pub fn schedule(&self, state: PlayerState) -> io::Result<()> {
        if let Some(sender) = &self.sender
            && sender.send(state).is_ok()
        {
            return Ok(());
        }
        Err(io::Error::other("поток сохранения остановлен"))
    }

    pub fn take_error(&self) -> Option<String> {
        self.errors.try_recv().ok()
    }

    pub fn flush_and_save(&mut self, state: &PlayerState) -> io::Result<()> {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        save(state)
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "portable")]
    #[test]
    fn portable_files_live_next_to_the_executable() -> io::Result<()> {
        let executable = std::env::current_exe()?;
        let data = executable.with_file_name("PSLSVT-SND-Data");
        assert_eq!(config_path()?, data.join("config.json"));
        assert_eq!(library_path()?, data.join("library.db"));
        Ok(())
    }

    #[test]
    fn old_config_keeps_user_settings_and_defaults_new_features() -> io::Result<()> {
        let state = decode(
            br#"{"queue":["old.wav"],"track":99,"position":7.5,"volume":0.42,"optics":{"retrace":true,"grain":true,"film":15,"rain":true}}"#,
        )?;
        assert_eq!(state.queue, [PathBuf::from("old.wav")]);
        assert_eq!(state.queue_start, 0);
        assert_eq!(state.track, 0);
        assert_eq!(state.position, 7.5);
        assert_eq!(state.volume, 0.42);
        assert_eq!(state.repeat, RepeatMode::Off);
        assert_eq!(state.optics.bands, 40);
        assert_eq!(state.optics.ambient_mode, AmbientMode::Ant);
        assert_eq!(state.optics.ambient_color, AmbientColorMode::Accent);
        assert_eq!(state.optics.noise_mode, NoiseMode::Both);
        assert_eq!(state.optics.noise_intensity, 4);
        assert_eq!(state.optics.grid_pitch, 64);
        assert!(state.optics.rays);
        assert!(state.optics.creases);
        assert!(state.appearance.cover.xerox_light);
        assert_eq!(state.appearance.depth, DepthLevel::Deep);
        assert_eq!(state.appearance.font_scale, 100);
        assert!(!state.appearance.custom_titlebar);
        assert!(state.appearance.animations);
        assert_eq!(state.wave, WavePrefs::default());
        Ok(())
    }

    #[test]
    fn partial_config_reports_an_error_and_valid_ranges_are_clamped() -> io::Result<()> {
        assert_eq!(
            decode(b"{").err().map(|error| error.kind()),
            Some(io::ErrorKind::UnexpectedEof)
        );
        let state = decode(
            br#"{"volume":5,"position":-1,"appearance":{"font_scale":220},"optics":{"fps":0,"bands":100,"ambient_opacity":180,"ambient_contrast":10,"ambient_weight":9.0,"ambient_density":250,"ambient_speed":8.0,"grid_pitch":72,"grid_alpha":150,"noise_intensity":99}}"#,
        )?;
        assert_eq!(state.volume, 1.0);
        assert_eq!(state.position, 0.0);
        assert_eq!(state.appearance.font_scale, 150);
        assert_eq!(state.optics.fps, 10);
        assert_eq!(state.optics.bands, 64);
        assert_eq!(state.optics.ambient_opacity, 100);
        assert_eq!(state.optics.ambient_contrast, 50);
        assert_eq!(state.optics.ambient_weight, 3.0);
        assert_eq!(state.optics.ambient_density, 180);
        assert_eq!(state.optics.ambient_speed, 2.5);
        assert_eq!(state.optics.grid_pitch, 64);
        assert_eq!(state.optics.grid_alpha, 100);
        assert_eq!(state.optics.noise_intensity, 25);
        Ok(())
    }
}
