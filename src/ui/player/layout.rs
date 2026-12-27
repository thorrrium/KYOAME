use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, Event, Key, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};
use pslsvt_snd::audio::RepeatMode;

use super::{Player, time_label};
use crate::{
    library::{Command as LibraryCommand, covers, is_playlist},
    persist::{BackgroundSpectrum, DepthLevel, LibraryRain, SpectrumMode},
    ui::theme::{self, PALETTES, Palette, label_font, pixel_font},
};

use super::{
    clock::Clock,
    effects::EffectFrame,
    track_info::TrackInfo,
    viz,
    widgets::{
        self, Icon, border, button, cover, icon_button, label, labeled_icon, paint_chamfered_row,
        paint_vertical_kanji, segmented, toggle_switch,
    },
};

fn top_height() -> f32 {
    (46.0 * theme::font_scale().clamp(1.0, 1.30)).round()
}

fn bar_height() -> f32 {
    (74.0 * theme::font_scale().clamp(1.0, 1.25)).round()
}

const SEARCH: &str = "library-search";

#[path = "catalog.rs"]
mod catalog;

#[derive(PartialEq)]
struct SettingsSnapshot {
    optics: crate::persist::Optics,
    appearance: crate::persist::Appearance,
    scale: Option<u8>,
    background: BackgroundSpectrum,
    rain: LibraryRain,
    device: Option<String>,
    normalization: (bool, f32),
}

#[derive(Default)]
pub(super) struct Layout {
    pub(super) track_info: TrackInfo,
    clock: Clock,
    pub(super) now: bool,
    pub(super) focus: bool,
    pub(super) applied_font: crate::persist::FontChoice,
    applied_theme: Option<(usize, bool, u8)>,
    ambient: super::ambient::AmbientField,
    scene_color: Option<egui::Color32>,
    pub(super) eq_open: bool,
    side: bool,
    queue: bool,
    pub(super) settings: bool,
    output: bool,
    search: String,
    catalog: catalog::CatalogUi,
    mute_restore: Option<f32>,
    volume_osd_until: Option<Instant>,
    folder_input: String,
    playlist_input: String,
    cover_texture: Option<(String, usize, egui::TextureHandle)>,
    embedded_cover: catalog::EmbeddedCover,
    last_title: String,
    title_since: Option<Instant>,
    applied_scale: Option<f32>,
    glitch: Option<(Instant, f32)>,
    settings_glitch_pending: bool,
}

impl Player {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        let scale = match self.state.scale {
            Some(1) => 1.0,
            Some(2) => 2.0,
            _ if native >= 1.5 => 2.0,
            _ => 1.0,
        };
        ctx.set_zoom_factor(scale / native);
        if (ctx.pixels_per_point() - scale).abs() < f32::EPSILON
            && self.layout.applied_scale != Some(scale)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(vec2(480.0, 300.0)));
            self.layout.applied_scale = Some(scale);
        }

        let files = ctx.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
        if !files.is_empty() {
            self.add_files(files.iter().map(|file| file.path().to_path_buf()).collect());
        }

        self.shortcuts(&ctx);
        if self.layout.applied_font != self.state.appearance.interface_font {
            self.layout.applied_font = self.state.appearance.interface_font;
            ctx.set_fonts(theme::interface_fonts(self.layout.applied_font));
            ctx.request_repaint();
        }
        let previous_settings = self.settings_snapshot();
        let p = PALETTES
            .get(self.state.palette)
            .copied()
            .unwrap_or(PALETTES[0]);
        self.prepare_cover(&ctx, p);

        let screen = ui.max_rect();
        if self.layout.focus {
            self.focus_page(ui, p, screen);
            return;
        }
        if self.layout.applied_theme
            != Some((self.state.palette, false, self.state.appearance.font_scale))
        {
            theme::apply(&ctx, p, self.state.appearance.font_scale);
            self.layout.applied_theme =
                Some((self.state.palette, false, self.state.appearance.font_scale));
        }
        ui.set_style(ctx.global_style());
        let pointer = ctx.pointer_latest_pos();
        let cursor = self.layout.ambient.smoothed_cursor(screen, pointer);
        let audio_energy = if self.playing && !self.spectrum.bands.is_empty() {
            self.spectrum.bands.iter().sum::<f32>() / self.spectrum.bands.len() as f32
        } else {
            0.0
        };
        let optics = self.effects.as_ref().map(|effects| {
            let data = EffectFrame::new(
                &self.state,
                p,
                screen.size(),
                ctx.pixels_per_point(),
                self.animation_start.elapsed().as_secs_f32(),
                self.layout.now,
                cursor,
                &self.spectrum.bands,
            );
            effects.background(&ctx, screen, &data);
            data
        });
        let bg_painter = ctx.layer_painter(egui::LayerId::background());
        if optics.is_none() {
            bg_painter.rect_filled(screen, 0.0, p.bg);
        }
        self.layout.ambient.step_and_paint(
            &bg_painter,
            screen,
            &self.state,
            p,
            self.layout.now,
            pointer,
            audio_energy,
        );
        let mut shell = p;
        let panel_opacity = if p.is_light { 0.88 } else { 0.84 };
        if optics.is_some() {
            shell.pan = p.pan.gamma_multiply(panel_opacity);
            shell.bg = p.bg.gamma_multiply(panel_opacity);
        }
        let width = screen.width();
        let wide_side = width >= 880.0;
        let wide_queue = width >= 1180.0;
        let rail = 32.0;
        let queue_min = if self.state.panels.queue_collapsed {
            rail
        } else {
            170.0
        };
        let menu_max =
            (width - 460.0 - if wide_queue { queue_min } else { 0.0 }).clamp(150.0, 560.0);
        let menu_width = if self.state.panels.menu_collapsed {
            rail
        } else {
            self.state.panels.menu_width.min(menu_max)
        };
        let queue_max = (width - 460.0 - menu_width).clamp(170.0, 640.0);
        let queue_width = if self.state.panels.queue_collapsed {
            rail
        } else {
            self.state.panels.queue_width.min(queue_max)
        };
        if wide_side {
            self.layout.side = false;
        }
        if wide_queue {
            self.layout.queue = false;
        }

        let top = top_height();
        let bar = bar_height();
        egui::Panel::top("top")
            .exact_size(top)
            .frame(panel(shell, 12, 0))
            .show(ui, |ui| self.top(ui, p, width));
        egui::Panel::bottom("bar")
            .exact_size(bar)
            .frame(panel(shell, 0, 0))
            .show(ui, |ui| self.bar(ui, p, width));

        if wide_side {
            egui::Panel::left("sidebar")
                .exact_size(menu_width)
                .resizable(false)
                .frame(panel(
                    shell,
                    if self.state.panels.menu_collapsed {
                        4
                    } else {
                        10
                    },
                    8,
                ))
                .show(ui, |ui| {
                    let collapsed = self.state.panels.menu_collapsed;
                    if column_toggle(
                        ui,
                        p,
                        if collapsed { ">" } else { "<" },
                        if collapsed {
                            "Развернуть меню"
                        } else {
                            "Свернуть меню"
                        },
                    ) {
                        self.state.panels.menu_collapsed = !collapsed;
                        self.dirty = true;
                    }
                    if !collapsed {
                        self.side(ui, p);
                    }
                });
        }
        if wide_queue {
            egui::Panel::right("queue")
                .exact_size(queue_width)
                .resizable(false)
                .frame(panel(
                    shell,
                    if self.state.panels.queue_collapsed {
                        4
                    } else {
                        12
                    },
                    8,
                ))
                .show(ui, |ui| {
                    let collapsed = self.state.panels.queue_collapsed;
                    if column_toggle(
                        ui,
                        p,
                        if collapsed { "<" } else { ">" },
                        if collapsed {
                            "Развернуть очередь"
                        } else {
                            "Свернуть очередь"
                        },
                    ) {
                        self.state.panels.queue_collapsed = !collapsed;
                        self.dirty = true;
                    }
                    if !collapsed {
                        self.queue(ui, p);
                    }
                });
        }
        let margin = if wide_queue { 22 } else { 14 };
        let central_fill = if self.layout.now {
            egui::Color32::TRANSPARENT
        } else {
            p.bg.gamma_multiply(match self.state.library_rain {
                LibraryRain::Full => 0.30,
                LibraryRain::Quiet => 0.50,
                LibraryRain::Off => 0.88,
            })
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(central_fill)
                    .inner_margin(egui::Margin::symmetric(margin, 18)),
            )
            .show(ui, |ui| {
                if self.layout.now {
                    self.now_page(ui, p);
                } else {
                    self.library(ui, p);
                }
            });

        let middle = rect_between(screen, top, bar);
        if wide_side
            && !self.layout.settings
            && !self.layout.eq_open
            && !self.state.panels.menu_collapsed
            && let Some(width) = grip(ui, p, middle, true, menu_width, 150.0..=menu_max)
        {
            self.state.panels.menu_width = width;
            self.dirty = true;
        }
        if wide_queue
            && !self.layout.settings
            && !self.layout.eq_open
            && !self.state.panels.queue_collapsed
            && let Some(width) = grip(ui, p, middle, false, queue_width, 170.0..=queue_max)
        {
            self.state.panels.queue_width = width;
            self.dirty = true;
        }

        if self.layout.side {
            let limit = (middle.width() - 40.0).clamp(150.0, 560.0);
            let width = self.state.panels.menu_width.min(limit);
            let rect = Rect::from_min_size(middle.min, vec2(width, middle.height()));
            drawer(&ctx, "side-drawer", rect, panel(p, 10, 14), |ui| {
                if column_toggle(ui, p, "<", "Свернуть меню") {
                    self.layout.side = false;
                }
                self.side(ui, p)
            });
            if !self.layout.settings
                && !self.layout.eq_open
                && let Some(width) = grip(ui, p, middle, true, width, 150.0..=limit)
            {
                self.state.panels.menu_width = width;
                self.dirty = true;
            }
        }
        if self.layout.queue {
            let limit = (middle.width() - 40.0).clamp(170.0, 640.0);
            let width = self.state.panels.queue_width.min(limit);
            let rect = Rect::from_min_size(
                pos2(middle.right() - width, middle.top()),
                vec2(width, middle.height()),
            );
            drawer(&ctx, "queue-drawer", rect, panel(p, 12, 14), |ui| {
                if column_toggle(ui, p, ">", "Свернуть очередь") {
                    self.layout.queue = false;
                }
                self.queue(ui, p)
            });
            if !self.layout.settings
                && !self.layout.eq_open
                && let Some(width) = grip(ui, p, middle, false, width, 170.0..=limit)
            {
                self.state.panels.queue_width = width;
                self.dirty = true;
            }
        }
        let settings_progress =
            ctx.animate_bool(egui::Id::unique("settings-slide"), self.layout.settings);
        if settings_progress > 0.0 {
            self.settings(&ctx, p, screen, settings_progress);
        }
        if self.layout.eq_open {
            self.equalizer(&ctx, p, screen);
        }
        self.volume_osd(&ctx, p, screen);
        self.catalog_dialogs(&ctx, p);
        self.draw_toast(&ctx, p, screen);
        self.layout.settings_glitch_pending |= previous_settings != self.settings_snapshot();
        if self.layout.settings_glitch_pending && !ctx.input(|input| input.pointer.primary_down()) {
            self.layout.settings_glitch_pending = false;
            self.trigger_glitch(0.48);
        }
        let glitch = self.layout_glitch(&ctx);
        super::effects::style_text(&ctx, ui.layer_id(), p, self.state.optics.glow, glitch);
        if let (Some(effects), Some(mut data)) = (&self.effects, optics) {
            data.set_glitch(glitch);
            effects.overlay(&ctx, screen, &data);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.layout.catalog.has_dialog() {
            return;
        }
        let search = egui::Id::unique(SEARCH);
        let typing = ctx.memory(|mem| mem.has_focus(search));
        let wants_keyboard = ctx.egui_wants_keyboard_input();
        let events = ctx.input(|input| input.events.clone());
        for event in events {
            let Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            let key = physical_key.unwrap_or(key);
            if key == Key::Escape && !repeat {
                if typing {
                    self.layout.search.clear();
                    ctx.memory_mut(|mem| mem.surrender_focus(search));
                } else if wants_keyboard {
                    ctx.memory_mut(|mem| {
                        if let Some(id) = mem.focused() {
                            mem.surrender_focus(id);
                        }
                    });
                } else if self.layout.settings {
                    self.layout.settings = false;
                } else if self.layout.focus {
                    self.layout.focus = false;
                } else if self.layout.eq_open {
                    self.layout.eq_open = false;
                } else if self.layout.side || self.layout.queue {
                    self.layout.side = false;
                    self.layout.queue = false;
                } else if self.layout.now {
                    self.layout.now = false;
                } else if self.catalog_back() {
                } else {
                    self.layout.search.clear();
                }
                continue;
            }
            if typing || wants_keyboard {
                continue;
            }
            if !repeat
                && ((modifiers.command && !modifiers.alt && key == Key::F)
                    || (modifiers.is_none() && key == Key::Slash))
            {
                self.layout.now = false;
                self.layout.side = false;
                self.layout.queue = false;
                self.layout.settings = false;
                ctx.memory_mut(|mem| mem.request_focus(search));
                ctx.input_mut(|input| {
                    input.events.retain(
                        |event| !matches!(event, Event::Text(text) if text == "/" || text == "."),
                    )
                });
                continue;
            }
            if modifiers.ctrl || modifiers.alt || modifiers.command {
                continue;
            }
            if modifiers.shift {
                if !repeat {
                    match key {
                        Key::ArrowLeft => self.previous(),
                        Key::ArrowRight => self.step(1),
                        _ => {}
                    }
                }
                continue;
            }
            match key {
                Key::ArrowLeft => self.seek(self.state.position - 5.0),
                Key::ArrowRight => self.seek(self.state.position + 5.0),
                Key::ArrowUp => self.set_volume(self.state.volume + 0.05),
                Key::ArrowDown => self.set_volume(self.state.volume - 0.05),
                _ if repeat => {}
                Key::N => self.layout.now = !self.layout.now,
                Key::F11 => self.toggle_focus(),
                Key::Space => {
                    ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Space));
                    self.set_playing(!self.playing);
                }
                Key::Enter => {
                    if !self.layout.now
                        && let Some(index) = self.layout.catalog.selected_index()
                    {
                        ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Enter));
                        self.play_catalog_row(index);
                    }
                }
                Key::M => self.mute(),
                Key::L => self.favorite(),
                _ => {
                    if let Some(pair) = [
                        Key::Num1,
                        Key::Num2,
                        Key::Num3,
                        Key::Num4,
                        Key::Num5,
                        Key::Num6,
                        Key::Num7,
                        Key::Num8,
                        Key::Num9,
                        Key::Num0,
                    ]
                    .iter()
                    .position(|candidate| *candidate == key)
                    {
                        let light = self.state.palette % 2;
                        self.set_palette(pair * 2 + light);
                    } else if matches!(key, Key::Minus | Key::Equals | Key::OpenBracket) {
                        self.set_palette(self.state.palette ^ 1);
                    }
                }
            }
        }
    }

    fn set_palette(&mut self, index: usize) {
        if self.state.palette == index {
            return;
        }
        self.state.palette = index;
        self.dirty = true;
        self.trigger_glitch(1.0);
    }

    fn settings_snapshot(&self) -> SettingsSnapshot {
        SettingsSnapshot {
            optics: self.state.optics,
            appearance: self.state.appearance,
            scale: self.state.scale,
            background: self.state.background_spectrum,
            rain: self.state.library_rain,
            device: self.state.device.clone(),
            normalization: (self.state.normalize_volume, self.state.normalize_preamp),
        }
    }

    fn trigger_glitch(&mut self, strength: f32) {
        if self.state.optics.glitch {
            self.layout.glitch = Some((Instant::now(), strength));
        }
    }

    fn layout_glitch(&mut self, ctx: &egui::Context) -> f32 {
        if !self.state.optics.glitch {
            self.layout.glitch = None;
        }
        if let Some((start, strength)) = self.layout.glitch {
            let remaining = 1.0 - start.elapsed().as_secs_f32() / 0.24;
            if remaining > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_millis(12));
                return remaining * strength;
            }
            self.layout.glitch = None;
        }
        0.0
    }

    pub(super) fn set_volume(&mut self, value: f32) {
        let value = value.clamp(0.0, 1.0);
        if self.state.volume == value {
            return;
        }
        self.layout.mute_restore = None;
        self.layout.volume_osd_until = Some(Instant::now() + Duration::from_secs(2));
        self.state.volume = value;
        self.send(pslsvt_snd::audio::PlayerCommand::SetVolume(
            self.state.volume,
        ));
        self.dirty = true;
    }

    fn mute(&mut self) {
        if self.state.volume > 0.0 {
            let volume = self.state.volume;
            self.set_volume(0.0);
            self.layout.mute_restore = Some(volume);
        } else {
            self.set_volume(self.layout.mute_restore.unwrap_or(0.62));
        }
    }

    fn favorite(&mut self) {
        if let Some(path) = self.state.queue.get(self.state.track).cloned() {
            self.toggle_favorite(path);
        }
    }

    fn top(&mut self, ui: &mut Ui, p: Palette, width: f32) {
        ui.set_height(top_height() - 1.0);
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = if width < 880.0 { 8.0 } else { 12.0 };
            if width < 880.0
                && icon_button(
                    ui,
                    p,
                    Icon::Menu,
                    "Меню",
                    vec2(28.0, 28.0),
                    self.layout.side,
                )
                .clicked()
            {
                self.layout.side = !self.layout.side;
                self.layout.queue = false;
            }
            ui.label(RichText::new("PSLSVT//").font(pixel_font(11.0)).color(p.hi));
            ui.add_space(-ui.spacing().item_spacing.x);
            ui.label(RichText::new("SND").font(pixel_font(11.0)).color(p.acc));
            let dots = width >= 640.0;
            let dot = if width >= 880.0 { 14.0 } else { 9.0 };
            let clock = width >= 880.0;
            let reserved = 48.0
                + if dots { 10.0 * (dot + 4.0) + 64.0 } else { 0.0 }
                + if clock { 85.0 } else { 0.0 }
                + if width >= 640.0 { 99.0 } else { 0.0 };
            let search_width = (ui.available_width() - reserved).clamp(80.0, 360.0);
            ui.add_sized(
                vec2(search_width, 27.0),
                egui::TextEdit::singleline(&mut self.layout.search)
                    .id(egui::Id::unique(SEARCH))
                    .font(theme::mono_font(11.0))
                    .hint_text("ПОИСК ПО БИБЛИОТЕКЕ…"),
            );
            if clock {
                ui.label(
                    RichText::new(self.layout.clock.label())
                        .font(pixel_font(10.0))
                        .color(p.dim),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let selected = self.layout.settings && !self.layout.output;
                let settings = if width >= 640.0 {
                    labeled_icon(ui, p, Icon::Settings, "НАСТРОЙКИ", selected)
                } else {
                    icon_button(
                        ui,
                        p,
                        Icon::Settings,
                        "Настройки",
                        vec2(28.0, 28.0),
                        selected,
                    )
                }
                .clicked();
                if settings {
                    self.layout.settings = !selected;
                    self.layout.output = false;
                }
                if dots {
                    let light = self.state.palette % 2;
                    let polarity_text = if light == 1 { "СВЕТ" } else { "ТЁМН" };
                    if widgets::button_with_height(ui, p, polarity_text, light == 1, 22.0)
                        .on_hover_text("Тёмная / светлая тема · − / = / [")
                        .clicked()
                    {
                        self.set_palette(self.state.palette ^ 1);
                    }
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for pair in (0..PALETTES.len() / 2).rev() {
                        let index = pair * 2 + light;
                        let palette = PALETTES[index];
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(dot, dot), Sense::click());
                        let tooltip = format!("{} · {}", palette.family, palette.variant);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, &tooltip)
                        });
                        let swatch = rect.shrink(1.0);
                        let (background, accent) = swatch.split_left_right_at_x(swatch.center().x);
                        ui.painter().rect_filled(background, 0, palette.bg);
                        ui.painter().rect_filled(accent, 0, palette.acc);
                        if self.state.palette == index || response.hovered() {
                            border(ui.painter(), rect.expand(1.0), p.hi);
                        }
                        if response.on_hover_text(tooltip).clicked() {
                            self.set_palette(index);
                        }
                    }
                }
            });
        });
        horizontal_line(ui, ui.max_rect().bottom(), p);
    }
}

impl Player {
    fn side(&mut self, ui: &mut Ui, p: Palette) {
        let height = ui.available_height();
        let status_height = 81.0;
        egui::ScrollArea::vertical()
            .id_salt("navigation")
            .max_height((height - status_height).max(24.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                label(ui, p, "БИБЛИОТЕКА", 11.0);
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                let active = !self.layout.now && self.layout.catalog.is_all();
                if response.hovered() || active {
                    paint_chamfered_row(
                        ui.painter(),
                        rect,
                        if active {
                            p.acc
                        } else {
                            p.pan.lerp_to_gamma(p.acc, 0.18)
                        },
                        if active { p.hi } else { p.acc },
                    );
                }
                ui.painter().text(
                    rect.min + vec2(10.0, 6.0),
                    Align2::LEFT_TOP,
                    "Все треки",
                    theme::mono_font(12.0),
                    if active { p.acc_ink } else { p.hi },
                );
                ui.painter().text(
                    rect.min + vec2(10.0, 25.0),
                    Align2::LEFT_TOP,
                    format!(
                        "{} файлов",
                        self.catalog.tracks.len().max(self.state.queue.len())
                    ),
                    label_font(10.0),
                    if active {
                        p.acc_ink.gamma_multiply(0.85)
                    } else {
                        p.dim
                    },
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, "Все треки")
                });
                if response.clicked() {
                    self.open_catalog(catalog::Page::All);
                }
                for (text, page) in [
                    ("Артисты", catalog::Page::Artists),
                    ("Альбомы", catalog::Page::Albums),
                    ("Плейлисты", catalog::Page::Playlists),
                    ("Избранное", catalog::Page::Favorites),
                    ("Недавние", catalog::Page::Recent(false)),
                ] {
                    self.catalog_nav(ui, p, text, page);
                }
                ui.add_space(20.0);
                label(ui, p, "ИСТОЧНИКИ", 11.0);
                if button(ui, p, "Папки…", false).clicked() {
                    self.import_hint();
                }
                if labeled_icon(ui, p, Icon::Plus, "Добавить", false).clicked() {
                    self.import_hint();
                }
            });

        horizontal_line(ui, ui.cursor().top(), p);
        ui.add_space(10.0);
        if let Some((done, total)) = self.scan_progress {
            label(
                ui,
                p,
                if total == 0 {
                    "СКАНИРУЮ…".into()
                } else {
                    format!("СКАНИРУЮ · {done} / {total}")
                },
                10.0,
            );
        }
        label(ui, p, "СТАТУС", 11.0);
        let (face, status) = if self.state.queue.is_empty() {
            ("(´-`).｡oO", "ПОКОЙ — жду файлы")
        } else if self.track_error {
            ("(¬_¬ )", "ОШИБКА — файл не читается")
        } else if self.layout.mute_restore.is_some() {
            ("(−_−) zzZ", "ТИШИНА — звук выключен")
        } else if self.ended {
            ("(｀_´)ゞ", "ГОТОВО — очередь кончилась")
        } else if self.playing {
            ("(o_o)…", "ЛИНИЯ — несу звук")
        } else {
            ("(−_−)", "ПАУЗА — звук держу на весу")
        };
        ui.label(RichText::new(face).font(label_font(15.0)).color(p.ac2));
        label(ui, p, status, 10.0);
        // Subtle vertical kanji rail along the sidebar bottom-right margin.
        let side_rect = ui.max_rect();
        if side_rect.width() >= 180.0 {
            let kanji = format!("蟻雪{}", p.glyph);
            paint_vertical_kanji(
                ui.painter(),
                side_rect.right() - 10.0,
                side_rect.top() + 34.0,
                (ui.cursor().top() - 12.0).max(side_rect.top() + 34.0),
                &kanji,
                p,
            );
        }
    }

    fn import_hint(&mut self) {
        self.layout.settings = true;
        self.layout.output = false;
        self.layout.side = false;
    }

    pub(super) fn prepare_cover(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(path) = self
            .state
            .queue
            .get(self.state.track)
            .filter(|path| self.catalog.track(path).is_some())
            .cloned()
        else {
            self.layout.cover_texture = None;
            self.layout.embedded_cover = catalog::EmbeddedCover::default();
            return;
        };
        if self.layout.embedded_cover.requested.as_ref() != Some(&path) {
            self.layout.embedded_cover = catalog::EmbeddedCover::default();
            if self
                .catalog
                .track(&path)
                .is_some_and(|track| track.embedded)
                && self.library_command(LibraryCommand::Cover(path.clone()))
            {
                self.layout.embedded_cover.requested = Some(path);
            }
        }
        if let Some(image) = self.layout.embedded_cover.pending.take() {
            let cover = &mut self.layout.embedded_cover;
            cover.color = covers::artwork_color(&image);
            cover.source = Some(image);
            cover.appearance = None;
        }
        let cover = &mut self.layout.embedded_cover;
        let style = self.state.appearance.cover;
        let key = (style, self.state.palette);
        if cover.appearance != Some(key)
            && let Some(source) = &cover.source
        {
            let (raw, filter) = if style.enabled {
                let ramp = [
                    [p.bg.r(), p.bg.g(), p.bg.b()],
                    [p.acc.r(), p.acc.g(), p.acc.b()],
                    [p.hi.r(), p.hi.g(), p.hi.b()],
                ];
                let xerox = (p.is_light && style.xerox_light).then_some((
                    [p.pan.r(), p.pan.g(), p.pan.b()],
                    [p.fg.r(), p.fg.g(), p.fg.b()],
                    [p.acc.r(), p.acc.g(), p.acc.b()],
                ));
                (
                    covers::dither(source, style, ramp, cover.color, xerox),
                    egui::TextureOptions::NEAREST,
                )
            } else {
                (source.clone(), egui::TextureOptions::LINEAR)
            };
            let image =
                egui::ColorImage::from_rgba_unmultiplied([raw.width, raw.height], &raw.rgba);
            if let Some(texture) = &mut cover.texture {
                texture.set(image, filter);
            } else {
                cover.texture = Some(ctx.load_texture("embedded-cover", image, filter));
            }
            cover.appearance = Some(key);
        }
        let Some(track) = self
            .state
            .queue
            .get(self.state.track)
            .and_then(|path| self.catalog.track(path))
        else {
            return;
        };
        if self
            .layout
            .cover_texture
            .as_ref()
            .is_some_and(|(glyph, palette, _)| {
                glyph == &track.glyph && *palette == self.state.palette
            })
        {
            return;
        }
        self.layout.cover_texture = self
            .catalog
            .glyphs
            .get(&track.glyph)
            .filter(|pixels| pixels.len() == covers::BYTES)
            .map(|bitmap| {
                let pixels = (0..covers::SIDE * covers::SIDE)
                    .map(|i| {
                        if bitmap[i / 8] & (1 << (i % 8)) == 0 {
                            p.bg
                        } else if (i / covers::SIDE + i % covers::SIDE).is_multiple_of(7) {
                            p.acc
                        } else {
                            p.fg
                        }
                    })
                    .collect();
                let image = egui::ColorImage::new([covers::SIDE; 2], pixels);
                let texture = ctx.load_texture("glyph-cover", image, egui::TextureOptions::NEAREST);
                (track.glyph.clone(), self.state.palette, texture)
            });
    }

    fn toggle_focus(&mut self) {
        self.layout.focus = !self.layout.focus;
        if self.layout.focus {
            self.layout.settings = false;
            self.layout.eq_open = false;
            self.layout.side = false;
            self.layout.queue = false;
        }
    }

    fn focus_page(&mut self, ui: &mut Ui, mut p: Palette, screen: Rect) {
        let ctx = ui.ctx().clone();
        let target = self
            .layout
            .embedded_cover
            .color
            .map_or(p.acc, |[r, g, b]| egui::Color32::from_rgb(r, g, b));
        let seconds = ctx.input(|input| input.stable_dt).min(0.1);
        let color = self
            .layout
            .scene_color
            .unwrap_or(target)
            .lerp_to_gamma(target, 1.0 - (-2.8 * seconds).exp());
        self.layout.scene_color = Some(color);
        let bass = if self.spectrum.live {
            self.spectrum
                .bands
                .iter()
                .take(5)
                .copied()
                .fold(0.0, f32::max)
        } else {
            0.0
        };
        p.bg = egui::Color32::from_rgb(9, 11, 19);
        p.pan = egui::Color32::from_rgb(19, 22, 34);
        p.line = color.lerp_to_gamma(p.pan, 0.62);
        p.acc = color.lerp_to_gamma(egui::Color32::WHITE, 0.54);
        p.fg = p.acc.lerp_to_gamma(egui::Color32::WHITE, 0.55);
        p.hi = egui::Color32::from_rgb(246, 245, 255);
        p.dim = p.fg.gamma_multiply(0.78);
        if self.layout.applied_theme
            != Some((self.state.palette, true, self.state.appearance.font_scale))
        {
            theme::apply(&ctx, p, self.state.appearance.font_scale);
            self.layout.applied_theme =
                Some((self.state.palette, true, self.state.appearance.font_scale));
        }
        ui.set_style(ctx.global_style());
        if let Some(effects) = &self.effects {
            let data = EffectFrame::focus(
                screen.size(),
                self.animation_start.elapsed().as_secs_f32(),
                color,
                f32::from(self.state.appearance.fog) / 100.0,
                bass,
            );
            effects.background(&ctx, screen, &data);
        } else {
            ui.painter().rect_filled(screen, 0, p.bg);
        }
        ui.horizontal(|ui| {
            if button(ui, p, "ВЫЙТИ · ESC", false).clicked() {
                self.layout.focus = false;
            }
            if button(ui, p, "НАСТРОЙКИ", self.layout.settings).clicked() {
                self.layout.settings = !self.layout.settings;
            }
        });
        let path = self.state.queue.get(self.state.track);
        let title = path.map_or_else(
            || "Ничего не играет".into(),
            |path| self.display_title(path).into_owned(),
        );
        let metadata = path.and_then(|path| self.catalog.track(path));
        let artist = metadata.and_then(|track| track.artist.clone());
        let glyph = metadata
            .map_or(p.glyph, |track| track.glyph.as_str())
            .to_owned();
        let texture = self.current_cover();
        let wide = ui.available_width() >= 720.0;
        let art_side = if wide {
            (ui.available_width() * 0.36)
                .min(ui.available_height() * 0.72)
                .clamp(120.0, 520.0)
        } else {
            (ui.available_width() * 0.61)
                .min(ui.available_height() * 0.46)
                .clamp(88.0, 340.0)
        };
        let open_space = if wide { art_side } else { art_side + 136.0 };
        ui.add_space(((ui.available_height() - open_space) * 0.41).max(12.0));
        let controls = |self_: &mut Self, ui: &mut Ui| {
            ui.label(
                RichText::new(&title)
                    .font(label_font(if wide { 43.0 } else { 27.0 }))
                    .color(p.hi),
            );
            if let Some(artist) = &artist {
                label(ui, p, artist, 14.0);
            }
            ui.add_space(14.0);
            self_.seek_control(ui, p, ui.available_width().clamp(96.0, 280.0), 18.0);
            label(
                ui,
                p,
                format!(
                    "{} / {}",
                    time_label(self_.state.position),
                    time_label(self_.total)
                ),
                11.0,
            );
            ui.horizontal(|ui| {
                self_.transport(ui, p, true);
            });
        };
        egui::ScrollArea::vertical()
            .id_salt("focus-content")
            .show(ui, |ui| {
                if wide {
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() * 0.10).min(100.0));
                        cover(ui, p, art_side, Some(&glyph), texture, Sense::hover());
                        ui.add_space(24.0);
                        ui.vertical(|ui| controls(self, ui));
                    });
                } else {
                    ui.vertical_centered(|ui| {
                        cover(ui, p, art_side, Some(&glyph), texture, Sense::hover());
                        ui.add_space(12.0);
                        controls(self, ui);
                    });
                }
            });
        if self.layout.settings {
            self.settings(&ctx, p, screen, 1.0);
        }
        self.volume_osd(&ctx, p, screen);
        self.draw_toast(&ctx, p, screen);
        super::effects::style_text(&ctx, ui.layer_id(), p, self.state.optics.glow, 0.0);
        if self.state.appearance.fog > 0 || self.playing || color != target {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn now_page(&mut self, ui: &mut Ui, p: Palette) {
        egui::ScrollArea::vertical()
            .id_salt("now-scroll")
            .scroll_source(egui::scroll_area::ScrollSource {
                drag: egui::scroll_area::DragScroll::Never,
                ..Default::default()
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if labeled_icon(ui, p, Icon::Back, "БИБЛИОТЕКА · ESC", false).clicked()
                    {
                        self.layout.now = false;
                    }
                    if button(ui, p, "ФОКУС · F11", false).clicked() {
                        self.toggle_focus();
                    }
                });
                ui.add_space(12.0);
                let mut card_shell = p;
                card_shell.pan = p.pan.gamma_multiply(if p.is_light { 0.88 } else { 0.84 });
                panel(card_shell, 16, 16)
                    .shadow(depth_shadow(p, self.state.appearance.depth, false))
                    .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let width = ui.available_width();
                    let track = self.state.queue.get(self.state.track);
                    let title = track.map_or_else(
                        || "Ничего не играет".into(),
                        |path| self.display_title(path).into_owned(),
                    );
                    let metadata = track.and_then(|path| self.catalog.track(path));
                    let glyph = track.map(|_| metadata.map_or(p.glyph, |meta| meta.glyph.as_str()));
                    let image = self.current_cover();
                    let side = if width >= 530.0 {
                        190.0
                    } else if width >= 365.0 {
                        140.0
                    } else {
                        116.0
                    };
                    let heading = |ui: &mut Ui| {
                        label(ui, p, "СЕЙЧАС ЗВУЧИТ · NOW PLAYING", 11.0);
                        ui.label(RichText::new(&title).font(label_font(24.0)).color(p.hi));
                        if let Some(meta) = metadata {
                            let year = meta.year.map(|year| year.to_string());
                            let details = [
                                meta.artist.as_deref(),
                                meta.album.as_deref(),
                                year.as_deref(),
                            ]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" · ");
                            if !details.is_empty() {
                                label(ui, p, details, 11.0);
                            }
                        }
                        if let Some(path) = track {
                            let format = path
                                .extension()
                                .and_then(|extension| extension.to_str())
                                .unwrap_or("—");
                            label(
                                ui,
                                p,
                                format!(
                                    "ФАЙЛ · {} · {}",
                                    time_label(self.total),
                                    format.to_uppercase()
                                ),
                                11.0,
                            );
                        } else {
                            label(ui, p, "Выбери трек в библиотеке", 11.0);
                        }
                        viz::glyph_line(ui, p, &self.spectrum.bands, self.glyph_phase as usize);
                    };
                    if width >= 365.0 {
                        ui.horizontal_top(|ui| {
                            cover(ui, p, side, glyph, image, Sense::hover());
                            ui.add_space(12.0);
                            ui.vertical(heading);
                        });
                    } else {
                        cover(ui, p, side, glyph, image, Sense::hover());
                        heading(ui);
                    }
                    ui.add_space(14.0);
                    horizontal_line(ui, ui.cursor().top(), p);
                    ui.add_space(7.0);
                    ui.horizontal_wrapped(|ui| {
                        let status = if self.spectrum.live {
                            "LIVE · ЧЕСТНЫЕ ДАННЫЕ"
                        } else if self.spectrum.error.is_some() || self.engine.is_none() {
                            "СПЕКТР НЕДОСТУПЕН"
                        } else {
                            "DEMO · СИНТЕЗ"
                        };
                        label(ui, p, format!("ВИЗУАЛИЗАТОР · {status}"), 11.0);
                        for (title, mode) in [
                            ("БАРЫ", SpectrumMode::Bars),
                            ("ГЛИФЫ", SpectrumMode::Glyphs),
                            ("ШАГ", SpectrumMode::Step),
                        ] {
                            if button(ui, p, title, mode == self.state.spectrum_mode).clicked() {
                                self.state.spectrum_mode = mode;
                                self.dirty = true;
                            }
                        }
                        let background = self.state.background_spectrum != BackgroundSpectrum::Off;
                        if button(ui, p, "ФОН-ЭКВАЛАЙЗЕР", background).clicked() {
                            self.state.background_spectrum = if background {
                                BackgroundSpectrum::Off
                            } else {
                                BackgroundSpectrum::NowPlaying
                            };
                            self.dirty = true;
                        }
                    });
                    viz::spectrum(
                        ui,
                        p,
                        &self.spectrum,
                        self.state.spectrum_mode,
                        (self.animation_start.elapsed().as_millis() / 90) as usize,
                        self.state.panels.spectrum_height,
                        self.state.appearance.glyphs,
                    );
                    let (handle, response) = ui.allocate_exact_size(
                        vec2(ui.available_width(), 18.0),
                        egui::Sense::click_and_drag(),
                    );
                    let response = response
                        .on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical)
                        .on_hover_text("Изменить высоту визуализатора");
                    let center = handle.center();
                    let color = if response.hovered() || response.dragged() {
                        p.acc
                    } else {
                        p.line
                    };
                    ui.painter().hline(
                        center.x - 22.0..=center.x + 22.0,
                        center.y,
                        Stroke::new(2.0, color),
                    );
                    if !self.layout.settings
                        && !self.layout.eq_open
                        && let Some(height) = drag_dimension(
                            ui,
                            response.id,
                            handle,
                            1,
                            1.0,
                            self.state.panels.spectrum_height,
                        )
                    {
                        let height = height.clamp(150.0, 1000.0);
                        self.dirty |= self.state.panels.spectrum_height != height;
                        self.state.panels.spectrum_height = height;
                    }
                });
            });
    }
}

impl Player {
    fn bar(&mut self, ui: &mut Ui, p: Palette, width: f32) {
        let compact = width < 640.0;
        let seek_below = width < 740.0;
        let queue_toggle = width < 1180.0;
        let mini_width = if width >= 1450.0 {
            164.0
        } else if width >= 1300.0 {
            132.0
        } else if width >= 1000.0 {
            114.0
        } else {
            0.0
        };
        let horizontal_margin = if compact { 8 } else { 12 };
        let bar_rect = ui.max_rect();
        horizontal_line(ui, bar_rect.top() + 0.5, p);
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(horizontal_margin, 0))
            .show(ui, |ui| {
                let row_height = if seek_below {
                    (53.0 * theme::font_scale().clamp(1.0, 1.25)).round()
                } else {
                    bar_height()
                };
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), row_height),
                    egui::Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = if compact { 3.0 } else { 6.0 };
                        if !compact {
                            let glyph = self.state.queue.get(self.state.track).map(|path| {
                                self.catalog
                                    .track(path)
                                    .map_or(p.glyph, |meta| meta.glyph.as_str())
                            });
                            if cover(
                                ui,
                                p,
                                if width < 880.0 { 40.0 } else { 52.0 },
                                glyph,
                                self.current_cover(),
                                Sense::click(),
                            )
                            .on_hover_text("Сейчас звучит")
                            .clicked()
                            {
                                self.layout.now = true;
                            }
                        }
                        let title_width = if compact {
                            (ui.available_width() - 310.0).max(48.0)
                        } else {
                            (width * 0.14).clamp(108.0, 245.0)
                        };
                        self.bar_title(ui, p, title_width);
                        self.transport(ui, p, compact);

                        if !seek_below {
                            let actions = if queue_toggle { 180.0 } else { 119.0 };
                            let volume = if width >= 880.0 { 120.0 } else { 0.0 };
                            let seek_width =
                                (ui.available_width() - actions - volume - mini_width - 18.0)
                                    .max(12.0);
                            self.seek_control(ui, p, seek_width, 12.0);
                            if mini_width > 0.0
                                && viz::mini(ui, p, mini_width, &self.spectrum)
                                    .on_hover_text("Сейчас звучит")
                                    .clicked()
                            {
                                self.layout.now = true;
                            }
                            if width >= 880.0 {
                                self.volume_control(ui, p);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if queue_toggle && button(ui, p, "ОЧЕРЕДЬ", self.layout.queue).clicked()
                            {
                                self.layout.queue = !self.layout.queue;
                                self.layout.side = false;
                            }
                            if button(ui, p, "NOW", self.layout.now)
                                .on_hover_text("Сейчас звучит · N")
                                .clicked()
                            {
                                self.layout.now = !self.layout.now;
                            }
                            if button(ui, p, "OUT", self.layout.settings && self.layout.output)
                                .on_hover_text("Устройство вывода")
                                .clicked()
                            {
                                self.layout.settings =
                                    !(self.layout.settings && self.layout.output);
                                self.layout.output = true;
                            }
                            if width >= 420.0
                                && button(ui, p, "EQ", self.layout.eq_open)
                                    .on_hover_text("Эквалайзер")
                                    .clicked()
                            {
                                self.layout.eq_open = !self.layout.eq_open;
                            }
                        });
                    },
                );
                if seek_below {
                    self.seek_control(ui, p, ui.available_width(), 8.0);
                }
            });
    }

    fn bar_title(&mut self, ui: &mut Ui, p: Palette, width: f32) {
        let title = self.state.queue.get(self.state.track).map_or_else(
            || "ПОСЛЕСВЕТ // ЗВУК · ЖДУ ФАЙЛЫ".into(),
            |path| self.display_title(path).into_owned(),
        );
        let (rect, response) = ui.allocate_exact_size(vec2(width, 40.0), Sense::click());
        if title != self.layout.last_title {
            self.layout.last_title.clone_from(&title);
            self.layout.title_since = Some(Instant::now());
        }
        let galley = ui
            .painter()
            .layout_no_wrap(title.clone(), label_font(13.0), p.hi);
        let painter = ui.painter().with_clip_rect(rect);
        let left = rect.left();
        let top = rect.top() + 4.0;
        if galley.size().x > width && width >= 64.0 {
            let elapsed = self
                .layout
                .title_since
                .map_or(0.0, |time| time.elapsed().as_secs_f32());
            widgets::paint_marquee(&painter, pos2(left, top), galley, p.hi, elapsed);
        } else {
            painter.galley(pos2(left, top), galley, p.hi);
        }
        let duration = if self.total > 0.0 {
            time_label(self.total)
        } else {
            "--:--".into()
        };
        painter.text(
            pos2(left, rect.bottom() - 4.0),
            Align2::LEFT_BOTTOM,
            format!("{} / {}", time_label(self.state.position), duration),
            pixel_font(9.0),
            p.dim,
        );
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Сейчас звучит"));
        if response.on_hover_text(title).clicked() {
            self.layout.now = true;
        }
    }

    fn transport(&mut self, ui: &mut Ui, p: Palette, compact: bool) {
        let ready = self.engine.is_some() && !self.state.queue.is_empty();
        let size = if compact {
            vec2(26.0, 28.0)
        } else {
            vec2(32.0, 28.0)
        };
        ui.add_enabled_ui(ready, |ui| {
            if icon_button(ui, p, Icon::Previous, "Предыдущий трек", size, false).clicked()
            {
                self.previous();
            }
            let (glyph, title) = if self.playing {
                (Icon::Pause, "Пауза")
            } else {
                (Icon::Play, "Играть")
            };
            let play_width = if compact { 30.0 } else { 50.0 };
            if icon_button(ui, p, glyph, title, vec2(play_width, 32.0), self.playing).clicked() {
                self.set_playing(!self.playing);
            }
            if icon_button(ui, p, Icon::Next, "Следующий трек", size, false).clicked()
            {
                self.step(1);
            }
        });
        if button(ui, p, "SHUF", self.state.shuffle)
            .on_hover_text("Перемешивание")
            .clicked()
        {
            self.toggle_shuffle();
        }
        let mode = self.state.repeat;
        let (caption, tooltip) = match mode {
            RepeatMode::Off => ("REP", "Повтор выключен"),
            RepeatMode::Queue => ("REP", "Повтор всей очереди"),
            RepeatMode::Track => ("REP 1", "Повтор текущего трека"),
        };
        if button(ui, p, caption, mode != RepeatMode::Off)
            .on_hover_text(tooltip)
            .clicked()
        {
            self.cycle_repeat();
        }
    }

    fn seek_control(&mut self, ui: &mut Ui, p: Palette, width: f32, height: f32) {
        let ratio = if self.total > 0.0 {
            self.state.position / self.total
        } else {
            0.0
        };
        let response = widgets::segments(ui, p, width, height, 48, ratio);
        response.widget_info(|| {
            egui::WidgetInfo::slider(self.total > 0.0, self.state.position, "Перемотка")
        });
        if (response.clicked() || response.drag_stopped())
            && let Some(ratio) = widgets::pointer_ratio(&response)
        {
            self.seek(ratio * self.total);
        }
    }

    fn volume_control(&mut self, ui: &mut Ui, p: Palette) {
        let mute = button(ui, p, "VOL", self.layout.mute_restore.is_some())
            .on_hover_text("Громкость · колесо, M — без звука");
        if mute.clicked() {
            self.mute();
        }
        let response = widgets::segments(ui, p, 74.0, 10.0, 14, f64::from(self.state.volume));
        response.widget_info(|| {
            egui::WidgetInfo::slider(true, f64::from(self.state.volume), "Громкость")
        });
        if response.is_pointer_button_down_on()
            && let Some(ratio) = widgets::pointer_ratio(&response)
        {
            self.set_volume(ratio as f32);
        } else {
            let change = widgets::volume_wheel(&mute.union(response));
            if change != 0.0 {
                self.set_volume(self.state.volume + change);
            }
        }
    }

    fn settings(&mut self, ctx: &egui::Context, p: Palette, screen: Rect, progress: f32) {
        let mut middle = rect_between(screen, top_height(), bar_height());
        let drawer_w = (440.0 * theme::font_scale().clamp(1.0, 1.22)).round();
        middle.min.x = (middle.right() - drawer_w).max(middle.left());
        middle = middle.translate(vec2(middle.width() * (1.0 - progress), 0.0));
        drawer(ctx, "settings-drawer", middle, panel(p, 18, 16), |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 28.0),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new("ОПТИКА · НАСТРОЙКИ")
                            .font(label_font(15.0))
                            .color(p.hi),
                    );
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(
                            ui,
                            p,
                            Icon::Close,
                            "Закрыть настройки",
                            vec2(28.0, 28.0),
                            false,
                        )
                        .clicked()
                        {
                            self.layout.settings = false;
                        }
                    });
                },
            );
            ui.add_space(10.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                settings_section(ui, p, "ЗВУК", true, |ui| {
                    if reset_button(ui, p) {
                        self.state.normalize_volume = false;
                        self.state.normalize_preamp = 0.0;
                        if self.state.device.is_some()
                            && (self.engine.is_none()
                                || self
                                    .send(pslsvt_snd::audio::PlayerCommand::SetOutputDevice(None)))
                        {
                            self.state.device = None;
                        }
                        self.dirty = true;
                    }
                    label(ui, p, "Устройство вывода", 12.0);
                    self.output_picker(ui);
                    self.dirty |= ui
                        .checkbox(&mut self.state.normalize_volume, "Выравнивать громкость")
                        .changed();
                    ui.add_enabled_ui(self.state.normalize_volume, |ui| {
                        self.dirty |= ui
                            .add(
                                egui::Slider::new(&mut self.state.normalize_preamp, -6.0..=6.0)
                                    .step_by(0.5)
                                    .suffix(" дБ")
                                    .text("Предусиление"),
                            )
                            .changed();
                    });
                });
                settings_section(ui, p, "БИБЛИОТЕКА", true, |ui| {
                    if reset_button(ui, p) {
                        self.layout.folder_input.clear();
                        self.layout.playlist_input.clear();
                    }
                    self.library_settings(ui, p);
                });
                self.optics_settings(ui, p);
                settings_section(ui, p, "ИНТЕРФЕЙС", !self.layout.output, |ui| {
                    if reset_button(ui, p) {
                        self.state.scale = None;
                        self.state.background_spectrum = BackgroundSpectrum::default();
                        self.state.library_rain = LibraryRain::default();
                        self.state.panels = crate::persist::Panels::default();
                        self.state.appearance.interface_font =
                            crate::persist::FontChoice::default();
                        self.state.appearance.font_scale = 100;
                        self.state.appearance.depth = DepthLevel::default();
                        self.state.appearance.taskbar_widget = false;
                        self.state.appearance.widget_position = None;
                        self.dirty = true;
                    }
                    self.dirty |= super::optics_settings::font_choice(
                        ui,
                        "interface-font",
                        "Шрифт интерфейса",
                        &mut self.state.appearance.interface_font,
                    );
                    label(ui, p, "Размер шрифта", 12.0);
                    let prev_scale = self.state.appearance.font_scale;
                    self.dirty |= segmented(
                        ui,
                        p,
                        &[
                            ("85%", 85),
                            ("100%", 100),
                            ("115%", 115),
                            ("130%", 130),
                            ("150%", 150),
                        ],
                        &mut self.state.appearance.font_scale,
                    );
                    self.dirty |= ui
                        .add(
                            egui::Slider::new(&mut self.state.appearance.font_scale, 80..=150)
                                .step_by(5.0)
                                .suffix("%"),
                        )
                        .changed();
                    if self.state.appearance.font_scale != prev_scale {
                        ctx.request_repaint();
                    }
                    label(ui, p, "Глубина и объём панелей", 12.0);
                    self.dirty |= segmented(
                        ui,
                        p,
                        &[
                            ("Плоско", DepthLevel::Flat),
                            ("Средне", DepthLevel::Medium),
                            ("Скульптура", DepthLevel::Deep),
                        ],
                        &mut self.state.appearance.depth,
                    );
                    #[cfg(windows)]
                    {
                        self.dirty |= toggle_switch(
                            ui,
                            p,
                            "Виджет у панели задач",
                            &mut self.state.appearance.taskbar_widget,
                        );
                    }
                    label(ui, p, "Масштаб интерфейса", 12.0);
                    ui.horizontal(|ui| {
                        for (text, scale) in [("1×", Some(1)), ("2×", Some(2)), ("АВТО", None)]
                        {
                            if button(ui, p, text, self.state.scale == scale).clicked() {
                                self.state.scale = scale;
                                self.dirty = true;
                                ctx.request_repaint();
                            }
                        }
                    });
                    label(ui, p, "ФОН-ЭКВАЛАЙЗЕР", 12.0);
                    let current = self.state.background_spectrum;
                    let modes = [
                        ("Только «Сейчас звучит»", BackgroundSpectrum::NowPlaying),
                        ("Везде", BackgroundSpectrum::Everywhere),
                        ("Выкл", BackgroundSpectrum::Off),
                    ];
                    let current_label = match current {
                        BackgroundSpectrum::NowPlaying => modes[0].0,
                        BackgroundSpectrum::Everywhere => modes[1].0,
                        BackgroundSpectrum::Off => modes[2].0,
                    };
                    egui::ComboBox::from_id_salt("background-spectrum")
                        .selected_text(current_label)
                        .show_ui(ui, |ui| {
                            for (title, mode) in modes {
                                ui.selectable_value(
                                    &mut self.state.background_spectrum,
                                    mode,
                                    title,
                                );
                            }
                        });
                    self.dirty |= current != self.state.background_spectrum;
                    label(ui, p, "ФОН В БИБЛИОТЕКЕ", 12.0);
                    self.dirty |= segmented(
                        ui,
                        p,
                        &[
                            ("Спокойный", LibraryRain::Quiet),
                            ("Полный", LibraryRain::Full),
                            ("Выкл", LibraryRain::Off),
                        ],
                        &mut self.state.library_rain,
                    );
                });
                #[cfg(feature = "portable")]
                settings_section(ui, p, "ЛИЦЕНЗИИ ШРИФТОВ", false, |ui| {
                    for (name, license) in [
                        (
                            "DotGothic16",
                            include_str!("../../../assets/fonts/DotGothic16-OFL.txt"),
                        ),
                        (
                            "IBM Plex Mono",
                            include_str!("../../../assets/fonts/IBMPlexMono-OFL.txt"),
                        ),
                        (
                            "Silkscreen",
                            include_str!("../../../assets/fonts/Silkscreen-OFL.txt"),
                        ),
                        (
                            "Cozette (MIT)",
                            include_str!("../../../assets/fonts/Cozette-MIT.txt"),
                        ),
                    ] {
                        egui::CollapsingHeader::new(name).show(ui, |ui| ui.label(license));
                    }
                });
            });
        });
    }

    fn library_settings(&mut self, ui: &mut Ui, p: Palette) {
        let mut remove = None;
        for path in &self.catalog.folders {
            ui.horizontal_wrapped(|ui| {
                if button(ui, p, "Убрать", false)
                    .on_hover_text("Убрать из библиотеки")
                    .clicked()
                {
                    remove = Some(path.clone());
                }
                label(ui, p, path.display().to_string(), 11.0);
            });
        }
        if let Some(path) = remove {
            self.library_command(LibraryCommand::RemoveFolder(path));
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.layout.folder_input)
                .id(egui::Id::unique("library-folder-path"))
                .desired_width(320.0)
                .hint_text("Путь к папке с музыкой"),
        );
        if button(ui, p, "+ ПАПКА", false).clicked() {
            if let Some(path) = entered_path(&self.layout.folder_input) {
                if self.library_command(LibraryCommand::AddFolder(path)) {
                    self.layout.folder_input.clear();
                }
            } else {
                self.pick_folder();
            }
        }
        ui.horizontal_wrapped(|ui| {
            if button(ui, p, "Пересканировать", false).clicked() {
                self.library_command(LibraryCommand::Scan { verify: false });
            }
            if button(ui, p, "Проверить библиотеку", false).clicked() {
                self.library_command(LibraryCommand::Scan { verify: true });
            }
        });
        let issues = self.catalog.tracks.iter().filter(|track| {
            track.missing || track.tag_error.is_some() || track.analysis_error.is_some()
        });
        let problems = issues.clone().count();
        let covers = self
            .catalog
            .tracks
            .iter()
            .filter(|track| track.embedded)
            .count();
        label(
            ui,
            p,
            format!(
                "Треков: {} · обложек: {covers} · проблем: {problems}",
                self.catalog.tracks.len()
            ),
            11.0,
        );
        if problems > 0 {
            egui::CollapsingHeader::new("ФАЙЛЫ С ПРОБЛЕМАМИ").show(ui, |ui| {
                for track in issues.take(100) {
                    let error = if track.missing {
                        "файл пропал"
                    } else {
                        track
                            .tag_error
                            .as_deref()
                            .or(track.analysis_error.as_deref())
                            .unwrap_or_default()
                    };
                    label(ui, p, format!("{} · {error}", track.path.display()), 11.0);
                }
                if problems > 100 {
                    label(ui, p, format!("Первые 100 из {problems}"), 11.0);
                }
            });
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.layout.playlist_input)
                .id(egui::Id::unique("library-playlist-path"))
                .desired_width(320.0)
                .hint_text("Путь к файлу M3U или M3U8"),
        );
        ui.horizontal_wrapped(|ui| {
            let Some(path) =
                entered_path(&self.layout.playlist_input).filter(|path| is_playlist(path))
            else {
                ui.add_enabled_ui(false, |ui| {
                    button(ui, p, "Импорт", false);
                    button(ui, p, "Экспорт очереди", false);
                });
                return;
            };
            if button(ui, p, "Импорт", false).clicked() {
                self.library_command(LibraryCommand::ImportPlaylist(path.clone()));
            }
            if !self.state.queue.is_empty() && button(ui, p, "Экспорт очереди", false).clicked()
            {
                self.library_command(LibraryCommand::ExportPlaylist(path, self.queue_paths()));
            }
        });
    }

    fn volume_osd(&self, ctx: &egui::Context, p: Palette, screen: Rect) {
        let Some(remaining) = self
            .layout
            .volume_osd_until
            .and_then(|until| until.checked_duration_since(Instant::now()))
        else {
            return;
        };
        ctx.request_repaint_after(remaining);
        egui::Area::new(egui::Id::unique("volume-osd"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -bar_height() - 22.0))
            .show(ctx, |ui| {
                panel(p, 14, 10)
                    .shadow(depth_shadow(p, self.state.appearance.depth, true))
                    .show(ui, |ui| {
                    let width = 220.0_f32.min((screen.width() - 36.0).max(1.0));
                    let volume = self.state.volume;
                    let caption = if self.layout.mute_restore.is_some() {
                        "БЕЗ ЗВУКА".into()
                    } else {
                        format!("{:.0}%", volume * 100.0)
                    };
                    ui.vertical_centered(|ui| {
                        ui.set_width(width);
                        label(ui, p, caption, 11.0);
                        let (rect, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
                        widgets::volume_dither(ui, p, rect, volume);
                    });
                });
            });
    }

    fn draw_toast(&self, ctx: &egui::Context, p: Palette, screen: Rect) {
        let Some((message, until)) = &self.toast else {
            return;
        };
        if Instant::now() >= *until {
            return;
        }
        let toast = egui::Area::new(egui::Id::unique("player-toast"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(screen.left() + 22.0, screen.bottom() - bar_height() - 18.0));
        toast.show(ctx, |ui| {
            egui::Frame::NONE
                .fill(p.pan)
                .stroke(Stroke::new(1.0, p.acc))
                .shadow(depth_shadow(p, self.state.appearance.depth, true))
                .inner_margin(12)
                .show(ui, |ui| {
                    let width = (screen.width() - 70.0).min(274.0);
                    ui.set_width(width);
                    ui.set_max_width(width);
                    let (rect, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
                    ui.painter().text(
                        rect.left_center(),
                        Align2::LEFT_CENTER,
                        "SYSTEM",
                        pixel_font(9.0),
                        p.ac2,
                    );
                    widgets::icon(
                        ui.painter(),
                        rect.left_center() + vec2(64.0, 0.0),
                        Icon::Play,
                        p.ac2,
                    );
                    ui.label(RichText::new(message).font(label_font(12.0)).color(p.hi));
                });
        });
    }
}

fn entered_path(text: &str) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"');
    (!text.is_empty()).then(|| PathBuf::from(text))
}

fn column_toggle(ui: &mut Ui, p: Palette, glyph: &str, title: &str) -> bool {
    ui.add_sized(
        [22.0, 22.0],
        egui::Button::new(RichText::new(glyph).font(pixel_font(11.0)).color(p.hi)).fill(p.pan),
    )
    .on_hover_text(title)
    .clicked()
}

fn grip(
    ui: &mut Ui,
    p: Palette,
    area: Rect,
    is_menu: bool,
    shown: f32,
    range: std::ops::RangeInclusive<f32>,
) -> Option<f32> {
    let x = if is_menu {
        area.left() + shown
    } else {
        area.right() - shown
    };
    let rect = Rect::from_min_max(pos2(x - 5.0, area.top()), pos2(x + 5.0, area.bottom()));
    let id = ui.scope_id().with(("column-grip", is_menu));
    let response = ui
        .interact(rect, id, egui::Sense::drag())
        .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal)
        .on_hover_text("Изменить ширину колонки");
    let color = if response.hovered() || response.dragged() {
        p.acc
    } else {
        p.line
    };
    ui.painter()
        .vline(x, area.y_range(), Stroke::new(1.0, color));
    let direction = if is_menu { 1.0 } else { -1.0 };
    drag_dimension(ui, id, rect, 0, direction, shown)
        .map(|width| width.clamp(*range.start(), *range.end()))
        .filter(|width| *width != shown)
}

fn drag_dimension(
    ui: &Ui,
    id: egui::Id,
    handle: Rect,
    axis: usize,
    direction: f32,
    size: f32,
) -> Option<f32> {
    let (press, pointer, down) = ui.input(|input| {
        let press = input.events.iter().find_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } => Some(*pos),
            _ => None,
        });
        (
            press,
            input.pointer.interact_pos(),
            input.pointer.primary_down(),
        )
    });
    let gesture_id = id.with("resize-gesture");
    let grip = handle.intersect(ui.clip_rect());
    ui.ctx().data_mut(|data| {
        if let Some(press) = press {
            data.remove::<(f32, f32)>(gesture_id);
            if grip.contains(press) {
                data.insert_temp(gesture_id, (press[axis], size));
            }
        }
        let gesture = data.get_temp::<(f32, f32)>(gesture_id);
        if !down {
            data.remove::<(f32, f32)>(gesture_id);
        }
        let (origin, start_size) = gesture?;
        let delta = pointer?[axis] - origin;
        (delta.abs() >= 1.0).then_some(start_size + direction * delta)
    })
}

pub(super) fn settings_section(
    ui: &mut Ui,
    p: Palette,
    title: &str,
    open: bool,
    contents: impl FnOnce(&mut Ui),
) {
    egui::Frame::NONE
        .fill(p.pan.gamma_multiply(0.48))
        .stroke(Stroke::new(1.0, p.line))
        .inner_margin(egui::Margin::symmetric(8, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::CollapsingHeader::new(RichText::new(title).font(label_font(13.0)).color(p.hi))
                .default_open(open)
                .show(ui, |ui| {
                    ui.add_space(5.0);
                    contents(ui);
                });
        });
    ui.add_space(7.0);
}

pub(super) fn reset_button(ui: &mut Ui, p: Palette) -> bool {
    button(ui, p, "По умолчанию", false).clicked()
}

fn depth_shadow(p: Palette, depth: DepthLevel, elevated: bool) -> egui::Shadow {
    match depth {
        DepthLevel::Flat => egui::Shadow::NONE,
        DepthLevel::Medium => egui::Shadow {
            offset: if elevated { [3, 3] } else { [2, 2] },
            blur: 0,
            spread: 0,
            color: p.shadow_hard.gamma_multiply(0.75),
        },
        DepthLevel::Deep => egui::Shadow {
            offset: if elevated { [6, 6] } else { [4, 4] },
            blur: if elevated { 14 } else { 8 },
            spread: 0,
            color: p.shadow_hard.gamma_multiply(0.82),
        },
    }
}

fn panel(p: Palette, x: i8, y: i8) -> egui::Frame {
    egui::Frame::NONE
        .fill(p.pan)
        .stroke(Stroke::new(1.0, p.line))
        .inner_margin(egui::Margin::symmetric(x, y))
}

fn horizontal_line(ui: &Ui, y: f32, p: Palette) {
    ui.painter()
        .hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.line));
}

fn rect_between(screen: Rect, top: f32, bottom: f32) -> Rect {
    Rect::from_min_max(screen.min + vec2(0.0, top), screen.max - vec2(0.0, bottom))
}

fn drawer(
    ctx: &egui::Context,
    id: &str,
    rect: Rect,
    frame: egui::Frame,
    contents: impl FnOnce(&mut Ui),
) {
    egui::Area::new(egui::Id::unique(id))
        .order(egui::Order::Foreground)
        .fade_in(false)
        .fixed_pos(rect.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(rect);
            frame.show(ui, |ui| {
                let size = rect.size() - frame.total_margin().sum();
                ui.set_min_size(size);
                ui.set_max_size(size);
                contents(ui);
            });
        });
}
