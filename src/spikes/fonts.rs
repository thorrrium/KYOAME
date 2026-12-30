use std::{collections::BTreeSet, fmt::Write};

use eframe::egui::{self, FontFamily, FontId};

use crate::ui::theme::{self, RAIN_POOLS};

fn describe(chars: &BTreeSet<char>) -> String {
    if chars.is_empty() {
        return "нет".into();
    }
    chars
        .iter()
        .map(|ch| format!("{ch} (U+{:04X})", *ch as u32))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn report() -> String {
    let ctx = egui::Context::default();
    ctx.set_fonts(theme::fonts());
    let mut report = String::from("# Покрытие встроенных шрифтов\n\n");
    let mut output = ctx.run_ui(Default::default(), |ui| {
        let ctx = ui.ctx();
        ctx.fonts_mut(|fonts| {
            let body = FontId::monospace(12.0);
            let rain = FontId::new(16.0, FontFamily::Name("rain".into()));
            let mut corpus = include_str!("../../assets/reference-strings.txt").to_owned();
            // Include every stage-0 UI literal directly from its owning source.
            corpus.push_str(include_str!("../ui/app.rs"));
            for palette in theme::PALETTES {
                corpus.push_str(palette.glyph);
                corpus.push_str(palette.name);
            }
            let excluded: BTreeSet<_> = corpus.chars().filter(|ch| ('\u{ac00}'..='\u{d7af}').contains(ch)).collect();
            let checked: BTreeSet<_> = corpus.chars().filter(|ch| !ch.is_control() && !excluded.contains(ch)).collect();
            let missing: BTreeSet<_> = checked.iter().copied().filter(|ch| !fonts.has_glyph(&body, *ch)).collect();
            writeln!(report, "Источник: видимый текст и атрибуты HTML, строковые литералы JavaScript (включая каомодзи и тосты), весь текст окна стадии 0, 13 палитр. Это надмножество строк интерфейса.\n\nПроверено уникальных символов: {}.\n\nНе покрыты цепочкой Plex Mono → DotGothic16: {}.\n\nХангыль исключён из v1: {}.\n", checked.len(), describe(&missing), describe(&excluded)).unwrap();
            for (name, pool) in RAIN_POOLS {
                let rejected: BTreeSet<_> = pool.chars().filter(|ch| !fonts.has_glyph(&rain, *ch)).collect();
                let atlas: String = pool.chars().filter(|ch| fonts.has_glyph(&rain, *ch)).collect();
                writeln!(report, "Пул `{name}`: отброшены {}; допустимый атлас: `{atlas}`.\n", describe(&rejected)).unwrap();
            }
            writeln!(report, "Silkscreen применяется только к латинице/цифрам; русские подписи используют DotGothic16 → Plex Mono. Системные и стандартные egui-шрифты отключены.\n\nКоманда повторения: `cargo run -- --font-report`.\n").unwrap();
        });
    });
    output.textures_delta.clear();
    report.trim_end().to_owned() + "\n"
}

fn stage_five_coverage() -> (usize, BTreeSet<char>) {
    // Source files form a superset of the built-in strings. User filenames and
    // OS-provided device names are open-ended and are outside this check.
    let mut checked = BTreeSet::new();
    for source in [
        include_str!("../main.rs"),
        include_str!("../ui/media.rs"),
        include_str!("../ui/player.rs"),
        include_str!("../ui/player/layout.rs"),
        include_str!("../ui/player/home_page.rs"),
        include_str!("../ui/player/focus_page.rs"),
        include_str!("../ui/player/lyrics_view.rs"),
        include_str!("../ui/player/wave.rs"),
        include_str!("../ui/player/anim.rs"),
        include_str!("../ui/player/settings_page.rs"),
        include_str!("../ui/player/optics_settings.rs"),
        include_str!("../ui/theme.rs"),
        include_str!("../ui/palettes.rs"),
    ] {
        checked.extend(source.chars().filter(|ch| !ch.is_control()));
    }
    let ctx = egui::Context::default();
    ctx.set_fonts(theme::fonts());
    let mut missing = BTreeSet::new();
    let mut output = ctx.run_ui(Default::default(), |ui| {
        ui.ctx().fonts_mut(|fonts| {
            for font in [
                FontId::monospace(12.0),
                theme::label_font(12.0),
                theme::pixel_font(11.0),
            ] {
                missing.extend(
                    checked
                        .iter()
                        .copied()
                        .filter(|ch| !fonts.has_glyph(&font, *ch)),
                );
            }
        });
    });
    output.textures_delta.clear();
    (checked.len(), missing)
}

pub fn stage_five_report() -> String {
    let (checked, missing) = stage_five_coverage();
    format!(
        "# Покрытие шрифтов стадии 5\n\n\
        Проверено уникальных символов: {checked}. Пропуски: {}.\n\n\
        Проверены встроенные строки окна, включая подписанные значки, тосты, каомодзи и палитры. \
        Учтены все три цепочки шрифтов. Названия файлов и устройств зависят от компьютера.\n\
        \nКоманда повторной проверки — `cargo test stage_five_strings -- --nocapture`.\n",
        describe(&missing)
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn stage_five_strings() {
        let (checked, missing) = super::stage_five_coverage();
        println!(
            "Проверено символов: {checked}. Пропуски: {}.",
            super::describe(&missing)
        );
        assert!(
            missing.is_empty(),
            "встроенные строки содержат отсутствующие глифы"
        );
    }

    #[test]
    fn hangul_glyphs_supported() {
        let sample = "한국어 사랑 가나다라 안녕 가힣";
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(crate::ui::theme::fonts());
        let mut missing = Vec::new();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.ctx().fonts_mut(|fonts| {
                for (name, font) in [
                    ("mono", eframe::egui::FontId::monospace(12.0)),
                    ("label", crate::ui::theme::label_font(12.0)),
                    ("pixel", crate::ui::theme::pixel_font(11.0)),
                ] {
                    for ch in sample.chars().filter(|c| !c.is_whitespace()) {
                        if !fonts.has_glyph(&font, ch) {
                            missing.push((name, ch));
                        }
                    }
                }
            });
        });
        output.textures_delta.clear();
        assert!(missing.is_empty(), "отсутствуют глифы хангыля: {missing:?}");
    }
}
