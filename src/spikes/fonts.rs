use std::{collections::BTreeSet, fmt::Write};

use eframe::egui::{self, FontFamily, FontId};

use crate::ui::theme;

pub const RAIN_POOLS: [(&str, &str); 4] = [
    ("kana", "アイウエオカキクケコサシスセソタチツテトナニヌネノ"),
    (
        "kanji",
        "信号残響蛍光受信待機周波数増幅同調覚書設計図降雨時刻活字明夜光記",
    ),
    ("lat", "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"),
    ("ext", "äöüß§/·:"),
];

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
    let _output = ctx.run_ui(Default::default(), |ui| {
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
    report.trim_end().to_owned() + "\n"
}
