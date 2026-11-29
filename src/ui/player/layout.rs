use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, Event, FontId, Key, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};
use pslsvt_snd::audio::RepeatMode;

use super::{Player, time_label, track_title};
use crate::{
    library::{Command as LibraryCommand, covers, is_playlist},
    persist::{BackgroundSpectrum, SpectrumMode},
    ui::theme::{self, PALETTES, Palette, label_font, pixel_font},
};

use super::{
    clock::Clock,
    track_info::TrackInfo,
    viz,
    widgets::{self, Icon, border, button, cover, icon_button, label, labeled_icon, trim},
};

const TOP: f32 = 46.0;
const BAR: f32 = 74.0;
const SIDE: f32 = 216.0;
const QUEUE: f32 = 296.0;
const SEARCH: &str = "library-search";

#[derive(Clone, Copy)]
enum TrackRow {
    Catalog(usize),
    Queue(usize),
}

#[derive(Default)]
pub(super) struct Layout {
    pub(super) track_info: TrackInfo,
    clock: Clock,
    pub(super) now: bool,
    pub(super) eq_open: bool,
    side: bool,
    queue: bool,
    settings: bool,
    output: bool,
    search: String,
    filtered_query: String,
    filtered_count: usize,
    filtered_version: u64,
    visible: Vec<TrackRow>,
    selected: Option<PathBuf>,
    mute_restore: Option<f32>,
    volume_osd_until: Option<Instant>,
    folder_input: String,
    playlist_input: String,
    cover_texture: Option<(String, usize, egui::TextureHandle)>,
    last_title: String,
    title_since: Option<Instant>,
    applied_scale: Option<f32>,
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
        let p = PALETTES
            .get(self.state.palette)
            .copied()
            .unwrap_or(PALETTES[0]);
        theme::apply(&ctx, p);
        ui.set_style(ctx.global_style());
        self.prepare_cover(&ctx, p);

        let screen = ui.max_rect();
        let width = screen.width();
        let wide_side = width >= 880.0;
        let wide_queue = width >= 1180.0;
        if wide_side {
            self.layout.side = false;
        }
        if wide_queue {
            self.layout.queue = false;
        }

        egui::Panel::top("top")
            .exact_size(TOP)
            .frame(panel(p, 12, 0))
            .show(ui, |ui| self.top(ui, p, width));
        egui::Panel::bottom("bar")
            .exact_size(BAR)
            .frame(panel(p, 0, 0))
            .show(ui, |ui| self.bar(ui, p, width));

        if wide_side {
            egui::Panel::left("sidebar")
                .exact_size(SIDE)
                .frame(panel(p, 10, 14))
                .show(ui, |ui| self.side(ui, p));
        }
        if wide_queue {
            egui::Panel::right("queue")
                .exact_size(QUEUE)
                .frame(panel(p, 12, 14))
                .show(ui, |ui| self.queue(ui, p));
        }
        let margin = if wide_queue { 22 } else { 14 };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(margin, 18)),
            )
            .show(ui, |ui| {
                if self.layout.now {
                    self.now_page(ui, p);
                } else {
                    self.library(ui, p);
                }
            });

        let middle = rect_between(screen, TOP, BAR);
        if self.layout.side {
            let rect = Rect::from_min_size(middle.min, vec2(SIDE, middle.height()));
            drawer(&ctx, "side-drawer", rect, panel(p, 10, 14), |ui| {
                self.side(ui, p)
            });
        }
        if self.layout.queue {
            let rect = Rect::from_min_size(
                pos2(middle.right() - QUEUE, middle.top()),
                vec2(QUEUE, middle.height()),
            );
            drawer(&ctx, "queue-drawer", rect, panel(p, 12, 14), |ui| {
                self.queue(ui, p)
            });
        }
        if self.layout.settings {
            self.settings(&ctx, p, screen);
        }
        if self.layout.eq_open {
            self.equalizer(&ctx, p, screen);
        }
        self.volume_osd(&ctx, p, screen);
        self.draw_toast(&ctx, p, screen);
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let search = egui::Id::unique(SEARCH);
        let typing = ctx.memory(|mem| mem.has_focus(search));
        let editing_path = ctx.memory(|mem| {
            mem.has_focus(egui::Id::unique("library-folder-path"))
                || mem.has_focus(egui::Id::unique("library-playlist-path"))
        });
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
                } else if self.layout.settings {
                    self.layout.settings = false;
                } else if self.layout.eq_open {
                    self.layout.eq_open = false;
                } else if self.layout.side || self.layout.queue {
                    self.layout.side = false;
                    self.layout.queue = false;
                } else if self.layout.now {
                    self.layout.now = false;
                } else {
                    self.layout.search.clear();
                }
                ctx.memory_mut(|mem| mem.surrender_focus(search));
                continue;
            }
            if typing || editing_path {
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
                        Key::ArrowLeft => self.step(-1),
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
                Key::Space => {
                    ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Space));
                    self.set_playing(!self.playing);
                }
                Key::Enter => {
                    if !self.layout.now
                        && let Some(path) = self.layout.selected.clone()
                    {
                        ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Enter));
                        self.play_library_path(path);
                    }
                }
                Key::M => self.mute(),
                Key::L => self.favorite(),
                _ => {
                    if let Some(index) = [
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
                        Key::Minus,
                        Key::Equals,
                        Key::OpenBracket,
                    ]
                    .iter()
                    .position(|candidate| *candidate == key)
                    {
                        self.set_palette(index);
                    }
                }
            }
        }
    }

    fn set_palette(&mut self, index: usize) {
        self.state.palette = index;
        self.dirty = true;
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
            let favorite = !self.catalog.favorites.contains(&path);
            if self.library_command(LibraryCommand::SetFavorite(path.clone(), favorite)) {
                if favorite {
                    self.catalog.favorites.insert(path);
                    self.notify("ИЗБРАННОЕ · ДОБАВЛЕНО".into());
                } else {
                    self.catalog.favorites.remove(&path);
                    self.notify("ИЗБРАННОЕ · УБРАНО".into());
                }
            }
        }
    }

    fn previous(&mut self) {
        if self.state.position > 3.0 {
            self.seek(0.0);
        } else {
            self.step(-1);
        }
    }

    fn top(&mut self, ui: &mut Ui, p: Palette, width: f32) {
        ui.set_height(TOP - 1.0);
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
                + if dots { 13.0 * (dot + 4.0) + 16.0 } else { 0.0 }
                + if clock { 85.0 } else { 0.0 }
                + if width >= 640.0 { 99.0 } else { 0.0 };
            let search_width = (ui.available_width() - reserved).clamp(80.0, 360.0);
            ui.add_sized(
                vec2(search_width, 27.0),
                egui::TextEdit::singleline(&mut self.layout.search)
                    .id(egui::Id::unique(SEARCH))
                    .font(FontId::monospace(11.0))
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
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (index, palette) in PALETTES.into_iter().enumerate().rev() {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(dot, dot), Sense::click());
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, palette.name)
                        });
                        ui.painter().rect_filled(rect.shrink(1.0), 0, palette.acc);
                        if self.state.palette == index || response.hovered() {
                            border(ui.painter(), rect.expand(1.0), p.hi);
                        }
                        if response.on_hover_text(palette.name).clicked() {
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
                ui.painter().rect_filled(
                    rect,
                    0,
                    p.pan
                        .lerp_to_gamma(p.acc, if response.hovered() { 0.18 } else { 0.1 }),
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
                    0,
                    p.acc,
                );
                ui.painter().text(
                    rect.min + vec2(10.0, 6.0),
                    Align2::LEFT_TOP,
                    "Все треки",
                    FontId::monospace(12.0),
                    p.hi,
                );
                ui.painter().text(
                    rect.min + vec2(10.0, 25.0),
                    Align2::LEFT_TOP,
                    format!(
                        "{} файлов",
                        self.catalog.tracks.len().max(self.state.queue.len())
                    ),
                    label_font(10.0),
                    p.dim,
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, "Все треки")
                });
                if response.clicked() {
                    self.layout.now = false;
                    self.layout.side = false;
                }
                for text in ["Артисты", "Альбомы", "Плейлисты", "Избранное", "Недавние"]
                {
                    nav_label(ui, p, text);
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
    }

    fn import_hint(&mut self) {
        self.layout.settings = true;
        self.layout.output = false;
        self.layout.side = false;
    }

    fn prepare_cover(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(track) = self
            .state
            .queue
            .get(self.state.track)
            .and_then(|path| self.catalog.track(path))
        else {
            self.layout.cover_texture = None;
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

    fn row_path(&self, row: TrackRow) -> &Path {
        match row {
            TrackRow::Catalog(index) => &self.catalog.tracks[index].path,
            TrackRow::Queue(index) => &self.state.queue[index],
        }
    }

    fn filter_tracks(&mut self) {
        if self.layout.filtered_query == self.layout.search
            && self.layout.filtered_count == self.state.queue.len()
            && self.layout.filtered_version == self.catalog_version
        {
            return;
        }
        let query = self.layout.search.to_lowercase();
        self.layout.visible = self
            .catalog
            .search(&query)
            .into_iter()
            .map(TrackRow::Catalog)
            .collect();
        let mut unique = HashSet::new();
        self.layout
            .visible
            .extend(
                self.state
                    .queue
                    .iter()
                    .enumerate()
                    .filter_map(|(index, path)| {
                        if self.catalog.track(path).is_some() || !unique.insert(path) {
                            return None;
                        }
                        let title = track_title(path).to_lowercase();
                        query
                            .split_whitespace()
                            .all(|word| title.contains(word))
                            .then_some(TrackRow::Queue(index))
                    }),
            );
        self.layout.filtered_query.clone_from(&self.layout.search);
        self.layout.filtered_count = self.state.queue.len();
        self.layout.filtered_version = self.catalog_version;
        if let Some(path) = &self.layout.selected
            && !self
                .layout
                .visible
                .iter()
                .any(|&row| self.row_path(row) == path)
        {
            self.layout.selected = None;
        }
    }

    fn library(&mut self, ui: &mut Ui, p: Palette) {
        self.filter_tracks();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 30.0),
            egui::Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(
                    RichText::new("ВСЕ ТРЕКИ")
                        .font(label_font(18.0))
                        .color(p.hi),
                );
                ui.label(
                    RichText::new(self.layout.visible.len().to_string())
                        .font(pixel_font(11.0))
                        .color(p.ac2),
                );
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if labeled_icon(ui, p, Icon::Plus, "МУЗЫКА", false).clicked() {
                        self.import_hint();
                    }
                });
            },
        );
        ui.add_space(12.0);
        panel(p, 0, 0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_height(28.0);
                ui.add_space(10.0);
                label(ui, p, "ЛОКАЛЬНАЯ КОЛЛЕКЦИЯ", 10.0);
                if ui.available_width() > 166.0 {
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);
                        label(ui, p, "двойной клик — играть", 10.0);
                    });
                }
            });
            horizontal_line(ui, ui.cursor().top(), p);
            let (header, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 27.0), Sense::hover());
            columns(ui, p, header, ["№", "НАЗВАНИЕ", "ВРЕМЯ"], true);
            horizontal_line(ui, header.bottom(), p);

            let body_height = (ui.available_height() - 37.0).max(0.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if self.layout.visible.is_empty() {
                    let (rect, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), body_height),
                        Sense::hover(),
                    );
                    let empty = self.state.queue.is_empty() && self.catalog.tracks.is_empty();
                    ui.painter().text(
                        rect.center() - vec2(0.0, 10.0),
                        Align2::CENTER_CENTER,
                        if empty {
                            "ЭФИР ПУСТ — добавь музыку"
                        } else {
                            "ничего не найдено — фильтр строгий"
                        },
                        label_font(if rect.width() < 310.0 { 12.0 } else { 17.0 }),
                        p.hi,
                    );
                    if empty {
                        ui.painter().text(
                            rect.center() + vec2(0.0, 18.0),
                            Align2::CENTER_CENTER,
                            "перетащи файлы",
                            FontId::monospace(11.0),
                            p.dim,
                        );
                    }
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("track-table")
                        .max_height(body_height)
                        .auto_shrink([false, false])
                        .show_rows(ui, 36.0, self.layout.visible.len(), |ui, rows| {
                            for row in rows {
                                let index = self.layout.visible[row];
                                self.track_row(ui, p, index, false);
                            }
                        });
                }
            });
            horizontal_line(ui, ui.cursor().top(), p);
            ui.horizontal(|ui| {
                ui.set_height(30.0);
                ui.add_space(10.0);
                let text = match self.scan_progress {
                    Some((_, 0)) => "СКАНИРУЮ ПАПКИ…".to_owned(),
                    Some((done, total)) => format!("СКАНИРУЮ · {done} / {total}"),
                    None => "ПЕРЕТАЩИ АУДИО ИЛИ ПАПКУ СЮДА".to_owned(),
                };
                label(ui, p, text, 11.0);
            });
        });
    }

    fn track_row(&mut self, ui: &mut Ui, p: Palette, row: TrackRow, queue: bool) {
        let path = self.row_path(row);
        let current = if queue && let TrackRow::Queue(index) = row {
            self.state.track == index
        } else {
            self.state
                .queue
                .get(self.state.track)
                .is_some_and(|active| active == path)
        };
        let selected = !queue && self.layout.selected.as_deref() == Some(path);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
        let meta = self.catalog.track(path);
        let title = meta.map_or_else(|| track_title(path), |track| track.title.as_str().into());
        let missing = meta.is_some_and(|track| track.missing);
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title.as_ref()));
        if selected || response.hovered() || current {
            ui.painter().rect_filled(
                rect,
                0,
                p.pan.lerp_to_gamma(
                    p.acc,
                    if selected || response.hovered() {
                        0.24
                    } else {
                        0.13
                    },
                ),
            );
        }
        if current {
            ui.painter().rect_filled(
                Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
                0,
                p.acc,
            );
        }
        let duration = if current && self.total > 0.0 {
            Some(self.total)
        } else {
            meta.and_then(|track| track.duration)
                .or_else(|| self.layout.track_info.duration(path))
        };
        let duration = duration.map_or_else(|| "—".into(), time_label);
        let number = if current && self.playing {
            String::new()
        } else {
            let index = match row {
                TrackRow::Catalog(index) | TrackRow::Queue(index) => index,
            };
            format!("{:02}", index + 1)
        };
        let duration = if missing { "НЕТ" } else { &duration };
        columns(ui, p, rect, [&number, &title, duration], false);
        if current && self.playing {
            widgets::icon(
                ui.painter(),
                pos2(rect.left() + 17.0, rect.center().y),
                Icon::Play,
                p.ac2,
            );
        }
        let mut x = rect.left() + 2.0;
        while x < rect.right() - 2.0 {
            ui.painter().hline(
                x..=(x + 3.0).min(rect.right()),
                rect.bottom() - 0.5,
                Stroke::new(1.0, p.line),
            );
            x += 6.0;
        }
        if response.clicked() && !queue {
            self.layout.selected = Some(self.row_path(row).to_owned());
        }
        if response.double_clicked() || (queue && response.clicked()) {
            if queue && let TrackRow::Queue(index) = row {
                self.cue(index, 0.0, false);
            } else {
                self.play_library_path(self.row_path(row).to_owned());
            }
        }
    }

    fn queue(&mut self, ui: &mut Ui, p: Palette) {
        let count = self.state.queue.len();
        label(ui, p, format!("ОЧЕРЕДЬ · {count}"), 11.0);
        if count == 0 {
            label(ui, p, "пусто — добавь файлы", 11.0);
        }
        let height = (ui.available_height() - 48.0).max(0.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .id_salt("queue-list")
                .max_height(height)
                .auto_shrink([false, false])
                .show_rows(ui, 36.0, count, |ui, rows| {
                    for index in rows {
                        self.track_row(ui, p, TrackRow::Queue(index), true);
                    }
                });
        });
        horizontal_line(ui, ui.cursor().top() + 2.0, p);
        ui.add_space(7.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(false, |ui| {
                button(ui, p, "ОЧИСТИТЬ", false);
                button(ui, p, "В ПЛЕЙЛИСТ", false);
            });
        });
    }

    fn now_page(&mut self, ui: &mut Ui, p: Palette) {
        egui::ScrollArea::vertical()
            .id_salt("now-scroll")
            .show(ui, |ui| {
                if labeled_icon(ui, p, Icon::Back, "БИБЛИОТЕКА · ESC", false).clicked() {
                    self.layout.now = false;
                }
                ui.add_space(12.0);
                panel(p, 16, 16).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let width = ui.available_width();
                    let track = self.state.queue.get(self.state.track);
                    let title = track.map_or_else(
                        || "Ничего не играет".into(),
                        |path| self.display_title(path).into_owned(),
                    );
                    let metadata = track.and_then(|path| self.catalog.track(path));
                    let glyph = track.map(|_| metadata.map_or(p.glyph, |meta| meta.glyph.as_str()));
                    let image = self
                        .layout
                        .cover_texture
                        .as_ref()
                        .map(|(_, _, texture)| texture.id());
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
                        if button(ui, p, "ФОН-ЭКВАЛАЙЗЕР", background)
                            .on_hover_text("Фоновый эффект появится на стадии 9")
                            .clicked()
                        {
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
                    );
                });
            });
    }
}

fn columns(ui: &Ui, p: Palette, rect: Rect, text: [&str; 3], header: bool) {
    let [number, title, duration] = text;
    let number_column = Rect::from_min_max(
        rect.min + vec2(10.0, 0.0),
        pos2(rect.left() + 37.0, rect.bottom()),
    );
    let duration_column = Rect::from_min_max(
        pos2(rect.right() - 62.0, rect.top()),
        rect.max - vec2(7.0, 0.0),
    );
    let title_column = Rect::from_min_max(
        pos2(number_column.right() + 7.0, rect.top()),
        pos2(duration_column.left() - 8.0, rect.bottom()),
    );
    let body_font = if header {
        label_font(11.0)
    } else {
        FontId::monospace(12.0)
    };
    let number_font = if header || duration == "—" {
        label_font(11.0)
    } else {
        pixel_font(9.0)
    };
    trim(
        ui.painter(),
        number_column,
        number,
        number_font.clone(),
        p.dim,
    );
    trim(
        ui.painter(),
        title_column,
        title,
        body_font,
        if header { p.dim } else { p.fg },
    );
    trim(ui.painter(), duration_column, duration, number_font, p.dim);
}

fn nav_label(ui: &mut Ui, p: Palette, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::hover());
    trim(
        ui.painter(),
        rect.shrink2(vec2(10.0, 0.0)),
        text,
        FontId::monospace(12.0),
        p.dim,
    );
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
                let row_height = if seek_below { 53.0 } else { BAR };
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
                                self.layout
                                    .cover_texture
                                    .as_ref()
                                    .map(|(_, _, texture)| texture.id()),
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
            let period = (title.chars().count() as f32 * 0.45).max(10.0);
            let distance = galley.size().x + 28.0;
            let elapsed = self
                .layout
                .title_since
                .map_or(0.0, |time| time.elapsed().as_secs_f32());
            let offset = ((elapsed % period) / period * distance).floor();
            painter.galley(pos2(left - offset, top), galley.clone(), p.hi);
            painter.galley(pos2(left + distance - offset, top), galley, p.hi);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(40));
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
        if !compact {
            ui.add_enabled_ui(false, |ui| {
                button(ui, p, "SHUF", false).on_hover_text("Перемешивание");
            });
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

    fn settings(&mut self, ctx: &egui::Context, p: Palette, screen: Rect) {
        let mut middle = rect_between(screen, TOP, BAR);
        middle.min.x = (middle.right() - 440.0).max(middle.left());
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
                egui::CollapsingHeader::new("ЗВУК")
                    .id_salt(self.layout.output)
                    .default_open(true)
                    .show(ui, |ui| {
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
                egui::CollapsingHeader::new("БИБЛИОТЕКА")
                    .default_open(true)
                    .show(ui, |ui| self.library_settings(ui, p));
                egui::CollapsingHeader::new("ИНТЕРФЕЙС")
                    .default_open(!self.layout.output)
                    .show(ui, |ui| {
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
                            })
                            .response
                            .on_hover_text("Фоновый эффект появится на стадии 9");
                        self.dirty |= current != self.state.background_spectrum;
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
        if button(ui, p, "+ ПАПКА", false).clicked()
            && let Some(path) = entered_path(&self.layout.folder_input)
            && self.library_command(LibraryCommand::AddFolder(path))
        {
            self.layout.folder_input.clear();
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
                self.library_command(LibraryCommand::ExportPlaylist(
                    path,
                    self.state.queue.clone(),
                ));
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
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -BAR - 22.0))
            .show(ctx, |ui| {
                panel(p, 14, 10).show(ui, |ui| {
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
            .fixed_pos(pos2(screen.left() + 22.0, screen.bottom() - BAR - 18.0));
        toast.show(ctx, |ui| {
            egui::Frame::NONE
                .fill(p.pan)
                .stroke(Stroke::new(1.0, p.acc))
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
