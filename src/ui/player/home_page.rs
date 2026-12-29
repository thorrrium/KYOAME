use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

use eframe::egui::{self, Align, Align2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::{
    Player,
    layout::{
        catalog::{Page, UNKNOWN_ALBUM, UNKNOWN_ARTIST, album, artist, track_count},
        depth_shadow, horizontal_line,
    },
    time_label, viz,
    wave::{self, WaveAnchor},
    widgets::{self, Icon, button, cover, icon_button, label, trim},
};
use crate::{
    persist::{WaveFreshness, WaveMood, WaveSeed},
    ui::theme::{self, Palette, label_font, mono_font, pixel_font},
};

const ALL_SEEDS: [WaveSeed; 4] = [
    WaveSeed::All,
    WaveSeed::Favorites,
    WaveSeed::Added,
    WaveSeed::Discovery,
];
const ALL_MOODS: [WaveMood; 5] = [
    WaveMood::Any,
    WaveMood::Calm,
    WaveMood::Energetic,
    WaveMood::Nocturnal,
    WaveMood::Bright,
];
const ALL_FRESHNESS: [WaveFreshness; 3] = [
    WaveFreshness::Balanced,
    WaveFreshness::Familiar,
    WaveFreshness::Unexplored,
];

#[derive(Clone)]
struct ArtistSummary {
    name: String,
    tracks: usize,
    favorites: usize,
    glyph: String,
}

#[derive(Clone)]
struct AlbumSummary {
    album: String,
    artist: Option<String>,
    year: Option<u32>,
    tracks: usize,
    glyph: String,
}

#[derive(Default)]
pub(super) struct HomeCache {
    key: Option<(u64, usize, Option<PathBuf>, usize)>,
    tracks_count: usize,
    artists_count: usize,
    albums_count: usize,
    favorites_count: usize,
    playlists_count: usize,
    total_duration_secs: f64,
    recent: Vec<PathBuf>,
    added: Vec<PathBuf>,
    top_artists: Vec<ArtistSummary>,
    featured_albums: Vec<AlbumSummary>,
}

enum HomeAction {
    StartWave,
    DislikeCurrent,
    ToggleFocus,
    OpenNow,
    TogglePlay,
    NextTrack,
    OpenPage(Page),
    PlayQueue(Vec<PathBuf>, usize),
    PlayArtist(String),
    PlayAlbum(String, Option<String>),
    PlayPlaylist(i64),
    NewPlaylist,
    PickFolder,
    OpenLibrarySettings,
}

fn home_card_frame(p: Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(p.pan.gamma_multiply(if p.is_light { 0.92 } else { 0.82 }))
        .stroke(Stroke::new(1.0, p.line))
        .inner_margin(egui::Margin::symmetric(16, 14))
}

fn format_total_hours(seconds: f64) -> String {
    let total_minutes = (seconds / 60.0).round() as u64;
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    if hours == 0 {
        format!("{minutes} мин")
    } else if minutes == 0 {
        format!("{hours} ч")
    } else {
        format!("{hours} ч {minutes} мин")
    }
}

fn section_header(ui: &mut Ui, p: Palette, title: &str, link: Option<(&str, Page)>) -> Option<Page> {
    let mut open = None;
    ui.horizontal(|ui| {
        let (bar_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        ui.painter().rect_filled(
            Rect::from_center_size(bar_rect.center(), vec2(12.0, 2.0)),
            0.0,
            p.acc,
        );
        ui.label(RichText::new(title).font(label_font(12.0)).color(p.hi));
        if let Some((link_text, target)) = link {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if small_link_button(ui, p, link_text).clicked() {
                    open = Some(target);
                }
            });
        }
    });
    open
}

fn small_link_button(ui: &mut Ui, p: Palette, text: &str) -> egui::Response {
    let font = label_font(11.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, p.dim);
    let desired = vec2(galley.size().x + 12.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, 0.0, p.pan.lerp_to_gamma(p.acc, 0.16));
    }
    let color = if hovered { p.acc } else { p.dim };
    let text_pos = pos2(rect.left() + 6.0, rect.center().y);
    ui.painter()
        .with_clip_rect(rect)
        .text(text_pos, Align2::LEFT_CENTER, text, label_font(11.0), color);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    response
}

fn primary_wave_button(ui: &mut Ui, p: Palette, text: &str) -> egui::Response {
    let font = label_font(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), p.acc_ink);
    let height = (36.0 * theme::font_scale().clamp(1.0, 1.25)).round();
    let desired = vec2(galley.size().x + 48.0, height);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let fill = if response.is_pointer_button_down_on() {
        p.acc.lerp_to_gamma(p.bg, 0.20)
    } else if response.hovered() {
        p.acc.lerp_to_gamma(p.hi, 0.16)
    } else {
        p.acc
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, fill);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, p.hi.gamma_multiply(0.35)), StrokeKind::Inside);
    widgets::icon(
        painter,
        pos2(rect.left() + 18.0, rect.center().y),
        Icon::Play,
        p.acc_ink,
    );
    painter.with_clip_rect(rect.shrink2(vec2(6.0, 0.0))).text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font,
        p.acc_ink,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    response
}

fn paint_glyph_tile(painter: &egui::Painter, rect: Rect, glyph: &str, p: Palette, active: bool) {
    painter.rect_filled(rect, 0.0, p.bg);
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, if active { p.acc } else { p.line }),
        StrokeKind::Inside,
    );
    let font_size = (rect.height() * 0.48).clamp(13.0, 22.0);
    let ch = glyph.chars().next().unwrap_or('無').to_string();
    painter.with_clip_rect(rect.shrink(1.0)).text(
        rect.center(),
        Align2::CENTER_CENTER,
        ch,
        theme::raw_label_font(font_size),
        if active { p.acc } else { p.fg },
    );
}

fn mini_play_button(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    p: Palette,
    tooltip: &str,
) -> egui::Response {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_text(tooltip);
    let hovered = response.hovered();
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, if hovered { p.acc } else { p.bg });
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, if hovered { p.acc } else { p.line }),
        StrokeKind::Inside,
    );
    widgets::icon(
        painter,
        rect.center(),
        Icon::Play,
        if hovered { p.acc_ink } else { p.fg },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tooltip));
    response
}

impl Player {
    fn refresh_home_cache(&mut self) {
        let key = (
            self.catalog_version,
            self.catalog.favorites.len(),
            self.catalog.recent.first().cloned(),
            self.catalog.playlists.len(),
        );
        if self.layout.home_cache.key.as_ref() == Some(&key) {
            return;
        }

        let recent_set: HashSet<&Path> = self
            .catalog
            .recent
            .iter()
            .map(PathBuf::as_path)
            .collect();
        let added_set: HashSet<&Path> = self
            .catalog
            .added
            .iter()
            .map(PathBuf::as_path)
            .collect();

        struct AlbumAcc {
            artist: Option<String>,
            consistent: bool,
            year: Option<u32>,
            tracks: usize,
            score: usize,
            glyph: String,
        }
        let mut artists_map: BTreeMap<String, (usize, usize, String)> = BTreeMap::new();
        let mut albums_map: BTreeMap<String, AlbumAcc> = BTreeMap::new();
        let mut all_artists: HashSet<&str> = HashSet::new();
        let mut all_albums: HashSet<&str> = HashSet::new();
        let mut total_duration_secs = 0.0;

        for track in &self.catalog.tracks {
            if let Some(duration) = track.duration {
                total_duration_secs += duration;
            }
            let is_fav = self.catalog.favorites.contains(&track.path);
            let is_recent = recent_set.contains(track.path.as_path());
            let is_added = added_set.contains(track.path.as_path());
            let artist_name = artist(track);
            let album_name = album(track);
            all_artists.insert(artist_name);
            all_albums.insert(album_name);

            if !track.missing && artist_name != UNKNOWN_ARTIST {
                let entry = artists_map
                    .entry(artist_name.to_owned())
                    .or_insert_with(|| (0, 0, track.glyph.clone()));
                entry.0 += 1;
                if is_fav {
                    entry.1 += 1;
                }
            }

            if !track.missing && album_name != UNKNOWN_ALBUM {
                let owner = (artist_name != UNKNOWN_ARTIST).then_some(artist_name);
                let entry = albums_map
                    .entry(album_name.to_owned())
                    .or_insert_with(|| AlbumAcc {
                        artist: owner.map(str::to_owned),
                        consistent: true,
                        year: track.year,
                        tracks: 0,
                        score: 0,
                        glyph: track.glyph.clone(),
                    });
                if entry.consistent && entry.artist.as_deref() != owner {
                    entry.artist = None;
                    entry.consistent = false;
                }
                if entry.year.is_none() {
                    entry.year = track.year;
                }
                entry.tracks += 1;
                if is_recent {
                    entry.score += 4;
                }
                if is_added {
                    entry.score += 3;
                }
                if is_fav {
                    entry.score += 2;
                }
            }
        }

        let mut top_artists: Vec<ArtistSummary> = artists_map
            .into_iter()
            .map(|(name, (tracks, favorites, glyph))| ArtistSummary {
                name,
                tracks,
                favorites,
                glyph,
            })
            .collect();
        top_artists.sort_by(|a, b| {
            b.favorites
                .cmp(&a.favorites)
                .then_with(|| b.tracks.cmp(&a.tracks))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        top_artists.truncate(10);

        let mut featured_albums: Vec<(usize, AlbumSummary)> = albums_map
            .into_iter()
            .map(|(album, acc)| {
                (
                    acc.score,
                    AlbumSummary {
                        album,
                        artist: acc.artist,
                        year: acc.year,
                        tracks: acc.tracks,
                        glyph: acc.glyph,
                    },
                )
            })
            .collect();
        featured_albums.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.tracks.cmp(&a.1.tracks))
                .then_with(|| a.1.album.to_lowercase().cmp(&b.1.album.to_lowercase()))
        });
        featured_albums.truncate(10);
        let featured_albums: Vec<AlbumSummary> =
            featured_albums.into_iter().map(|(_, item)| item).collect();

        let recent: Vec<PathBuf> = self
            .catalog
            .recent
            .iter()
            .filter(|path| self.catalog.track(path).is_some_and(|t| !t.missing))
            .take(8)
            .cloned()
            .collect();

        let added: Vec<PathBuf> = self
            .catalog
            .added
            .iter()
            .filter(|path| self.catalog.track(path).is_some_and(|t| !t.missing))
            .take(6)
            .cloned()
            .collect();

        self.layout.home_cache = HomeCache {
            key: Some(key),
            tracks_count: self.catalog.tracks.len(),
            artists_count: all_artists.len(),
            albums_count: all_albums.len(),
            favorites_count: self.catalog.favorites.len(),
            playlists_count: self.catalog.playlists.len(),
            total_duration_secs,
            recent,
            added,
            top_artists,
            featured_albums,
        };
    }

    fn play_artist(&mut self, artist_name: &str) {
        let mut tracks: Vec<_> = self
            .catalog
            .tracks
            .iter()
            .filter(|t| !t.missing && artist(t) == artist_name)
            .collect();
        tracks.sort_by_key(|t| {
            (
                album(t).to_lowercase(),
                t.number.unwrap_or(u32::MAX),
                t.title.to_lowercase(),
            )
        });
        let queue: Vec<PathBuf> = tracks.into_iter().map(|t| t.path.clone()).collect();
        if !queue.is_empty() {
            self.play_catalog_queue(queue, 0);
        }
    }

    fn play_album(&mut self, album_name: &str, owner: Option<&str>) {
        let mut tracks: Vec<_> = self
            .catalog
            .tracks
            .iter()
            .filter(|t| {
                !t.missing
                    && album(t) == album_name
                    && owner.is_none_or(|expected| artist(t) == expected)
            })
            .collect();
        tracks.sort_by_key(|t| (t.number.unwrap_or(u32::MAX), t.title.to_lowercase()));
        let queue: Vec<PathBuf> = tracks.into_iter().map(|t| t.path.clone()).collect();
        if !queue.is_empty() {
            self.play_catalog_queue(queue, 0);
        }
    }

    fn play_playlist_by_id(&mut self, id: i64) {
        let Some(playlist) = self.catalog.playlists.iter().find(|p| p.id == id) else {
            return;
        };
        let queue: Vec<PathBuf> = playlist
            .tracks
            .iter()
            .filter(|path| self.catalog.track(path).is_none_or(|t| !t.missing))
            .cloned()
            .collect();
        if !queue.is_empty() {
            self.play_catalog_queue(queue, 0);
        } else {
            self.notify("В плейлисте нет доступных треков".into());
        }
    }

    pub(super) fn home_page(&mut self, ui: &mut Ui, p: Palette) {
        self.refresh_home_cache();
        let mut action: Option<HomeAction> = None;

        let empty = self.catalog.tracks.is_empty() && self.state.queue.is_empty();
        let current_path = self.state.queue.get(self.state.track).cloned();
        let current_title = current_path
            .as_ref()
            .map(|path| self.display_title(path).into_owned());
        let current_meta = current_path
            .as_ref()
            .and_then(|path| self.catalog.track(path));
        let current_artist = current_meta.and_then(|t| t.artist.clone());
        let current_glyph = current_meta
            .map_or(p.glyph, |t| t.glyph.as_str())
            .to_owned();
        let current_cover = self.current_cover();
        let queue_len = self.state.queue.len();
        let queue_pos = self.state.track + 1;
        let playing = self.playing;
        let position = self.state.position;
        let total = self.total;
        let wave_active = self.wave_session.active;
        let wave_reason = current_path
            .as_deref()
            .map(|p| self.wave_session.reason_for(p))
            .unwrap_or("микс коллекции");
        let acoustic_done = self.catalog.acoustic_done;
        let acoustic_total = self.catalog.acoustic_total;
        let has_graph = !self.enrichment.is_empty();
        let selected_seed = self.state.wave.seed;
        let selected_mood = self.state.wave.mood;
        let selected_freshness = self.state.wave.freshness;
        let has_favorites = self.layout.home_cache.favorites_count > 0;
        let has_added = !self.layout.home_cache.added.is_empty();
        let depth = self.state.appearance.depth;

        egui::ScrollArea::vertical()
            .id_salt("home-page-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let inner_w = (ui.available_width() - 12.0).max(120.0);
                ui.set_max_width(inner_w);
                ui.set_width(inner_w);

                if empty {
                    let frame = home_card_frame(p).shadow(depth_shadow(p, depth, false));
                    let resp = frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            let (bar_rect, _) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::hover());
                            ui.painter().rect_filled(
                                Rect::from_center_size(bar_rect.center(), vec2(18.0, 2.0)),
                                0.0,
                                p.acc,
                            );
                            label(ui, p, "KYŌAME · 響雨 · ДОБРО ПОЖАЛОВАТЬ", 11.0);
                        });
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Коллекция пока пуста")
                                .font(label_font(24.0))
                                .color(p.hi),
                        );
                        ui.add_space(4.0);
                        label(
                            ui,
                            p,
                            "Укажи папку с музыкой или перетащи аудиофайлы прямо в окно.",
                            12.0,
                        );
                        ui.add_space(16.0);
                        ui.horizontal_wrapped(|ui| {
                            if primary_wave_button(ui, p, "ВЫБРАТЬ ПАПКУ С МУЗЫКОЙ").clicked() {
                                action = Some(HomeAction::PickFolder);
                            }
                            if widgets::button_with_height(ui, p, "НАСТРОЙКИ БИБЛИОТЕКИ", false, 36.0)
                                .clicked()
                            {
                                action = Some(HomeAction::OpenLibrarySettings);
                            }
                        });
                        ui.add_space(16.0);
                    });
                    let card_rect = resp.response.rect;
                    ui.painter().rect_filled(
                        Rect::from_min_size(card_rect.min, vec2(3.0, card_rect.height())),
                        0.0,
                        p.acc,
                    );
                    return;
                }

                // 1. Hero stage: Моя волна + Live mini-deck + telemetry strip
                let hero_resp = home_card_frame(p)
                    .shadow(depth_shadow(p, depth, false))
                    .show(ui, |ui| {
                        let card_inner = ui.available_width();
                        ui.set_width(card_inner);
                        let wide = inner_w >= 860.0;
                        let mut draw_wave_column = |ui: &mut Ui, action: &mut Option<HomeAction>| {
                            ui.horizontal(|ui| {
                                let (bar_rect, _) =
                                    ui.allocate_exact_size(vec2(18.0, 14.0), Sense::hover());
                                ui.painter().rect_filled(
                                    Rect::from_center_size(bar_rect.center(), vec2(18.0, 2.0)),
                                    0.0,
                                    p.acc,
                                );
                                ui.label(
                                    RichText::new("KYŌAME · 響雨 · МОЯ ВОЛНА")
                                        .font(label_font(11.0))
                                        .color(p.acc),
                                );
                            });
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Моя волна")
                                    .font(label_font(if wide { 28.0 } else { 22.0 }))
                                    .color(p.hi),
                            );
                            let status_line = match (acoustic_total > 0, acoustic_done < acoustic_total, has_graph) {
                                (true, true, true) => format!(
                                    "Анализ звука: {acoustic_done} / {acoustic_total} · граф артистов подключён"
                                ),
                                (true, true, false) => {
                                    format!("Анализ звука: {acoustic_done} / {acoustic_total}")
                                }
                                (true, false, true) => {
                                    "Анализ звука готов · граф артистов подключён".into()
                                }
                                (true, false, false) => {
                                    "Анализ звука готов · подбор по звучанию и истории".into()
                                }
                                (false, _, _) => "Умный локальный поток по вашей коллекции".into(),
                            };
                            label(ui, p, status_line, 11.0);
                            ui.add_space(10.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                for seed in ALL_SEEDS {
                                    let enabled = match seed {
                                        WaveSeed::Favorites => has_favorites,
                                        WaveSeed::Added => has_added,
                                        _ => true,
                                    };
                                    let selected = selected_seed == seed;
                                    if ui
                                        .add_enabled_ui(enabled, |ui| {
                                            button(ui, p, wave::seed_label(seed), selected)
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        self.state.wave.seed = seed;
                                        self.dirty = true;
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                for mood in ALL_MOODS {
                                    if button(ui, p, wave::mood_label(mood), selected_mood == mood)
                                        .clicked()
                                    {
                                        self.state.wave.mood = mood;
                                        self.dirty = true;
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                for freshness in ALL_FRESHNESS {
                                    if button(
                                        ui,
                                        p,
                                        wave::freshness_label(freshness),
                                        selected_freshness == freshness,
                                    )
                                    .clicked()
                                    {
                                        self.state.wave.freshness = freshness;
                                        self.dirty = true;
                                    }
                                }
                            });
                            ui.add_space(12.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                                let cta = if wave_active {
                                    "ОБНОВИТЬ ВОЛНУ"
                                } else {
                                    "ЗАПУСТИТЬ ВОЛНУ"
                                };
                                if primary_wave_button(ui, p, cta).clicked() {
                                    *action = Some(HomeAction::StartWave);
                                }
                                if ui
                                    .add_enabled_ui(queue_len > 0, |ui| {
                                        widgets::button_with_height(
                                            ui,
                                            p,
                                            "В ФОКУСЕ · F11",
                                            false,
                                            36.0,
                                        )
                                    })
                                    .inner
                                    .clicked()
                                {
                                    *action = Some(HomeAction::ToggleFocus);
                                }
                                if widgets::button_with_height(ui, p, "ВСЕ ТРЕКИ", false, 36.0)
                                    .clicked()
                                {
                                    *action = Some(HomeAction::OpenPage(Page::All));
                                }
                            });
                        };

                        let draw_deck_column = |ui: &mut Ui, action: &mut Option<HomeAction>| {
                            let deck_frame = egui::Frame::NONE
                                .fill(p.lcd_bg)
                                .stroke(Stroke::new(1.0, p.line))
                                .inner_margin(egui::Margin::symmetric(12, 10));
                            let deck_resp = deck_frame.show(ui, |ui| {
                                let w = ui.available_width();
                                ui.set_width(w);
                                if let Some(title) = &current_title {
                                    ui.horizontal(|ui| {
                                        let deck_status = if wave_active {
                                            format!("ВОЛНА · {wave_reason}")
                                        } else if playing {
                                            "СЕЙЧАС В ЭФИРЕ".into()
                                        } else {
                                            "НА ПАУЗЕ".into()
                                        };
                                        ui.label(
                                            RichText::new(deck_status)
                                                .font(label_font(10.0))
                                                .color(if playing || wave_active {
                                                    p.acc
                                                } else {
                                                    p.dim
                                                }),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!("{queue_pos} / {queue_len}"))
                                                        .font(pixel_font(9.0))
                                                        .color(p.dim),
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        if cover(
                                            ui,
                                            p,
                                            68.0,
                                            Some(&current_glyph),
                                            current_cover,
                                            Sense::click(),
                                        )
                                        .on_hover_text("Открыть «Сейчас звучит»")
                                        .clicked()
                                        {
                                            *action = Some(HomeAction::OpenNow);
                                        }
                                        ui.add_space(6.0);
                                        ui.vertical(|ui| {
                                            let tw = ui.available_width().max(40.0);
                                            let (trect, _) = ui.allocate_exact_size(
                                                vec2(tw, 20.0),
                                                Sense::hover(),
                                            );
                                            trim(
                                                ui.painter(),
                                                trect,
                                                title,
                                                mono_font(13.0),
                                                p.hi,
                                            );
                                            if let Some(artist_text) = &current_artist {
                                                let (arect, _) = ui.allocate_exact_size(
                                                    vec2(tw, 16.0),
                                                    Sense::hover(),
                                                );
                                                trim(
                                                    ui.painter(),
                                                    arect,
                                                    artist_text,
                                                    label_font(11.0),
                                                    p.dim,
                                                );
                                            }
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} / {}",
                                                    time_label(position),
                                                    if total > 0.0 {
                                                        time_label(total)
                                                    } else {
                                                        "--:--".into()
                                                    }
                                                ))
                                                .font(pixel_font(9.0))
                                                .color(p.dim),
                                            );
                                        });
                                    });
                                    ui.add_space(8.0);
                                    let mini_w = ui.available_width().max(60.0);
                                    if viz::mini(ui, p, mini_w, &self.spectrum)
                                        .on_hover_text("Открыть «Сейчас звучит»")
                                        .clicked()
                                    {
                                        *action = Some(HomeAction::OpenNow);
                                    }
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        let play_icon = if playing { Icon::Pause } else { Icon::Play };
                                        let play_tip = if playing { "Пауза" } else { "Играть" };
                                        if icon_button(
                                            ui,
                                            p,
                                            play_icon,
                                            play_tip,
                                            vec2(30.0, 24.0),
                                            playing,
                                        )
                                        .clicked()
                                        {
                                            *action = Some(HomeAction::TogglePlay);
                                        }
                                        if icon_button(
                                            ui,
                                            p,
                                            Icon::Next,
                                            "Следующий трек",
                                            vec2(28.0, 24.0),
                                            false,
                                        )
                                        .clicked()
                                        {
                                            *action = Some(HomeAction::NextTrack);
                                        }
                                        if button(ui, p, "МИМО", false)
                                            .on_hover_text("Не нравится · X")
                                            .clicked()
                                        {
                                            *action = Some(HomeAction::DislikeCurrent);
                                        }
                                        if button(ui, p, "СЕЙЧАС", false).clicked() {
                                            *action = Some(HomeAction::OpenNow);
                                        }
                                        if button(ui, p, "ФОКУС", false).clicked() {
                                            *action = Some(HomeAction::ToggleFocus);
                                        }
                                    });
                                } else {
                                    ui.add_space(18.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new("ТИШИНА В ЭФИРЕ")
                                                .font(label_font(12.0))
                                                .color(p.lcd_fg),
                                        );
                                        ui.add_space(4.0);
                                        label(
                                            ui,
                                            p,
                                            format!(
                                                "В коллекции {}",
                                                format_total_hours(
                                                    self.layout.home_cache.total_duration_secs
                                                )
                                            ),
                                            11.0,
                                        );
                                        label(ui, p, "Выбери трек или запусти волну", 11.0);
                                    });
                                    ui.add_space(18.0);
                                }
                            });
                            let drect = deck_resp.response.rect;
                            ui.painter().rect_stroke(
                                drect,
                                0.0,
                                Stroke::new(1.0, p.line),
                                StrokeKind::Inside,
                            );
                        };

                        if wide {
                            let gap = 18.0;
                            let left_w = ((card_inner - gap) * 0.57).floor().max(260.0);
                            let right_w = (card_inner - gap - left_w).max(200.0);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.allocate_ui_with_layout(
                                    vec2(left_w, 0.0),
                                    egui::Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(left_w);
                                        draw_wave_column(ui, &mut action);
                                    },
                                );
                                ui.add_space(gap);
                                ui.allocate_ui_with_layout(
                                    vec2(right_w, 0.0),
                                    egui::Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(right_w);
                                        draw_deck_column(ui, &mut action);
                                    },
                                );
                            });
                        } else {
                            draw_wave_column(ui, &mut action);
                            ui.add_space(12.0);
                            draw_deck_column(ui, &mut action);
                        }

                        // Telemetry strip
                        ui.add_space(12.0);
                        horizontal_line(ui, ui.cursor().top(), p);
                        ui.add_space(8.0);
                        let cache = &self.layout.home_cache;
                        let metrics = [
                            ("ТРЕКИ", cache.tracks_count.to_string(), Some(Page::All)),
                            ("АРТИСТЫ", cache.artists_count.to_string(), Some(Page::Artists)),
                            ("АЛЬБОМЫ", cache.albums_count.to_string(), Some(Page::Albums)),
                            (
                                "ИЗБРАННОЕ",
                                cache.favorites_count.to_string(),
                                Some(Page::Favorites),
                            ),
                            (
                                "ПЛЕЙЛИСТЫ",
                                cache.playlists_count.to_string(),
                                Some(Page::Playlists),
                            ),
                            (
                                "ДЛИТЕЛЬНОСТЬ",
                                format_total_hours(cache.total_duration_secs),
                                None,
                            ),
                        ];
                        if card_inner >= 620.0 {
                            let gap = 8.0;
                            let col_w = ((card_inner - gap * 5.0) / 6.0).floor().max(70.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for (idx, (caption, value, target)) in
                                    metrics.iter().enumerate()
                                {
                                    let w = if idx == 5 {
                                        (card_inner - (col_w + gap) * 5.0).max(col_w)
                                    } else {
                                        col_w
                                    };
                                    let (rect, resp) = ui.allocate_exact_size(
                                        vec2(w, 40.0),
                                        if target.is_some() {
                                            Sense::click()
                                        } else {
                                            Sense::hover()
                                        },
                                    );
                                    let hovered = target.is_some() && resp.hovered();
                                    let painter = ui.painter();
                                    if hovered {
                                        painter.rect_filled(
                                            rect,
                                            0.0,
                                            p.bg.lerp_to_gamma(p.acc, 0.14),
                                        );
                                    }
                                    let clipped = painter.with_clip_rect(rect.shrink2(vec2(6.0, 0.0)));
                                    clipped.text(
                                        pos2(rect.left() + 6.0, rect.top() + 5.0),
                                        Align2::LEFT_TOP,
                                        *caption,
                                        label_font(10.0),
                                        if hovered { p.acc } else { p.dim },
                                    );
                                    clipped.text(
                                        pos2(rect.left() + 6.0, rect.bottom() - 5.0),
                                        Align2::LEFT_BOTTOM,
                                        value.as_str(),
                                        mono_font(13.0),
                                        p.hi,
                                    );
                                    if let Some(page) = target {
                                        resp.widget_info(|| {
                                            egui::WidgetInfo::labeled(
                                                egui::Role::Button,
                                                true,
                                                *caption,
                                            )
                                        });
                                        if resp.clicked() {
                                            action = Some(HomeAction::OpenPage(page.clone()));
                                        }
                                    }
                                }
                            });
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(14.0, 6.0);
                                for (caption, value, target) in metrics {
                                    let text = format!("{caption}: {value}");
                                    if let Some(page) = target {
                                        if small_link_button(ui, p, &text).clicked() {
                                            action = Some(HomeAction::OpenPage(page));
                                        }
                                    } else {
                                        label(ui, p, text, 11.0);
                                    }
                                }
                            });
                        }
                    });
                let hero_rect = hero_resp.response.rect;
                ui.painter().rect_filled(
                    Rect::from_min_size(hero_rect.min, vec2(3.0, hero_rect.height())),
                    0.0,
                    p.acc,
                );

                // 2. Recently played
                if !self.layout.home_cache.recent.is_empty() {
                    ui.add_space(16.0);
                    if let Some(page) = section_header(
                        ui,
                        p,
                        "НЕДАВНО СЛУШАЛИ",
                        Some(("ВСЕ НЕДАВНИЕ", Page::Recent(false))),
                    ) {
                        action = Some(HomeAction::OpenPage(page));
                    }
                    ui.add_space(6.0);
                    let cols = if inner_w >= 1360.0 {
                        4
                    } else if inner_w >= 960.0 {
                        3
                    } else if inner_w >= 600.0 {
                        2
                    } else {
                        1
                    };
                    let gap = 8.0;
                    let card_w =
                        ((inner_w - gap * (cols - 1) as f32) / cols as f32).floor().max(120.0);
                    let show_count = self.layout.home_cache.recent.len().min(cols * 2);
                    let recent_queue: Vec<PathBuf> =
                        self.layout.home_cache.recent[..show_count].to_vec();
                    let row_h = (54.0 * theme::font_scale().clamp(1.0, 1.25)).round();
                    let mut idx = 0;
                    while idx < show_count {
                        let end = (idx + cols).min(show_count);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for (offset, path) in recent_queue[idx..end].iter().enumerate() {
                                let track_idx = idx + offset;
                                let is_active = current_path.as_ref() == Some(path);
                                let meta = self.catalog.track(path);
                                let title = self.display_title(path);
                                let sub = meta.map_or(UNKNOWN_ARTIST, artist);
                                let glyph = meta.map_or(p.glyph, |t| t.glyph.as_str());
                                let dur = meta.and_then(|t| t.duration);

                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(card_w, row_h), Sense::click());
                                let painter = ui.painter();
                                let bg = if is_active {
                                    p.pan.lerp_to_gamma(p.acc, 0.22)
                                } else if resp.hovered() {
                                    p.pan.lerp_to_gamma(p.acc, 0.14)
                                } else {
                                    p.pan.gamma_multiply(if p.is_light { 0.92 } else { 0.80 })
                                };
                                painter.rect_filled(rect, 0.0, bg);
                                painter.rect_stroke(
                                    rect,
                                    0.0,
                                    Stroke::new(1.0, if is_active { p.acc } else { p.line }),
                                    StrokeKind::Inside,
                                );
                                if is_active {
                                    painter.rect_filled(
                                        Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
                                        0.0,
                                        p.acc,
                                    );
                                }
                                let tile_side = (row_h - 14.0).clamp(32.0, 44.0);
                                let tile_rect = Rect::from_min_size(
                                    pos2(rect.left() + 8.0, rect.center().y - tile_side * 0.5),
                                    vec2(tile_side, tile_side),
                                );
                                paint_glyph_tile(painter, tile_rect, glyph, p, is_active);

                                let dur_w = if dur.is_some() { 44.0 } else { 0.0 };
                                let text_left = tile_rect.right() + 10.0;
                                let text_right = (rect.right() - 8.0 - dur_w).max(text_left + 10.0);
                                let title_rect = Rect::from_min_max(
                                    pos2(text_left, rect.top() + 8.0),
                                    pos2(text_right, rect.center().y + 1.0),
                                );
                                let sub_rect = Rect::from_min_max(
                                    pos2(text_left, rect.center().y + 1.0),
                                    pos2(text_right, rect.bottom() - 7.0),
                                );
                                trim(painter, title_rect, title.as_ref(), mono_font(12.0), p.hi);
                                trim(painter, sub_rect, sub, label_font(10.0), p.dim);
                                if let Some(secs) = dur {
                                    painter.with_clip_rect(rect).text(
                                        pos2(rect.right() - 8.0, rect.center().y),
                                        Align2::RIGHT_CENTER,
                                        time_label(secs),
                                        pixel_font(9.0),
                                        p.dim,
                                    );
                                }
                                resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Button,
                                        true,
                                        title.as_ref(),
                                    )
                                });
                                if resp.clicked() {
                                    action = Some(HomeAction::PlayQueue(
                                        recent_queue.clone(),
                                        track_idx,
                                    ));
                                }
                            }
                        });
                        ui.add_space(gap);
                        idx = end;
                    }
                }

                // 3. Top artists
                if !self.layout.home_cache.top_artists.is_empty() {
                    ui.add_space(10.0);
                    if let Some(page) = section_header(
                        ui,
                        p,
                        "АРТИСТЫ",
                        Some(("ВСЕ АРТИСТЫ", Page::Artists)),
                    ) {
                        action = Some(HomeAction::OpenPage(page));
                    }
                    ui.add_space(6.0);
                    let cols = if inner_w >= 1450.0 {
                        5
                    } else if inner_w >= 1100.0 {
                        4
                    } else if inner_w >= 780.0 {
                        3
                    } else if inner_w >= 480.0 {
                        2
                    } else {
                        1
                    };
                    let gap = 8.0;
                    let card_w =
                        ((inner_w - gap * (cols - 1) as f32) / cols as f32).floor().max(120.0);
                    let artists = self.layout.home_cache.top_artists.clone();
                    let show_count = artists.len().min(cols * 2);
                    let row_h = (58.0 * theme::font_scale().clamp(1.0, 1.25)).round();
                    let mut idx = 0;
                    while idx < show_count {
                        let end = (idx + cols).min(show_count);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for (offset, item) in artists[idx..end].iter().enumerate() {
                                let card_idx = idx + offset;
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(card_w, row_h), Sense::click());
                                let play_rect = Rect::from_min_size(
                                    pos2(rect.right() - 36.0, rect.center().y - 14.0),
                                    vec2(28.0, 28.0),
                                );
                                let play_resp = mini_play_button(
                                    ui,
                                    play_rect,
                                    ui.scope_id().with(("home-artist-play", card_idx)),
                                    p,
                                    "Играть артиста",
                                );
                                let painter = ui.painter();
                                let hovered = resp.hovered() && !play_resp.hovered();
                                painter.rect_filled(
                                    rect,
                                    0.0,
                                    if hovered {
                                        p.pan.lerp_to_gamma(p.acc, 0.14)
                                    } else {
                                        p.pan.gamma_multiply(if p.is_light { 0.92 } else { 0.80 })
                                    },
                                );
                                painter.rect_stroke(
                                    rect,
                                    0.0,
                                    Stroke::new(1.0, if hovered { p.acc } else { p.line }),
                                    StrokeKind::Inside,
                                );
                                // Re-paint play button on top of card background
                                let p_hover = play_resp.hovered();
                                painter.rect_filled(
                                    play_rect,
                                    0.0,
                                    if p_hover { p.acc } else { p.bg },
                                );
                                painter.rect_stroke(
                                    play_rect,
                                    0.0,
                                    Stroke::new(1.0, if p_hover { p.acc } else { p.line }),
                                    StrokeKind::Inside,
                                );
                                widgets::icon(
                                    painter,
                                    play_rect.center(),
                                    Icon::Play,
                                    if p_hover { p.acc_ink } else { p.fg },
                                );

                                let tile_side = (row_h - 18.0).clamp(32.0, 42.0);
                                let tile_rect = Rect::from_min_size(
                                    pos2(rect.left() + 9.0, rect.center().y - tile_side * 0.5),
                                    vec2(tile_side, tile_side),
                                );
                                paint_glyph_tile(painter, tile_rect, &item.glyph, p, false);

                                let text_left = tile_rect.right() + 9.0;
                                let text_right = (play_rect.left() - 6.0).max(text_left + 10.0);
                                trim(
                                    painter,
                                    Rect::from_min_max(
                                        pos2(text_left, rect.top() + 9.0),
                                        pos2(text_right, rect.center().y + 1.0),
                                    ),
                                    &item.name,
                                    mono_font(12.0),
                                    p.hi,
                                );
                                let stats = if item.favorites > 0 {
                                    format!(
                                        "{} · {} избр.",
                                        track_count(item.tracks),
                                        item.favorites
                                    )
                                } else {
                                    track_count(item.tracks)
                                };
                                trim(
                                    painter,
                                    Rect::from_min_max(
                                        pos2(text_left, rect.center().y + 2.0),
                                        pos2(text_right, rect.bottom() - 8.0),
                                    ),
                                    &stats,
                                    label_font(10.0),
                                    p.dim,
                                );
                                resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Button,
                                        true,
                                        &item.name,
                                    )
                                });
                                if play_resp.clicked() {
                                    action = Some(HomeAction::PlayArtist(item.name.clone()));
                                } else if resp.clicked() {
                                    action = Some(HomeAction::OpenPage(Page::Artist(
                                        item.name.clone(),
                                    )));
                                }
                            }
                        });
                        ui.add_space(gap);
                        idx = end;
                    }
                }

                // 4. Featured albums
                if !self.layout.home_cache.featured_albums.is_empty() {
                    ui.add_space(10.0);
                    if let Some(page) = section_header(
                        ui,
                        p,
                        "АЛЬБОМЫ",
                        Some(("ВСЕ АЛЬБОМЫ", Page::Albums)),
                    ) {
                        action = Some(HomeAction::OpenPage(page));
                    }
                    ui.add_space(6.0);
                    let cols = if inner_w >= 1450.0 {
                        5
                    } else if inner_w >= 1100.0 {
                        4
                    } else if inner_w >= 780.0 {
                        3
                    } else if inner_w >= 480.0 {
                        2
                    } else {
                        1
                    };
                    let gap = 8.0;
                    let card_w =
                        ((inner_w - gap * (cols - 1) as f32) / cols as f32).floor().max(120.0);
                    let albums = self.layout.home_cache.featured_albums.clone();
                    let show_count = albums.len().min(cols * 2);
                    let row_h = (64.0 * theme::font_scale().clamp(1.0, 1.25)).round();
                    let mut idx = 0;
                    while idx < show_count {
                        let end = (idx + cols).min(show_count);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for (offset, item) in albums[idx..end].iter().enumerate() {
                                let card_idx = idx + offset;
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(card_w, row_h), Sense::click());
                                let play_rect = Rect::from_min_size(
                                    pos2(rect.right() - 36.0, rect.center().y - 14.0),
                                    vec2(28.0, 28.0),
                                );
                                let play_resp = mini_play_button(
                                    ui,
                                    play_rect,
                                    ui.scope_id().with(("home-album-play", card_idx)),
                                    p,
                                    "Играть альбом",
                                );
                                let painter = ui.painter();
                                let hovered = resp.hovered() && !play_resp.hovered();
                                painter.rect_filled(
                                    rect,
                                    0.0,
                                    if hovered {
                                        p.pan.lerp_to_gamma(p.acc, 0.14)
                                    } else {
                                        p.pan.gamma_multiply(if p.is_light { 0.92 } else { 0.80 })
                                    },
                                );
                                painter.rect_stroke(
                                    rect,
                                    0.0,
                                    Stroke::new(1.0, if hovered { p.acc } else { p.line }),
                                    StrokeKind::Inside,
                                );
                                let p_hover = play_resp.hovered();
                                painter.rect_filled(
                                    play_rect,
                                    0.0,
                                    if p_hover { p.acc } else { p.bg },
                                );
                                painter.rect_stroke(
                                    play_rect,
                                    0.0,
                                    Stroke::new(1.0, if p_hover { p.acc } else { p.line }),
                                    StrokeKind::Inside,
                                );
                                widgets::icon(
                                    painter,
                                    play_rect.center(),
                                    Icon::Play,
                                    if p_hover { p.acc_ink } else { p.fg },
                                );

                                let tile_side = (row_h - 18.0).clamp(36.0, 46.0);
                                let tile_rect = Rect::from_min_size(
                                    pos2(rect.left() + 9.0, rect.center().y - tile_side * 0.5),
                                    vec2(tile_side, tile_side),
                                );
                                paint_glyph_tile(painter, tile_rect, &item.glyph, p, false);

                                let text_left = tile_rect.right() + 9.0;
                                let text_right = (play_rect.left() - 6.0).max(text_left + 10.0);
                                trim(
                                    painter,
                                    Rect::from_min_max(
                                        pos2(text_left, rect.top() + 8.0),
                                        pos2(text_right, rect.top() + 26.0),
                                    ),
                                    &item.album,
                                    mono_font(12.0),
                                    p.hi,
                                );
                                let owner_year = match (&item.artist, item.year) {
                                    (Some(a), Some(y)) => format!("{a} · {y}"),
                                    (Some(a), None) => a.clone(),
                                    (None, Some(y)) => format!("{y}"),
                                    (None, None) => "Сборник".into(),
                                };
                                trim(
                                    painter,
                                    Rect::from_min_max(
                                        pos2(text_left, rect.top() + 27.0),
                                        pos2(text_right, rect.top() + 43.0),
                                    ),
                                    &owner_year,
                                    label_font(10.0),
                                    p.dim,
                                );
                                trim(
                                    painter,
                                    Rect::from_min_max(
                                        pos2(text_left, rect.bottom() - 18.0),
                                        pos2(text_right, rect.bottom() - 5.0),
                                    ),
                                    &track_count(item.tracks),
                                    pixel_font(9.0),
                                    p.dim,
                                );
                                resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Button,
                                        true,
                                        &item.album,
                                    )
                                });
                                if play_resp.clicked() {
                                    action = Some(HomeAction::PlayAlbum(
                                        item.album.clone(),
                                        item.artist.clone(),
                                    ));
                                } else if resp.clicked() {
                                    action = Some(HomeAction::OpenPage(Page::Album(
                                        item.album.clone(),
                                        item.artist.clone(),
                                    )));
                                }
                            }
                        });
                        ui.add_space(gap);
                        idx = end;
                    }
                }

                // 5. Playlists + Recently Added
                ui.add_space(10.0);
                let draw_playlists = |ui: &mut Ui, action: &mut Option<HomeAction>| {
                    home_card_frame(p).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (bar_rect, _) =
                                ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            ui.painter().rect_filled(
                                Rect::from_center_size(bar_rect.center(), vec2(12.0, 2.0)),
                                0.0,
                                p.acc,
                            );
                            ui.label(
                                RichText::new("ПЛЕЙЛИСТЫ")
                                    .font(label_font(12.0))
                                    .color(p.hi),
                            );
                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                if small_link_button(ui, p, "ВСЕ").clicked() {
                                    *action = Some(HomeAction::OpenPage(Page::Playlists));
                                }
                                if button(ui, p, "+ НОВЫЙ", false).clicked() {
                                    *action = Some(HomeAction::NewPlaylist);
                                }
                            });
                        });
                        ui.add_space(6.0);
                        horizontal_line(ui, ui.cursor().top(), p);
                        ui.add_space(6.0);
                        if self.catalog.playlists.is_empty() {
                            ui.add_space(8.0);
                            label(ui, p, "Плейлистов пока нет", 11.0);
                            ui.add_space(6.0);
                            if button(ui, p, "СОЗДАТЬ ПЛЕЙЛИСТ", false).clicked() {
                                *action = Some(HomeAction::NewPlaylist);
                            }
                            ui.add_space(8.0);
                        } else {
                            let row_h = (36.0 * theme::font_scale().clamp(1.0, 1.25)).round();
                            for playlist in self.catalog.playlists.iter().take(6) {
                                let (rect, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), row_h),
                                    Sense::click(),
                                );
                                let play_rect = Rect::from_min_size(
                                    pos2(rect.right() - 30.0, rect.center().y - 12.0),
                                    vec2(24.0, 24.0),
                                );
                                let play_resp = mini_play_button(
                                    ui,
                                    play_rect,
                                    ui.scope_id().with(("home-playlist-play", playlist.id)),
                                    p,
                                    "Играть плейлист",
                                );
                                let painter = ui.painter();
                                let hovered = resp.hovered() && !play_resp.hovered();
                                if hovered {
                                    painter.rect_filled(
                                        rect,
                                        0.0,
                                        p.bg.lerp_to_gamma(p.acc, 0.14),
                                    );
                                }
                                let p_hover = play_resp.hovered();
                                painter.rect_filled(
                                    play_rect,
                                    0.0,
                                    if p_hover { p.acc } else { p.bg },
                                );
                                painter.rect_stroke(
                                    play_rect,
                                    0.0,
                                    Stroke::new(1.0, if p_hover { p.acc } else { p.line }),
                                    StrokeKind::Inside,
                                );
                                widgets::icon(
                                    painter,
                                    play_rect.center(),
                                    Icon::Play,
                                    if p_hover { p.acc_ink } else { p.fg },
                                );
                                let count_text = track_count(playlist.tracks.len());
                                let name_right = (play_rect.left() - 90.0).max(rect.left() + 40.0);
                                trim(
                                    painter,
                                    Rect::from_min_max(
                                        pos2(rect.left() + 6.0, rect.top()),
                                        pos2(name_right, rect.bottom()),
                                    ),
                                    &playlist.name,
                                    mono_font(12.0),
                                    if hovered { p.hi } else { p.fg },
                                );
                                painter.with_clip_rect(rect).text(
                                    pos2(play_rect.left() - 8.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    count_text,
                                    label_font(10.0),
                                    p.dim,
                                );
                                horizontal_line(ui, rect.bottom(), p);
                                resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Button,
                                        true,
                                        &playlist.name,
                                    )
                                });
                                if play_resp.clicked() {
                                    *action = Some(HomeAction::PlayPlaylist(playlist.id));
                                } else if resp.clicked() {
                                    *action =
                                        Some(HomeAction::OpenPage(Page::Playlist(playlist.id)));
                                }
                            }
                        }
                    });
                };

                let draw_added = |ui: &mut Ui, action: &mut Option<HomeAction>| {
                    home_card_frame(p).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(page) = section_header(
                            ui,
                            p,
                            "НОВОЕ В БИБЛИОТЕКЕ",
                            Some(("ВСЕ", Page::Recent(true))),
                        ) {
                            *action = Some(HomeAction::OpenPage(page));
                        }
                        ui.add_space(6.0);
                        horizontal_line(ui, ui.cursor().top(), p);
                        ui.add_space(6.0);
                        if self.layout.home_cache.added.is_empty() {
                            ui.add_space(8.0);
                            label(ui, p, "Пока нет недавно добавленных треков", 11.0);
                            ui.add_space(8.0);
                        } else {
                            let added_queue = self.layout.home_cache.added.clone();
                            let row_h = (36.0 * theme::font_scale().clamp(1.0, 1.25)).round();
                            for (idx, path) in added_queue.iter().enumerate() {
                                let meta = self.catalog.track(path);
                                let title = self.display_title(path);
                                let sub = meta.map_or(UNKNOWN_ARTIST, artist);
                                let dur = meta.and_then(|t| t.duration);
                                let (rect, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), row_h),
                                    Sense::click(),
                                );
                                let is_active = current_path.as_ref() == Some(path);
                                let painter = ui.painter();
                                if is_active || resp.hovered() {
                                    painter.rect_filled(
                                        rect,
                                        0.0,
                                        p.bg.lerp_to_gamma(p.acc, if is_active { 0.22 } else { 0.14 }),
                                    );
                                }
                                let dur_w = if dur.is_some() { 48.0 } else { 6.0 };
                                let available = (rect.right() - rect.left() - dur_w - 14.0).max(40.0);
                                let title_w = (available * 0.62).floor();
                                trim(
                                    painter,
                                    Rect::from_min_max(
                                        pos2(rect.left() + 6.0, rect.top()),
                                        pos2(rect.left() + 6.0 + title_w, rect.bottom()),
                                    ),
                                    title.as_ref(),
                                    mono_font(12.0),
                                    if is_active { p.acc } else { p.hi },
                                );
                                trim(
                                    painter,
                                    Rect::from_min_max(
                                        pos2(rect.left() + 12.0 + title_w, rect.top()),
                                        pos2(rect.right() - dur_w, rect.bottom()),
                                    ),
                                    sub,
                                    label_font(10.0),
                                    p.dim,
                                );
                                if let Some(secs) = dur {
                                    painter.with_clip_rect(rect).text(
                                        pos2(rect.right() - 6.0, rect.center().y),
                                        Align2::RIGHT_CENTER,
                                        time_label(secs),
                                        pixel_font(9.0),
                                        p.dim,
                                    );
                                }
                                horizontal_line(ui, rect.bottom(), p);
                                resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Button,
                                        true,
                                        title.as_ref(),
                                    )
                                });
                                if resp.clicked() {
                                    *action = Some(HomeAction::PlayQueue(added_queue.clone(), idx));
                                }
                            }
                        }
                    });
                };

                if inner_w >= 980.0 {
                    let gap = 12.0;
                    let col_w = ((inner_w - gap) * 0.5).floor().max(260.0);
                    let right_w = (inner_w - gap - col_w).max(260.0);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.allocate_ui_with_layout(
                            vec2(col_w, 0.0),
                            egui::Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(col_w);
                                draw_playlists(ui, &mut action);
                            },
                        );
                        ui.add_space(gap);
                        ui.allocate_ui_with_layout(
                            vec2(right_w, 0.0),
                            egui::Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(right_w);
                                draw_added(ui, &mut action);
                            },
                        );
                    });
                } else {
                    draw_playlists(ui, &mut action);
                    ui.add_space(12.0);
                    draw_added(ui, &mut action);
                }

                ui.add_space(16.0);
            });

        if let Some(action) = action {
            match action {
                HomeAction::StartWave => self.start_wave(WaveAnchor::None),
                HomeAction::DislikeCurrent => self.dislike_current(),
                HomeAction::ToggleFocus => self.toggle_focus(),
                HomeAction::OpenNow => {
                    self.layout.settings = false;
                    self.layout.now = true;
                }
                HomeAction::TogglePlay => self.set_playing(!self.playing),
                HomeAction::NextTrack => self.step(1),
                HomeAction::OpenPage(page) => self.open_catalog(page),
                HomeAction::PlayQueue(queue, idx) => self.play_catalog_queue(queue, idx),
                HomeAction::PlayArtist(name) => self.play_artist(&name),
                HomeAction::PlayAlbum(album_name, owner) => {
                    self.play_album(&album_name, owner.as_deref())
                }
                HomeAction::PlayPlaylist(id) => self.play_playlist_by_id(id),
                HomeAction::NewPlaylist => self.open_new_playlist_dialog(),
                HomeAction::PickFolder => self.pick_folder(),
                HomeAction::OpenLibrarySettings => self.import_hint(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Playlist, Snapshot, Track};
    use crate::persist::PlayerState;
    use crate::ui::theme::PALETTES;

    fn sample_player() -> Player {
        let mut player = Player::with_state(PlayerState::default());
        let tracks = vec![
            Track {
                path: "a.flac".into(),
                title: "Signal Dawn".into(),
                artist: Some("Alpha".into()),
                album: Some("First Light".into()),
                year: Some(2024),
                number: Some(1),
                duration: Some(200.0),
                glyph: "響".into(),
                ..Track::default()
            },
            Track {
                path: "b.opus".into(),
                title: "Rain Pulse".into(),
                artist: Some("Alpha".into()),
                album: Some("First Light".into()),
                year: Some(2024),
                number: Some(2),
                duration: Some(180.0),
                glyph: "雨".into(),
                ..Track::default()
            },
            Track {
                path: "c.mp3".into(),
                title: "Night Corridor".into(),
                artist: Some("Beta".into()),
                album: Some("Paper City".into()),
                year: Some(2023),
                number: Some(1),
                duration: Some(240.0),
                glyph: "狂".into(),
                ..Track::default()
            },
        ];
        let favorites = ["a.flac".into()].into_iter().collect();
        let mut snapshot = Snapshot::new(tracks, Vec::new(), favorites, Default::default());
        snapshot.recent = vec!["a.flac".into(), "b.opus".into()];
        snapshot.added = vec!["c.mp3".into(), "b.opus".into()];
        snapshot.playlists = vec![Playlist {
            id: 1,
            name: "Ночной эфир".into(),
            tracks: vec!["a.flac".into(), "c.mp3".into()],
        }];
        player.catalog = snapshot;
        player.catalog_version = 1;
        player.state.queue = vec!["a.flac".into(), "b.opus".into()];
        player.state.track = 0;
        player.total = 200.0;
        player
    }

    #[test]
    fn wave_starts_from_home_and_respects_selected_seed() {
        let mut player = sample_player();
        player.state.wave.seed = WaveSeed::Discovery;
        player.start_wave(WaveAnchor::None);
        assert!(player.wave_session.active);
        assert!(!player.state.shuffle);
        assert_eq!(player.state.queue, vec![PathBuf::from("c.mp3")]);
        assert_eq!(player.state.track, 0);
    }

    #[test]
    fn home_page_renders_empty_and_populated_across_themes_and_sizes() {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts());

        // Empty library across dark and light themes
        let mut empty_player = Player::with_state(PlayerState::default());
        for palette_idx in [0, 1] {
            let p = PALETTES[palette_idx];
            theme::apply(&ctx, p, 100);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1440.0, 900.0))),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        empty_player.home_page(ui, p);
                    });
                },
            );
            output.textures_delta.clear();
        }

        // Populated library across 2K wide and narrow windows, dark and light themes
        let mut player = sample_player();
        for (size, palette_idx) in [
            (vec2(2560.0, 1440.0), 0),
            (vec2(2560.0, 1440.0), 1),
            (vec2(800.0, 600.0), 0),
            (vec2(800.0, 600.0), 1),
        ] {
            let p = PALETTES[palette_idx];
            theme::apply(&ctx, p, 100);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        player.home_page(ui, p);
                    });
                },
            );
            output.textures_delta.clear();
        }
    }
}
