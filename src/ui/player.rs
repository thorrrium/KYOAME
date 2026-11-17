use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui::{self, Key, Rect, Sense, vec2};
use pslsvt_snd::audio::{AudioEngine, PlayerCommand, PlayerEvent, TrackSource};

use super::theme;
use crate::persist::{self, PlayerState};

const SAVE_INTERVAL: Duration = Duration::from_secs(5);
const DEVICE_INTERVAL: Duration = Duration::from_secs(2);
const LOST_TOAST: &str = "ПЛЕЕР · УСТРОЙСТВО ПРОПАЛО";
const DEFAULT_OUTPUT: &str = "Системное по умолчанию";

pub struct Player {
    state: PlayerState,
    engine: Option<AudioEngine>,
    devices: Vec<String>,
    playing: bool,
    loaded: bool,
    ended: bool,
    total: f64,
    dirty: bool,
    last_save: Instant,
    next_devices: Instant,
    toast: Option<(String, Instant)>,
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
        let mut player = Self {
            state,
            engine: None,
            devices: AudioEngine::devices(),
            playing: false,
            loaded: false,
            ended: false,
            total: 0.0,
            dirty: false,
            last_save: Instant::now(),
            next_devices: Instant::now() + DEVICE_INTERVAL,
            toast: None,
            #[cfg(windows)]
            media: match super::media::Media::new(cc) {
                Ok(media) => Some(media),
                Err(error) => {
                    eprintln!("Медиаклавиши Windows недоступны: {error}");
                    None
                }
            },
        };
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
        player.connect();
        player
    }

    fn notify(&mut self, message: String) {
        self.toast = Some((message, Instant::now() + Duration::from_secs(5)));
    }

    fn audio_files(&mut self, files: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut accepted = Vec::new();
        let mut rejected = 0;
        for file in files {
            let supported = file
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    matches!(
                        extension.to_ascii_lowercase().as_str(),
                        "mp3" | "wav" | "ogg" | "oga" | "flac" | "m4a" | "aac" | "alac" | "mp4"
                    )
                });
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
                self.send(PlayerCommand::SetTrackGain(0.0));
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
        let playlist = self
            .state
            .queue
            .iter()
            .cloned()
            .map(|path| TrackSource { path })
            .collect();
        if self.send(PlayerCommand::LoadPlaylist(playlist)) && !self.state.queue.is_empty() {
            self.cue(self.state.track, self.state.position, !self.playing);
        }
    }

    fn cue(&mut self, track: usize, position: f64, paused: bool) {
        let Some(engine) = &self.engine else { return };
        if let Err(error) = engine.cue(track, position, paused) {
            self.notify(error);
            return;
        }
        self.state.track = track;
        self.state.position = position;
        self.playing = !paused;
        self.loaded = false;
        self.ended = false;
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
        }
    }

    fn step(&mut self, offset: isize) {
        let next = self.state.track.saturating_add_signed(offset);
        if next != self.state.track && next < self.state.queue.len() {
            self.total = 0.0;
            self.cue(next, 0.0, false);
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
        let files = self.audio_files(files);
        if files.is_empty() {
            return;
        }
        if self.state.queue.is_empty() {
            self.playing = true;
        }
        self.state.queue.extend(files);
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
                }
                PlayerEvent::EndOfQueue => {
                    self.set_playing(false);
                    self.ended = true;
                }
                PlayerEvent::TrackError(error) => {
                    self.loaded = false;
                    self.playing = false;
                    self.total = 0.0;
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
        let title = self.state.queue.get(index).map(|path| track_title(path));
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

    fn controls(&mut self, ui: &mut egui::Ui) {
        let ready = self.engine.is_some() && !self.state.queue.is_empty();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    ready && self.state.track > 0,
                    egui::Button::new("Предыдущий"),
                )
                .clicked()
            {
                self.step(-1);
            }
            let play = if self.playing {
                "Пауза"
            } else {
                "Играть"
            };
            if ui.add_enabled(ready, egui::Button::new(play)).clicked() {
                self.set_playing(!self.playing);
            }
            let has_next = self.state.track + 1 < self.state.queue.len();
            if ui
                .add_enabled(ready && has_next, egui::Button::new("Следующий"))
                .clicked()
            {
                self.step(1);
            }
            ui.label(format!(
                "{} / {}",
                time_label(self.state.position),
                time_label(self.total)
            ));
        });
        if let Some(position) = seek_bar(ui, self.loaded, self.state.position, self.total) {
            self.seek(position);
        }
        ui.horizontal(|ui| {
            ui.label("Громкость");
            let mut percent = (self.state.volume * 100.0).round() as u32;
            if ui
                .add(egui::Slider::new(&mut percent, 0..=100).suffix(" %"))
                .changed()
            {
                self.state.volume = percent as f32 / 100.0;
                self.send(PlayerCommand::SetVolume(self.state.volume));
                self.dirty = true;
            }
        });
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
        #[cfg(windows)]
        self.media_keys();
        #[cfg(windows)]
        self.update_media();
        if self.dirty && self.last_save.elapsed() >= SAVE_INTERVAL {
            self.save();
        }
        let visible = ctx.input(|input| input.viewport().minimized != Some(true));
        ctx.request_repaint_after(if self.playing && visible {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(250)
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        let scale = if native < 1.5 { 1.0 } else { 2.0 };
        ctx.set_zoom_factor(scale / native);

        let files = ctx.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
        if !files.is_empty() {
            self.add_files(files.iter().map(|file| file.path().to_path_buf()).collect());
        }

        egui::Panel::top("output").resizable(false).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Устройство вывода");
                self.output_picker(ui);
            });
        });
        egui::Panel::bottom("controls")
            .resizable(false)
            .show(ui, |ui| {
                self.controls(ui);
                if let Some((message, until)) = &self.toast
                    && Instant::now() < *until
                {
                    ui.colored_label(ui.visuals().warn_fg_color, message);
                }
            });
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(path) = self.state.queue.get(self.state.track) {
                ui.heading(track_title(path));
                ui.label(format!("ОЧЕРЕДЬ · {}", self.state.queue.len()));
                egui::ScrollArea::vertical().show_rows(
                    ui,
                    ui.spacing().interact_size.y,
                    self.state.queue.len(),
                    |ui, rows| {
                        for index in rows {
                            let title = track_title(&self.state.queue[index]);
                            if ui
                                .selectable_label(self.state.track == index, title)
                                .double_clicked()
                            {
                                self.total = 0.0;
                                self.cue(index, 0.0, false);
                            }
                        }
                    },
                );
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.heading("ОЧЕРЕДЬ ПУСТА");
                    ui.label("ПЕРЕТАЩИ АУДИО СЮДА");
                });
            }
        });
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

fn seek_bar(ui: &mut egui::Ui, loaded: bool, position: f64, total: f64) -> Option<f64> {
    let enabled = loaded && total > 0.0;
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 16.0),
        if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| egui::WidgetInfo::slider(enabled, position, "Перемотка"));
    let palette = theme::PALETTES[0];
    let pointer = response
        .interact_pointer_pos()
        .map(|point| f64::from(((point.x - rect.left()) / rect.width()).clamp(0.0, 1.0)) * total);
    let preview = pointer.unwrap_or(position);
    let ratio = if total > 0.0 {
        (preview / total).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let width = rect.width() / 48.0;
    for index in 0..48 {
        let x = rect.left() + index as f32 * width;
        let segment = Rect::from_min_size(
            egui::pos2(x, rect.top() + 3.0),
            vec2((width - 2.0).max(1.0), 10.0),
        );
        ui.painter().rect_filled(
            segment,
            0.0,
            if f64::from(index) < ratio * 48.0 {
                palette.acc
            } else {
                palette.line
            },
        );
    }
    if enabled && (response.clicked() || response.drag_stopped()) {
        return pointer;
    }
    if enabled && response.has_focus() {
        if ui.input(|input| input.key_pressed(Key::ArrowLeft)) {
            return Some(position - 5.0);
        }
        if ui.input(|input| input.key_pressed(Key::ArrowRight)) {
            return Some(position + 5.0);
        }
    }
    None
}
