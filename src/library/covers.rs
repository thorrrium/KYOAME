use std::{io::Cursor, sync::OnceLock};

use crate::persist::CoverStyle;

pub const SIDE: usize = 60;
pub const BYTES: usize = SIDE * SIDE / 8;

/// Decoded RGBA image independent of any UI framework.
#[derive(Clone)]
pub struct RgbaImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: usize, height: usize, rgba: Vec<u8>) -> Self {
        debug_assert_eq!(rgba.len(), width * height * 4);
        Self {
            width,
            height,
            rgba,
        }
    }

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.width + x) * 4;
        [
            self.rgba[i],
            self.rgba[i + 1],
            self.rgba[i + 2],
            self.rgba[i + 3],
        ]
    }
}

static RASTERIZER: OnceLock<fn(&str) -> [u8; BYTES]> = OnceLock::new();

/// Register a UI-provided glyph rasterizer so `src/library/` stays free of `egui`.
pub fn set_glyph_rasterizer(rasterizer: fn(&str) -> [u8; BYTES]) {
    let _ = RASTERIZER.set(rasterizer);
}

pub(super) fn decode(bytes: &[u8]) -> Option<RgbaImage> {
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
    Some(RgbaImage::new(
        image.width() as usize,
        image.height() as usize,
        image.into_raw(),
    ))
}

pub fn artwork_color(image: &RgbaImage) -> Option<[u8; 3]> {
    let mut sum = [0.0; 3];
    let mut weight = 0.0;
    for px in image.rgba.as_chunks::<4>().0.iter().step_by(13) {
        let (r, g, b, alpha) = (px[0], px[1], px[2], px[3]);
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
    Some(sum.map(|value| (value / weight).round() as u8))
}

fn luminance(color: [u8; 3]) -> u32 {
    2126 * u32::from(color[0]) + 7152 * u32::from(color[1]) + 722 * u32::from(color[2])
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (f32::from(a[0]) + (f32::from(b[0]) - f32::from(a[0])) * t).round() as u8,
        (f32::from(a[1]) + (f32::from(b[1]) - f32::from(a[1])) * t).round() as u8,
        (f32::from(a[2]) + (f32::from(b[2]) - f32::from(a[2])) * t).round() as u8,
    ]
}

/// Dither a cover image to a square RGBA bitmap.
///
/// When `xerox_paper_ink` is `Some((paper, ink, accent))`, applies a crisp 1-bit
/// xerox threshold (with subtle risograph accent edges) designed for light themes.
pub fn dither(
    source: &RgbaImage,
    style: CoverStyle,
    palette_ramp: [[u8; 3]; 3],
    art_color: Option<[u8; 3]>,
    xerox_paper_ink: Option<([u8; 3], [u8; 3], [u8; 3])>,
) -> RgbaImage {
    let side = usize::from(style.resolution);
    let (width, height) = (source.width, source.height);
    let crop = width.min(height).max(1);
    let left = (width - crop) / 2;
    let top = (height - crop) / 2;
    let matrix = usize::from(style.matrix);
    let mut out = Vec::with_capacity(side * side * 4);

    if let Some((paper, ink, accent)) = xerox_paper_ink {
        for index in 0..side * side {
            let (x, y) = (index % side, index / side);
            let sample = source.pixel(
                left + (2 * x + 1) * crop / (2 * side),
                top + (2 * y + 1) * crop / (2 * side),
            );
            let lum = luminance([sample[0], sample[1], sample[2]]) as f32 / 2_550_000.0;
            let t = lum + (threshold(x, y, matrix) - 0.5) * 0.34;
            let rgb = if t < 0.44 {
                ink
            } else if t < 0.50 && (x + y).is_multiple_of(5) {
                accent
            } else {
                paper
            };
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        return RgbaImage::new(side, side, out);
    }

    let mut ramp = if style.use_art_color {
        let accent = art_color.unwrap_or(palette_ramp[1]);
        [
            lerp_rgb([8, 9, 18], accent, 0.18),
            accent,
            lerp_rgb(accent, [255, 255, 255], 0.8),
        ]
    } else {
        palette_ramp
    };
    ramp.sort_by_key(|&color| luminance(color));
    let [dark, accent, light] = ramp;
    let gradations = usize::from(style.tones.max(2) - 1);
    let colors: Vec<[u8; 3]> = (0..=gradations)
        .map(|i| {
            let t = i as f32 / gradations as f32;
            if t < 0.5 {
                lerp_rgb(dark, accent, t * 2.0)
            } else {
                lerp_rgb(accent, light, t * 2.0 - 1.0)
            }
        })
        .collect();

    for index in 0..side * side {
        let (x, y) = (index % side, index / side);
        let sample = source.pixel(
            left + (2 * x + 1) * crop / (2 * side),
            top + (2 * y + 1) * crop / (2 * side),
        );
        let brightness = luminance([sample[0], sample[1], sample[2]]) as f32 / 2_550_000.0;
        let tone = (brightness * gradations as f32 + threshold(x, y, matrix)) as usize;
        let rgb = colors[tone.min(gradations)];
        out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    RgbaImage::new(side, side, out)
}

pub(super) fn rasterize(glyph: &str) -> [u8; BYTES] {
    if let Some(rasterizer) = RASTERIZER.get() {
        return rasterizer(glyph);
    }
    // Minimal pure-Rust fallback when running headless without UI registration.
    let mut bitmap = [0; BYTES];
    for y in 10..SIDE - 10 {
        for x in 10..SIDE - 10 {
            let border = x == 10 || x == SIDE - 11 || y == 10 || y == SIDE - 11;
            let diag = x == y || x + y == SIDE - 1;
            if border || (diag && (x + y).is_multiple_of(2)) {
                let index = y * SIDE + x;
                bitmap[index / 8] |= 1 << (index % 8);
            }
        }
    }
    bitmap
}

pub fn bayer(x: usize, y: usize) -> f32 {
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
            assert_eq!((decoded.width, decoded.height), (48, 40));
            assert!(artwork_color(&decoded).is_some_and(|[r, _, b]| b > r + 90));
        }
        assert!(decode(b"broken cover").is_none());
        Ok(())
    }

    #[test]
    fn dither_quantizes_to_requested_tones_and_resolution() {
        let mut rgba = Vec::with_capacity(256 * 256 * 4);
        for _ in 0..256 {
            for g in 0u8..=255 {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        let source = RgbaImage::new(256, 256, rgba);
        let ramp = [[18, 20, 29], [60, 70, 235], [225, 225, 233]];
        for (matrix, tones) in [(4, 3), (8, 5)] {
            let result = dither(
                &source,
                CoverStyle {
                    matrix,
                    tones,
                    resolution: 128,
                    ..CoverStyle::default()
                },
                ramp,
                None,
                None,
            );
            assert_eq!((result.width, result.height), (128, 128));
            let used: std::collections::HashSet<_> = result
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|px| [px[0], px[1], px[2]])
                .collect();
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
        let dark_ramp = dither(&source, CoverStyle::default(), ramp, None, None);
        let dark = dark_ramp.pixel(0, 0);
        let light = dark_ramp.pixel(dark_ramp.width - 1, 0);
        assert!(luminance([dark[0], dark[1], dark[2]]) < luminance([light[0], light[1], light[2]]));
    }

    #[test]
    fn xerox_light_dither_uses_paper_ink_and_optional_accent() {
        let mut rgba = Vec::with_capacity(64 * 64 * 4);
        for _ in 0..64 {
            for x in 0..64 {
                let g = (x * 4) as u8;
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        let source = RgbaImage::new(64, 64, rgba);
        let paper = [240, 237, 231];
        let ink = [20, 19, 20];
        let accent = [194, 22, 40];
        let result = dither(
            &source,
            CoverStyle {
                resolution: 64,
                ..CoverStyle::default()
            },
            [paper, accent, ink],
            None,
            Some((paper, ink, accent)),
        );
        let used: std::collections::HashSet<_> = result
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| [px[0], px[1], px[2]])
            .collect();
        assert!(used.contains(&paper));
        assert!(used.contains(&ink));
        assert!(used.iter().all(|c| *c == paper || *c == ink || *c == accent));
    }
}
