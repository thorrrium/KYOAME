use std::cell::RefCell;

use eframe::egui::{
    Color32,
    epaint::text::{Fonts, TextOptions},
};

use crate::ui::theme::{self, label_font};

pub const SIDE: usize = 60;
pub const BYTES: usize = SIDE * SIDE / 8;

pub(super) fn decode(bytes: &[u8]) -> Option<eframe::egui::ColorImage> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return None;
    }
    let icon = eframe::icon_data::from_png_bytes(bytes).ok()?;
    Some(eframe::egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    ))
}

thread_local! {
    static FONTS: RefCell<Fonts> = RefCell::new(Fonts::new(TextOptions::default(), theme::fonts()));
}

pub(super) fn rasterize(glyph: &str) -> [u8; BYTES] {
    FONTS.with_borrow_mut(|fonts| {
        fonts.begin_pass(TextOptions::default(), Default::default());
        let font = label_font(48.0);
        let glyph = if glyph.chars().all(|ch| fonts.has_glyph(&font, ch)) {
            glyph
        } else {
            "無"
        };
        let galley =
            fonts
                .with_pixels_per_point(1.0)
                .layout_no_wrap(glyph.into(), font, Color32::WHITE);
        let atlas = fonts.texture_atlas().image();
        let mut bitmap = [0; BYTES];
        for glyph in galley.rows.iter().flat_map(|row| row.glyphs.iter()) {
            let [left, top] = glyph.uv_rect.min.map(usize::from);
            let [right, bottom] = glyph.uv_rect.max.map(usize::from);
            let width = (right - left).min(SIDE);
            let height = (bottom - top).min(SIDE);
            for sy in 0..height {
                for sx in 0..width {
                    let x = (SIDE - width) / 2 + sx;
                    let y = (SIDE - height) / 2 + sy;
                    let alpha =
                        f32::from(atlas.pixels[(top + sy) * atlas.size[0] + left + sx].a()) / 255.0;
                    if alpha > bayer(x % 8, y % 8) * 0.6 {
                        let index = y * SIDE + x;
                        bitmap[index / 8] |= 1 << (index % 8);
                    }
                }
            }
        }
        bitmap
    })
}

fn bayer(x: usize, y: usize) -> f32 {
    let value = (0..3).fold(0, |v, bit| {
        (v << 2) | ((((x ^ y) >> bit) & 1) << 1) | ((y >> bit) & 1)
    });
    (value as f32 + 0.5) / 64.0
}
