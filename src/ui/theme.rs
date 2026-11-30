use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId};

use crate::persist::FontChoice;

#[derive(Clone, Copy)]
pub struct Palette {
    pub name: &'static str,
    pub glyph: &'static str,
    pub bg: Color32,
    pub pan: Color32,
    pub line: Color32,
    pub dim: Color32,
    pub fg: Color32,
    pub hi: Color32,
    pub acc: Color32,
    pub ac2: Color32,
    pub warn: Color32,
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
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
    }
    for (family, names) in [
        (FontFamily::Proportional, vec!["plex", "dot"]),
        (FontFamily::Monospace, vec!["plex", "dot"]),
        (
            FontFamily::Name("pixel".into()),
            vec!["pixel", "dot", "plex"],
        ),
        (FontFamily::Name("dot".into()), vec!["dot", "plex"]),
        (FontFamily::Name("glyph-dot".into()), vec!["dot", "plex"]),
        (FontFamily::Name("glyph-plex".into()), vec!["plex", "dot"]),
        (
            FontFamily::Name("glyph-pixel".into()),
            vec!["pixel", "dot", "plex"],
        ),
        // This family is used to filter the future rain atlas without fallbacks.
        (FontFamily::Name("rain".into()), vec!["dot"]),
    ] {
        fonts
            .families
            .insert(family, names.into_iter().map(String::from).collect());
    }
    fonts
}

impl FontChoice {
    pub const ALL: [Self; 4] = [Self::Classic, Self::Dot, Self::Plex, Self::Pixel];

    pub fn label(self) -> &'static str {
        match self {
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
        FontChoice::Classic | FontChoice::Dot => "glyph-dot",
        FontChoice::Plex => "glyph-plex",
        FontChoice::Pixel => "glyph-pixel",
    };
    FontId::new(size, FontFamily::Name(family.into()))
}

pub fn label_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("dot".into()))
}

pub fn pixel_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("pixel".into()))
}

pub fn apply(ctx: &egui::Context, palette: Palette) {
    let mut style = (*ctx.global_style()).clone();
    style.visuals = if palette.bg.r() > 128 {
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
    style.visuals.selection.stroke.color = palette.hi;
    style.visuals.widgets.inactive.bg_fill = palette.bg;
    style.visuals.widgets.inactive.fg_stroke.color = palette.fg;
    style.visuals.widgets.hovered.bg_fill = palette.line;
    style.visuals.widgets.active.bg_fill = palette.acc;
    style.visuals.warn_fg_color = palette.warn;
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::monospace(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, label_font(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, label_font(24.0));
    ctx.set_global_style(style);
}
