use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui;
use pslsvt_snd::audio::{AudioEngine, PlayerCommand, SpectrumFrame};

use super::theme;
use crate::{
    library::{self, Library, Snapshot},
    persist::{self, PlayerState},
};

mod ambient;
mod anim;
mod clock;
mod controller;
mod effects;
mod eq;
mod focus_page;
mod home_page;
mod layout;
mod lyrics_view;
mod optics_settings;
mod queue_edit;
mod settings_page;
mod track_info;
mod viz;
mod wave;
#[cfg(windows)]
mod widget;
mod widgets;

pub(in crate::ui) use widgets::paint_kyoame_mark;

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
    enrichment: std::sync::Arc<library::enrichment::EnrichmentGraph>,
    enricher: Option<library::enricher::EnricherHandle>,
    enrich_progress: library::enricher::EnrichProgress,
    enrich_only_incomplete: bool,
    enrich_embed_tags: bool,
    enrich_discogs_token: String,
    lyrics_job: Option<library::lyrics::LyricsHandle>,
    lyrics_progress: library::lyrics::LyricsProgress,
    lyrics_stats: library::lyrics::LyricsStats,
    lyrics_only_missing: bool,
    lyrics_save_lrc: bool,
    dedupe_groups: Option<Vec<library::dedupe::DuplicateGroup>>,
    quarantine_summary: library::dedupe::QuarantineSummary,
    quarantine_loaded: bool,
    wave_session: wave::WaveSession,
    active_play: Option<controller::ActivePlay>,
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
        let (state, config_error) = match persist::load() {
            Ok(state) => (state, None),
            Err(error) => (PlayerState::default(), Some(error)),
        };
        theme::apply(
            &cc.egui_ctx,
            theme::PALETTES
                .get(state.palette)
                .copied()
                .unwrap_or(theme::PALETTES[0]),
            state.appearance.font_scale,
        );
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
        library::covers::set_glyph_rasterizer(theme::rasterize_glyph);
        match Library::start(player.state.queue.clone()) {
            Ok(library) => player.library = Some(library),
            Err(error) => player.notify(format!("Библиотека недоступна: {error}")),
        }
        player.connect();
        player
    }

    fn with_state(state: PlayerState) -> Self {
        let saved_position = state.position;
        let lyrics_stats = persist::library_path()
            .ok()
            .map(|p| library::lyrics::stats(&p))
            .unwrap_or_default();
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
            enrichment: std::sync::Arc::new(library::enrichment::EnrichmentGraph::default()),
            enricher: None,
            enrich_progress: library::enricher::EnrichProgress::default(),
            enrich_only_incomplete: true,
            enrich_embed_tags: true,
            enrich_discogs_token: String::new(),
            lyrics_job: None,
            lyrics_progress: library::lyrics::LyricsProgress::default(),
            lyrics_stats,
            lyrics_only_missing: true,
            lyrics_save_lrc: false,
            dedupe_groups: None,
            quarantine_summary: library::dedupe::QuarantineSummary::default(),
            quarantine_loaded: false,
            wave_session: wave::WaveSession::default(),
            active_play: None,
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
        let effects_preview = self.layout.settings
            && self.layout.settings_tab == settings_page::SettingsTab::Effects;
        let animate = visible
            && effects::animation_active(&self.state, self.layout.now || effects_preview);
        let show_spectrum = visible
            && self.engine.is_some()
            && (self.layout.now
                || self.layout.focus
                || self.layout.eq_open
                || ctx.content_rect().width() >= 1000.0
                || effects::background_enabled(&self.state, self.layout.now));
        let spectrum_interval = Duration::from_secs_f32(1.0 / f32::from(self.state.optics.fps));
        let since_spectrum = now.duration_since(self.spectrum_read_at);
        let settled = spectrum_settled(self.playing, &self.spectrum);
        let poll_spectrum = show_spectrum && !settled;
        if poll_spectrum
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
        let repaint_after = if poll_spectrum {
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
        self.flush_active_play(false);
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

fn spectrum_settled(playing: bool, frame: &SpectrumFrame) -> bool {
    !playing
        && !frame.bands.is_empty()
        && frame.bands.iter().all(|&b| b < 0.002)
        && frame.peaks.iter().all(|&p| p < 0.002)
        && frame.rms < 0.002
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

#[cfg(test)]
mod tests {
    use super::{Player, controller};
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
        assert_eq!(controller::manual_target(0, 0, 1), None);
        assert_eq!(controller::manual_target(0, 1, 1), Some(0));
        assert_eq!(controller::manual_target(0, 3, -1), Some(2));
        assert_eq!(controller::manual_target(2, 3, 1), Some(0));
        assert_eq!(controller::manual_target(1, 3, 1), Some(2));
        assert_eq!(controller::manual_target(1, 3, -1), Some(0));
    }

    #[test]
    fn shuffle_previous_uses_history_and_wraps_when_history_has_one_item() {
        assert_eq!(controller::shuffle_prev_target(&[], 0), None);
        assert_eq!(controller::shuffle_prev_target(&[2], 2), None);
        assert_eq!(controller::shuffle_prev_target(&[2, 0, 3, 1], 2), Some(1));
        assert_eq!(controller::shuffle_prev_target(&[2, 0, 3, 1], 3), Some(0));

        let mut player = Player::with_state(Default::default());
        player.state.queue = ["a", "b", "c", "d"].map(PathBuf::from).to_vec();
        player.state.shuffle = true;
        player.shuffle_order = vec![2, 0, 3, 1];
        player.state.track = 2;
        player.shuffle_history = vec![0, 2];
        player.step(-1);
        assert_eq!(player.shuffle_history, vec![0]);
    }

    #[test]
    fn spectrum_settled_only_when_paused_and_meters_at_zero() {
        let zero = pslsvt_snd::audio::SpectrumFrame {
            bands: vec![0.0; 8],
            peaks: vec![0.0; 8],
            rms: 0.0,
            ..Default::default()
        };
        assert!(super::spectrum_settled(false, &zero));
        assert!(!super::spectrum_settled(true, &zero));
        let active = pslsvt_snd::audio::SpectrumFrame {
            bands: vec![0.1; 8],
            peaks: vec![0.1; 8],
            rms: 0.05,
            ..Default::default()
        };
        assert!(!super::spectrum_settled(false, &active));
        assert!(!super::spectrum_settled(
            false,
            &pslsvt_snd::audio::SpectrumFrame::default()
        ));
    }
}
