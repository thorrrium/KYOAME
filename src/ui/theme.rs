use std::{
    cell::RefCell,
    sync::atomic::{AtomicU32, Ordering},
};

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId,
    epaint::text::{Fonts, TextOptions},
};

use crate::{library::covers, persist::FontChoice};

pub const RAIN_POOLS: [(&str, &str); 4] = [
    ("kana", "アイウエオカキクケコサシスセソタチツテトナニヌネノ"),
    (
        "kanji",
        "信号残響蛍光受信待機周波数増幅同調覚書設計図降雨時刻活字明夜光記",
    ),
    ("lat", "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"),
    ("ext", "äöüß§/·:"),
];

thread_local! {
    static COVER_FONTS: RefCell<Fonts> = RefCell::new(Fonts::new(TextOptions::default(), fonts()));
}

static FONT_SCALE_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

pub fn font_scale() -> f32 {
    f32::from_bits(FONT_SCALE_BITS.load(Ordering::Relaxed))
}

pub fn set_font_scale(percent: u8) {
    let factor = f32::from(percent.clamp(80, 150)) / 100.0;
    FONT_SCALE_BITS.store(factor.to_bits(), Ordering::Relaxed);
}

pub fn scaled_size(base: f32) -> f32 {
    (base * font_scale()).round().max(7.0)
}

pub fn rasterize_glyph(glyph: &str) -> [u8; covers::BYTES] {
    COVER_FONTS.with_borrow_mut(|fonts| {
        fonts.begin_pass(TextOptions::default(), Default::default());
        let font = raw_label_font(48.0);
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
        let mut bitmap = [0; covers::BYTES];
        for glyph in galley.rows.iter().flat_map(|row| row.glyphs.iter()) {
            let [left, top] = glyph.uv_rect.min.map(usize::from);
            let [right, bottom] = glyph.uv_rect.max.map(usize::from);
            let width = (right - left).min(covers::SIDE);
            let height = (bottom - top).min(covers::SIDE);
            for sy in 0..height {
                for sx in 0..width {
                    let x = (covers::SIDE - width) / 2 + sx;
                    let y = (covers::SIDE - height) / 2 + sy;
                    let alpha =
                        f32::from(atlas.pixels[(top + sy) * atlas.size[0] + left + sx].a()) / 255.0;
                    if alpha > covers::bayer(x % 8, y % 8) * 0.6 {
                        let index = y * covers::SIDE + x;
                        bitmap[index / 8] |= 1 << (index % 8);
                    }
                }
            }
        }
        bitmap
    })
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub name: &'static str,
    pub family: &'static str,
    pub variant: &'static str,
    pub glyph: &'static str,
    pub is_light: bool,
    pub bg: Color32,
    pub pan: Color32,
    pub raised: Color32,
    pub line: Color32,
    pub dim: Color32,
    pub fg: Color32,
    pub hi: Color32,
    pub acc: Color32,
    pub ac2: Color32,
    pub warn: Color32,
    pub acc_ink: Color32,
    pub lcd_bg: Color32,
    pub lcd_fg: Color32,
    pub lcd_grid: Color32,
    pub shadow_hard: Color32,
    pub rim_light: Color32,
    pub grain: f32,
    pub scan: f32,
}

include!("palettes.rs");

pub fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    for (name, bytes) in [
        (
            "dot",
            include_bytes!("../../assets/fonts/DotGothic16-Regular.ttf").as_slice(),
        ),
        (
            "pixel",
            include_bytes!("../../assets/fonts/Silkscreen-Regular.ttf").as_slice(),
        ),
        (
            "plex",
            include_bytes!("../../assets/fonts/IBMPlexMono-Regular.ttf").as_slice(),
        ),
        (
            "cozette",
            include_bytes!("../../assets/fonts/CozetteVector.ttf").as_slice(),
        ),
        (
            "neodgm",
            include_bytes!("../../assets/fonts/NeoDunggeunmo.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
    }
    for (family, names) in [
        (FontFamily::Proportional, vec!["plex", "dot", "neodgm"]),
        (FontFamily::Monospace, vec!["plex", "dot", "neodgm"]),
        (
            FontFamily::Name("pixel".into()),
            vec!["pixel", "cozette", "dot", "plex", "neodgm"],
        ),
        (FontFamily::Name("dot".into()), vec!["dot", "plex", "neodgm"]),
        (
            FontFamily::Name("glyph-cozette".into()),
            vec!["cozette", "dot", "plex", "neodgm"],
        ),
        (
            FontFamily::Name("glyph-dot".into()),
            vec!["dot", "plex", "neodgm"],
        ),
        (
            FontFamily::Name("glyph-plex".into()),
            vec!["plex", "dot", "neodgm"],
        ),
        (
            FontFamily::Name("glyph-pixel".into()),
            vec!["pixel", "cozette", "dot", "plex", "neodgm"],
        ),
        // This family is used to filter the rain atlas without fallbacks.
        (FontFamily::Name("rain".into()), vec!["dot"]),
    ] {
        fonts
            .families
            .insert(family, names.into_iter().map(String::from).collect());
    }
    fonts
}

impl FontChoice {
    pub const ALL: [Self; 5] = [
        Self::Arisetsu,
        Self::Classic,
        Self::Dot,
        Self::Plex,
        Self::Pixel,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Arisetsu => "Арисэтцу (Cozette)",
            Self::Classic => "Классический",
            Self::Dot => "DotGothic16",
            Self::Plex => "IBM Plex Mono",
            Self::Pixel => "Silkscreen",
        }
    }
}

pub fn interface_fonts(choice: FontChoice) -> FontDefinitions {
    let mut fonts = fonts();
    let family = match choice {
        FontChoice::Classic => return fonts,
        FontChoice::Arisetsu => {
            let order: Vec<String> = ["cozette", "dot", "plex", "neodgm"]
                .into_iter()
                .map(String::from)
                .collect();
            for alias in [
                FontFamily::Proportional,
                FontFamily::Monospace,
                FontFamily::Name("dot".into()),
            ] {
                fonts.families.insert(alias, order.clone());
            }
            fonts.families.insert(
                FontFamily::Name("pixel".into()),
                ["pixel", "cozette", "dot", "plex", "neodgm"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
            );
            return fonts;
        }
        FontChoice::Dot => "glyph-dot",
        FontChoice::Plex => "glyph-plex",
        FontChoice::Pixel => "glyph-pixel",
    };
    let order = fonts.families[&FontFamily::Name(family.into())].clone();
    for alias in [
        FontFamily::Proportional,
        FontFamily::Monospace,
        FontFamily::Name("dot".into()),
        FontFamily::Name("pixel".into()),
    ] {
        fonts.families.insert(alias, order.clone());
    }
    fonts
}

pub fn glyph_font(size: f32, choice: FontChoice) -> FontId {
    let family = match choice {
        FontChoice::Arisetsu => "glyph-cozette",
        FontChoice::Classic | FontChoice::Dot => "glyph-dot",
        FontChoice::Plex => "glyph-plex",
        FontChoice::Pixel => "glyph-pixel",
    };
    FontId::new(size, FontFamily::Name(family.into()))
}

pub fn raw_label_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("dot".into()))
}

pub fn raw_pixel_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("pixel".into()))
}

pub fn ambient_glyph_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("glyph-dot".into()))
}

pub fn mono_font(size: f32) -> FontId {
    FontId::monospace(scaled_size(size))
}

pub fn label_font(size: f32) -> FontId {
    raw_label_font(scaled_size(size))
}

pub fn pixel_font(size: f32) -> FontId {
    raw_pixel_font(scaled_size(size))
}

pub fn apply(ctx: &egui::Context, palette: Palette, font_scale_pct: u8) {
    set_font_scale(font_scale_pct);
    let mut style = (*ctx.global_style()).clone();
    style.visuals = if palette.is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    style.visuals.override_text_color = Some(palette.fg);
    style.visuals.panel_fill = palette.pan;
    style.visuals.window_fill = palette.pan;
    style.visuals.extreme_bg_color = palette.bg;
    style.visuals.faint_bg_color = palette.line;
    style.visuals.selection.bg_fill = palette.acc;
    style.visuals.selection.stroke.color = palette.acc_ink;
    style.visuals.widgets.inactive.bg_fill = palette.raised;
    style.visuals.widgets.inactive.fg_stroke.color = palette.fg;
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::ZERO;
    style.visuals.widgets.hovered.bg_fill = palette.line;
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::ZERO;
    style.visuals.widgets.active.bg_fill = palette.acc;
    style.visuals.widgets.active.fg_stroke.color = palette.acc_ink;
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::ZERO;
    style.visuals.warn_fg_color = palette.warn;
    style
        .text_styles
        .insert(egui::TextStyle::Small, mono_font(10.0));
    style
        .text_styles
        .insert(egui::TextStyle::Body, mono_font(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, mono_font(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, label_font(13.0));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, label_font(22.0));
    ctx.set_global_style(style);
}
