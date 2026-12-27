use std::sync::Arc;

use eframe::egui::{self, Align2, Rect, Response, Sense, Stroke, Ui, pos2, vec2};
use pslsvt_snd::audio::SpectrumFrame;

use crate::{
    persist::{GlyphStyle, SpectrumMode},
    ui::theme::{Palette, glyph_font, label_font, pixel_font},
};

use super::widgets::{self, border};

pub(super) const GLYPHS: &[char] = &[
    'ア', 'イ', 'ウ', 'エ', 'オ', 'カ', 'キ', 'ク', 'ケ', 'コ', 'サ', 'シ', 'ス', 'セ', 'ソ', 'タ',
    'チ', 'ツ', 'テ', 'ト', 'ナ', 'ニ', 'ヌ', 'ネ', 'ノ', '信', '号', '残', '響', '蛍', '光', '受',
    '待', '機', '周', '波', '数', '増', '幅', '同', '調', '覚', '書', '設', '計', '図', '降', '雨',
    '時', '刻', '活', '字', '明', '夜', '記', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J',
    'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', '0', '1', '2',
    '3', '4', '5', '6', '7', '8', '9',
];

pub(super) fn glyph_line(ui: &mut Ui, p: Palette, bands: &[f32], phase: usize) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    let energy = bands.iter().sum::<f32>() / bands.len().max(1) as f32;
    let count = (width / 24.0).ceil() as usize;
    for index in 0..count {
        let fraction = index as f32 / count.saturating_sub(1).max(1) as f32;
        let color = if fraction > 0.94 && energy > 0.05 {
            p.hi
        } else {
            p.acc
        };
        let glyph = GLYPHS[(index * 5 + phase * 7 + index * index) % GLYPHS.len()];
        painter.text(
            pos2(
                rect.right() - (count - index) as f32 * 24.0 + 3.0,
                rect.center().y,
            ),
            Align2::LEFT_CENTER,
            glyph,
            label_font(24.0),
            color.gamma_multiply((0.14 + 0.5 * fraction) * (0.35 + 0.65 * energy)),
        );
    }
}

pub(super) fn mini(ui: &mut Ui, p: Palette, width: f32, frame: &SpectrumFrame) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 40.0), Sense::click());
    response.widget_info(|| {
        eframe::egui::WidgetInfo::labeled(eframe::egui::Role::Button, true, "Сейчас звучит")
    });
    let painter = ui.painter().with_clip_rect(rect);
    widgets::paint_lcd_well(&painter, rect, p);
    if response.hovered() {
        border(&painter, rect, p.acc);
    }
    let inner = rect.shrink(3.0);
    let step = inner.width() / 32.0;
    for index in 0..32 {
        let band = index * frame.bands.len() / 32;
        let height = frame.bands.get(band).copied().unwrap_or_default() * inner.height();
        let peak = frame.peaks.get(band).copied().unwrap_or_default() * inner.height();
        let x = (inner.left() + index as f32 * step).round();
        let width = (step - 1.0).clamp(1.0, 3.0).floor();
        for cell in 0..(height / 4.0).ceil() as usize {
            let y = cell as f32 * 4.0;
            let color = if y > 28.0 {
                p.hi
            } else {
                band_color(p, y / inner.height())
            };
            painter.rect_filled(
                Rect::from_min_size(pos2(x, inner.bottom() - y - 3.0), vec2(width, 3.0)),
                0,
                color,
            );
        }
        painter.rect_filled(
            Rect::from_min_size(
                pos2(x, inner.bottom() - peak.round() - 1.0),
                vec2(width, 1.0),
            ),
            0,
            p.hi,
        );
    }
    response
}

pub(super) fn spectrum(
    ui: &mut Ui,
    p: Palette,
    frame: &SpectrumFrame,
    mode: SpectrumMode,
    tick: usize,
    height: f32,
    glyphs: GlyphStyle,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    widgets::paint_lcd_well(&painter, rect, p);
    let inner = rect.shrink(4.0);
    let step = inner.width() / frame.bands.len().max(1) as f32;
    let baseline = inner.bottom() - 12.0;
    let height = baseline - inner.top();
    let cell_height = 18.0;
    let rows = (height / cell_height).floor() as usize;
    let glyphs_for_cell = (mode == SpectrumMode::Glyphs).then(|| {
        let size = step.floor().clamp(8.0, 16.0);
        let key = (size.to_bits(), glyphs.font, glyphs.width);
        let cache_id = egui::Id::unique("viz-glyph-galleys");
        let cached = ui.ctx().data(|data| {
            data.get_temp::<((u32, crate::persist::FontChoice, u16), Arc<Vec<Arc<egui::Galley>>>)>(
                cache_id,
            )
            .filter(|(cached_key, _)| *cached_key == key)
            .map(|(_, cached)| cached)
        });
        if let Some(cached) = cached {
            cached
        } else {
            let font = glyph_font(size, glyphs.font);
            let width = f32::from(glyphs.width) / 100.0;
            let built: Vec<_> = GLYPHS
                .iter()
                .map(|ch| {
                    let mut galley = painter.layout_no_wrap(
                        ch.to_string(),
                        font.clone(),
                        egui::Color32::PLACEHOLDER,
                    );
                    if width != 1.0 {
                        let galley = Arc::make_mut(&mut galley);
                        galley.rect.min.x *= width;
                        galley.rect.max.x *= width;
                        galley.mesh_bounds.min.x *= width;
                        galley.mesh_bounds.max.x *= width;
                        for placed in &mut galley.rows {
                            placed.pos.x *= width;
                            let row = Arc::make_mut(&mut placed.row);
                            row.size.x *= width;
                            row.visuals.mesh_bounds.min.x *= width;
                            row.visuals.mesh_bounds.max.x *= width;
                            for vertex in &mut row.visuals.mesh.vertices {
                                vertex.pos.x *= width;
                            }
                        }
                    }
                    galley
                })
                .collect();
            let arc = Arc::new(built);
            ui.ctx().data_mut(|data| {
                data.insert_temp(cache_id, (key, Arc::clone(&arc)));
            });
            arc
        }
    });
    for (index, (&level, &peak)) in frame.bands.iter().zip(&frame.peaks).enumerate() {
        let x = (inner.left() + (index as f32 + 0.5) * step).round();
        let width = (step - 4.0).floor().max(1.0);
        let fill = |top, height, color| {
            painter.rect_filled(
                Rect::from_min_size(pos2(x - width / 2.0, top), vec2(width, height)),
                0,
                color,
            );
        };
        if mode == SpectrumMode::Step {
            let center = inner.center().y.round();
            let max_height = inner.height() / 2.0 - 8.0;
            let height = ((level * max_height / 13.0).round() * 13.0).max(2.0);
            let peak = (peak * max_height / 13.0).round() * 13.0;
            let alpha = 0.25 + 0.75 * level;
            fill(center - height, height, p.acc.gamma_multiply(alpha));
            fill(center, height, p.acc.gamma_multiply(alpha * 0.4));
            if peak >= 13.0 {
                fill(center - peak - 3.0, 2.0, p.hi.gamma_multiply(0.75));
                fill(center + peak + 1.0, 2.0, p.hi.gamma_multiply(0.75));
            }
            continue;
        }
        let filled = level * rows as f32;
        let count = filled.ceil() as usize;
        for cell in 0..count {
            let fraction = cell as f32 / rows as f32;
            let top = baseline - (cell + 1) as f32 * cell_height;
            let color = band_color(p, fraction);
            let coverage = (filled - cell as f32).min(1.0);
            if let Some(galleys) = &glyphs_for_cell {
                let galley = &galleys[(index * 7 + cell * 3 + tick) % GLYPHS.len()];
                let start = pos2(x, top + cell_height / 2.0) - galley.size() / 2.0;
                let clip = if glyphs.gap == 0 && glyphs.width == 100 {
                    inner
                } else {
                    let half = step * (1.0 - f32::from(glyphs.gap) / 100.0) / 2.0;
                    inner.intersect(Rect::from_min_max(
                        pos2(x - half, inner.top()),
                        pos2(x + half, inner.bottom()),
                    ))
                };
                painter
                    .with_clip_rect(clip)
                    .galley_with_override_text_color(
                        start,
                        Arc::clone(galley),
                        color.gamma_multiply(coverage),
                    );
            } else {
                let full_height = cell_height - 4.0;
                let partial_height = full_height * coverage;
                let highlight = 1.0 - (filled - cell as f32 - 1.0).clamp(0.0, 1.0);
                fill(
                    top + full_height - partial_height,
                    partial_height,
                    color.lerp_to_gamma(p.hi, highlight).gamma_multiply(0.8),
                );
            }
        }
        if mode == SpectrumMode::Bars && peak > 0.03 {
            fill(
                baseline - peak * height - 1.0,
                2.0,
                p.hi.gamma_multiply(0.7),
            );
        }
    }
    if mode == SpectrumMode::Step {
        let x = inner.x_range();
        for start in (x.min.ceil() as i32..x.max.floor() as i32).step_by(8) {
            painter.hline(
                start as f32..=(start as f32 + 3.0).min(x.max),
                inner.center().y.round(),
                Stroke::new(1.0, p.lcd_fg.gamma_multiply(0.45)),
            );
        }
    } else if let Some(&last_frequency) = frame.frequencies.last() {
        for (frequency, label) in [
            (50.0, "50"),
            (125.0, "125"),
            (500.0, "500"),
            (2_000.0, "2K"),
            (5_000.0, "5K"),
            (10_000.0, "10K"),
        ] {
            if frequency > last_frequency && frequency != 10_000.0 {
                continue;
            }
            if frequency == 10_000.0 && last_frequency < 8_000.0 {
                continue;
            }
            let index = frame
                .frequencies
                .partition_point(|&center| center < frequency);
            let x = (inner.left() + index as f32 * step).clamp(
                inner.left() + 12.0,
                (inner.right() - 12.0).max(inner.left() + 12.0),
            );
            painter.text(
                pos2(x, inner.bottom()),
                Align2::CENTER_BOTTOM,
                label,
                pixel_font(8.0),
                p.lcd_fg.gamma_multiply(0.72),
            );
        }
    }
}

fn band_color(p: Palette, level: f32) -> eframe::egui::Color32 {
    if level > 0.82 {
        p.warn
    } else if level > 0.6 {
        p.ac2
    } else {
        p.acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_spectrum_renders_without_reentrant_lock_deadlock() {
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(crate::ui::theme::fonts());
        let p = crate::ui::theme::PALETTES[0];
        let frame = SpectrumFrame {
            bands: vec![0.4; 24],
            peaks: vec![0.6; 24],
            frequencies: (0..24).map(|i| 40.0 + i as f32 * 500.0).collect(),
            ..Default::default()
        };
        let glyphs = GlyphStyle::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            spectrum(ui, p, &frame, SpectrumMode::Glyphs, 0, 220.0, glyphs);
            spectrum(ui, p, &frame, SpectrumMode::Glyphs, 1, 220.0, glyphs);
        });
        output.textures_delta.clear();
    }
}
