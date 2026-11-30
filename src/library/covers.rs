use std::{cell::RefCell, io::Cursor};

use eframe::egui::{
    Color32,
    epaint::text::{Fonts, TextOptions},
};

use crate::{
    persist::CoverStyle,
    ui::theme::{self, Palette, label_font},
};

pub const SIDE: usize = 60;
pub const BYTES: usize = SIDE * SIDE / 8;

pub(super) fn decode(bytes: &[u8]) -> Option<eframe::egui::ColorImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let image = if image.width() > 720 || image.height() > 720 {
        image.thumbnail(720, 720)
    } else {
        image
    }
    .into_rgba8();
    Some(eframe::egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        &image,
    ))
}

pub fn artwork_color(image: &eframe::egui::ColorImage) -> Option<Color32> {
    let mut sum = [0.0; 3];
    let mut weight = 0.0;
    for pixel in image.pixels.iter().step_by(13) {
        let [r, g, b, alpha] = pixel.to_srgba_unmultiplied();
        let high = r.max(g).max(b);
        let low = r.min(g).min(b);
        if high < 35 || low > 231 {
            continue;
        }
        let w = f32::from(high - low) * f32::from(high.min(190)) * f32::from(alpha);
        for (sum, value) in sum.iter_mut().zip([r, g, b]) {
            *sum += f32::from(value) * w;
        }
        weight += w;
    }
    if weight == 0.0 {
        return None;
    }
    let [r, g, b] = sum.map(|value| (value / weight).round() as u8);
    Some(Color32::from_rgb(r, g, b))
}

fn luminance(color: Color32) -> u32 {
    2126 * u32::from(color.r()) + 7152 * u32::from(color.g()) + 722 * u32::from(color.b())
}

pub fn dither(
    source: &eframe::egui::ColorImage,
    style: CoverStyle,
    palette: Palette,
    art_color: Option<Color32>,
) -> eframe::egui::ColorImage {
    let side = usize::from(style.resolution);
    let [width, height] = source.size;
    let crop = width.min(height);
    let left = (width - crop) / 2;
    let top = (height - crop) / 2;
    let mut ramp = if style.use_art_color {
        let accent = art_color.unwrap_or(palette.acc);
        [
            Color32::from_rgb(8, 9, 18).lerp_to_gamma(accent, 0.18),
            accent,
            accent.lerp_to_gamma(Color32::WHITE, 0.8),
        ]
    } else {
        [palette.bg, palette.acc, palette.hi]
    };
    ramp.sort_by_key(|&color| luminance(color));
    let [dark, accent, light] = ramp;
    let gradations = usize::from(style.tones - 1);
    let colors: Vec<_> = (0..=gradations)
        .map(|i| {
            let t = i as f32 / gradations as f32;
            if t < 0.5 {
                dark.lerp_to_gamma(accent, t * 2.0)
            } else {
                accent.lerp_to_gamma(light, t * 2.0 - 1.0)
            }
        })
        .collect();
    let matrix = usize::from(style.matrix);
    let pixels = (0..side * side)
        .map(|index| {
            let (x, y) = (index % side, index / side);
            let sample = source[(
                left + (2 * x + 1) * crop / (2 * side),
                top + (2 * y + 1) * crop / (2 * side),
            )];
            let brightness = luminance(sample) as f32 / luminance(Color32::WHITE) as f32;
            let tone = (brightness * gradations as f32 + threshold(x, y, matrix)) as usize;
            colors[tone.min(gradations)]
        })
        .collect();
    eframe::egui::ColorImage::new([side, side], pixels)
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
    threshold(x, y, 8)
}

fn threshold(x: usize, y: usize, matrix: usize) -> f32 {
    let value = (0..matrix.trailing_zeros()).fold(0, |v, bit| {
        (v << 2) | ((((x ^ y) >> bit) & 1) << 1) | ((y >> bit) & 1)
    });
    (value as f32 + 0.5) / (matrix * matrix) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_jpeg_decode_and_provide_a_cover_accent() -> image::ImageResult<()> {
        let base = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            48,
            40,
            image::Rgb([26, 107, 192]),
        ));
        for format in [image::ImageFormat::Png, image::ImageFormat::Jpeg] {
            let mut encoded = Cursor::new(Vec::new());
            base.write_to(&mut encoded, format)?;
            let decoded = decode(encoded.get_ref()).expect("supported cover");
            assert_eq!(decoded.size, [48, 40]);
            assert!(artwork_color(&decoded).is_some_and(|color| color.b() > color.r() + 90));
        }
        assert!(decode(b"broken cover").is_none());
        Ok(())
    }

    #[test]
    fn dither_quantizes_to_requested_tones_and_resolution() {
        let pixels = (0..256)
            .flat_map(|_| (0..=255).map(Color32::from_gray))
            .collect();
        let source = eframe::egui::ColorImage::new([256, 256], pixels);
        for (matrix, tones) in [(4, 3), (8, 5)] {
            let result = dither(
                &source,
                CoverStyle {
                    matrix,
                    tones,
                    resolution: 128,
                    ..CoverStyle::default()
                },
                theme::PALETTES[0],
                None,
            );
            assert_eq!(result.size, [128, 128]);
            let used: std::collections::HashSet<_> = result.pixels.into_iter().collect();
            assert_eq!(used.len(), usize::from(tones));
            let entries: std::collections::HashSet<_> = (0..matrix)
                .flat_map(|y| {
                    (0..matrix).map(move |x| {
                        threshold(usize::from(x), usize::from(y), usize::from(matrix)).to_bits()
                    })
                })
                .collect();
            assert_eq!(entries.len(), usize::from(matrix).pow(2));
        }
        for &palette in &theme::PALETTES {
            let result = dither(&source, CoverStyle::default(), palette, None);
            let dark = result[(0, 0)];
            let light = result[(result.size[0] - 1, 0)];
            assert!(luminance(dark) < luminance(light), "{}", palette.name);
        }
    }
}
