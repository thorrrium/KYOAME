use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui;
use pslsvt_snd::audio::{
    AudioEngine, PlayerCommand, PlayerEvent, RepeatMode, SpectrumFrame, TrackSource,
    shuffled_queue, shuffled_round,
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
#[cfg(windows)]
mod widget;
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
    pending_devices: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    playing: bool,
    loaded: bool,
    ended: bool,
    track_error: bool,
    total: f64,
    dirty: bool,
    saved_position: f64,
    last_save: Instant,
    saver: Option<persist::Saver>,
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
    shuffle_order: Vec<usize>,
    shuffle_history: Vec<usize>,
    #[cfg(windows)]
    media: Option<super::media::Media>,
}

impl Player {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        theme::apply(&cc.egui_ctx, theme::PALETTES[0]);
        let (state, config_error) = match persist::load() {
            Ok(state) => (state, None),
            Err(error) => (PlayerState::default(), Some(error)),
        };
        let mut player = Self::with_state(state);
        player.saver = Some(persist::Saver::new());
        player.layout.applied_font = player.state.appearance.interface_font;
        cc.egui_ctx
            .set_fonts(theme::interface_fonts(player.layout.applied_font));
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
            player.state.queue_start = 0;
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
        let saved_position = state.position;
        Self {
            state,
            layout: layout::Layout::default(),
            engine: None,
            devices: Vec::new(),
            pending_devices: None,
            playing: false,
            loaded: false,
            ended: false,
            track_error: false,
            total: 0.0,
            dirty: false,
            saved_position,
            last_save: Instant::now(),
            saver: None,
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
            shuffle_order: Vec::new(),
            shuffle_history: Vec::new(),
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
                engine.configure_spectrum(self.state.optics.spectrum());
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
        let order = self.new_queue_order(self.state.track);
        if self.send_queue(order, self.state.queue_start) && !self.state.queue.is_empty() {
            self.cue(self.state.track, self.state.position, !self.playing);
        }
    }

    fn new_queue_order(&self, track: usize) -> Vec<usize> {
        if self.state.shuffle {
            shuffled_queue(self.state.queue.len(), Some(track))
        } else {
            Vec::new()
        }
    }

    fn send_queue(&mut self, order: Vec<usize>, start: usize) -> bool {
        let playlist = self
            .state
            .queue
            .iter()
            .cloned()
            .map(|path| TrackSource { path })
            .collect();
        if self.engine.is_some() && !self.send(PlayerCommand::LoadPlaylist(playlist)) {
            return false;
        }
        self.set_queue_order(order, start)
    }

    fn set_queue_order(&mut self, order: Vec<usize>, start: usize) -> bool {
        if self.engine.is_some() {
            let command = if order.is_empty() {
                PlayerCommand::SetQueueStart(start)
            } else {
                PlayerCommand::SetQueueOrder(Some(order.clone()))
            };
            if !self.send(command) {
                return false;
            }
        }
        self.state.queue_start = start;
        self.shuffle_order = order;
        true
    }

    fn toggle_shuffle(&mut self) {
        self.sync_audio();
        let enabled = !self.state.shuffle;
        let start = self.state.track;
        let order = if enabled {
            shuffled_queue(self.state.queue.len(), Some(start))
        } else {
            Vec::new()
        };
        if self.set_queue_order(order, start) {
            self.state.shuffle = enabled;
            self.shuffle_history.clear();
            if enabled && self.loaded {
                self.shuffle_history.push(self.state.track);
            }
            self.dirty = true;
            self.notify(
                if enabled {
                    "ПЕРЕМЕШИВАНИЕ · ВКЛ"
                } else {
                    "ПЕРЕМЕШИВАНИЕ · ВЫКЛ"
                }
                .into(),
            );
        }
    }

    fn queue_index(&self, row: usize) -> usize {
        self.shuffle_order
            .get(row)
            .copied()
            .unwrap_or_else(|| (self.state.queue_start + row) % self.state.queue.len())
    }

    fn queue_paths(&self) -> Vec<PathBuf> {
        (0..self.state.queue.len())
            .map(|row| self.state.queue[self.queue_index(row)].clone())
            .collect()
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
        if self.state.shuffle {
            if offset < 0 {
                if self.shuffle_history.len() > 1 {
                    self.shuffle_history.pop();
                    if let Some(&track) = self.shuffle_history.last() {
                        self.cue(track, 0.0, false);
                    }
                } else if let Some(track) = shuffle_prev_target(&self.shuffle_order, self.state.track)
                {
                    self.cue(track, 0.0, false);
                }
            } else if let Some(at) = self
                .shuffle_order
                .iter()
                .position(|&index| index == self.state.track)
            {
                if let Some(&track) = self.shuffle_order.get(at + 1) {
                    self.cue(track, 0.0, false);
                } else {
                    let order = shuffled_round(self.state.queue.len(), self.state.track);
                    if let Some(&track) = order.first()
                        && self.set_queue_order(order, track)
                    {
                        self.cue(track, 0.0, false);
                    }
                }
            }
            return;
        }
        if let Some(next) = manual_target(self.state.track, self.state.queue.len(), offset) {
            self.cue(next, 0.0, false);
        }
    }

    fn previous(&mut self) {
        if self.state.position > 3.0 {
            self.seek(0.0);
        } else {
            self.step(-1);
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
        self.edit_queue(queue_edit::Edit::Append(files));
        self.notify("ПРИЁМ · ФАЙЛЫ ДОБАВЛЕНЫ".into());
        self.dirty = true;
    }

    fn sync_audio(&mut self) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        let (events, (position, total)) = engine.events_and_position();
        let mut skipped = false;
        for event in events {
            match event {
                PlayerEvent::SegmentStart {
                    track, total_sec, ..
                } => {
                    if self.state.shuffle && self.shuffle_history.last() != Some(&track) {
                        if self.shuffle_history.len() == 1024 {
                            self.shuffle_history.remove(0);
                        }
                        self.shuffle_history.push(track);
                    }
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
                    if !skipped {
                        self.notify("ОЧЕРЕДЬ · КОНЕЦ".into());
                    }
                }
                PlayerEvent::TrackSkipped { track, error } => {
                    skipped = true;
                    self.notify(format!("ПРОПУЩЕН ТРЕК №{} · {error}", track + 1));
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
                    self.request_devices();
                }
                PlayerEvent::DeviceChanged(_) => self.request_devices(),
                PlayerEvent::QueueOrderChanged(order)
                    if self.state.shuffle && order.len() == self.state.queue.len() =>
                {
                    self.shuffle_order = order
                }
                _ => {}
            }
        }
        if self.loaded {
            if self.state.position != position {
                self.state.position = position;
                if (self.state.position - self.saved_position).abs() >= 1.0 {
                    self.dirty = true;
                }
            }
            self.total = total;
        }
    }

    fn play_catalog_queue(&mut self, queue: Vec<PathBuf>, index: usize) {
        let previous = std::mem::replace(&mut self.state.queue, queue);
        let order = self.new_queue_order(index);
        if self.send_queue(order, index) {
            self.shuffle_history.clear();
            self.total = 0.0;
            self.dirty = true;
            self.cue(index, 0.0, false);
        } else {
            self.state.queue = previous;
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
                Event::Previous => self.previous(),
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

    fn request_devices(&mut self) {
        if self.pending_devices.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_devices = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(AudioEngine::devices());
        });
    }

    fn collect_devices(&mut self) {
        let Some(receiver) = &self.pending_devices else {
            return;
        };
        match receiver.try_recv() {
            Ok(devices) => {
                self.devices = devices;
                self.pending_devices = None;
                if self.engine.is_none() && !self.devices.is_empty() {
                    self.connect();
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_devices = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    fn save(&mut self) {
        if !self.dirty {
            return;
        }
        self.last_save = Instant::now();
        self.saved_position = self.state.position;
        if let Some(saver) = &self.saver {
            match saver.schedule(self.state.clone()) {
                Ok(()) => self.dirty = false,
                Err(_) => match persist::save(&self.state) {
                    Ok(()) => self.dirty = false,
                    Err(error) => {
                        eprintln!("Не удалось сохранить настройки: {error}");
                        self.notify(format!("Не удалось сохранить настройки: {error}"));
                    }
                },
            }
        } else {
            match persist::save(&self.state) {
                Ok(()) => self.dirty = false,
                Err(error) => {
                    eprintln!("Не удалось сохранить настройки: {error}");
                    self.notify(format!("Не удалось сохранить настройки: {error}"));
                }
            }
        }
    }
}

impl eframe::App for Player {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        self.collect_devices();
        if (self.layout.settings || self.engine.is_none()) && now >= self.next_devices {
            self.request_devices();
            self.next_devices = now + DEVICE_INTERVAL;
        }
        if let Some(error) = self.saver.as_ref().and_then(persist::Saver::take_error) {
            eprintln!("Не удалось сохранить настройки: {error}");
            self.notify(format!("Не удалось сохранить настройки: {error}"));
        }
        self.sync_audio();
        self.sync_library();
        self.layout.track_info.collect();
        #[cfg(windows)]
        self.taskbar_widget(ctx);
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
                || self.layout.focus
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
            self.spectrum = engine.spectrum();
            let late = since_spectrum.saturating_sub(spectrum_interval);
            self.spectrum_read_at = now - late.min(spectrum_interval / 2);
            let energy =
                self.spectrum.bands.iter().sum::<f32>() / self.spectrum.bands.len().max(1) as f32;
            self.glyph_phase =
                (self.glyph_phase + dt * (3.0 + 34.0 * energy)) % viz::GLYPHS.len() as f32;
        }
        if !visible && !self.spectrum.bands.is_empty() {
            self.spectrum = SpectrumFrame::default();
        }
        let repaint_after = if show_spectrum {
            spectrum_interval
                .saturating_sub(now.duration_since(self.spectrum_read_at))
                .max(Duration::from_millis(1))
        } else if self.playing && visible {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(250)
        };
        ctx.request_repaint_after(if animate {
            repaint_after.min(Duration::from_millis(16))
        } else {
            repaint_after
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
        if let Some(saver) = &mut self.saver {
            if let Err(error) = saver.flush_and_save(&self.state) {
                eprintln!("Не удалось сохранить настройки: {error}");
            } else {
                self.dirty = false;
                self.saved_position = self.state.position;
            }
        } else {
            self.save();
        }
    }
}

fn track_title(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

fn manual_target(current: usize, count: usize, offset: isize) -> Option<usize> {
    if current >= count {
        return None;
    }
    Some(if offset < 0 {
        current.checked_sub(1).unwrap_or(count - 1)
    } else {
        (current + 1) % count
    })
}

fn shuffle_prev_target(order: &[usize], current: usize) -> Option<usize> {
    if order.len() < 2 {
        return None;
    }
    let at = order.iter().position(|&index| index == current).unwrap_or(0);
    let prev = at.checked_sub(1).unwrap_or(order.len() - 1);
    order.get(prev).copied()
}

fn time_label(seconds: f64) -> String {
    let seconds = seconds as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::{Player, manual_target};
    use std::path::PathBuf;

    #[test]
    fn catalog_and_shuffle_switches_rebuild_the_visible_queue_from_the_selected_track() {
        let tracks = ["a", "b", "c", "d", "e"].map(PathBuf::from);
        let mut player = Player::with_state(Default::default());
        player.play_catalog_queue(tracks.to_vec(), 2);
        assert_eq!(
            player.queue_paths(),
            ["c", "d", "e", "a", "b"].map(PathBuf::from)
        );
        player.play_catalog_queue(tracks.to_vec(), 4);
        assert_eq!(
            player.queue_paths(),
            ["e", "a", "b", "c", "d"].map(PathBuf::from)
        );

        player.state.track = 3;
        player.state.position = 1.5;
        player.toggle_shuffle();
        let mut shuffled = player.queue_paths();
        assert_eq!(shuffled[0], tracks[3]);
        shuffled.sort();
        assert_eq!(shuffled, tracks);

        player.state.track = 1;
        player.toggle_shuffle();
        assert_eq!(
            player.queue_paths(),
            ["b", "c", "d", "e", "a"].map(PathBuf::from)
        );
        assert_eq!(player.state.position, 1.5);
    }

    #[test]
    fn manual_navigation_wraps_in_both_directions() {
        assert_eq!(manual_target(0, 0, 1), None);
        assert_eq!(manual_target(0, 1, 1), Some(0));
        assert_eq!(manual_target(0, 3, -1), Some(2));
        assert_eq!(manual_target(2, 3, 1), Some(0));
        assert_eq!(manual_target(1, 3, 1), Some(2));
        assert_eq!(manual_target(1, 3, -1), Some(0));
    }

    #[test]
    fn shuffle_previous_uses_history_and_wraps_when_history_has_one_item() {
        assert_eq!(super::shuffle_prev_target(&[], 0), None);
        assert_eq!(super::shuffle_prev_target(&[2], 2), None);
        assert_eq!(super::shuffle_prev_target(&[2, 0, 3, 1], 2), Some(1));
        assert_eq!(super::shuffle_prev_target(&[2, 0, 3, 1], 3), Some(0));

        let mut player = Player::with_state(Default::default());
        player.state.queue = ["a", "b", "c", "d"].map(PathBuf::from).to_vec();
        player.state.shuffle = true;
        player.shuffle_order = vec![2, 0, 3, 1];
        player.state.track = 2;
        player.shuffle_history = vec![0, 2];
        player.step(-1);
        assert_eq!(player.shuffle_history, vec![0]);
    }
}
