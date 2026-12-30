use std::ops::RangeInclusive;

use eframe::egui::{self, Ui};

use crate::{
    persist::{AmbientColorMode, AmbientMode, Appearance, FontChoice, NoiseMode, Optics, RainSet},
    ui::theme::Palette,
};

use super::{
    Player,
    settings_page::settings_card,
    widgets::{label, segmented, toggle_switch},
};

fn ambient_mode_label(mode: AmbientMode) -> &'static str {
    match mode {
        AmbientMode::Ant => "Тропа муравья",
        AmbientMode::Relief => "Рельеф + Тропы",
        AmbientMode::Isolines => "Линии тишины",
        AmbientMode::Caravan => "Караван",
        AmbientMode::Depth => "Слои глубины",
        AmbientMode::Joints => "Узлы",
        AmbientMode::Waves => "Сигнал",
        AmbientMode::Tapestry => "Поле глифов",
        AmbientMode::Rain => "Телеграф глифов",
        AmbientMode::Static => "Статика",
    }
}

impl Player {
    pub(super) fn ambient_settings_card(&mut self, ui: &mut Ui, p: Palette) {
        let defaults = Optics::default();
        let mut reset = false;
        settings_card(ui, p, "АКТИВНЫЙ ФОН", Some(&mut reset), |ui| {
            // Live dedicated preview viewport so style changes are immediately obvious.
            let preview_w = ui.available_width().max(180.0);
            let (preview_rect, _) =
                ui.allocate_exact_size(egui::vec2(preview_w, 168.0), egui::Sense::hover());
            let preview_painter = ui.painter().with_clip_rect(preview_rect);
            preview_painter.rect_filled(preview_rect, 0.0, p.bg);
            if self.state.optics.grid && self.state.optics.grid_alpha > 0 {
                let pitch = f32::from(self.state.optics.grid_pitch).max(16.0);
                let g_alpha = (f32::from(self.state.optics.grid_alpha) / 100.0 * 0.36).clamp(0.0, 0.9);
                let grid_col = if self.state.optics.ambient_color == AmbientColorMode::Mono {
                    p.fg
                } else {
                    p.acc
                }
                .gamma_multiply(g_alpha);
                let stroke = egui::Stroke::new(1.0, grid_col);
                let mut x = preview_rect.left() + pitch;
                while x < preview_rect.right() {
                    preview_painter.vline(x, preview_rect.top()..=preview_rect.bottom(), stroke);
                    x += pitch;
                }
                let mut y = preview_rect.top() + pitch;
                while y < preview_rect.bottom() {
                    preview_painter.hline(preview_rect.left()..=preview_rect.right(), y, stroke);
                    y += pitch;
                }
            }
            let pointer = ui.ctx().pointer_latest_pos();
            let audio_energy = if self.playing && !self.spectrum.bands.is_empty() {
                self.spectrum.bands.iter().sum::<f32>() / self.spectrum.bands.len() as f32
            } else {
                0.35
            };
            self.layout.ambient_preview.step_and_paint(
                &preview_painter,
                preview_rect,
                &self.state,
                p,
                true,
                pointer,
                audio_energy,
            );
            preview_painter.rect_stroke(
                preview_rect,
                0.0,
                egui::Stroke::new(1.0, p.line),
                egui::StrokeKind::Inside,
            );
            let mode_name = ambient_mode_label(self.state.optics.ambient_mode);
            let badge_text = if self.state.optics.ambient_opacity == 0 {
                format!("ПРЕДПРОСМОТР · {mode_name} · ВИДИМОСТЬ 0%")
            } else {
                format!("ПРЕДПРОСМОТР · {mode_name}")
            };
            let badge_color = if self.state.optics.ambient_opacity == 0 {
                p.warn
            } else {
                p.dim
            };
            let badge_bg = p.bg.gamma_multiply(0.78);
            let badge_pos = preview_rect.left_top() + egui::vec2(8.0, 6.0);
            let badge_galley = preview_painter.layout_no_wrap(
                badge_text,
                crate::ui::theme::pixel_font(9.0),
                badge_color,
            );
            let badge_rect = egui::Rect::from_min_size(
                badge_pos - egui::vec2(4.0, 2.0),
                badge_galley.size() + egui::vec2(8.0, 4.0),
            );
            preview_painter.rect_filled(badge_rect, 0.0, badge_bg);
            preview_painter.galley(badge_pos, badge_galley, badge_color);
            ui.add_space(8.0);

            let optics = &mut self.state.optics;
            label(ui, p, "Режим фона", 11.0);
            self.dirty |= segmented(
                ui,
                p,
                &[
                    ("Тропа муравья", AmbientMode::Ant),
                    ("Рельеф + Тропы", AmbientMode::Relief),
                    ("Линии тишины", AmbientMode::Isolines),
                    ("Караван", AmbientMode::Caravan),
                    ("Слои глубины", AmbientMode::Depth),
                    ("Узлы", AmbientMode::Joints),
                    ("Сигнал", AmbientMode::Waves),
                    ("Поле глифов", AmbientMode::Tapestry),
                    ("Телеграф глифов", AmbientMode::Rain),
                    ("Статика", AmbientMode::Static),
                ],
                &mut optics.ambient_mode,
            );
            ui.add_space(4.0);
            label(ui, p, "Цвет фона", 11.0);
            self.dirty |= segmented(
                ui,
                p,
                &[
                    ("Моно", AmbientColorMode::Mono),
                    ("Акцент", AmbientColorMode::Accent),
                    ("Дуотон+", AmbientColorMode::Duotone),
                ],
                &mut optics.ambient_color,
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                self.dirty |= toggle_switch(ui, p, "Реперная сетка", &mut optics.grid);
                self.dirty |= toggle_switch(ui, p, "След глифов", &mut optics.glyph_drift);
            });
            ui.add_enabled_ui(optics.grid, |ui| {
                label(ui, p, "Шаг сетки", 11.0);
                self.dirty |= segmented(
                    ui,
                    p,
                    &[("48 px", 48), ("64 px", 64), ("96 px", 96)],
                    &mut optics.grid_pitch,
                );
            });
            ui.add_space(4.0);
            self.dirty |= ui
                .add(
                    egui::Slider::new(&mut optics.ambient_opacity, 0..=100)
                        .text("Видимость фона")
                        .suffix("%"),
                )
                .changed();
            self.dirty |= ui
                .add(
                    egui::Slider::new(&mut optics.ambient_contrast, 50..=180)
                        .text("Контраст")
                        .suffix("%"),
                )
                .changed();
            self.dirty |= ui
                .add(
                    egui::Slider::new(&mut optics.ambient_weight, 0.6..=3.0)
                        .step_by(0.1)
                        .text("Толщина линий")
                        .suffix(" px"),
                )
                .changed();
            self.dirty |= ui
                .add(
                    egui::Slider::new(&mut optics.ambient_density, 30..=180)
                        .text("Плотность")
                        .suffix("%"),
                )
                .changed();
            self.dirty |= ui
                .add(
                    egui::Slider::new(&mut optics.ambient_speed, 0.2..=2.5)
                        .step_by(0.1)
                        .text("Скорость")
                        .suffix("×"),
                )
                .changed();
            ui.add_enabled_ui(optics.grid, |ui| {
                self.dirty |= ui
                    .add(
                        egui::Slider::new(&mut optics.grid_alpha, 0..=100)
                            .text("Яркость сетки")
                            .suffix("%"),
                    )
                    .changed();
            });
            ui.add_space(2.0);
            label(ui, p, "Набор глифов", 11.0);
            let choice = [
                ("Арисэтцу (смеш.)", RainSet::Mixed),
                ("Кана", RainSet::Kana),
                ("Кандзи", RainSet::Kanji),
                ("Латиница", RainSet::Latin),
            ];
            let current = choice
                .iter()
                .find(|(_, set)| *set == optics.rain_set)
                .map_or(choice[0].0, |(title, _)| *title);
            egui::ComboBox::from_id_salt("rain-glyph-set")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (title, set) in choice {
                        self.dirty |= ui
                            .selectable_value(&mut optics.rain_set, set, title)
                            .changed();
                    }
                });
        });
        if reset {
            let optics = &mut self.state.optics;
            *optics = Optics {
                ambient_mode: defaults.ambient_mode,
                ambient_color: defaults.ambient_color,
                ambient_opacity: defaults.ambient_opacity,
                ambient_contrast: defaults.ambient_contrast,
                ambient_weight: defaults.ambient_weight,
                ambient_density: defaults.ambient_density,
                ambient_speed: defaults.ambient_speed,
                glyph_drift: defaults.glyph_drift,
                grid: defaults.grid,
                grid_pitch: defaults.grid_pitch,
                grid_alpha: defaults.grid_alpha,
                rain_set: defaults.rain_set,
                ..*optics
            };
            self.dirty = true;
        }
    }

    pub(super) fn crt_media_settings_card(&mut self, ui: &mut Ui, p: Palette) {
        let optics = &mut self.state.optics;
        let defaults = Optics::default();
        let mut reset = false;
        settings_card(ui, p, "ЭЛТ, ШУМ И НОСИТЕЛЬ", Some(&mut reset), |ui| {
            label(ui, p, "Шум носителя", 11.0);
            let prev_noise = optics.noise_mode;
            if segmented(
                ui,
                p,
                &[
                    ("Снег ЭЛТ", NoiseMode::Snow),
                    ("Плёнка", NoiseMode::Film),
                    ("Снег + Плёнка", NoiseMode::Both),
                    ("Выкл", NoiseMode::Off),
                ],
                &mut optics.noise_mode,
            ) {
                if prev_noise == NoiseMode::Off
                    && optics.noise_mode != NoiseMode::Off
                    && optics.noise_intensity == 0
                {
                    optics.noise_intensity = defaults.noise_intensity;
                }
                self.dirty = true;
            }
            ui.add_enabled_ui(optics.noise_mode != NoiseMode::Off, |ui| {
                self.dirty |= ui
                    .add(
                        egui::Slider::new(&mut optics.noise_intensity, 0..=25)
                            .text("Интенсивность шума")
                            .suffix("%"),
                    )
                    .changed();
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                self.dirty |= toggle_switch(ui, p, "Виньетка", &mut optics.vignette);
                self.dirty |= toggle_switch(ui, p, "Лучи (ЭЛТ)", &mut optics.rays);
                self.dirty |= toggle_switch(ui, p, "Складки (бумага)", &mut optics.creases);
                self.dirty |= toggle_switch(ui, p, "Глитчи", &mut optics.glitch);
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                self.dirty |= fader(ui, p, "СВЕЧЕНИЕ", &mut optics.glow, 0.0..=14.0, "", 0.5);
                self.dirty |= fader(ui, p, "СКАН-ЛИНИИ", &mut optics.scan, 0.0..=2.0, "", 0.05);
            });
        });
        if reset {
            *optics = Optics {
                glow: defaults.glow,
                glitch: defaults.glitch,
                scan: defaults.scan,
                noise_mode: defaults.noise_mode,
                noise_intensity: defaults.noise_intensity,
                vignette: defaults.vignette,
                rays: defaults.rays,
                creases: defaults.creases,
                ..*optics
            };
            self.dirty = true;
        }
    }

    pub(super) fn visualizer_settings_card(&mut self, ui: &mut Ui, p: Palette) {
        let optics = &mut self.state.optics;
        let appearance = &mut self.state.appearance;
        let previous_spectrum = optics.spectrum();
        let defaults = Optics::default();
        let mut reset = false;
        settings_card(ui, p, "ВИЗУАЛИЗАТОР СПЕКТРА", Some(&mut reset), |ui| {
            self.dirty |= font_choice(
                ui,
                "spectrum-font",
                "Шрифт глифов",
                &mut appearance.glyphs.font,
            );
            self.dirty |= ui
                .add(
                    egui::Slider::new(&mut appearance.glyphs.width, 60..=180)
                        .text("Ширина глифа")
                        .suffix("%"),
                )
                .changed();
            self.dirty |= ui
                .add(
                    egui::Slider::new(&mut appearance.glyphs.gap, 0..=65)
                        .text("Интервал")
                        .suffix("%"),
                )
                .changed();
            let width = ui.available_width();
            let columns = (width / 124.0).floor().clamp(1.0, 7.0) as usize;
            egui::Grid::new("spectrum-faders")
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                let mut column = 0;
                let mut next_column = |ui: &mut Ui| {
                    column += 1;
                    if column == columns {
                        ui.end_row();
                        column = 0;
                    }
                };
                self.dirty |= fader(ui, p, "ПОЛОС", &mut optics.bands, 16..=64, "", 1.0);
                next_column(ui);
                self.dirty |= fader(ui, p, "FPS", &mut optics.fps, 10..=120, "", 1.0);
                next_column(ui);
                self.dirty |= fader(
                    ui,
                    p,
                    "ГРАВИТАЦИЯ",
                    &mut optics.gravity,
                    0.0..=200.0,
                    "%",
                    0.1,
                );
                next_column(ui);
                self.dirty |= fader(
                    ui,
                    p,
                    "ПЛАВНОСТЬ",
                    &mut optics.smoothing_ms,
                    0..=500,
                    " мс",
                    1.0,
                );
                next_column(ui);
                self.dirty |= fader(
                    ui,
                    p,
                    "СОСЕДНИЕ ПОЛОСЫ",
                    &mut optics.spread,
                    0..=100,
                    "%",
                    1.0,
                );
                next_column(ui);
                self.dirty |= fader(
                    ui,
                    p,
                    "ЧУВСТВИТ.",
                    &mut optics.sensitivity,
                    50..=200,
                    "%",
                    1.0,
                );
                next_column(ui);
                self.dirty |= fader(ui, p, "ГЛУБИНА ФОНА", &mut optics.depth, 12..=60, "%", 1.0);
                ui.end_row();
            });
        });
        if reset {
            *optics = Optics {
                bands: defaults.bands,
                fps: defaults.fps,
                gravity: defaults.gravity,
                smoothing_ms: defaults.smoothing_ms,
                spread: defaults.spread,
                sensitivity: defaults.sensitivity,
                depth: defaults.depth,
                ..*optics
            };
            self.dirty = true;
            appearance.glyphs = Default::default();
        }
        let spectrum = optics.spectrum();
        if spectrum != previous_spectrum
            && let Some(engine) = &self.engine
        {
            engine.configure_spectrum(spectrum);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn covers_focus_settings_card(&mut self, ui: &mut Ui, p: Palette) {
        let appearance = &mut self.state.appearance;
        let mut reset = false;
        settings_card(ui, p, "ОБЛОЖКИ И ФОКУС", Some(&mut reset), |ui| {
            self.dirty |= toggle_switch(ui, p, "Дизеринг фото", &mut appearance.cover.enabled);
            ui.add_enabled_ui(appearance.cover.enabled, |ui| {
                self.dirty |= toggle_switch(
                    ui,
                    p,
                    "Ксерокс-порог (светлые темы)",
                    &mut appearance.cover.xerox_light,
                );
                self.dirty |= segmented(
                    ui,
                    p,
                    &[("4×4", 4), ("8×8", 8)],
                    &mut appearance.cover.matrix,
                );
                self.dirty |= segmented(
                    ui,
                    p,
                    &[("3 тона", 3), ("5 тонов", 5)],
                    &mut appearance.cover.tones,
                );
                self.dirty |= ui
                    .add(
                        egui::Slider::new(&mut appearance.cover.resolution, 48..=480)
                            .step_by(8.0)
                            .text("Разрешение")
                            .suffix(" px"),
                    )
                    .changed();
                self.dirty |= toggle_switch(
                    ui,
                    p,
                    "Цвета обложки",
                    &mut appearance.cover.use_art_color,
                );
            });
            self.dirty |= ui
                .add(
                    egui::Slider::new(&mut appearance.fog, 0..=100)
                        .text("Туман")
                        .suffix("%"),
                )
                .changed();
        });
        if reset {
            appearance.cover = Default::default();
            appearance.fog = Appearance::default().fog;
            self.dirty = true;
        }
    }
}

pub(super) fn font_choice(ui: &mut Ui, id: &str, title: &str, font: &mut FontChoice) -> bool {
    let previous = *font;
    ui.label(title);
    egui::ComboBox::from_id_salt(id)
        .selected_text(font.label())
        .show_ui(ui, |ui| {
            for choice in FontChoice::ALL {
                ui.selectable_value(font, choice, choice.label());
            }
        });
    previous != *font
}

fn fader<T: egui::emath::Numeric>(
    ui: &mut Ui,
    p: Palette,
    text: &str,
    value: &mut T,
    range: RangeInclusive<T>,
    unit: &str,
    step: f64,
) -> bool {
    ui.vertical(|ui| {
        ui.set_min_width(108.0);
        label(ui, p, text, 10.0);
        ui.spacing_mut().slider_width = 80.0;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = p.line;
        ui.add(
            egui::Slider::new(value, range)
                .vertical()
                .trailing_fill(true)
                .suffix(unit)
                .step_by(step),
        )
        .changed()
    })
    .inner
}
