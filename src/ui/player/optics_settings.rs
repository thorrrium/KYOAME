use std::ops::RangeInclusive;

use eframe::egui::{self, Ui};

use crate::{persist::RainSet, ui::theme::Palette};

use super::{Player, widgets::label};

impl Player {
    pub(super) fn optics_settings(&mut self, ui: &mut Ui, p: Palette) {
        let optics = &mut self.state.optics;
        egui::CollapsingHeader::new("ЭЛТ").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                self.dirty |= ui.checkbox(&mut optics.grain, "Зерно").changed();
                self.dirty |= ui.checkbox(&mut optics.vignette, "Виньетка").changed();
                self.dirty |= ui
                    .checkbox(&mut optics.retrace, "Полоса развёртки")
                    .changed();
            });
            ui.horizontal_wrapped(|ui| {
                self.dirty |= fader(ui, p, "СКАН-ЛИНИИ", &mut optics.scan, 0.0..=2.0, "", 0.05);
                self.dirty |= fader(ui, p, "СТАРАЯ ПЛЁНКА", &mut optics.film, 0..=100, "%", 1.0);
            });
        });
        egui::CollapsingHeader::new("ДОЖДЬ И СЕТКА").show(ui, |ui| {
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
        egui::CollapsingHeader::new("ВИЗУАЛИЗАТОР").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                self.dirty |= fader(ui, p, "ПОЛОС", &mut optics.bands, 16..=64, "", 1.0);
                self.dirty |= fader(ui, p, "FPS", &mut optics.fps, 10..=60, "", 1.0);
                self.dirty |= fader(ui, p, "ГРАВИТАЦИЯ", &mut optics.gravity, 1..=100, "", 1.0);
                self.dirty |= fader(ui, p, "СГЛАЖИВАНИЕ", &mut optics.spread, 0..=100, "%", 1.0);
                self.dirty |= fader(
                    ui,
                    p,
                    "ЧУВСТВИТ.",
                    &mut optics.sensitivity,
                    50..=200,
                    "%",
                    1.0,
                );
                self.dirty |= fader(ui, p, "ГЛУБИНА ФОНА", &mut optics.depth, 12..=60, "%", 1.0);
            });
        });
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
