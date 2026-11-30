use std::ops::RangeInclusive;

use eframe::egui::{self, Ui};

use crate::{
    persist::{Optics, RainSet},
    ui::theme::Palette,
};

use super::{
    Player,
    layout::{reset_button, settings_section},
    widgets::label,
};

impl Player {
    pub(super) fn optics_settings(&mut self, ui: &mut Ui, p: Palette) {
        let optics = &mut self.state.optics;
        let previous_spectrum = optics.spectrum();
        let defaults = Optics::default();
        settings_section(ui, p, "ЭЛТ", false, |ui| {
            if reset_button(ui, p) {
                *optics = Optics {
                    glow: defaults.glow,
                    glitch: defaults.glitch,
                    scan: defaults.scan,
                    grain: defaults.grain,
                    film: defaults.film,
                    vignette: defaults.vignette,
                    retrace: defaults.retrace,
                    ..*optics
                };
                self.dirty = true;
            }
            self.dirty |= ui.checkbox(&mut optics.glitch, "Глитчи").changed();
            ui.horizontal_wrapped(|ui| {
                self.dirty |= ui.checkbox(&mut optics.grain, "Зерно").changed();
                self.dirty |= ui.checkbox(&mut optics.vignette, "Виньетка").changed();
                self.dirty |= ui
                    .checkbox(&mut optics.retrace, "Полоса развёртки")
                    .changed();
            });
            ui.horizontal_wrapped(|ui| {
                self.dirty |= fader(ui, p, "СВЕЧЕНИЕ", &mut optics.glow, 0.0..=14.0, "", 0.5);
                self.dirty |= fader(ui, p, "СКАН-ЛИНИИ", &mut optics.scan, 0.0..=2.0, "", 0.05);
                self.dirty |= fader(ui, p, "СТАРАЯ ПЛЁНКА", &mut optics.film, 0..=100, "%", 1.0);
            });
        });
        settings_section(ui, p, "ДОЖДЬ И СЕТКА", false, |ui| {
            if reset_button(ui, p) {
                *optics = Optics {
                    grid: defaults.grid,
                    rain: defaults.rain,
                    rain_set: defaults.rain_set,
                    rain_speed: defaults.rain_speed,
                    rain_density: defaults.rain_density,
                    rain_brightness: defaults.rain_brightness,
                    rain_trail: defaults.rain_trail,
                    ..*optics
                };
                self.dirty = true;
            }
            ui.horizontal_wrapped(|ui| {
                self.dirty |= ui.checkbox(&mut optics.grid, "Реперная сетка").changed();
                self.dirty |= ui.checkbox(&mut optics.rain, "Дождь символов").changed();
            });
            let choice = [
                ("Смешанный", RainSet::Mixed),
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
            ui.horizontal_wrapped(|ui| {
                self.dirty |= fader(ui, p, "СКОРОСТЬ", &mut optics.rain_speed, 1..=20, "", 1.0);
                self.dirty |= fader(
                    ui,
                    p,
                    "ПЛОТНОСТЬ",
                    &mut optics.rain_density,
                    10..=100,
                    "%",
                    1.0,
                );
            });
            ui.horizontal_wrapped(|ui| {
                self.dirty |= fader(
                    ui,
                    p,
                    "ЯРКОСТЬ",
                    &mut optics.rain_brightness,
                    20..=100,
                    "%",
                    1.0,
                );
                self.dirty |= fader(ui, p, "СЛЕД", &mut optics.rain_trail, 4..=26, "", 1.0);
            });
        });
        settings_section(ui, p, "ВИЗУАЛИЗАТОР", false, |ui| {
            if reset_button(ui, p) {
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
            }
            let width = ui.ctx().content_rect().right() - ui.cursor().left();
            let columns = (width / 126.0).floor().clamp(1.0, 3.0) as usize;
            egui::Grid::new("spectrum-faders").show(ui, |ui| {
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
        let spectrum = optics.spectrum();
        if spectrum != previous_spectrum
            && let Some(engine) = &self.engine
        {
            engine.configure_spectrum(spectrum);
            ui.ctx().request_repaint();
        }
    }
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
