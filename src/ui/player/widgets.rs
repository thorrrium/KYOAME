use std::{sync::Arc, time::Duration};

use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

use crate::ui::theme::{Palette, label_font, pixel_font, raw_label_font};
use super::anim;

pub(super) fn volume_wheel(response: &Response) -> f32 {
    if !response.contains_pointer() {
        return 0.0;
    }
    response.ctx.input_mut(|input| {
        // Use the wheel events to keep the step independent of scroll smoothing.
        input.smooth_scroll_delta.y = 0.0;
        input
            .events
            .iter()
            .map(|event| match event {
                egui::Event::MouseWheel { delta, .. } if delta.y != 0.0 => 0.04 * delta.y.signum(),
                _ => 0.0,
            })
            .sum()
    })
}

#[cfg(test)]
#[test]
fn wheel_steps_only_when_the_pointer_is_over_the_volume_controls() {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::ui::theme::fonts());
    let frame = |events| {
        let mut controls = Rect::NOTHING;
        let mut change = 0.0;
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.horizontal(|ui| {
                    let p = crate::ui::theme::PALETTES[0];
                    let mute = button(ui, p, "VOL", false);
                    let scale = segments(ui, p, 74.0, 10.0, 14, 0.5);
                    let response = mute.union(scale);
                    controls = response.rect;
                    change = volume_wheel(&response);
                });
            },
        );
        output.textures_delta.clear();
        (controls, change)
    };
    let (controls, _) = frame(vec![]);
    let scroll = |pointer, steps: &[f32]| {
        let mut events = vec![egui::Event::PointerMoved(pointer)];
        events.extend(steps.iter().map(|&y| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, y),
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Wheel,
            phase: egui::TouchPhase::Move,
        }));
        frame(events).1
    };
    let button_point = pos2(controls.left() + 5.0, controls.center().y);
    let scale_point = pos2(controls.right() - 5.0, controls.center().y);
    assert_eq!(scroll(button_point, &[1.0]), 0.04);
    assert_eq!(scroll(scale_point, &[-1.0, -1.0]), -0.08);
    assert_eq!(
        scroll(controls.right_bottom() + vec2(20.0, 20.0), &[1.0]),
        0.0
    );
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Play,
    Pause,
    Previous,
    Next,
    Menu,
    Settings,
    Back,
    Close,
    Plus,
    Minimize,
    Maximize,
    Restore,
}

pub(super) fn icon(painter: &Painter, center: Pos2, icon: Icon, color: Color32) {
    let stroke = Stroke::new(1.25, color);
    let line = |a, b| painter.line_segment([center + a, center + b], stroke);
    let triangle = |offset: f32, direction: f32| {
        painter.add(Shape::convex_polygon(
            vec![
                center + vec2(offset - direction * 3.0, -4.0),
                center + vec2(offset - direction * 3.0, 4.0),
                center + vec2(offset + direction * 4.0, 0.0),
            ],
            color,
            Stroke::NONE,
        ))
    };
    match icon {
        Icon::Play => {
            triangle(0.0, 1.0);
        }
        Icon::Previous | Icon::Next => {
            let direction = if matches!(icon, Icon::Next) {
                1.0
            } else {
                -1.0
            };
            triangle(-3.0, direction);
            triangle(3.0, direction);
        }
        Icon::Pause => {
            for x in [-2.0, 2.0] {
                painter.rect_filled(
                    Rect::from_center_size(center + vec2(x, 0.0), vec2(2.0, 9.0)),
                    0,
                    color,
                );
            }
        }
        Icon::Menu => {
            for y in [-4.0, 0.0, 4.0] {
                line(vec2(-5.0, y), vec2(5.0, y));
            }
        }
        Icon::Settings => {
            painter.circle_stroke(center, 3.7, stroke);
            painter.circle_filled(center, 1.2, color);
            for index in 0..8 {
                let direction = egui::Vec2::angled(index as f32 * std::f32::consts::FRAC_PI_4);
                line(direction * 4.0, direction * 6.0);
            }
        }
        Icon::Back => {
            line(vec2(-5.0, 0.0), vec2(5.0, 0.0));
            line(vec2(-5.0, 0.0), vec2(-1.0, -4.0));
            line(vec2(-5.0, 0.0), vec2(-1.0, 4.0));
        }
        Icon::Close => {
            line(vec2(-4.0, -4.0), vec2(4.0, 4.0));
            line(vec2(-4.0, 4.0), vec2(4.0, -4.0));
        }
        Icon::Plus => {
            line(vec2(-4.0, 0.0), vec2(4.0, 0.0));
            line(vec2(0.0, -4.0), vec2(0.0, 4.0));
        }
        Icon::Minimize => {
            line(vec2(-4.5, 2.5), vec2(4.5, 2.5));
        }
        Icon::Maximize => {
            painter.rect_stroke(
                Rect::from_center_size(center, vec2(9.0, 9.0)),
                0.0,
                stroke,
                StrokeKind::Inside,
            );
        }
        Icon::Restore => {
            let front = Rect::from_center_size(center + vec2(-1.0, 1.0), vec2(7.0, 7.0));
            painter.rect_stroke(front, 0.0, stroke, StrokeKind::Inside);
            line(vec2(-1.5, -2.5), vec2(-1.5, -4.5));
            line(vec2(-1.5, -4.5), vec2(4.5, -4.5));
            line(vec2(4.5, -4.5), vec2(4.5, 1.5));
            line(vec2(4.5, 1.5), vec2(2.5, 1.5));
        }
    }
}

pub(super) fn button(ui: &mut Ui, p: Palette, title: &str, selected: bool) -> Response {
    let height = (28.0 * crate::ui::theme::font_scale()).round().max(24.0);
    button_with_height(ui, p, title, selected, height)
}

pub(super) fn button_with_height(
    ui: &mut Ui,
    p: Palette,
    title: &str,
    selected: bool,
    height: f32,
) -> Response {
    let font = if title.is_ascii() {
        pixel_font(9.0)
    } else {
        label_font(11.0)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font, p.fg);
    let desired = vec2((galley.size().x + 18.0).ceil(), height);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = ui.is_enabled() && (response.hovered() || response.has_focus());
    let on = anim::enabled(ui.ctx());
    let sel_t = anim::toggle(ui.ctx(), response.id.with("btn-sel"), selected, anim::FAST, on);
    let hov_t = anim::toggle(ui.ctx(), response.id.with("btn-hov"), hovered, anim::FAST, on);
    let base_fill = p.raised.lerp_to_gamma(p.pan.lerp_to_gamma(p.acc, 0.22), hov_t);
    let fill = base_fill.lerp_to_gamma(p.acc, sel_t);
    let stroke_color = p
        .line
        .lerp_to_gamma(p.acc, hov_t.max(sel_t));
    let text_color = if !ui.is_enabled() {
        p.dim
    } else {
        p.fg.lerp_to_gamma(p.acc_ink, sel_t)
    };
    ui.painter().rect_filled(rect, 0.0, fill);
    border(ui.painter(), rect, stroke_color);
    let origin = pos2(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().with_clip_rect(rect.shrink2(vec2(3.0, 0.0))).galley(origin, galley, text_color);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), title));
    response
}

pub(super) fn toggle_switch(ui: &mut Ui, p: Palette, title: &str, value: &mut bool) -> bool {
    let font = label_font(11.0);
    let state_text = if *value { "ВКЛ" } else { "ВЫКЛ" };
    let state_font = pixel_font(8.0);
    let state_galley = ui.painter().layout_no_wrap(state_text.into(), state_font.clone(), p.dim);
    let label_galley = ui.painter().layout_no_wrap(title.into(), font, p.fg);
    let badge_w = (state_galley.size().x + 10.0).ceil().max(38.0);
    let height = (24.0 * crate::ui::theme::font_scale()).round().max(22.0);
    let width = (label_galley.size().x + badge_w + 18.0).ceil();
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let hovered = response.hovered() || response.has_focus();
    let on = anim::enabled(ui.ctx());
    let val_t = anim::toggle(ui.ctx(), response.id.with("sw-val"), *value, anim::FAST, on);
    let hov_t = anim::toggle(ui.ctx(), response.id.with("sw-hov"), hovered, anim::FAST, on);
    let fill = p.raised.lerp_to_gamma(p.pan.lerp_to_gamma(p.acc, 0.14), val_t);
    ui.painter().rect_filled(rect, 0, fill);
    border(
        ui.painter(),
        rect,
        p.line.lerp_to_gamma(p.acc, val_t.max(hov_t)),
    );
    let badge = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(badge_w, height - 8.0));
    ui.painter()
        .rect_filled(badge, 0, p.bg.lerp_to_gamma(p.acc, val_t));
    ui.painter().text(
        badge.center(),
        Align2::CENTER_CENTER,
        state_text,
        state_font,
        p.dim.lerp_to_gamma(p.acc_ink, val_t),
    );
    ui.painter().galley(
        pos2(badge.right() + 7.0, rect.center().y - label_galley.size().y * 0.5),
        label_galley,
        p.fg.lerp_to_gamma(p.hi, val_t),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, true, *value, title)
    });
    if response.clicked() {
        *value = !*value;
        true
    } else {
        false
    }
}

pub(super) fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    p: Palette,
    options: &[(&str, T)],
    value: &mut T,
) -> bool {
    let mut changed = false;
    let height = (24.0 * crate::ui::theme::font_scale()).round().max(22.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for &(title, option) in options {
            if button_with_height(ui, p, title, *value == option, height).clicked()
                && *value != option
            {
                *value = option;
                changed = true;
            }
        }
    });
    changed
}

/// Draw an ARISETSU-G Level -1 recessed LCD well with a subtle 4px subpixel grid.
pub(super) fn paint_lcd_well(painter: &Painter, rect: Rect, p: Palette) {
    let clipped = painter.with_clip_rect(rect);
    clipped.rect_filled(rect, 0, p.lcd_bg);
    let step = 4.0;
    let stroke = Stroke::new(1.0, p.lcd_grid.gamma_multiply(0.45));
    let mut x = rect.left() + step;
    while x < rect.right() {
        clipped.vline(x, rect.y_range(), stroke);
        x += step;
    }
    let mut y = rect.top() + step;
    while y < rect.bottom() {
        clipped.hline(rect.x_range(), y, stroke);
        y += step;
    }
    // Inner recessed bevel: dark top/left shadow, subtle bottom/right rim.
    clipped.hline(rect.x_range(), rect.top() + 1.5, Stroke::new(1.0, p.shadow_hard));
    clipped.vline(rect.left() + 1.5, rect.y_range(), Stroke::new(1.0, p.shadow_hard));
    clipped.hline(rect.x_range(), rect.bottom() - 1.5, Stroke::new(1.0, p.rim_light));
    clipped.vline(rect.right() - 1.5, rect.y_range(), Stroke::new(1.0, p.rim_light));
    border(painter, rect, p.line);
}

/// Draw a chamfered row polygon (9px diagonal cut on the top-right corner) with a left stripe.
pub(super) fn paint_chamfered_row(painter: &Painter, rect: Rect, fill: Color32, stripe: Color32) {
    let cut = 9.0_f32.min(rect.height() * 0.4).min(rect.width() * 0.25);
    let points = vec![
        rect.left_top(),
        pos2(rect.right() - cut, rect.top()),
        pos2(rect.right(), rect.top() + cut),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    painter.add(Shape::convex_polygon(points, fill, Stroke::NONE));
    painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 0, stripe);
}

/// Draw vertical CJK margin glyphs (ARISETSU-G side rail accent).
pub(super) fn paint_vertical_kanji(
    painter: &Painter,
    x: f32,
    top: f32,
    bottom: f32,
    text: &str,
    p: Palette,
) {
    let font = raw_label_font(12.0);
    let step = 16.0;
    let color = p.dim.gamma_multiply(0.55);
    for (idx, ch) in text.chars().enumerate() {
        let y = top + idx as f32 * step;
        if y + step > bottom {
            break;
        }
        painter.text(pos2(x, y), Align2::CENTER_TOP, ch, font.clone(), color);
    }
}

pub(super) fn icon_button(
    ui: &mut Ui,
    p: Palette,
    glyph: Icon,
    label: &str,
    size: egui::Vec2,
    selected: bool,
) -> Response {
    let response = control(ui, p, size, selected);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    icon(
        ui.painter(),
        response.rect.center(),
        glyph,
        if !ui.is_enabled() {
            p.dim
        } else if selected {
            p.ac2
        } else {
            p.hi
        },
    );
    response.on_hover_text(label)
}

pub(super) fn labeled_icon(
    ui: &mut Ui,
    p: Palette,
    glyph: Icon,
    title: &str,
    selected: bool,
) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(title.into(), label_font(11.0), p.fg);
    let height = (28.0 * crate::ui::theme::font_scale()).round().max(24.0);
    let response = control(ui, p, vec2((galley.size().x + 34.0).ceil(), height), selected);
    let center = response.rect.left_center();
    icon(ui.painter(), center + vec2(13.0, 0.0), glyph, p.hi);
    let origin = center + vec2(25.0, -galley.size().y * 0.5);
    ui.painter().galley(origin, galley, p.fg);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
    response
}

fn control(ui: &mut Ui, p: Palette, size: egui::Vec2, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let accent = selected || response.hovered() || response.has_focus();
    let t = anim::toggle(
        ui.ctx(),
        response.id.with("ctrl-anim"),
        accent,
        anim::FAST,
        anim::enabled(ui.ctx()),
    );
    ui.painter().rect_filled(
        rect,
        0,
        p.bg.lerp_to_gamma(p.bg.lerp_to_gamma(p.acc, 0.19), t),
    );
    border(ui.painter(), rect, p.line.lerp_to_gamma(p.acc, t));
    response
}

pub(super) fn label(ui: &mut Ui, p: Palette, text: impl Into<String>, size: f32) {
    ui.label(RichText::new(text).font(label_font(size)).color(p.dim));
}

pub(super) fn trim(painter: &Painter, rect: Rect, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap.max_width = rect.width().max(0.0);
    job.wrap.max_rows = 1;
    let galley = painter.layout_job(job);
    let origin = pos2(rect.left(), rect.center().y - galley.size().y * 0.5);
    painter.with_clip_rect(rect).galley(origin, galley, color);
}

pub(super) fn marquee(ui: &Ui, rect: Rect, text: &str, font: FontId, color: Color32, elapsed: f32) {
    if rect.width() <= 0.0 || !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let galley = painter.layout_job(egui::text::LayoutJob::simple_singleline(
        text.into(),
        font,
        color,
    ));
    let origin = pos2(rect.left(), rect.center().y - galley.size().y * 0.5);
    if galley.size().x <= rect.width() {
        painter.galley(origin, galley, color);
        return;
    }
    paint_marquee(&painter, origin, galley, color, elapsed);
}

pub(super) fn paint_marquee(
    painter: &Painter,
    origin: Pos2,
    galley: Arc<egui::Galley>,
    color: Color32,
    elapsed: f32,
) {
    let period = (galley.job.text.chars().count() as f32 * 0.45).max(10.0);
    let distance = galley.size().x + 28.0;
    let offset = (elapsed % period / period * distance).floor();
    painter.galley(origin - vec2(offset, 0.0), galley.clone(), color);
    painter.galley(origin + vec2(distance - offset, 0.0), galley, color);
    painter
        .ctx()
        .request_repaint_after(Duration::from_millis(40));
}

pub(super) fn border(painter: &Painter, rect: Rect, color: Color32) {
    painter.rect_stroke(rect, 0, Stroke::new(1.0, color), StrokeKind::Inside);
}

#[derive(Clone, Copy)]
pub(super) struct CoverArt {
    pub(super) texture: egui::TextureId,
    pub(super) snap_60: bool,
}

pub(super) fn cover(
    ui: &mut Ui,
    p: Palette,
    side: f32,
    glyph: Option<&str>,
    image: Option<CoverArt>,
    sense: Sense,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), sense);
    ui.painter().rect_filled(rect, 0, p.bg);
    if let Some(image) = image {
        let available = (side - 4.0).max(1.0);
        let width = if image.snap_60 && available >= 60.0 {
            (available / 60.0).floor() * 60.0
        } else {
            available
        };
        ui.painter().image(
            image.texture,
            Rect::from_center_size(rect.center(), vec2(width, width)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        border(
            ui.painter(),
            rect,
            if response.hovered() && sense.senses_click() {
                p.acc
            } else {
                p.line
            },
        );
        return response;
    }
    border(ui.painter(), rect, p.line);
    // Draw a static replacement for cover art using the reference's glyph motif.
    let inset = (side * 0.12).round();
    border(
        ui.painter(),
        rect.shrink(inset),
        p.pan.lerp_to_gamma(p.line, 0.65),
    );
    let font = raw_label_font((side * 0.40).round());
    let glyph = glyph
        .filter(|glyph| {
            glyph
                .chars()
                .all(|ch| ui.fonts_mut(|fonts| fonts.has_glyph(&font, ch)))
        })
        .unwrap_or(if glyph.is_some() { p.glyph } else { "無" });
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, glyph, font, p.acc);
    response
}

pub(super) fn volume_dither(ui: &Ui, p: Palette, rect: Rect, volume: f32) {
    const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let width = (rect.width().round() as usize).max(1);
    let height = 16usize;
    let key = (
        width,
        (volume.clamp(0.0, 1.0) * 200.0).round() as u16,
        p.line,
        p.acc,
    );
    let ctx = ui.ctx();
    let texture_id = egui::Id::unique("volume-dither-texture");
    let cached = ctx.data(|data| {
        data.get_temp::<((usize, u16, Color32, Color32), egui::TextureHandle)>(texture_id)
            .filter(|(cached_key, _)| *cached_key == key)
            .map(|(_, cached_tex)| cached_tex)
    });
    let handle = if let Some(cached_tex) = cached {
        cached_tex
    } else {
        let mut pixels = vec![Color32::TRANSPARENT; width * height];
        for x in (0..width).step_by(3) {
            for y in 0..height {
                pixels[y * width + x] = p.line;
            }
        }
        let fill = ((width as f32 * volume.clamp(0.0, 1.0)).round() as usize).min(width);
        let threshold_bias = volume.clamp(0.0, 1.0).max(0.08);
        for y in 0..height {
            for x in 0..fill {
                if f32::from(BAYER[y % 4][x % 4]) / 16.0 < threshold_bias {
                    pixels[y * width + x] = p.acc;
                }
            }
        }
        let image = egui::ColorImage::new([width, height], pixels);
        let tex = ctx.load_texture("volume-dither", image, egui::TextureOptions::NEAREST);
        ctx.data_mut(|data| {
            data.insert_temp(texture_id, (key, tex.clone()));
        });
        tex
    };
    let start = rect.min.round();
    ui.painter().with_clip_rect(rect).image(
        handle.id(),
        Rect::from_min_size(start, vec2(width as f32, height as f32)),
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

pub(super) fn segments(
    ui: &mut Ui,
    p: Palette,
    width: f32,
    height: f32,
    count: usize,
    ratio: f64,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
    let step = width / count as f32;
    for index in 0..count {
        let left = (rect.left() + index as f32 * step).round();
        let right = (rect.left() + (index + 1) as f32 * step).round();
        if right > left {
            ui.painter().rect_filled(
                Rect::from_min_max(
                    pos2(left, rect.top()),
                    pos2((right - 1.0).max(left + 1.0), rect.bottom()),
                ),
                0,
                if (index as f64) < ratio * count as f64 {
                    p.acc
                } else {
                    p.line
                },
            );
        }
    }
    response
}

pub(super) fn pointer_ratio(response: &Response) -> Option<f64> {
    let point = response.interact_pointer_pos()?;
    Some(f64::from(
        ((point.x - response.rect.left()) / response.rect.width()).clamp(0.0, 1.0),
    ))
}

const KYOAME_MARK: [[u8; 16]; 17] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 2, 2, 2, 0, 1, 0, 1, 0, 0, 0],
    [0, 0, 0, 0, 2, 2, 2, 2, 2, 2, 2, 1, 0, 1, 0, 0],
    [0, 0, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 0, 0, 1, 0],
    [0, 0, 2, 2, 2, 0, 0, 0, 0, 0, 0, 2, 2, 1, 0, 0],
    [0, 2, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 1, 0],
    [0, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
    [2, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0],
    [2, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 0, 0],
    [2, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 1],
    [0, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0],
    [0, 2, 2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 0, 1],
    [0, 0, 2, 2, 2, 0, 0, 0, 0, 0, 2, 2, 0, 1, 0, 0],
    [0, 0, 2, 2, 2, 2, 2, 2, 2, 2, 0, 2, 2, 0, 1, 0],
    [0, 0, 0, 0, 2, 2, 2, 2, 2, 2, 2, 0, 0, 1, 0, 0],
    [0, 0, 0, 0, 0, 0, 2, 2, 2, 1, 0, 1, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0],
];

/// Paint the transparent monochrome KYŌAME 16×17 pixel-matrix emblem with left-to-right alpha fade.
pub(in crate::ui) fn paint_kyoame_mark(painter: &Painter, rect: Rect, p: Palette) {
    let cell = (rect.width() / 16.0).min(rect.height() / 17.0);
    if cell <= 0.0 {
        return;
    }
    let ox = rect.center().x - cell * 8.0;
    let oy = rect.center().y - cell * 8.5;
    for (r, row) in KYOAME_MARK.iter().enumerate() {
        for (c, &v) in row.iter().enumerate() {
            if v == 0 {
                continue;
            }
            let t = c as f32 / 15.0;
            let base_alpha = 0.96 - t * 0.48;
            let (sz, alpha) = if v == 2 {
                ((cell * 0.84).max(1.0), base_alpha)
            } else {
                ((cell * 0.60).max(1.0), base_alpha * 0.62)
            };
            let center = pos2(ox + (c as f32 + 0.5) * cell, oy + (r as f32 + 0.5) * cell);
            painter.rect_filled(
                Rect::from_center_size(center, vec2(sz, sz)),
                0.0,
                p.hi.gamma_multiply(alpha),
            );
        }
    }
}

/// ARISETSU editorial KYŌAME lockup: pixel emblem + KYŌAME with custom accent macron + 響雨 / キョウアメ.
pub(super) fn kyoame_brand(ui: &mut Ui, p: Palette, wide: bool, compact: bool) {
    let fs = crate::ui::theme::font_scale().clamp(1.0, 1.2);
    let mark_w = (22.0 * fs).round();
    let mark_h = (23.0 * fs).round();
    let word_font = pixel_font(11.0);
    let painter = ui.painter();
    let g_ky = painter.layout_no_wrap("KY".into(), word_font.clone(), p.hi);
    let g_o = painter.layout_no_wrap("O".into(), word_font.clone(), p.hi);
    let g_ame = painter.layout_no_wrap("AME".into(), word_font, p.hi);
    let word_w = g_ky.size().x + g_o.size().x + g_ame.size().x;
    let word_h = g_ky.size().y.max(g_o.size().y).max(g_ame.size().y);

    let g_kanji = (!compact).then(|| painter.layout_no_wrap("響雨".into(), raw_label_font(10.0), p.acc));
    let g_kana =
        (!compact && wide).then(|| painter.layout_no_wrap("キョウアメ".into(), raw_label_font(8.0), p.dim));
    let jp_w = match (&g_kanji, &g_kana) {
        (Some(k), Some(ka)) => k.size().x.max(ka.size().x),
        (Some(k), None) => k.size().x,
        _ => 0.0,
    };
    let sep_w = if compact { 0.0 } else { 13.0 };
    let total_w = mark_w + 6.0 + word_w + sep_w + jp_w + 2.0;
    let total_h = mark_h.max(word_h + 6.0).max(24.0);

    let (rect, response) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::hover());
    let mark_rect = Rect::from_min_size(
        pos2(rect.left(), rect.center().y - mark_h * 0.5),
        vec2(mark_w, mark_h),
    );
    paint_kyoame_mark(ui.painter(), mark_rect, p);

    let word_x = mark_rect.right() + 6.0;
    let word_y = rect.center().y - word_h * 0.5 + 1.0;
    let o_x = word_x + g_ky.size().x;
    let o_w = g_o.size().x;
    let ame_x = o_x + o_w;
    ui.painter().galley(pos2(word_x, word_y), g_ky, p.hi);
    ui.painter().galley(pos2(o_x, word_y), g_o, p.hi);
    ui.painter().galley(pos2(ame_x, word_y), g_ame, p.hi);

    // Signature accent macron bar over the "O" — avoids Silkscreen→Cozette fallback jump.
    let macron_w = (o_w * 0.78).max(5.0);
    let macron_h = if fs >= 1.15 { 2.0 } else { 1.5 };
    let macron_rect = Rect::from_center_size(
        pos2(o_x + o_w * 0.5, word_y - 2.0),
        vec2(macron_w, macron_h),
    );
    ui.painter().rect_filled(macron_rect, 0.0, p.acc);

    if let Some(kanji) = g_kanji {
        let sep_x = word_x + word_w + 6.0;
        let sep_half = (total_h * 0.40).min(10.0);
        ui.painter().vline(
            sep_x,
            (rect.center().y - sep_half)..=(rect.center().y + sep_half),
            Stroke::new(1.0, p.line),
        );
        let jp_x = sep_x + 7.0;
        if let Some(kana) = g_kana {
            let stack_h = kanji.size().y + kana.size().y - 1.0;
            let top_y = rect.center().y - stack_h * 0.5;
            ui.painter().galley(pos2(jp_x, top_y), kanji, p.acc);
            ui.painter()
                .galley(pos2(jp_x, rect.center().y + stack_h * 0.5 - kana.size().y), kana, p.dim);
        } else {
            let ky = rect.center().y - kanji.size().y * 0.5;
            ui.painter().galley(pos2(jp_x, ky), kanji, p.acc);
        }
    }
    response.on_hover_text("KYŌAME (Кёамэ · 響雨 / 狂雨) — ARISETSU");
}

pub(super) fn titlebar_drag_area(ui: &mut Ui, rect: Rect, id: &str) {
    let response = ui.interact(rect, egui::Id::unique(id), Sense::click_and_drag());
    if response.double_clicked_by(egui::PointerButton::Primary) {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

fn window_control_button(
    ui: &mut Ui,
    p: Palette,
    glyph: Icon,
    tooltip: &str,
    close: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
    let hovered = response.hovered();
    let down = response.is_pointer_button_down_on();
    let hov_t = anim::toggle(
        ui.ctx(),
        response.id.with("wc-hov"),
        hovered || down,
        anim::FAST,
        anim::enabled(ui.ctx()),
    );
    let target_bg = if close {
        if down {
            p.warn.lerp_to_gamma(p.bg, 0.20)
        } else {
            p.warn
        }
    } else {
        p.pan.lerp_to_gamma(p.acc, if down { 0.30 } else { 0.18 })
    };
    let target_fg = if close {
        if p.is_light { p.bg } else { p.hi }
    } else {
        p.hi
    };
    let target_border = if close { p.warn } else { p.acc };
    if hov_t > 0.01 {
        ui.painter()
            .rect_filled(rect, 0.0, target_bg.gamma_multiply(hov_t));
        ui.painter().rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, target_border.gamma_multiply(hov_t)),
            StrokeKind::Inside,
        );
    }
    let fg = p.fg.lerp_to_gamma(target_fg, hov_t);
    icon(ui.painter(), rect.center(), glyph, fg);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tooltip));
    response.on_hover_text(tooltip)
}

pub(super) fn window_controls(ui: &mut Ui, p: Palette) {
    let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
    if window_control_button(ui, p, Icon::Close, "Закрыть", true).clicked() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
    let (max_icon, max_tip) = if maximized {
        (Icon::Restore, "Восстановить")
    } else {
        (Icon::Maximize, "Развернуть")
    };
    if window_control_button(ui, p, max_icon, max_tip, false).clicked() {
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    if window_control_button(ui, p, Icon::Minimize, "Свернуть", false).clicked() {
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
    let (sep_rect, _) = ui.allocate_exact_size(vec2(6.0, 26.0), Sense::hover());
    ui.painter().vline(
        sep_rect.center().x,
        (sep_rect.center().y - 9.0)..=(sep_rect.center().y + 9.0),
        Stroke::new(1.0, p.line),
    );
}

fn resize_direction_for_pos(screen: Rect, pos: Pos2) -> Option<egui::ResizeDirection> {
    if !screen.contains(pos) {
        return None;
    }
    let top_edge = 4.0;
    let side_edge = 6.0;
    let corner = 12.0;
    let near_left = pos.x - screen.left() <= side_edge;
    let near_right = screen.right() - pos.x <= side_edge;
    let near_top = pos.y - screen.top() <= top_edge;
    let near_bottom = screen.bottom() - pos.y <= side_edge;
    let corner_left = pos.x - screen.left() <= corner;
    let corner_right = screen.right() - pos.x <= corner;
    let corner_top = pos.y - screen.top() <= corner;
    let corner_bottom = screen.bottom() - pos.y <= corner;
    use egui::ResizeDirection;
    if (near_left && corner_top) || (near_top && corner_left) {
        Some(ResizeDirection::NorthWest)
    } else if (near_right && corner_top) || (near_top && corner_right) {
        Some(ResizeDirection::NorthEast)
    } else if (near_left && corner_bottom) || (near_bottom && corner_left) {
        Some(ResizeDirection::SouthWest)
    } else if (near_right && corner_bottom) || (near_bottom && corner_right) {
        Some(ResizeDirection::SouthEast)
    } else if near_top {
        Some(ResizeDirection::North)
    } else if near_bottom {
        Some(ResizeDirection::South)
    } else if near_left {
        Some(ResizeDirection::West)
    } else if near_right {
        Some(ResizeDirection::East)
    } else {
        None
    }
}

pub(super) fn window_resize_and_border(ctx: &egui::Context, p: Palette, screen: Rect) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let border_painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("custom-window-border"),
    ));
    border_painter.rect_stroke(
        screen,
        0.0,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    let Some(direction) = resize_direction_for_pos(screen, pos) else {
        return;
    };
    if ctx.egui_is_using_pointer() {
        return;
    }
    let cursor = match direction {
        egui::ResizeDirection::NorthWest | egui::ResizeDirection::SouthEast => {
            egui::CursorIcon::ResizeNwSe
        }
        egui::ResizeDirection::NorthEast | egui::ResizeDirection::SouthWest => {
            egui::CursorIcon::ResizeNeSw
        }
        egui::ResizeDirection::North | egui::ResizeDirection::South => {
            egui::CursorIcon::ResizeVertical
        }
        egui::ResizeDirection::West | egui::ResizeDirection::East => {
            egui::CursorIcon::ResizeHorizontal
        }
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod dither_tests {
    use super::*;

    #[test]
    fn volume_dither_renders_without_reentrant_lock_deadlock() {
        let ctx = egui::Context::default();
        let p = crate::ui::theme::PALETTES[0];
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(220.0, 16.0));
        let mut output = ctx.run_ui(Default::default(), |ui| {
            volume_dither(ui, p, rect, 0.5);
            volume_dither(ui, p, rect, 0.5);
            volume_dither(ui, p, rect, 0.75);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn resize_direction_detects_edges_corners_and_interior() {
        use egui::ResizeDirection;
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0));
        assert_eq!(
            resize_direction_for_pos(screen, pos2(2.0, 2.0)),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            resize_direction_for_pos(screen, pos2(998.0, 2.0)),
            Some(ResizeDirection::NorthEast)
        );
        assert_eq!(
            resize_direction_for_pos(screen, pos2(2.0, 598.0)),
            Some(ResizeDirection::SouthWest)
        );
        assert_eq!(
            resize_direction_for_pos(screen, pos2(998.0, 598.0)),
            Some(ResizeDirection::SouthEast)
        );
        assert_eq!(
            resize_direction_for_pos(screen, pos2(500.0, 2.0)),
            Some(ResizeDirection::North)
        );
        assert_eq!(
            resize_direction_for_pos(screen, pos2(500.0, 598.0)),
            Some(ResizeDirection::South)
        );
        assert_eq!(
            resize_direction_for_pos(screen, pos2(2.0, 300.0)),
            Some(ResizeDirection::West)
        );
        assert_eq!(
            resize_direction_for_pos(screen, pos2(998.0, 300.0)),
            Some(ResizeDirection::East)
        );
        assert_eq!(resize_direction_for_pos(screen, pos2(500.0, 300.0)), None);
        assert_eq!(resize_direction_for_pos(screen, pos2(-5.0, 300.0)), None);
    }
}
