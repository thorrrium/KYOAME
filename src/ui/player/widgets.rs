use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

use crate::ui::theme::{Palette, label_font, pixel_font};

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
    }
}

pub(super) fn button(ui: &mut Ui, p: Palette, title: &str, selected: bool) -> Response {
    button_with_height(ui, p, title, selected, 28.0)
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
    ui.add(
        egui::Button::new(RichText::new(title).font(font))
            .corner_radius(0)
            .fill(if selected {
                p.bg.lerp_to_gamma(p.acc, 0.19)
            } else {
                p.bg
            })
            .stroke(Stroke::new(1.0, if selected { p.acc } else { p.line }))
            .min_size(vec2(0.0, height)),
    )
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
    let response = control(ui, p, vec2((galley.size().x + 34.0).ceil(), 28.0), selected);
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
    ui.painter().rect_filled(
        rect,
        0,
        if accent {
            p.bg.lerp_to_gamma(p.acc, 0.19)
        } else {
            p.bg
        },
    );
    border(ui.painter(), rect, if accent { p.acc } else { p.line });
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

pub(super) fn border(painter: &Painter, rect: Rect, color: Color32) {
    painter.rect_stroke(rect, 0, Stroke::new(1.0, color), StrokeKind::Inside);
}

pub(super) fn cover(
    ui: &mut Ui,
    p: Palette,
    side: f32,
    glyph: Option<&str>,
    image: Option<egui::TextureId>,
    sense: Sense,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), sense);
    ui.painter().rect_filled(rect, 0, p.bg);
    if let Some(image) = image {
        let available = (side - 4.0).max(1.0);
        let width = if available >= 60.0 {
            (available / 60.0).floor() * 60.0
        } else {
            available
        };
        ui.painter().image(
            image,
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
    let font = label_font((side * 0.40).round());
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
    let painter = ui.painter().with_clip_rect(rect);
    let start = rect.min.round();
    for x in (0..rect.width() as usize).step_by(3) {
        painter.rect_filled(
            Rect::from_min_size(start + vec2(x as f32, 0.0), vec2(1.0, 16.0)),
            0,
            p.line,
        );
    }
    for y in 0..16 {
        for x in 0..(rect.width() * volume).round() as usize {
            if f32::from(BAYER[y % 4][x % 4]) / 16.0 < volume.max(0.08) {
                painter.rect_filled(
                    Rect::from_min_size(start + vec2(x as f32, y as f32), vec2(1.0, 1.0)),
                    0,
                    p.acc,
                );
            }
        }
    }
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
