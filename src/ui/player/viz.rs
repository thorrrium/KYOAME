use eframe::egui::{Align2, Rect, Response, Sense, Stroke, Ui, pos2, vec2};
use pslsvt_snd::audio::SpectrumFrame;

use crate::{
    persist::{Optics, SpectrumMode},
    ui::theme::{Palette, label_font, pixel_font},
};

use super::widgets::border;

#[derive(Default)]
pub(super) struct DisplaySpectrum {
    targets: Vec<f32>,
    levels: Vec<f32>,
}

impl DisplaySpectrum {
    pub(super) fn update(
        &mut self,
        mut frame: SpectrumFrame,
        optics: &Optics,
        dt: f32,
    ) -> SpectrumFrame {
        if frame.bands.is_empty() || frame.peaks.is_empty() {
            self.targets.clear();
            self.levels.clear();
            return frame;
        }
        let count = usize::from(optics.bands);
        resize_bands(&mut frame.bands, count);
        resize_bands(&mut frame.peaks, count);
        let sensitivity = f32::from(optics.sensitivity) / 100.0;
        for level in frame.bands.iter_mut().chain(&mut frame.peaks) {
            *level = (*level * sensitivity).clamp(0.0, 1.0);
        }
        if optics.spread > 0 {
            let factor = 0.3 + f32::from(optics.spread) / 100.0 * 0.4;
            spread(&mut frame.bands, factor);
            spread(&mut frame.peaks, factor);
        }
        if self.targets.len() == count && optics.gravity != 25 {
            let relative_gravity = f32::from(optics.gravity) / 25.0;
            for (index, value) in frame.bands.iter_mut().enumerate() {
                let target = *value;
                let delta = target - self.targets[index];
                let previous = self.levels[index];
                *value = if relative_gravity < 1.0 && target < previous {
                    target.max(previous - f32::from(optics.gravity) / 100.0 * 2.2 * dt)
                } else if relative_gravity > 1.0 && delta <= 0.0 {
                    target.min((previous + delta * relative_gravity).max(0.0))
                } else {
                    target
                };
                self.targets[index] = target;
                self.levels[index] = *value;
                frame.peaks[index] = frame.peaks[index].max(*value);
            }
        } else {
            self.targets.clone_from(&frame.bands);
            self.levels.clone_from(&frame.bands);
        }
        frame
    }
}

fn resize_bands(bands: &mut Vec<f32>, count: usize) {
    if bands.len() == count {
        return;
    }
    let source = std::mem::take(bands);
    let length = source.len();
    bands.extend((0..count).map(|index| {
        let first = index * length / count;
        let end = ((index + 1) * length).div_ceil(count);
        source[first..end].iter().copied().fold(0.0, f32::max)
    }));
}

fn spread(levels: &mut [f32], factor: f32) {
    for i in 0..levels.len() - 1 {
        levels[i + 1] = levels[i + 1].max(levels[i] * factor);
    }
    for i in (1..levels.len()).rev() {
        levels[i - 1] = levels[i - 1].max(levels[i] * factor);
    }
}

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
    painter.rect_filled(rect, 0, p.bg);
    border(
        &painter,
        rect,
        if response.hovered() { p.acc } else { p.line },
    );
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
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 240.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0, p.bg);
    border(&painter, rect, p.line);
    let inner = rect.shrink(4.0);
    let step = inner.width() / frame.bands.len().max(1) as f32;
    let baseline = inner.bottom() - 12.0;
    let height = baseline - inner.top();
    let cell_height = 18.0;
    let rows = (height / cell_height).floor() as usize;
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
        let count = (level * rows as f32).round() as usize;
        for cell in 0..count {
            let fraction = cell as f32 / rows as f32;
            let top = baseline - (cell + 1) as f32 * cell_height;
            let color = band_color(p, fraction);
            if mode == SpectrumMode::Glyphs {
                let glyph = GLYPHS[(index * 7 + cell * 3 + tick) % GLYPHS.len()];
                painter.text(
                    pos2(x, top + cell_height / 2.0),
                    Align2::CENTER_CENTER,
                    glyph,
                    label_font(step.floor().clamp(8.0, 16.0)),
                    color,
                );
            } else {
                fill(
                    top,
                    cell_height - 4.0,
                    if cell + 1 == count { p.hi } else { color }.gamma_multiply(0.8),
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
                Stroke::new(1.0, p.dim),
            );
        }
    } else {
        for (index, frequency) in ["31", "125", "500", "2K", "8K", "16K"]
            .into_iter()
            .enumerate()
        {
            let x = inner.left() + 16.0 + index as f32 / 5.0 * (inner.width() - 32.0).max(0.0);
            painter.text(
                pos2(x, inner.bottom()),
                Align2::CENTER_BOTTOM,
                frequency,
                pixel_font(8.0),
                p.dim,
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
#[test]
fn display_optics_preserve_defaults_and_apply_band_count_sensitivity_and_spread() {
    let mut display = DisplaySpectrum::default();
    let frame = SpectrumFrame {
        bands: vec![0.0; 40],
        peaks: vec![0.0; 40],
        ..Default::default()
    };
    let mut sample = frame;
    sample.bands[12] = 0.5;
    sample.peaks[12] = 0.6;
    let default = display.update(sample.clone(), &Optics::default(), 0.03);
    assert_eq!(default.bands, sample.bands);
    assert_eq!(default.peaks, sample.peaks);
    let optics = Optics {
        bands: 64,
        sensitivity: 160,
        spread: 100,
        ..Optics::default()
    };
    let changed = display.update(sample, &optics, 0.03);
    assert_eq!(changed.bands.len(), 64);
    assert!(
        changed
            .bands
            .iter()
            .all(|&level| (0.0..=1.0).contains(&level))
    );
    assert!(
        changed
            .bands
            .iter()
            .any(|&level| (level - 0.8).abs() < 1e-6)
    );
    assert!(changed.bands.iter().filter(|&&level| level > 0.01).count() > 3);
}
