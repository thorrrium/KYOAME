use eframe::egui::{self, Align2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use pslsvt_snd::audio::{EqPreset, PlayerCommand};

use crate::ui::theme::{Palette, label_font, pixel_font};

use super::{
    Player,
    widgets::{border, button_with_height, label},
};

const PRESETS: [(&str, EqPreset); 7] = [
    ("FLAT", EqPreset::Flat),
    ("РОК", EqPreset::Rock),
    ("ПОП", EqPreset::Pop),
    ("ДЖАЗ", EqPreset::Jazz),
    ("КЛАСС", EqPreset::Classical),
    ("БАСС", EqPreset::Bass),
    ("ПОСЛЕСВЕТ", EqPreset::Poslesvet),
];
const FREQUENCIES: [&str; 10] = [
    "31", "62", "125", "250", "500", "1K", "2K", "4K", "8K", "16K",
];

impl Player {
    pub(super) fn equalizer(&mut self, ctx: &egui::Context, p: Palette, screen: Rect) {
        let mut open = self.layout.eq_open;
        let width = (screen.width() - 30.0).clamp(240.0, 432.0);
        let height = (screen.height() - 62.0).clamp(72.0, 300.0);
        egui::Window::new(
            RichText::new("ЭКВАЛАЙЗЕР · 10 ПОЛОС")
                .font(label_font(12.0))
                .color(p.hi),
        )
        .id(egui::Id::unique("equalizer"))
        .open(&mut open)
        .default_width(width)
        .default_pos(pos2(
            (screen.right() - width - 36.0).max(screen.left()),
            (screen.bottom() - 334.0).max(screen.top()),
        ))
        .resizable(false)
        .collapsible(false)
        .frame(
            egui::Frame::window(&ctx.global_style())
                .fill(p.pan)
                .stroke(Stroke::new(1.0, p.line)),
        )
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| {
                    ui.set_width(width);
                    let enabled = self.state.eq_enabled;
                    if button_with_height(
                        ui,
                        p,
                        if enabled { "ON" } else { "BYPASS" },
                        enabled,
                        20.0,
                    )
                    .on_hover_text("Включить или обойти эквалайзер")
                    .clicked()
                    {
                        self.send(PlayerCommand::SetEqEnabled(!enabled));
                        self.state.eq_enabled = !enabled;
                        self.dirty = true;
                    }
                    ui.separator();
                    if width >= 405.0 {
                        ui.horizontal_top(|ui| {
                            self.eq_faders(ui, p);
                            ui.vertical(|ui| {
                                ui.set_width(width - 255.0);
                                self.eq_controls(ui, p);
                            });
                        });
                    } else {
                        self.eq_faders(ui, p);
                        self.eq_controls(ui, p);
                    }
                });
        });
        self.layout.eq_open = open;
    }

    fn eq_faders(&mut self, ui: &mut Ui, p: Palette) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (index, frequency) in FREQUENCIES.into_iter().enumerate() {
                let gain = self.state.eq_gains[index];
                if let Some(next) = fader(ui, p, frequency, gain) {
                    self.send(PlayerCommand::SetEqBand(index, next));
                    self.state.eq_gains[index] = next;
                    self.dirty = true;
                }
            }
        });
    }

    fn eq_controls(&mut self, ui: &mut Ui, p: Palette) {
        label(ui, p, "ПРЕСЕТЫ", 10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            for (name, preset) in PRESETS {
                if button_with_height(ui, p, name, self.state.eq_gains == preset.gains(), 20.0)
                    .clicked()
                {
                    self.send(PlayerCommand::SetEqPreset(preset));
                    self.state.eq_gains = preset.gains();
                    self.dirty = true;
                }
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(64.0);
                let volume = self.state.volume;
                if let Some(next) = knob(ui, p, volume) {
                    self.set_volume(next);
                }
                label(
                    ui,
                    p,
                    format!("VOL {:.0}%", self.state.volume * 100.0),
                    10.0,
                );
            });
            let volume = self.state.volume * self.state.volume;
            for (channel, level) in ["L", "R"].into_iter().zip(self.spectrum.vu_stereo) {
                // The analyzer is before the main volume control. Apply its dB change to the meter.
                let level = if self.spectrum.live && volume > 0.0 && level > 0.0 {
                    (level + (20.0 / 60.0) * volume.log10()).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                meter(ui, p, channel, level);
            }
        });
    }
}

fn fader(ui: &mut Ui, p: Palette, frequency: &str, gain: f32) -> Option<f32> {
    let (slot, _) = ui.allocate_exact_size(vec2(22.0, 156.0), Sense::hover());
    let rail = Rect::from_min_size(
        pos2(slot.center().x - 8.0, slot.top() + 14.0),
        vec2(16.0, 128.0),
    );
    let response = ui
        .interact(
            rail,
            ui.make_persistent_id(("eq-band", frequency)),
            Sense::click_and_drag(),
        )
        .on_hover_text(format!("{frequency} Гц · {gain:+.0} дБ"));
    response
        .widget_info(|| egui::WidgetInfo::slider(true, f64::from(gain), format!("{frequency} Гц")));
    let travel = rail.shrink2(vec2(0.0, 5.0));
    let next =
        if response.is_pointer_button_down_on() || response.clicked() || response.drag_stopped() {
            response
                .interact_pointer_pos()
                .map(|point| {
                    (12.0 - 24.0 * ((point.y - travel.top()) / travel.height()).clamp(0.0, 1.0))
                        .round()
                })
                .filter(|value| *value != gain)
        } else {
            None
        };
    let gain = next.unwrap_or(gain);
    let painter = ui.painter();
    painter.rect_filled(rail, 0, p.bg);
    border(
        painter,
        rail,
        if response.hovered() { p.acc } else { p.line },
    );
    for tick in -4..=4 {
        let y = (rail.center().y + tick as f32 * 14.0).round();
        painter.hline(
            (rail.left() + 1.0)..=(rail.right() - 1.0),
            y,
            Stroke::new(1.0, if tick == 0 { p.dim } else { p.line }),
        );
    }
    let y = (travel.center().y - gain / 24.0 * travel.height()).round();
    painter.rect_filled(
        Rect::from_center_size(pos2(slot.center().x, y), vec2(12.0, 9.0)),
        0,
        p.hi,
    );
    painter.text(
        slot.center_top(),
        Align2::CENTER_TOP,
        if gain > 0.0 {
            format!("+{gain:.0}")
        } else {
            format!("{gain:.0}")
        },
        label_font(10.0),
        p.acc,
    );
    painter.text(
        slot.center_bottom(),
        Align2::CENTER_BOTTOM,
        frequency,
        pixel_font(8.0),
        p.dim,
    );
    next
}

fn knob(ui: &mut Ui, p: Palette, volume: f32) -> Option<f32> {
    let (rect, response) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::click_and_drag());
    let response = response.on_hover_text("Громкость · тяни вверх или вниз, либо прокрути колесо");
    response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(volume), "Громкость"));
    let change = if response.dragged() {
        -response.drag_delta().y / 150.0
    } else if response.hovered() {
        ui.input_mut(|input| {
            let scroll = input
                .events
                .iter()
                .filter_map(|event| {
                    if let egui::Event::MouseWheel { delta, .. } = event {
                        Some(delta.y)
                    } else {
                        None
                    }
                })
                .sum::<f32>();
            if scroll == 0.0 {
                0.0
            } else {
                input.smooth_scroll_delta.y = 0.0;
                scroll.signum() * 0.04
            }
        })
    } else {
        0.0
    };
    let next = (volume + change).clamp(0.0, 1.0);
    let center = rect.center();
    let painter = ui.painter();
    painter.circle(center, 31.0, p.bg, Stroke::new(1.0, p.line));
    for index in 0..=18 {
        let angle = (index as f32 * 15.0 - 135.0).to_radians();
        let radial = vec2(angle.sin(), -angle.cos());
        painter.line_segment(
            [center + radial * 24.0, center + radial * 27.0],
            Stroke::new(1.0, p.dim),
        );
    }
    let angle = (next * 270.0 - 135.0).to_radians();
    let radial = vec2(angle.sin(), -angle.cos());
    painter.line_segment([center, center + radial * 20.0], Stroke::new(2.0, p.acc));
    painter.circle_filled(center + radial * 20.0, 3.0, p.hi);
    (next != volume).then_some(next)
}

fn meter(ui: &mut Ui, p: Palette, channel: &str, level: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 72.0), Sense::hover());
    for index in 0..12 {
        let y = rect.bottom() - 13.0 - index as f32 * 5.0;
        let cell = Rect::from_min_size(pos2(rect.left() + 1.0, y), vec2(12.0, 3.0));
        let lit = (level * 12.0).round() as usize;
        let color = if index < lit {
            if level >= 0.75 && index + 1 == lit {
                p.warn
            } else {
                p.acc
            }
        } else {
            p.line
        };
        ui.painter().rect_filled(cell, 0, color);
    }
    ui.painter().text(
        rect.center_bottom(),
        Align2::CENTER_BOTTOM,
        channel,
        pixel_font(8.0),
        p.dim,
    );
}
