use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui;
use pslsvt_snd::audio::{
    AudioEngine, PlayerCommand, PlayerEvent, RepeatMode, SpectrumFrame, TrackSource,
};

use super::theme;
use crate::{
    library::{self, Command as LibraryCommand, Event as LibraryEvent, Library, Snapshot},
    persist::{self, PlayerState},
};

mod clock;
mod effects;
mod eq;
mod layout;
mod optics_settings;
mod queue_edit;
mod track_info;
mod viz;
mod widgets;

const SAVE_INTERVAL: Duration = Duration::from_secs(5);
const DEVICE_INTERVAL: Duration = Duration::from_secs(2);
const LOST_TOAST: &str = "ПЛЕЕР · УСТРОЙСТВО ПРОПАЛО";
const DEFAULT_OUTPUT: &str = "Системное по умолчанию";

pub struct Player {
    state: PlayerState,
    layout: layout::Layout,
    engine: Option<AudioEngine>,
    devices: Vec<String>,
    playing: bool,
    loaded: bool,
    ended: bool,
    track_error: bool,
    total: f64,
    dirty: bool,
    last_save: Instant,
    next_devices: Instant,
    toast: Option<(String, Instant)>,
    spectrum: SpectrumFrame,
    animation_start: Instant,
    glyph_phase: f32,
    spectrum_read_at: Instant,
    library: Option<Library>,
    catalog: Snapshot,
    catalog_version: u64,
    scan_progress: Option<(usize, usize)>,
    track_gain: f32,
    recent_track: Option<PathBuf>,
    effects: Option<effects::Effects>,
    display_spectrum: viz::DisplaySpectrum,
    #[cfg(windows)]
    media: Option<super::media::Media>,
}

impl Player {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        cc.egui_ctx.set_fonts(theme::fonts());
        theme::apply(&cc.egui_ctx, theme::PALETTES[0]);
        let (state, config_error) = match persist::load() {
            Ok(state) => (state, None),
            Err(error) => (PlayerState::default(), Some(error)),
        };
        let mut player = Self::with_state(state);
        player.effects = cc.wgpu_render_state.as_ref().map(effects::Effects::new);
        player.devices = AudioEngine::devices();
        #[cfg(windows)]
        {
            player.media = match super::media::Media::new(cc) {
                Ok(media) => Some(media),
                Err(error) => {
                    eprintln!("Медиаклавиши Windows недоступны: {error}");
                    None
                }
            };
        }
        if let Some(error) = config_error {
            player.notify(format!("Не удалось прочитать настройки: {error}"));
        }
        let files = player.audio_files(files);
        if !files.is_empty() {
            player.state.queue = files;
            player.state.track = 0;
            player.state.position = 0.0;
            player.playing = true;
            player.dirty = true;
        }
        player.layout.track_info.add(&player.state.queue);
        match Library::start(player.state.queue.clone()) {
            Ok(library) => player.library = Some(library),
            Err(error) => player.notify(format!("Библиотека недоступна: {error}")),
        }
        player.connect();
        player
    }

    fn with_state(state: PlayerState) -> Self {
        Self {
            state,
            layout: layout::Layout::default(),
            engine: None,
            devices: Vec::new(),
            playing: false,
            loaded: false,
            ended: false,
            track_error: false,
            total: 0.0,
            dirty: false,
            last_save: Instant::now(),
            next_devices: Instant::now() + DEVICE_INTERVAL,
            toast: None,
            spectrum: SpectrumFrame::default(),
            animation_start: Instant::now(),
            glyph_phase: 0.0,
            spectrum_read_at: Instant::now(),
            library: None,
            catalog: Snapshot::default(),
            catalog_version: 0,
            scan_progress: None,
            track_gain: 0.0,
            recent_track: None,
            effects: None,
            display_spectrum: viz::DisplaySpectrum::default(),
            #[cfg(windows)]
            media: None,
        }
    }

    fn notify(&mut self, message: String) {
        self.toast = Some((message, Instant::now() + Duration::from_secs(4)));
    }

    fn audio_files(&mut self, files: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut accepted = Vec::new();
        let mut rejected = 0;
        for file in files {
            let supported = library::supported_audio(&file);
            match std::path::absolute(file) {
                Ok(path) if supported && path.is_file() => accepted.push(path),
                _ => rejected += 1,
            }
        }
        if rejected > 0 {
            self.notify(format!(
                "Пропущено недоступных или неподдерживаемых файлов: {rejected}"
            ));
        }
        accepted
    }

    fn connect(&mut self) {
        let result =
            AudioEngine::with_output_device(self.state.device.as_deref()).or_else(|error| {
                if self.state.device.is_none() {
                    return Err(error);
                }
                let engine = AudioEngine::with_output_device(None)?;
                self.state.device = None;
                self.dirty = true;
                self.notify(LOST_TOAST.into());
                Ok(engine)
            });
        match result {
            Ok(engine) => {
                self.engine = Some(engine);
                self.send(PlayerCommand::SetVolume(self.state.volume));
                self.send(PlayerCommand::SetRepeat(self.state.repeat));
                self.send(PlayerCommand::SetEqEnabled(self.state.eq_enabled));
                for (index, gain) in self.state.eq_gains.into_iter().enumerate() {
                    if gain != 0.0 {
                        self.send(PlayerCommand::SetEqBand(index, gain));
                    }
                }
                self.track_gain = 0.0;
                self.apply_track_gain(self.state.track);
                self.load_queue();
            }
            Err(error) => self.notify(format!("Выход звука недоступен: {error}")),
        }
    }

    fn send(&mut self, command: PlayerCommand) -> bool {
        let Some(engine) = &mut self.engine else {
            return false;
        };
        match engine.command(command) {
            Ok(()) => true,
            Err(error) => {
                self.notify(error);
                false
            }
        }
    }

    fn load_queue(&mut self) {
        if self.send_queue() && !self.state.queue.is_empty() {
            self.cue(self.state.track, self.state.position, !self.playing);
        }
    }

    fn send_queue(&mut self) -> bool {
        let playlist = self
            .state
            .queue
            .iter()
            .cloned()
            .map(|path| TrackSource { path })
            .collect();
        self.send(PlayerCommand::LoadPlaylist(playlist))
    }

    fn cue(&mut self, track: usize, position: f64, paused: bool) {
        self.apply_track_gain(track);
        let Some(engine) = &self.engine else { return };
        if let Err(error) = engine.cue(track, position, paused) {
            self.notify(error);
            self.apply_track_gain(self.state.track);
            return;
        }
        if self.state.track != track {
            self.total = 0.0;
        }
        self.state.track = track;
        self.state.position = position;
        self.playing = !paused;
        self.loaded = false;
        self.ended = false;
        self.track_error = false;
        self.dirty = true;
    }

    fn set_playing(&mut self, playing: bool) {
        if self.state.queue.is_empty() || self.playing == playing {
            return;
        }
        let at_end = self.ended || (self.total > 0.0 && self.state.position >= self.total);
        if playing && (at_end || !self.loaded) {
            self.cue(
                self.state.track,
                if at_end { 0.0 } else { self.state.position },
                false,
            );
        } else if self.send(if playing {
            PlayerCommand::Resume
        } else {
            PlayerCommand::Pause
        }) {
            self.playing = playing;
            if playing {
                self.record_recent();
            }
        }
    }

    fn step(&mut self, offset: isize) {
        let next = self.state.track.saturating_add_signed(offset);
        if next != self.state.track && next < self.state.queue.len() {
            self.total = 0.0;
            self.cue(next, 0.0, false);
        }
    }

    fn cycle_repeat(&mut self) {
        let (mode, notice) = match self.state.repeat {
            RepeatMode::Off => (RepeatMode::Queue, "ПОВТОР · ВСЯ ОЧЕРЕДЬ"),
            RepeatMode::Queue => (RepeatMode::Track, "ПОВТОР · ТЕКУЩИЙ ТРЕК"),
            RepeatMode::Track => (RepeatMode::Off, "ПОВТОР · ВЫКЛЮЧЕН"),
        };
        if self.engine.is_none() || self.send(PlayerCommand::SetRepeat(mode)) {
            self.state.repeat = mode;
            self.dirty = true;
            self.notify(notice.into());
        }
    }

    fn seek(&mut self, seconds: f64) {
        let seconds = seconds.clamp(0.0, self.total);
        if self.loaded && self.total > 0.0 && self.send(PlayerCommand::Seek(seconds)) {
            self.state.position = seconds;
            self.loaded = false;
            self.ended = false;
            self.dirty = true;
        }
    }

    fn add_files(&mut self, files: Vec<PathBuf>) {
        let mut audio = Vec::new();
        for file in files {
            if file.is_dir() {
                self.library_command(LibraryCommand::AddFolder(file));
            } else if library::is_playlist(&file) {
                self.library_command(LibraryCommand::ImportPlaylist(file));
            } else {
                audio.push(file);
            }
        }
        let files = self.audio_files(audio);
        if files.is_empty() {
            return;
        }
        if self.state.queue.is_empty() {
            self.playing = true;
        }
        self.layout.track_info.add(&files);
        self.library_command(LibraryCommand::ImportFiles(files.clone()));
        self.state.queue.extend(files);
        self.notify("ПРИЁМ · ФАЙЛЫ ДОБАВЛЕНЫ".into());
        self.dirty = true;
        self.load_queue();
    }

    fn sync_audio(&mut self) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        let events = engine.events();
        for event in events {
            match event {
                PlayerEvent::SegmentStart {
                    track, total_sec, ..
                } => {
                    self.state.track = track;
                    self.total = total_sec;
                    self.loaded = true;
                    self.dirty = true;
                    self.apply_track_gain(track);
                    self.record_recent();
                }
                PlayerEvent::EndOfQueue => {
                    self.set_playing(false);
                    self.ended = true;
                    self.recent_track = None;
                    self.notify("ОЧЕРЕДЬ · КОНЕЦ".into());
                }
                PlayerEvent::TrackError(error) => {
                    self.loaded = false;
                    self.playing = false;
                    self.total = 0.0;
                    self.track_error = true;
                    self.recent_track = None;
                    self.notify(error);
                }
                PlayerEvent::DeviceLost(_) => {
                    self.playing = false;
                    self.state.device = None;
                    self.dirty = true;
                    self.notify(LOST_TOAST.into());
                }
                PlayerEvent::DeviceChanged(_) => self.devices = AudioEngine::devices(),
                _ => {}
            }
        }
        if self.loaded
            && let Some(engine) = &mut self.engine
        {
            let (position, total) = engine.position();
            if self.state.position != position {
                self.state.position = position;
                self.dirty = true;
            }
            self.total = total;
        }
    }

    fn play_library_path(&mut self, path: PathBuf) {
        if self.catalog.track(&path).is_some_and(|track| track.missing) {
            self.notify("ПЛЕЕР · ФАЙЛ ПРОПАЛ".into());
            return;
        }
        if let Some(index) = self.state.queue.iter().position(|queued| *queued == path) {
            self.cue(index, 0.0, false);
            return;
        }
        let index = self.state.queue.len();
        self.state.queue.push(path);
        if self.send_queue() {
            self.dirty = true;
            self.cue(index, 0.0, false);
        } else {
            self.state.queue.pop();
        }
    }

    fn library_command(&mut self, command: LibraryCommand) -> bool {
        if self
            .library
            .as_ref()
            .is_some_and(|library| library.send(command))
        {
            true
        } else {
            self.notify("БИБЛИОТЕКА · НЕДОСТУПНА".into());
            false
        }
    }

    fn sync_library(&mut self) {
        for _ in 0..128 {
            let Some(event) = self.library.as_ref().and_then(Library::receive) else {
                break;
            };
            match event {
                LibraryEvent::Index(index) => {
                    self.catalog = index;
                    self.catalog_version = self.catalog_version.wrapping_add(1);
                }
                LibraryEvent::Progress { done, total } => self.scan_progress = Some((done, total)),
                LibraryEvent::ScanFinished => self.scan_progress = None,
                LibraryEvent::Measured(path, lufs, peak, error) => {
                    self.catalog.apply_measurement(&path, lufs, peak, error);
                }
                LibraryEvent::FavoriteChanged(path, favorite) => {
                    if favorite {
                        self.catalog.favorites.insert(path);
                    } else {
                        self.catalog.favorites.remove(&path);
                    }
                    self.catalog_version = self.catalog_version.wrapping_add(1);
                }
                LibraryEvent::Playlists(playlists) => {
                    self.catalog.playlists = playlists;
                    self.catalog_version = self.catalog_version.wrapping_add(1);
                }
                LibraryEvent::Recent(path) => {
                    self.catalog.recent.retain(|entry| entry != &path);
                    self.catalog.recent.insert(0, path);
                    self.catalog.recent.truncate(100);
                    self.catalog_version = self.catalog_version.wrapping_add(1);
                }
                LibraryEvent::Cover(path, image) => {
                    self.layout.receive_cover(path, image);
                }
                LibraryEvent::Notice(message) | LibraryEvent::Error(message) => {
                    self.notify(message)
                }
            }
        }
        self.apply_track_gain(self.state.track);
    }

    fn apply_track_gain(&mut self, index: usize) {
        let gain = if self.state.normalize_volume {
            self.state
                .queue
                .get(index)
                .and_then(|path| self.catalog.track(path))
                .map_or(0.0, |track| track.gain(self.state.normalize_preamp))
        } else {
            0.0
        };
        if self.track_gain != gain && self.send(PlayerCommand::SetTrackGain(gain)) {
            self.track_gain = gain;
        }
    }

    fn record_recent(&mut self) {
        if self.playing
            && let Some(path) = self.state.queue.get(self.state.track)
            && self.recent_track.as_ref() != Some(path)
        {
            let path = path.clone();
            if self.library_command(LibraryCommand::Played(path.clone())) {
                self.recent_track = Some(path);
            }
        }
    }

    fn display_title<'a>(&'a self, path: &'a Path) -> std::borrow::Cow<'a, str> {
        self.catalog
            .track(path)
            .map_or_else(|| track_title(path), |track| track.title.as_str().into())
    }

    #[cfg(windows)]
    fn media_keys(&mut self) {
        use souvlaki::{MediaControlEvent as Event, SeekDirection};

        let events = self
            .media
            .as_ref()
            .map(|media| media.events().collect::<Vec<_>>())
            .unwrap_or_default();
        for event in events {
            match event {
                Event::Play => self.set_playing(true),
                Event::Pause => self.set_playing(false),
                Event::Toggle => self.set_playing(!self.playing),
                Event::Next => self.step(1),
                Event::Previous => self.step(-1),
                Event::Stop => {
                    self.set_playing(false);
                    self.seek(0.0);
                }
                Event::SetPosition(position) => self.seek(position.0.as_secs_f64()),
                Event::Seek(direction) => {
                    let offset = if direction == SeekDirection::Forward {
                        10.0
                    } else {
                        -10.0
                    };
                    self.seek(self.state.position + offset);
                }
                _ => {}
            }
        }
    }

    #[cfg(windows)]
    fn update_media(&mut self) {
        let Some(media) = &mut self.media else { return };
        let index = self.state.track;
        let title = self.state.queue.get(index).map(|path| {
            self.catalog.track(path).map_or_else(
                || track_title(path),
                |track| std::borrow::Cow::Borrowed(track.title.as_str()),
            )
        });
        if let Err(error) = media.refresh(
            title.as_ref().map(|title| (index, title.as_ref())),
            self.total,
            self.state.position,
            self.playing,
        ) {
            eprintln!("Не удалось обновить карточку Windows: {error}");
            self.media = None;
        }
    }

    fn output_picker(&mut self, ui: &mut egui::Ui) {
        let current = self.state.device.clone();
        let mut selected = current.clone();
        egui::ComboBox::from_id_salt("output")
            .selected_text(current.as_deref().unwrap_or(DEFAULT_OUTPUT))
            .width(270.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, DEFAULT_OUTPUT);
                for name in &self.devices {
                    ui.selectable_value(&mut selected, Some(name.clone()), name);
                }
            });
        if selected != current {
            if self.engine.is_none() {
                self.state.device = selected;
                self.dirty = true;
                self.connect();
            } else if self.send(PlayerCommand::SetOutputDevice(selected.clone())) {
                self.state.device = selected;
                self.dirty = true;
            }
        }
        if let Some(output) = self.engine.as_ref().and_then(AudioEngine::active_output) {
            if self.state.device.is_none() {
                ui.label(format!("Звук: {}", output.device));
            }
        } else {
            ui.label("Выход звука недоступен");
        }
    }

    fn save(&mut self) {
        if !self.dirty {
            return;
        }
        self.last_save = Instant::now();
        match persist::save(&self.state) {
            Ok(()) => self.dirty = false,
            Err(error) => {
                eprintln!("Не удалось сохранить настройки: {error}");
                self.notify(format!("Не удалось сохранить настройки: {error}"));
            }
        }
    }
}

impl eframe::App for Player {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        if now >= self.next_devices {
            self.devices = AudioEngine::devices();
            if self.engine.is_none() && !self.devices.is_empty() {
                self.connect();
            }
            self.next_devices = now + DEVICE_INTERVAL;
        }
        self.sync_audio();
        self.sync_library();
        self.layout.track_info.collect();
        #[cfg(windows)]
        self.media_keys();
        #[cfg(windows)]
        self.update_media();
        if self.dirty && self.last_save.elapsed() >= SAVE_INTERVAL {
            self.save();
        }
        let visible = ctx.input(|input| input.viewport().minimized != Some(true));
        let animate = visible
            && self.effects.is_some()
            && effects::animation_active(&self.state, self.layout.now);
        let show_spectrum = visible
            && self.engine.is_some()
            && (self.layout.now
                || self.layout.eq_open
                || ctx.content_rect().width() >= 1000.0
                || effects::background_enabled(&self.state, self.layout.now));
        let spectrum_interval = Duration::from_secs_f32(1.0 / f32::from(self.state.optics.fps));
        let since_spectrum = now.duration_since(self.spectrum_read_at);
        if show_spectrum
            && (since_spectrum >= spectrum_interval || self.spectrum.bands.is_empty())
            && let Some(engine) = &self.engine
        {
            let dt = since_spectrum.as_secs_f32().min(0.1);
            self.spectrum = self
                .display_spectrum
                .update(engine.spectrum(), &self.state.optics, dt);
            let late = since_spectrum.saturating_sub(spectrum_interval);
            self.spectrum_read_at = now - late.min(spectrum_interval / 2);
            let energy =
                self.spectrum.bands.iter().sum::<f32>() / self.spectrum.bands.len().max(1) as f32;
            self.glyph_phase =
                (self.glyph_phase + dt * (3.0 + 34.0 * energy)) % viz::GLYPHS.len() as f32;
        }
        if !visible && !self.spectrum.bands.is_empty() {
            self.spectrum = SpectrumFrame::default();
            self.display_spectrum = viz::DisplaySpectrum::default();
        }
        ctx.request_repaint_after(if animate {
            Duration::from_millis(16)
        } else if show_spectrum {
            spectrum_interval
                .saturating_sub(now.duration_since(self.spectrum_read_at))
                .max(Duration::from_millis(1))
        } else if self.playing && visible {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(250)
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if ui
            .ctx()
            .input(|input| input.viewport().minimized != Some(true))
        {
            self.draw(ui);
        }
    }

    fn on_exit(&mut self) {
        self.sync_audio();
        self.save();
    }
}

fn track_title(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

fn time_label(seconds: f64) -> String {
    let seconds = seconds as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}
