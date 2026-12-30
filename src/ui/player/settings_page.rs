use eframe::egui::{self, Align, Align2, RichText, Sense, Stroke, Ui, vec2};

use crate::{
    library::{Command as LibraryCommand, is_playlist},
    persist::{BackgroundSpectrum, DepthLevel, FontChoice, LibraryRain, Panels},
    ui::theme::{self, PALETTES, Palette, label_font, mono_font, pixel_font},
};

use super::{
    Player,
    layout::{entered_path, horizontal_line},
    optics_settings::font_choice,
    widgets::{border, button, label, paint_chamfered_row, segmented, toggle_switch},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum SettingsTab {
    #[default]
    Appearance,
    Effects,
    Audio,
    Library,
    System,
}

impl SettingsTab {
    pub(super) const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Effects,
        Self::Audio,
        Self::Library,
        Self::System,
    ];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Темы и вид",
            Self::Effects => "Фон и эффекты",
            Self::Audio => "Звук и спектр",
            Self::Library => "Библиотека",
            Self::System => "Система",
        }
    }

    pub(super) fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "20 тем · шрифт · вид",
            Self::Effects => "фоны · шум · обложки",
            Self::Audio => "вывод · EQ · спектр",
            Self::Library => "папки · скан · M3U",
            Self::System => "клавиши · о плеере",
        }
    }
}

pub(super) fn settings_card(
    ui: &mut Ui,
    p: Palette,
    title: &str,
    reset: Option<&mut bool>,
    contents: impl FnOnce(&mut Ui),
) {
    let fill = p.pan.gamma_multiply(if p.is_light { 0.86 } else { 0.74 });
    egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0, p.line))
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).font(label_font(13.0)).color(p.hi));
                if let Some(flag) = reset {
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, p, "По умолчанию", false).clicked() {
                            *flag = true;
                        }
                    });
                }
            });
            ui.add_space(6.0);
            horizontal_line(ui, ui.cursor().top(), p);
            ui.add_space(8.0);
            ui.spacing_mut().slider_width = 220.0;
            contents(ui);
        });
    ui.add_space(10.0);
}

impl Player {
    pub(super) fn settings_page(&mut self, ui: &mut Ui, p: Palette) {
        let tab = self.layout.settings_tab;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("НАСТРОЙКИ")
                        .font(label_font(18.0))
                        .color(p.hi),
                );
                label(
                    ui,
                    p,
                    format!("KYŌAME · ARISETSU · {}", tab.subtitle()),
                    11.0,
                );
            });
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if button(ui, p, "Закрыть · Esc", false)
                    .on_hover_text("Вернуться к плееру")
                    .clicked()
                {
                    self.layout.settings = false;
                }
                egui::Frame::NONE
                    .fill(p.bg.gamma_multiply(0.85))
                    .stroke(Stroke::new(1.0, p.line))
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{} {} · {}", p.glyph, p.family, p.variant))
                                .font(label_font(11.0))
                                .color(p.acc),
                        );
                    });
            });
        });
        ui.add_space(8.0);
        horizontal_line(ui, ui.cursor().top(), p);
        ui.add_space(10.0);

        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        if avail_w >= 680.0 {
            let rail_w = (224.0 * theme::font_scale().clamp(1.0, 1.25)).round();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.allocate_ui_with_layout(
                    vec2(rail_w, avail_h),
                    egui::Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(rail_w);
                        for candidate in SettingsTab::ALL {
                            if settings_nav_item(ui, p, candidate, tab == candidate) {
                                self.layout.settings_tab = candidate;
                            }
                            ui.add_space(4.0);
                        }
                    },
                );
                let (sep, _) = ui.allocate_exact_size(vec2(14.0, avail_h), Sense::hover());
                ui.painter()
                    .vline(sep.center().x, sep.y_range(), Stroke::new(1.0, p.line));
                let content_w = (avail_w - rail_w - 14.0).max(120.0);
                ui.allocate_ui_with_layout(
                    vec2(content_w, avail_h),
                    egui::Layout::top_down(Align::Min),
                    |ui| {
                        self.settings_tab_scroll(ui, p, content_w);
                    },
                );
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                for candidate in SettingsTab::ALL {
                    if button(ui, p, candidate.title(), tab == candidate).clicked() {
                        self.layout.settings_tab = candidate;
                    }
                }
            });
            ui.add_space(8.0);
            horizontal_line(ui, ui.cursor().top(), p);
            ui.add_space(8.0);
            let content_w = ui.available_width();
            self.settings_tab_scroll(ui, p, content_w);
        }
    }

    fn settings_tab_scroll(&mut self, ui: &mut Ui, p: Palette, content_w: f32) {
        let tab = self.layout.settings_tab;
        egui::ScrollArea::vertical()
            .id_salt(("settings-scroll", tab))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let inner_w = (content_w - 12.0).max(120.0);
                ui.set_max_width(inner_w);
                ui.set_width(inner_w);
                match tab {
                    SettingsTab::Appearance => self.settings_appearance_tab(ui, p),
                    SettingsTab::Effects => self.settings_effects_tab(ui, p),
                    SettingsTab::Audio => self.settings_audio_tab(ui, p),
                    SettingsTab::Library => self.settings_library_tab(ui, p),
                    SettingsTab::System => self.settings_system_tab(ui, p),
                }
                ui.add_space(12.0);
            });
    }

    fn settings_appearance_tab(&mut self, ui: &mut Ui, p: Palette) {
        let ctx = ui.ctx().clone();
        settings_card(ui, p, "ПАЛИТРЫ И ТЕМЫ · ARISETSU", None, |ui| {
            let mut polarity = self.state.palette % 2;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                if segmented(
                    ui,
                    p,
                    &[("Тёмная · ЭЛТ", 0usize), ("Светлая · Бумага", 1usize)],
                    &mut polarity,
                ) {
                    let pair = self.state.palette / 2;
                    self.set_palette(pair * 2 + polarity);
                }
                label(
                    ui,
                    p,
                    "Клавиши 1–9, 0 — выбор пары · − / = / [ — свет / тьма",
                    10.0,
                );
            });
            ui.add_space(10.0);
            let light = self.state.palette % 2;
            let gap = 8.0;
            let avail = ui.available_width();
            let cols = if avail >= 800.0 {
                5
            } else if avail >= 420.0 {
                2
            } else {
                1
            };
            let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor().max(110.0);
            let card_h = (82.0 * theme::font_scale().clamp(1.0, 1.25)).round();
            let pair_count = PALETTES.len() / 2;
            for row in (0..pair_count).step_by(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for pair in row..(row + cols).min(pair_count) {
                        let index = pair * 2 + light;
                        if theme_card(
                            ui,
                            p,
                            pair,
                            index,
                            self.state.palette == index,
                            vec2(card_w, card_h),
                        ) {
                            self.set_palette(index);
                        }
                    }
                });
                ui.add_space(gap);
            }
        });

        let mut reset_ui = false;
        settings_card(ui, p, "ТИПОГРАФИКА И ИНТЕРФЕЙС", Some(&mut reset_ui), |ui| {
            let left_col = |this: &mut Self, ui: &mut Ui| {
                this.dirty |= font_choice(
                    ui,
                    "interface-font",
                    "Шрифт интерфейса",
                    &mut this.state.appearance.interface_font,
                );
                ui.add_space(6.0);
                label(ui, p, "Размер шрифта", 12.0);
                let prev_scale = this.state.appearance.font_scale;
                this.dirty |= segmented(
                    ui,
                    p,
                    &[
                        ("85%", 85),
                        ("100%", 100),
                        ("115%", 115),
                        ("130%", 130),
                        ("150%", 150),
                    ],
                    &mut this.state.appearance.font_scale,
                );
                this.dirty |= ui
                    .add(
                        egui::Slider::new(&mut this.state.appearance.font_scale, 80..=150)
                            .step_by(5.0)
                            .suffix("%"),
                    )
                    .changed();
                if this.state.appearance.font_scale != prev_scale {
                    ctx.request_repaint();
                }
                ui.add_space(6.0);
                label(ui, p, "Масштаб интерфейса", 12.0);
                ui.horizontal(|ui| {
                    for (text, scale) in [("1×", Some(1)), ("2×", Some(2)), ("АВТО", None)] {
                        if button(ui, p, text, this.state.scale == scale).clicked() {
                            this.state.scale = scale;
                            this.dirty = true;
                            ctx.request_repaint();
                        }
                    }
                });
            };
            let right_col = |this: &mut Self, ui: &mut Ui| {
                label(ui, p, "Глубина и объём панелей", 12.0);
                this.dirty |= segmented(
                    ui,
                    p,
                    &[
                        ("Плоско", DepthLevel::Flat),
                        ("Средне", DepthLevel::Medium),
                        ("Скульптура", DepthLevel::Deep),
                    ],
                    &mut this.state.appearance.depth,
                );
                #[cfg(windows)]
                {
                    ui.add_space(6.0);
                    this.dirty |= toggle_switch(
                        ui,
                        p,
                        "Виджет у панели задач",
                        &mut this.state.appearance.taskbar_widget,
                    );
                }
                ui.add_space(6.0);
                this.dirty |= toggle_switch(
                    ui,
                    p,
                    "Скрыть системный заголовок окна",
                    &mut this.state.appearance.custom_titlebar,
                );
                ui.add_space(6.0);
                this.dirty |= toggle_switch(
                    ui,
                    p,
                    "Анимации интерфейса",
                    &mut this.state.appearance.animations,
                );
                ui.add_space(6.0);
                label(ui, p, "Фон-эквалайзер", 12.0);
                let current = this.state.background_spectrum;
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
                            ui.selectable_value(&mut this.state.background_spectrum, mode, title);
                        }
                    });
                this.dirty |= current != this.state.background_spectrum;
                ui.add_space(6.0);
                label(ui, p, "Фон в библиотеке", 12.0);
                this.dirty |= segmented(
                    ui,
                    p,
                    &[
                        ("Спокойный", LibraryRain::Quiet),
                        ("Полный", LibraryRain::Full),
                        ("Выкл", LibraryRain::Off),
                    ],
                    &mut this.state.library_rain,
                );
                ui.add_space(6.0);
                if button(ui, p, "Сбросить размеры панелей", false).clicked() {
                    this.state.panels = Panels::default();
                    this.dirty = true;
                }
            };
            let avail_w = ui.available_width();
            if avail_w >= 760.0 {
                let col_w = ((avail_w - 28.0) / 2.0).floor().max(240.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 28.0;
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        left_col(self, ui);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        right_col(self, ui);
                    });
                });
            } else {
                left_col(self, ui);
                ui.add_space(8.0);
                right_col(self, ui);
            }
        });
        if reset_ui {
            self.state.scale = None;
            self.state.background_spectrum = BackgroundSpectrum::default();
            self.state.library_rain = LibraryRain::default();
            self.state.panels = Panels::default();
            self.state.appearance.interface_font = FontChoice::default();
            self.state.appearance.font_scale = 100;
            self.state.appearance.depth = DepthLevel::default();
            self.state.appearance.taskbar_widget = false;
            self.state.appearance.widget_position = None;
            self.state.appearance.custom_titlebar = false;
            self.state.appearance.animations = true;
            self.dirty = true;
            ctx.request_repaint();
        }
    }

    fn settings_effects_tab(&mut self, ui: &mut Ui, p: Palette) {
        self.ambient_settings_card(ui, p);
        self.crt_media_settings_card(ui, p);
        self.covers_focus_settings_card(ui, p);
    }

    fn settings_audio_tab(&mut self, ui: &mut Ui, p: Palette) {
        let mut reset_audio = false;
        settings_card(ui, p, "ЗВУК И ВЫВОД", Some(&mut reset_audio), |ui| {
            label(ui, p, "Устройство вывода", 12.0);
            self.output_picker(ui);
            ui.add_space(6.0);
            self.dirty |= toggle_switch(
                ui,
                p,
                "Выравнивать громкость",
                &mut self.state.normalize_volume,
            );
            ui.add_space(4.0);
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
            ui.add_space(8.0);
            if button(ui, p, "Открыть эквалайзер (EQ)", self.layout.eq_open).clicked() {
                self.layout.eq_open = !self.layout.eq_open;
            }
        });
        if reset_audio {
            self.state.normalize_volume = false;
            self.state.normalize_preamp = 0.0;
            if self.state.device.is_some()
                && (self.engine.is_none()
                    || self.send(pslsvt_snd::audio::PlayerCommand::SetOutputDevice(None)))
            {
                self.state.device = None;
            }
            self.dirty = true;
        }
        self.visualizer_settings_card(ui, p);
    }

    fn settings_library_tab(&mut self, ui: &mut Ui, p: Palette) {
        let mut reset_inputs = false;
        let mut clear_dislikes = false;
        settings_card(ui, p, "ПАПКИ И СКАНИРОВАНИЕ", Some(&mut reset_inputs), |ui| {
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
            ui.add_space(4.0);
            let input_w = ui.available_width().min(480.0);
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.layout.folder_input)
                        .id(egui::Id::unique("library-folder-path"))
                        .desired_width(input_w.min(340.0))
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
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if button(ui, p, "Пересканировать", false).clicked() {
                    self.library_command(LibraryCommand::Scan { verify: false });
                }
                if button(ui, p, "Проверить библиотеку", false).clicked() {
                    self.library_command(LibraryCommand::Scan { verify: true });
                }
            });
            ui.add_space(4.0);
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
            label(
                ui,
                p,
                format!(
                    "Акустический анализ: {} / {}",
                    self.catalog.acoustic_done, self.catalog.acoustic_total
                ),
                11.0,
            );
            let graph_status = if !self.enrichment.is_empty() {
                format!(
                    "Внешний граф (metadata.db): подключён · {} связей артистов · {} размеченных треков",
                    self.enrichment.similar_artist_links, self.enrichment.tagged_tracks
                )
            } else {
                "Внешний граф (metadata.db): не найден · волна работает автономно".into()
            };
            label(ui, p, graph_status, 11.0);
            if !self.catalog.dislikes.is_empty() {
                let dislike_count = self.catalog.dislikes.len();
                if button(ui, p, &format!("Сбросить дизлайки ({dislike_count})"), false).clicked() {
                    clear_dislikes = true;
                }
            }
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
        });
        if reset_inputs {
            self.layout.folder_input.clear();
            self.layout.playlist_input.clear();
        }
        if clear_dislikes {
            self.library_command(LibraryCommand::ClearDislikes);
        }

        settings_card(ui, p, "ПЛЕЙЛИСТЫ M3U / M3U8", None, |ui| {
            let input_w = ui.available_width().min(420.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.layout.playlist_input)
                    .id(egui::Id::unique("library-playlist-path"))
                    .desired_width(input_w)
                    .hint_text("Путь к файлу M3U или M3U8"),
            );
            ui.add_space(4.0);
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
        });

        if !self.quarantine_loaded {
            if let Ok(dir) = crate::persist::quarantine_dir() {
                self.quarantine_summary = crate::library::dedupe::quarantine_summary(&dir);
            }
            self.quarantine_loaded = true;
        }

        settings_card(ui, p, "ОБОГАЩЕНИЕ МЕТАДАННЫХ И ОБЛОЖЕК", None, |ui| {
            label(
                ui,
                p,
                "Бесплатный поиск жанров, года, обложек и похожих артистов (Deezer · iTunes · MusicBrainz · VocaDB). Заполняет только пустые поля и обновляет metadata.db для «Моей волны».",
                11.0,
            );
            ui.add_space(6.0);
            let running = self.enricher.is_some();
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal_wrapped(|ui| {
                    toggle_switch(
                        ui,
                        p,
                        "Только треки без жанра / года / обложки",
                        &mut self.enrich_only_incomplete,
                    );
                    toggle_switch(
                        ui,
                        p,
                        "Вшивать теги и обложки в файлы",
                        &mut self.enrich_embed_tags,
                    );
                });
                ui.add_space(4.0);
                egui::CollapsingHeader::new("Дополнительно: токен Discogs").show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.enrich_discogs_token)
                            .id(egui::Id::unique("enrich-discogs-token"))
                            .password(true)
                            .desired_width(ui.available_width().min(360.0))
                            .hint_text("Необязательный токен (хранится только в памяти)"),
                    );
                });
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if running {
                    if button(ui, p, "ОСТАНОВИТЬ", true).clicked()
                        && let Some(handle) = &self.enricher
                    {
                        handle.cancel();
                    }
                } else {
                    let can_start = !self.catalog.tracks.is_empty();
                    if ui
                        .add_enabled_ui(can_start, |ui| {
                            button(ui, p, "ЗАПУСТИТЬ ОБОГАЩЕНИЕ", false)
                        })
                        .inner
                        .clicked()
                    {
                        let targets: Vec<_> = self
                            .catalog
                            .tracks
                            .iter()
                            .filter(|t| !t.missing)
                            .filter(|t| {
                                !self.enrich_only_incomplete
                                    || t.genre.is_none()
                                    || t.year.is_none()
                                    || !t.embedded
                            })
                            .map(|t| {
                                let folder_root = self
                                    .catalog
                                    .folders
                                    .iter()
                                    .find(|root| t.path.starts_with(root))
                                    .cloned()
                                    .or_else(|| t.path.parent().map(std::path::Path::to_path_buf))
                                    .unwrap_or_else(|| std::path::PathBuf::from("."));
                                crate::library::enricher::EnrichTarget {
                                    path: t.path.clone(),
                                    folder_root,
                                    artist: t.artist.clone(),
                                    title: t.title.clone(),
                                    album: t.album.clone(),
                                    has_genre: t.genre.is_some(),
                                    has_year: t.year.is_some(),
                                    has_cover: t.embedded,
                                }
                            })
                            .collect();
                        if targets.is_empty() {
                            self.notify("Все треки уже заполнены".into());
                        } else {
                            let token = self.enrich_discogs_token.trim();
                            let options = crate::library::enricher::EnrichOptions {
                                embed_tags: self.enrich_embed_tags,
                                discogs_token: (!token.is_empty()).then(|| token.to_owned()),
                            };
                            self.enrich_progress = crate::library::enricher::EnrichProgress {
                                running: true,
                                total: targets.len(),
                                ..Default::default()
                            };
                            self.enricher =
                                Some(crate::library::enricher::EnricherHandle::start(targets, options));
                        }
                    }
                }
            });
            let prog = &self.enrich_progress;
            if prog.running || prog.done > 0 {
                ui.add_space(6.0);
                let ratio = if prog.total > 0 {
                    prog.done as f32 / prog.total as f32
                } else {
                    0.0
                };
                ui.add(egui::ProgressBar::new(ratio).desired_height(8.0));
                label(
                    ui,
                    p,
                    format!(
                        "Обработано: {} / {} · тегов: {} · обложек: {} · связей: {} · ошибок: {}",
                        prog.done,
                        prog.total,
                        prog.enriched_tags,
                        prog.embedded_covers,
                        prog.artist_links,
                        prog.errors
                    ),
                    11.0,
                );
                if prog.running && !prog.current_track.is_empty() {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 16.0), egui::Sense::hover());
                    crate::ui::player::widgets::trim(
                        ui.painter(),
                        rect,
                        &prog.current_track,
                        label_font(10.0),
                        p.dim,
                    );
                }
            }
        });

        settings_card(ui, p, "ТЕКСТЫ ПЕСЕН (LRCLIB · VOCADB)", None, |ui| {
            label(
                ui,
                p,
                "Скачивание синхронизированных (.lrc) и обычных текстов, чтение локальных .lrc и встроенных тегов. Кэшируется в базе плеера.",
                11.0,
            );
            ui.add_space(4.0);
            label(
                ui,
                p,
                format!(
                    "В кэше: {} (синхр.: {}, инструм.: {})",
                    self.lyrics_stats.with_text,
                    self.lyrics_stats.synced,
                    self.lyrics_stats.instrumental
                ),
                11.0,
            );
            ui.add_space(6.0);
            let running = self.lyrics_job.is_some();
            ui.add_enabled_ui(!running, |ui| {
                ui.horizontal_wrapped(|ui| {
                    toggle_switch(
                        ui,
                        p,
                        "Только треки без текста в кэше",
                        &mut self.lyrics_only_missing,
                    );
                    toggle_switch(
                        ui,
                        p,
                        "Сохранять .lrc рядом с треками",
                        &mut self.lyrics_save_lrc,
                    );
                });
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if running {
                    if button(ui, p, "ОСТАНОВИТЬ", true).clicked()
                        && let Some(handle) = &self.lyrics_job
                    {
                        handle.cancel();
                    }
                } else {
                    let can_start = !self.catalog.tracks.is_empty();
                    if ui
                        .add_enabled_ui(can_start, |ui| button(ui, p, "СКАЧАТЬ ТЕКСТЫ", false))
                        .inner
                        .clicked()
                    {
                        match crate::persist::library_path() {
                            Ok(db_path) => {
                                let targets: Vec<_> = self
                                    .catalog
                                    .tracks
                                    .iter()
                                    .filter(|t| !t.missing)
                                    .map(|t| crate::library::lyrics::LyricsTarget {
                                        path: t.path.clone(),
                                        artist: t.artist.clone(),
                                        title: t.title.clone(),
                                        album: t.album.clone(),
                                        duration: t.duration,
                                    })
                                    .collect();
                                if targets.is_empty() {
                                    self.notify("В библиотеке нет доступных треков".into());
                                } else {
                                    let options = crate::library::lyrics::LyricsOptions {
                                        only_missing: self.lyrics_only_missing,
                                        save_lrc_files: self.lyrics_save_lrc,
                                        fetch_online: true,
                                    };
                                    self.lyrics_progress = crate::library::lyrics::LyricsProgress {
                                        running: true,
                                        total: targets.len(),
                                        ..Default::default()
                                    };
                                    self.lyrics_job = Some(
                                        crate::library::lyrics::LyricsHandle::start(
                                            db_path, targets, options,
                                        ),
                                    );
                                }
                            }
                            Err(err) => self.notify(format!("База библиотеки недоступна: {err}")),
                        }
                    }
                }
            });
            let lprog = &self.lyrics_progress;
            if lprog.running || lprog.processed > 0 {
                ui.add_space(6.0);
                let ratio = if lprog.total > 0 {
                    lprog.processed as f32 / lprog.total as f32
                } else {
                    0.0
                };
                ui.add(egui::ProgressBar::new(ratio).desired_height(8.0));
                label(
                    ui,
                    p,
                    format!(
                        "Обработано: {} / {} · синхр.: {} · обычных: {} · инструм.: {} · в кэше: {} · не найдено: {}",
                        lprog.processed,
                        lprog.total,
                        lprog.found_synced,
                        lprog.found_plain,
                        lprog.found_instrumental,
                        lprog.skipped_cached,
                        lprog.failed
                    ),
                    11.0,
                );
                if lprog.running && !lprog.current_label.is_empty() {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 16.0), egui::Sense::hover());
                    crate::ui::player::widgets::trim(
                        ui.painter(),
                        rect,
                        &lprog.current_label,
                        label_font(10.0),
                        p.dim,
                    );
                }
            }
        });

        settings_card(ui, p, "ПОИСК И КАРАНТИН ДУБЛЕЙ", None, |ui| {
            label(
                ui,
                p,
                "Ищет точные и кросс-форматные дубли, оставляя лучшую версию (FLAC > Opus > M4A > MP3). Отдельные версии (live, piano, instrumental, remix) защищены. Файлы переносятся в обратимый карантин.",
                11.0,
            );
            ui.add_space(6.0);
            let mut do_scan = false;
            let mut do_quarantine = false;
            let mut do_restore = false;
            ui.horizontal_wrapped(|ui| {
                if button(ui, p, "НАЙТИ ДУБЛИ", false).clicked() {
                    do_scan = true;
                }
                if let Some(groups) = &self.dedupe_groups {
                    let dup_files: usize = groups.iter().map(|g| g.duplicates.len()).sum();
                    let reclaim_mb =
                        groups.iter().map(|g| g.reclaim_bytes).sum::<u64>() as f64 / 1_048_576.0;
                    if dup_files > 0
                        && button(
                            ui,
                            p,
                            &format!("В КАРАНТИН ({dup_files} файлов · {reclaim_mb:.1} МБ)"),
                            true,
                        )
                        .clicked()
                    {
                        do_quarantine = true;
                    }
                }
                if self.quarantine_summary.files > 0
                    && button(
                        ui,
                        p,
                        &format!("ВОССТАНОВИТЬ ({})", self.quarantine_summary.files),
                        false,
                    )
                    .clicked()
                {
                    do_restore = true;
                }
            });

            if let Some(groups) = &self.dedupe_groups {
                ui.add_space(6.0);
                if groups.is_empty() {
                    label(ui, p, "Дубли не найдены — коллекция чистая.", 11.0);
                } else {
                    let dup_files: usize = groups.iter().map(|g| g.duplicates.len()).sum();
                    label(
                        ui,
                        p,
                        format!("Найдено групп: {} · лишних файлов: {dup_files}", groups.len()),
                        11.0,
                    );
                    egui::CollapsingHeader::new("ПОКАЗАТЬ СПИСОК ДУБЛЕЙ").show(ui, |ui| {
                        for group in groups.iter().take(40) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(group.kind.label())
                                        .font(pixel_font(9.0))
                                        .color(p.ac2),
                                );
                                let keep_label = match &group.keep.artist {
                                    Some(a) if !a.is_empty() => format!("{a} — {}", group.keep.title),
                                    _ => group.keep.title.clone(),
                                };
                                ui.label(
                                    RichText::new(format!(
                                        "Оставить: [{}] {keep_label}",
                                        group.keep.format.to_uppercase(),
                                    ))
                                    .font(mono_font(11.0))
                                    .color(p.acc),
                                );
                            });
                            for dup in &group.duplicates {
                                label(
                                    ui,
                                    p,
                                    format!(
                                        "  В карантин: [{}] {}",
                                        dup.format.to_uppercase(),
                                        dup.path.display()
                                    ),
                                    10.0,
                                );
                            }
                            ui.add_space(3.0);
                        }
                        if groups.len() > 40 {
                            label(ui, p, format!("Показаны первые 40 из {}", groups.len()), 10.0);
                        }
                    });
                }
            } else if self.quarantine_summary.files > 0 {
                let mb = self.quarantine_summary.total_bytes as f64 / 1_048_576.0;
                label(
                    ui,
                    p,
                    format!(
                        "В карантине сейчас: {} файлов ({mb:.1} МБ)",
                        self.quarantine_summary.files
                    ),
                    11.0,
                );
            }

            if do_scan {
                let groups = crate::library::dedupe::scan_duplicates(&self.catalog);
                self.dedupe_groups = Some(groups);
                if let Ok(dir) = crate::persist::quarantine_dir() {
                    self.quarantine_summary = crate::library::dedupe::quarantine_summary(&dir);
                }
            }
            if do_quarantine
                && let Some(groups) = self.dedupe_groups.take()
            {
                match crate::persist::quarantine_dir().and_then(|dir| {
                    crate::library::dedupe::move_to_quarantine(&dir, &groups)
                        .map_err(|e| std::io::Error::other(e.to_string()))
                        .map(|res| (dir, res))
                }) {
                    Ok((dir, res)) => {
                        if !res.replacements.is_empty() {
                            self.library_command(LibraryCommand::ReplacePlaylistPaths(
                                res.replacements,
                            ));
                        }
                        self.quarantine_summary = crate::library::dedupe::quarantine_summary(&dir);
                        let mb = res.moved_bytes as f64 / 1_048_576.0;
                        self.notify(format!(
                            "КАРАНТИН · ПЕРЕНЕСЕНО {} файлов ({mb:.1} МБ)",
                            res.moved
                        ));
                        self.library_command(LibraryCommand::Scan { verify: true });
                    }
                    Err(e) => self.notify(format!("Ошибка карантина: {e}")),
                }
            }
            if do_restore {
                match crate::persist::quarantine_dir().and_then(|dir| {
                    crate::library::dedupe::restore_all(&dir)
                        .map_err(|e| std::io::Error::other(e.to_string()))
                        .map(|count| (dir, count))
                }) {
                    Ok((dir, restored)) => {
                        self.quarantine_summary = crate::library::dedupe::quarantine_summary(&dir);
                        self.dedupe_groups = None;
                        self.notify(format!("КАРАНТИН · ВОССТАНОВЛЕНО {restored} файлов"));
                        self.library_command(LibraryCommand::Scan { verify: true });
                    }
                    Err(e) => self.notify(format!("Ошибка восстановления: {e}")),
                }
            }
        });
    }

    fn settings_system_tab(&mut self, ui: &mut Ui, p: Palette) {
        settings_card(ui, p, "О ПЛЕЕРЕ · KYŌAME", None, |ui| {
            ui.label(
                RichText::new(format!("KYŌAME · 響雨 / 狂雨 · キョウアメ · v{}", env!("CARGO_PKG_VERSION")))
                    .font(mono_font(12.0))
                    .color(p.hi),
            );
            ui.add_space(4.0);
            label(
                ui,
                p,
                "Дизайн-идентичность: ARISETSU · нативный аудиоплеер без браузерного движка.",
                11.0,
            );
            ui.add_space(8.0);
            for (stage, status) in [
                ("Этап 1 · Чистка репозитория и папок", "готово"),
                ("Этап 2 · Полноценные настройки и темы", "готово"),
                ("Этап 3 · Базовая страница «Главная»", "готово"),
                ("Этап 4 · Локальная «Моя волна»", "готово"),
                ("Этап 5 · Встроенные теги и дубли", "готово"),
                ("Этап 6 · «Эфир» (интернет-радио)", "далее"),
                ("Этап 7 · Navidrome / Jellyfin", "в плане"),
            ] {
                ui.horizontal(|ui| {
                    let is_done = status == "готово";
                    ui.label(
                        RichText::new(status)
                            .font(pixel_font(9.0))
                            .color(if is_done { p.acc } else { p.dim }),
                    );
                    label(ui, p, stage, 11.0);
                });
            }
        });

        settings_card(ui, p, "ГОРЯЧИЕ КЛАВИШИ", None, |ui| {
            egui::Grid::new("shortcuts-grid")
                .num_columns(2)
                .spacing([22.0, 5.0])
                .show(ui, |ui| {
                    for (keys, desc) in [
                        ("Space", "Пауза / воспроизведение"),
                        ("Left / Right", "Перемотка −5 / +5 сек"),
                        ("Shift + Left / Right", "Предыдущий / следующий трек"),
                        ("Up / Down", "Громкость +5% / −5%"),
                        ("M", "Выключить / вернуть звук"),
                        ("L", "В избранное"),
                        ("X", "Не нравится / пропустить в волне"),
                        ("N", "Открыть / закрыть «Сейчас звучит»"),
                        ("T", "Показать / скрыть текст песни"),
                        ("F11", "Режим фокуса"),
                        ("Ctrl + F или /", "Поиск по библиотеке"),
                        ("Enter", "Запустить выбранный трек"),
                        ("1–9, 0", "Выбор пары тем ARISETSU"),
                        ("− / = / [", "Переключить тёмную / светлую тему"),
                        ("Esc", "Закрыть настройки / окно / поиск"),
                    ] {
                        ui.label(RichText::new(keys).font(mono_font(11.0)).color(p.acc));
                        label(ui, p, desc, 11.0);
                        ui.end_row();
                    }
                });
        });

        settings_card(ui, p, "ЛИЦЕНЗИИ ШРИФТОВ", None, |ui| {
            #[cfg(feature = "portable")]
            {
                for (name, license) in [
                    (
                        "DotGothic16 (OFL)",
                        include_str!("../../../assets/fonts/DotGothic16-OFL.txt"),
                    ),
                    (
                        "IBM Plex Mono (OFL)",
                        include_str!("../../../assets/fonts/IBMPlexMono-OFL.txt"),
                    ),
                    (
                        "Silkscreen (OFL)",
                        include_str!("../../../assets/fonts/Silkscreen-OFL.txt"),
                    ),
                    (
                        "Cozette (MIT)",
                        include_str!("../../../assets/fonts/Cozette-MIT.txt"),
                    ),
                    (
                        "NeoDunggeunmo (OFL)",
                        include_str!("../../../assets/fonts/NeoDunggeunmo-OFL.txt"),
                    ),
                ] {
                    egui::CollapsingHeader::new(name).show(ui, |ui| ui.label(license));
                }
            }
            #[cfg(not(feature = "portable"))]
            {
                for line in [
                    "CozetteVector.ttf — MIT License",
                    "DotGothic16-Regular.ttf — SIL Open Font License 1.1",
                    "IBMPlexMono-Regular.ttf — SIL Open Font License 1.1",
                    "Silkscreen-Regular.ttf — SIL Open Font License 1.1",
                    "NeoDunggeunmo.ttf — SIL Open Font License 1.1",
                ] {
                    label(ui, p, line, 11.0);
                }
            }
        });
    }
}

fn settings_nav_item(ui: &mut Ui, p: Palette, tab: SettingsTab, active: bool) -> bool {
    let h = (46.0 * theme::font_scale().clamp(1.0, 1.25)).round();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let t = super::anim::toggle(
        ui.ctx(),
        response.id.with("snav-anim"),
        response.hovered() || active,
        super::anim::FAST,
        super::anim::enabled(ui.ctx()),
    );
    if t > 0.01 {
        let target_fill = if active {
            p.acc
        } else {
            p.pan.lerp_to_gamma(p.acc, 0.16)
        };
        let target_stripe = if active { p.hi } else { p.acc };
        paint_chamfered_row(
            ui.painter(),
            rect,
            target_fill.gamma_multiply(t),
            target_stripe.gamma_multiply(t),
        );
    }
    let painter = ui.painter().with_clip_rect(rect.shrink2(vec2(6.0, 0.0)));
    painter.text(
        rect.min + vec2(10.0, 6.0),
        Align2::LEFT_TOP,
        tab.title(),
        mono_font(12.0),
        if active { p.acc_ink } else { p.hi },
    );
    painter.text(
        rect.min + vec2(10.0, 26.0),
        Align2::LEFT_TOP,
        tab.subtitle(),
        label_font(10.0),
        if active {
            p.acc_ink.gamma_multiply(0.84)
        } else {
            p.dim
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tab.title()));
    response.clicked()
}

fn theme_card(
    ui: &mut Ui,
    host_p: Palette,
    pair: usize,
    index: usize,
    active: bool,
    size: egui::Vec2,
) -> bool {
    let pal = PALETTES[index];
    let twin = PALETTES[index ^ 1];
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let tooltip = format!("{} · {} ({} / 10)", pal.family, pal.variant, pair + 1);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &tooltip));
    let painter = ui.painter();

    painter.rect_filled(rect, 0, pal.pan);
    // Top 5px color bar split across bg, acc, ac2, lcd_fg.
    let bar_h = 5.0;
    let bar_w = rect.width() / 4.0;
    for (i, color) in [pal.bg, pal.acc, pal.ac2, pal.lcd_fg].into_iter().enumerate() {
        let x0 = rect.left() + bar_w * i as f32;
        let x1 = if i == 3 { rect.right() } else { x0 + bar_w };
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1, rect.top() + bar_h)),
            0,
            color,
        );
    }

    let pad = 8.0;
    let badge_s = (34.0 * theme::font_scale().clamp(1.0, 1.2)).round();
    let badge = egui::Rect::from_min_size(
        egui::pos2(rect.left() + pad, rect.top() + bar_h + pad),
        vec2(badge_s, badge_s),
    );
    painter.rect_filled(badge, 0, pal.bg);
    border(painter, badge, pal.line);
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        pal.glyph,
        label_font(16.0),
        pal.acc,
    );

    let text_x = badge.right() + 8.0;
    let text_painter = painter.with_clip_rect(rect.shrink2(vec2(6.0, 0.0)));
    text_painter.text(
        egui::pos2(text_x, rect.top() + bar_h + 7.0),
        Align2::LEFT_TOP,
        pal.family,
        mono_font(11.0),
        pal.hi,
    );
    text_painter.text(
        egui::pos2(text_x, rect.top() + bar_h + 24.0),
        Align2::LEFT_TOP,
        pal.variant,
        label_font(10.0),
        pal.dim,
    );

    let status_text = if active {
        "АКТИВНА".to_owned()
    } else {
        format!("{} / 10", pair + 1)
    };
    painter.text(
        egui::pos2(rect.left() + pad, rect.bottom() - 6.0),
        Align2::LEFT_BOTTOM,
        status_text,
        pixel_font(9.0),
        if active { pal.acc } else { pal.dim },
    );

    // Small twin polarity preview square in the bottom-right corner.
    let twin_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - pad - 12.0, rect.bottom() - 6.0 - 12.0),
        egui::pos2(rect.right() - pad, rect.bottom() - 6.0),
    );
    let (tw_bg, tw_acc) = twin_rect.split_left_right_at_x(twin_rect.center().x);
    painter.rect_filled(tw_bg, 0, twin.bg);
    painter.rect_filled(tw_acc, 0, twin.acc);
    border(painter, twin_rect, if active { pal.hi } else { pal.line });

    let hov_t = super::anim::toggle(
        ui.ctx(),
        response.id.with("theme-hov"),
        response.hovered(),
        super::anim::FAST,
        super::anim::enabled(ui.ctx()),
    );
    let (stroke_w, stroke_c) = if active {
        (2.0, pal.acc)
    } else {
        (1.0 + 0.5 * hov_t, pal.line.lerp_to_gamma(host_p.hi, hov_t))
    };
    painter.rect_stroke(rect, 0, Stroke::new(stroke_w, stroke_c), egui::StrokeKind::Inside);

    response.on_hover_text(tooltip).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_page_renders_all_tabs_in_dark_and_light_modes() {
        let mut player = Player::with_state(crate::persist::PlayerState::default());
        player.layout.settings = true;
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts());
        for palette_idx in [0usize, 1usize] {
            player.state.palette = palette_idx;
            let p = PALETTES[palette_idx];
            theme::apply(&ctx, p, 100);
            for tab in SettingsTab::ALL {
                player.layout.settings_tab = tab;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1024.0, 680.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            player.settings_page(ui, p);
                        });
                    },
                );
                output.textures_delta.clear();
            }
        }
        assert_eq!(PALETTES.len(), 20);
    }
}
