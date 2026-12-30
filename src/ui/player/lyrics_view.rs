use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{self, Align, Align2, Color32, CursorIcon, Rect, RichText, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::{
    library::lyrics::{self, LyricsLine, LyricsRecord, LyricsTarget},
    persist,
    ui::theme::{Palette, label_font, pixel_font},
};

use super::widgets::{button, label};

fn time_label(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

const MANUAL_SCROLL_GRACE: Duration = Duration::from_secs(4);
const SYNC_LEAD_SEC: f64 = 0.08;
const OFFSET_STEP_SEC: f64 = 0.2;
const OFFSET_LIMIT_SEC: f64 = 10.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LyricsVariant {
    #[default]
    Original,
    Romanized,
    Translation,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LyricsPanelProps {
    pub(super) position_sec: f64,
    pub(super) playing: bool,
    pub(super) has_track: bool,
    pub(super) immersive: bool,
    pub(super) height: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LyricsAction {
    pub(super) seek_to: Option<f64>,
    pub(super) refresh: bool,
}

#[derive(Default)]
pub(super) struct LyricsViewState {
    pub(super) open: bool,
    loaded_path: Option<PathBuf>,
    loading_path: Option<PathBuf>,
    pending_rx: Option<Receiver<(PathBuf, Option<LyricsRecord>)>>,
    record: Option<LyricsRecord>,
    parsed_lines: Vec<LyricsLine>,
    variant: LyricsVariant,
    offset_sec: f64,
    active_line: Option<usize>,
    last_auto_line: Option<usize>,
    scroll_y: f32,
    manual_scroll_until: Option<Instant>,
    manual_lock_active: bool,
    not_found: bool,
}

impl LyricsViewState {
    pub(super) fn sync_track(&mut self, path: Option<&Path>, target: Option<LyricsTarget>) {
        if let Some(rx) = &self.pending_rx
            && let Ok((done_path, rec)) = rx.try_recv()
        {
            if self.loaded_path.as_deref() == Some(done_path.as_path()) {
                self.apply_record(rec);
                self.last_auto_line = None;
                self.variant = LyricsVariant::Original;
            }
            self.loading_path = None;
            self.pending_rx = None;
        }

        if self.loaded_path.as_deref() != path {
            self.loaded_path = path.map(Path::to_path_buf);
            self.loading_path = None;
            self.pending_rx = None;
            self.record = None;
            self.parsed_lines.clear();
            self.variant = LyricsVariant::Original;
            self.offset_sec = 0.0;
            self.active_line = None;
            self.last_auto_line = None;
            self.scroll_y = 0.0;
            self.manual_scroll_until = None;
            self.manual_lock_active = false;
            self.not_found = false;
        }

        if !self.open {
            return;
        }
        let Some(p) = path else {
            return;
        };
        if self.record.is_some() || self.not_found || self.loading_path.as_deref() == Some(p) {
            return;
        }

        if let Ok(db_path) = persist::library_path()
            && let Some(cached) = lyrics::load_cached(&db_path, p)
        {
            self.apply_record(Some(cached));
            return;
        }

        if let Some(target) = target {
            self.spawn_fetch(target);
        }
    }

    pub(super) fn force_refresh(&mut self, target: LyricsTarget) {
        self.record = None;
        self.parsed_lines.clear();
        self.not_found = false;
        self.variant = LyricsVariant::Original;
        self.last_auto_line = None;
        self.manual_scroll_until = None;
        self.manual_lock_active = false;
        self.spawn_fetch(target);
    }

    pub(super) fn is_loading(&self) -> bool {
        self.loading_path.is_some()
    }

    fn apply_record(&mut self, rec: Option<LyricsRecord>) {
        match rec {
            Some(r) => {
                self.parsed_lines = r
                    .synced_lrc
                    .as_deref()
                    .map(lyrics::parse_lrc)
                    .unwrap_or_default();
                self.not_found = false;
                self.record = Some(r);
            }
            None => {
                self.parsed_lines.clear();
                self.record = None;
                self.not_found = true;
            }
        }
    }

    fn spawn_fetch(&mut self, target: LyricsTarget) {
        let Ok(db_path) = persist::library_path() else {
            self.not_found = true;
            return;
        };
        let track_path = target.path.clone();
        let (tx, rx) = mpsc::channel();
        self.loading_path = Some(track_path.clone());
        self.pending_rx = Some(rx);
        let _ = thread::Builder::new()
            .name("lyrics-single".into())
            .spawn(move || {
                let rec = lyrics::fetch_single(&db_path, &target, true, false);
                let _ = tx.send((track_path, rec));
            });
    }
}

pub(crate) fn active_line_index(lines: &[LyricsLine], pos_sec: f64) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let eff = pos_sec + SYNC_LEAD_SEC;
    let mut active = None;
    for (idx, line) in lines.iter().enumerate() {
        if line.time_sec <= eff {
            active = Some(idx);
        } else {
            break;
        }
    }
    active
}

pub(crate) fn interlude_progress(
    lines: &[LyricsLine],
    active: Option<usize>,
    pos_sec: f64,
) -> Option<f32> {
    match active {
        None => {
            let first = lines.first()?;
            if first.time_sec >= 4.0 && pos_sec < first.time_sec {
                Some((pos_sec / first.time_sec).clamp(0.0, 1.0) as f32)
            } else {
                None
            }
        }
        Some(idx) => {
            let cur = lines.get(idx)?;
            let next = lines.get(idx + 1)?;
            let gap = next.time_sec - cur.time_sec;
            if cur.text.trim().is_empty() && gap >= 2.0 {
                let p = (pos_sec - cur.time_sec) / gap;
                Some(p.clamp(0.0, 1.0) as f32)
            } else if gap >= 6.0 && pos_sec - cur.time_sec >= 3.0 {
                let p = (pos_sec - cur.time_sec - 3.0) / (gap - 3.0).max(0.1);
                Some(p.clamp(0.0, 1.0) as f32)
            } else {
                None
            }
        }
    }
}

fn source_badge(record: Option<&LyricsRecord>, has_synced: bool) -> &'static str {
    let Some(rec) = record else {
        return "ТЕКСТ ПЕСНИ";
    };
    if rec.instrumental && rec.synced_lrc.is_none() && rec.plain_text.is_none() {
        return "ИНСТРУМЕНТАЛ";
    }
    match rec.source.as_str() {
        "lrclib" if has_synced => "LRCLIB · СИНХР.",
        "lrclib" => "LRCLIB · ТЕКСТ",
        "local-lrc" if has_synced => "ЛОКАЛЬНЫЙ .LRC · СИНХР.",
        "local-lrc" => "ЛОКАЛЬНЫЙ .LRC",
        "embedded" if has_synced => "ВШИТЫЙ ТЕГ · СИНХР.",
        "embedded" => "ВШИТЫЙ ТЕГ",
        "vocadb" => "VOCADB",
        "utaitedb" => "UTAITEDB",
        "touhoudb" => "TOUHOUDB",
        _ if has_synced => "ТЕКСТ · СИНХР.",
        _ => "ТЕКСТ ПЕСНИ",
    }
}

fn paint_interlude_dots(ui: &mut Ui, p: Palette, width: f32, progress: f32, playing: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
    let painter = ui.painter();
    let time = ui.input(|i| i.time) as f32;
    let center_y = rect.center().y;
    let base_x = rect.left() + 18.0;
    for i in 0..3 {
        let phase = (progress * 3.0 - i as f32).clamp(0.0, 1.0);
        let pulse = if playing {
            0.5 + 0.5 * (time * 3.2 - i as f32 * 0.9).sin()
        } else {
            0.35
        };
        let strength = (phase * 0.7 + pulse * 0.3).clamp(0.15, 1.0);
        let color = p.dim.lerp_to_gamma(p.acc, strength);
        let radius = 3.0 + strength * 1.4;
        painter.circle_filled(egui::pos2(base_x + i as f32 * 14.0, center_y), radius, color);
    }
    if playing {
        ui.ctx().request_repaint_after(Duration::from_millis(60));
    }
}

fn draw_centered_notice(
    ui: &mut Ui,
    p: Palette,
    height: f32,
    heading: &str,
    subtitle: &str,
    action_label: Option<&str>,
) -> bool {
    let mut clicked = false;
    let avail_w = ui.available_width();
    let box_h = height.max(120.0);
    let pad_top = ((box_h - 110.0) * 0.42).max(16.0);
    ui.allocate_ui_with_layout(
        vec2(avail_w, box_h),
        egui::Layout::top_down(Align::Center),
        |ui| {
            ui.add_space(pad_top);
            let card_w = (avail_w - 32.0).clamp(180.0, 460.0);
            egui::Frame::NONE
                .fill(p.pan.gamma_multiply(if p.is_light { 0.80 } else { 0.64 }))
                .stroke(Stroke::new(1.0, p.line))
                .inner_margin(egui::Margin::symmetric(18, 16))
                .show(ui, |ui| {
                    ui.set_max_width(card_w);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(heading).font(label_font(15.0)).color(p.hi));
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(subtitle).font(label_font(11.0)).color(p.dim),
                            )
                            .wrap(),
                        );
                        if let Some(lbl) = action_label {
                            ui.add_space(10.0);
                            if button(ui, p, lbl, false).clicked() {
                                clicked = true;
                            }
                        }
                    });
                });
        },
    );
    clicked
}

pub(super) fn draw_lyrics_panel(
    ui: &mut Ui,
    p: Palette,
    state: &mut LyricsViewState,
    props: LyricsPanelProps,
) -> LyricsAction {
    let LyricsPanelProps {
        position_sec,
        playing,
        has_track,
        immersive,
        height,
    } = props;
    let mut action = LyricsAction::default();
    ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        draw_lyrics_panel_inner(
            ui,
            p,
            state,
            position_sec,
            playing,
            has_track,
            immersive,
            height,
            &mut action,
        );
    });
    action
}

#[allow(clippy::too_many_arguments)]
fn draw_lyrics_panel_inner(
    ui: &mut Ui,
    p: Palette,
    state: &mut LyricsViewState,
    position_sec: f64,
    playing: bool,
    has_track: bool,
    immersive: bool,
    height: f32,
    action: &mut LyricsAction,
) {
    let total_h = height.max(160.0);
    let has_synced = state.variant == LyricsVariant::Original && !state.parsed_lines.is_empty();
    let has_romanized = state
        .record
        .as_ref()
        .is_some_and(|r| r.romanized_text.is_some());
    let has_translation = state
        .record
        .as_ref()
        .is_some_and(|r| r.translation_text.is_some());

    // Header control strip
    let header_resp = ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        let badge = source_badge(state.record.as_ref(), has_synced);
        ui.label(RichText::new(badge).font(pixel_font(9.0)).color(p.acc));

        if has_romanized || has_translation {
            ui.add_space(6.0);
            if button(ui, p, "ОРИГИНАЛ", state.variant == LyricsVariant::Original).clicked() {
                state.variant = LyricsVariant::Original;
                state.last_auto_line = None;
            }
            if has_romanized
                && button(ui, p, "РОМАДЗИ", state.variant == LyricsVariant::Romanized).clicked()
            {
                state.variant = LyricsVariant::Romanized;
            }
            if has_translation
                && button(
                    ui,
                    p,
                    "ПЕРЕВОД",
                    state.variant == LyricsVariant::Translation,
                )
                .clicked()
            {
                state.variant = LyricsVariant::Translation;
            }
        }

        if has_synced {
            ui.add_space(6.0);
            let sign = if state.offset_sec > 0.01 { "+" } else { "" };
            label(ui, p, format!("СДВИГ {sign}{:.1}с", state.offset_sec), 10.0);
            if button(ui, p, "−", false)
                .on_hover_text("Раньше на 0.2 сек")
                .clicked()
            {
                state.offset_sec =
                    ((state.offset_sec - OFFSET_STEP_SEC).clamp(-OFFSET_LIMIT_SEC, OFFSET_LIMIT_SEC)
                        * 10.0)
                        .round()
                        / 10.0;
            }
            if button(ui, p, "+", false)
                .on_hover_text("Позже на 0.2 сек")
                .clicked()
            {
                state.offset_sec =
                    ((state.offset_sec + OFFSET_STEP_SEC).clamp(-OFFSET_LIMIT_SEC, OFFSET_LIMIT_SEC)
                        * 10.0)
                        .round()
                        / 10.0;
            }
            if state.offset_sec.abs() > 0.01
                && button(ui, p, "0", false)
                    .on_hover_text("Сбросить сдвиг")
                    .clicked()
            {
                state.offset_sec = 0.0;
            }
        }

        if has_synced
            && state.manual_lock_active
            && button(ui, p, "К СТРОКЕ", true)
                .on_hover_text("Вернуть автопрокрутку")
                .clicked()
        {
            state.manual_scroll_until = None;
            state.manual_lock_active = false;
            state.last_auto_line = None;
        }

        if has_track {
            let loading = state.is_loading();
            if ui
                .add_enabled_ui(!loading, |ui| {
                    button(ui, p, "ОБНОВИТЬ", false).on_hover_text("Повторить поиск текста")
                })
                .inner
                .clicked()
            {
                action.refresh = true;
            }
        }
    });

    let header_h = header_resp.response.rect.height() + 8.0;
    ui.add_space(4.0);
    let sep_rect = ui.available_rect_before_wrap();
    ui.painter().hline(
        sep_rect.left()..=sep_rect.right(),
        sep_rect.top(),
        Stroke::new(1.0, p.line),
    );
    ui.add_space(6.0);
    let body_h = (total_h - header_h - 8.0).max(120.0);

    if !has_track {
        draw_centered_notice(
            ui,
            p,
            body_h,
            "НЕТ АКТИВНОГО ТРЕКА",
            "Включи трек в библиотеке или «Моей волне».",
            None,
        );
        return;
    }

    if state.is_loading() {
        draw_centered_notice(
            ui,
            p,
            body_h,
            "ИЩУ ТЕКСТ...",
            "Проверяю локальный .lrc, теги файла, LRCLIB и VocaDB.",
            None,
        );
        ui.ctx().request_repaint_after(Duration::from_millis(80));
        return;
    }

    if let Some(rec) = &state.record
        && rec.instrumental
        && rec.synced_lrc.is_none()
        && rec.plain_text.is_none()
    {
        draw_centered_notice(
            ui,
            p,
            body_h,
            "ИНСТРУМЕНТАЛЬНАЯ КОМПОЗИЦИЯ",
            "Вокальная партия отсутствует · без текста.",
            None,
        );
        return;
    }

    if state.not_found || state.record.is_none() {
        if draw_centered_notice(
            ui,
            p,
            body_h,
            "ТЕКСТ НЕ НАЙДЕН",
            "Не найден в LRCLIB и VocaDB. Можно положить файл .lrc рядом с треком.",
            Some("ИСКАТЬ СНОВА"),
        ) {
            action.refresh = true;
        }
        return;
    }

    // Synced karaoke mode
    if has_synced {
        let now = Instant::now();
        let manual_active = state.manual_scroll_until.is_some_and(|until| now < until);
        state.manual_lock_active = manual_active;
        if manual_active {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }

        let eff_pos = (position_sec + state.offset_sec).max(0.0);
        let active = active_line_index(&state.parsed_lines, eff_pos);
        state.active_line = active;
        let intro_prog = if active.is_none() {
            interlude_progress(&state.parsed_lines, None, eff_pos)
        } else {
            None
        };
        let mid_interlude = active.and_then(|idx| interlude_progress(&state.parsed_lines, Some(idx), eff_pos));

        let scroll_id = if immersive {
            "focus-lyrics-scroll"
        } else {
            "now-lyrics-scroll"
        };
        let mut scroll_area = egui::ScrollArea::vertical()
            .id_salt(scroll_id)
            .max_height(body_h)
            .auto_shrink([false, false]);
        if !manual_active {
            scroll_area = scroll_area.vertical_scroll_offset(state.scroll_y);
        }

        let top_pad = (body_h * 0.14).clamp(16.0, 90.0);
        let bot_pad = (body_h * 0.42).clamp(48.0, 220.0);
        let mut active_y_rel: Option<f32> = None;

        let out = scroll_area.show(ui, |ui| {
            ui.vertical(|ui| {
                let content_top = ui.cursor().top();
                let row_w = (ui.available_width() - 14.0).max(120.0);
                ui.add_space(top_pad);

                if let Some(prog) = intro_prog {
                    paint_interlude_dots(ui, p, row_w, prog, playing);
                    ui.add_space(if immersive { 12.0 } else { 8.0 });
                }

                let lines = &state.parsed_lines;
                for (idx, line) in lines.iter().enumerate() {
                    let is_active = active == Some(idx);
                    let is_past = active.is_some_and(|a| idx < a);
                    let is_empty = line.text.trim().is_empty();

                    if is_empty {
                        if is_active {
                            active_y_rel = Some(ui.cursor().top() - content_top);
                            if let Some(prog) = mid_interlude {
                                paint_interlude_dots(ui, p, row_w, prog, playing);
                            } else {
                                ui.add_space(16.0);
                            }
                        } else {
                            ui.add_space(10.0);
                        }
                        continue;
                    }

                    let font_size = if is_active {
                        if immersive { 26.0 } else { 19.0 }
                    } else if is_past {
                        if immersive { 18.0 } else { 14.5 }
                    } else if immersive {
                        19.0
                    } else {
                        15.0
                    };
                    let font = label_font(font_size);
                    let text_w = (row_w - 64.0).max(80.0);
                    let galley = ui
                        .painter()
                        .layout(line.text.clone(), font, Color32::WHITE, text_w);
                    let pad_y = if is_active {
                        if immersive { 10.0 } else { 7.0 }
                    } else {
                        5.0
                    };
                    let row_h = (galley.size().y + pad_y * 2.0).max(24.0);
                    let (row_rect, resp) =
                        ui.allocate_exact_size(vec2(row_w, row_h), Sense::click());
                    if is_active {
                        active_y_rel = Some(row_rect.top() - content_top);
                    }

                    let hovered = resp.hovered();
                    if hovered {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }

                    let painter = ui.painter();
                    if is_active {
                        let bg = p
                            .pan
                            .lerp_to_gamma(p.acc, if p.is_light { 0.14 } else { 0.16 });
                        painter.rect_filled(row_rect, 0.0, bg);
                        painter.rect_filled(
                            Rect::from_min_size(row_rect.min, vec2(3.0, row_rect.height())),
                            0.0,
                            p.acc,
                        );
                    } else if hovered {
                        let bg = p.pan.lerp_to_gamma(p.line, 0.45);
                        painter.rect_filled(row_rect, 0.0, bg);
                        painter.rect_stroke(
                            row_rect,
                            0.0,
                            Stroke::new(1.0, p.line),
                            StrokeKind::Inside,
                        );
                    }

                    let text_color = if is_active {
                        p.hi
                    } else if hovered {
                        p.hi.gamma_multiply(0.95)
                    } else if is_past {
                        p.dim.gamma_multiply(0.76)
                    } else {
                        p.fg.gamma_multiply(0.84)
                    };

                    let text_pos = egui::pos2(row_rect.left() + 14.0, row_rect.top() + pad_y);
                    painter.galley(text_pos, galley, text_color);

                    if hovered || is_active {
                        let ts = time_label(line.time_sec);
                        painter.with_clip_rect(row_rect).text(
                            egui::pos2(row_rect.right() - 8.0, row_rect.center().y),
                            Align2::RIGHT_CENTER,
                            ts,
                            pixel_font(9.0),
                            if hovered { p.acc } else { p.dim },
                        );
                    }

                    if resp.clicked() {
                        action.seek_to = Some((line.time_sec - state.offset_sec).max(0.0));
                        state.manual_scroll_until = None;
                        state.manual_lock_active = false;
                        state.last_auto_line = None;
                    }

                    if is_active
                        && let Some(prog) = mid_interlude
                    {
                        paint_interlude_dots(ui, p, row_w, prog, playing);
                    }

                    ui.add_space(if immersive { 8.0 } else { 5.0 });
                }

                ui.add_space(bot_pad);
            });
        });

        let viewport = out.inner_rect;
        let wheel_delta = ui.ctx().input(|i| i.smooth_scroll_delta.y);
        let pointer_in = ui.rect_contains_pointer(viewport);
        let dragging_bar = ui.ctx().input(|i| i.pointer.primary_down()) && pointer_in;
        if pointer_in && (wheel_delta.abs() > 0.5 || dragging_bar) {
            state.manual_scroll_until = Some(now + MANUAL_SCROLL_GRACE);
            state.manual_lock_active = true;
            state.scroll_y = out.state.clamped_offset().y;
        } else if !manual_active {
            if let Some(line_y) = active_y_rel {
                let target_y = (line_y - body_h * 0.36).max(0.0);
                let dt = ui.input(|i| i.stable_dt.clamp(0.001, 0.1));
                let animate = super::anim::enabled(ui.ctx());
                if animate && (target_y - state.scroll_y).abs() > 0.75 {
                    let factor = 1.0 - (-8.5 * dt).exp();
                    state.scroll_y += (target_y - state.scroll_y) * factor;
                    ui.ctx().request_repaint();
                } else {
                    state.scroll_y = target_y;
                }
                state.last_auto_line = active;
            }
        } else {
            state.scroll_y = out.state.clamped_offset().y;
        }

        return;
    }

    // Plain / VocaDB (romanized / translation) mode
    let text = state.record.as_ref().and_then(|rec| match state.variant {
        LyricsVariant::Original => rec.plain_text.as_deref().or(rec.synced_lrc.as_deref()),
        LyricsVariant::Romanized => rec.romanized_text.as_deref(),
        LyricsVariant::Translation => rec.translation_text.as_deref(),
    });
    let Some(content) = text else {
        draw_centered_notice(
            ui,
            p,
            body_h,
            "НЕТ ДАННЫХ ДЛЯ ВАРИАНТА",
            "Выбери другой вариант текста сверху.",
            None,
        );
        return;
    };

    let scroll_id = if immersive {
        "focus-lyrics-plain-scroll"
    } else {
        "now-lyrics-plain-scroll"
    };
    let font_size = if immersive { 17.0 } else { 14.5 };
    egui::ScrollArea::vertical()
        .id_salt(scroll_id)
        .max_height(body_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.add_space(10.0);
                for line in content.lines() {
                    if line.trim().is_empty() {
                        ui.add_space(10.0);
                    } else {
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(line)
                                        .font(label_font(font_size))
                                        .color(p.fg),
                                )
                                .wrap(),
                            );
                        });
                        ui.add_space(3.0);
                    }
                }
                ui.add_space(28.0);
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::{self, PALETTES};

    fn sample_lines() -> Vec<LyricsLine> {
        vec![
            LyricsLine {
                time_sec: 8.0,
                text: "First line".into(),
            },
            LyricsLine {
                time_sec: 12.0,
                text: "Second line".into(),
            },
            LyricsLine {
                time_sec: 22.0,
                text: "After break".into(),
            },
        ]
    }

    #[test]
    fn active_line_index_tracks_playback_position() {
        let lines = sample_lines();
        assert_eq!(active_line_index(&lines, 0.0), None);
        assert_eq!(active_line_index(&lines, 7.5), None);
        assert_eq!(active_line_index(&lines, 8.0), Some(0));
        assert_eq!(active_line_index(&lines, 11.95), Some(1));
        assert_eq!(active_line_index(&lines, 25.0), Some(2));
        assert_eq!(active_line_index(&[], 10.0), None);
    }

    #[test]
    fn interlude_progress_detects_intro_and_breaks() {
        let lines = sample_lines();
        assert!(interlude_progress(&lines, None, 2.0).is_some());
        assert!(interlude_progress(&lines, Some(0), 9.0).is_none());
        assert!(interlude_progress(&lines, Some(1), 13.0).is_none());
        assert!(interlude_progress(&lines, Some(1), 17.0).is_some());
    }

    #[test]
    fn lyrics_panel_renders_synced_plain_instrumental_and_empty_states() {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts());
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(960.0, 600.0));

        for palette_idx in [0, 1] {
            let p = PALETTES[palette_idx];
            // 1. Empty state
            let mut st = LyricsViewState::default();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = draw_lyrics_panel(
                        ui,
                        p,
                        &mut st,
                        LyricsPanelProps {
                            position_sec: 0.0,
                            playing: false,
                            has_track: false,
                            immersive: false,
                            height: 360.0,
                        },
                    );
                },
            );
            out.textures_delta.clear();

            // 2. Synced lyrics
            st.apply_record(Some(LyricsRecord {
                path: "song.opus".into(),
                source: "lrclib".into(),
                instrumental: false,
                synced_lrc: Some("[00:08.00]First line\n[00:12.00]Second line\n[00:22.00]After break".into()),
                plain_text: Some("First line\nSecond line".into()),
                romanized_text: None,
                translation_text: None,
                updated_at: 1,
            }));
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = draw_lyrics_panel(
                        ui,
                        p,
                        &mut st,
                        LyricsPanelProps {
                            position_sec: 12.5,
                            playing: true,
                            has_track: true,
                            immersive: true,
                            height: 460.0,
                        },
                    );
                },
            );
            out.textures_delta.clear();

            // 3. Plain + VocaDB variants
            st.apply_record(Some(LyricsRecord {
                path: "miku.opus".into(),
                source: "vocadb".into(),
                instrumental: false,
                synced_lrc: None,
                plain_text: Some("Original line".into()),
                romanized_text: Some("Romanized line".into()),
                translation_text: Some("Translated line".into()),
                updated_at: 1,
            }));
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = draw_lyrics_panel(
                        ui,
                        p,
                        &mut st,
                        LyricsPanelProps {
                            position_sec: 5.0,
                            playing: true,
                            has_track: true,
                            immersive: false,
                            height: 360.0,
                        },
                    );
                },
            );
            out.textures_delta.clear();

            // 4. Instrumental
            st.apply_record(Some(LyricsRecord {
                path: "inst.flac".into(),
                source: "lrclib".into(),
                instrumental: true,
                synced_lrc: None,
                plain_text: None,
                romanized_text: None,
                translation_text: None,
                updated_at: 1,
            }));
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = draw_lyrics_panel(
                        ui,
                        p,
                        &mut st,
                        LyricsPanelProps {
                            position_sec: 5.0,
                            playing: true,
                            has_track: true,
                            immersive: true,
                            height: 360.0,
                        },
                    );
                },
            );
            out.textures_delta.clear();
        }
    }

    #[test]
    fn synced_lyrics_stack_vertically_even_inside_horizontal_parent() {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts());
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1280.0, 720.0));
        let mut st = LyricsViewState::default();
        st.apply_record(Some(LyricsRecord {
            path: "song.opus".into(),
            source: "lrclib".into(),
            instrumental: false,
            synced_lrc: Some(
                "[00:08.00]First line\n[00:12.00]Second line\n[00:22.00]Third line".into(),
            ),
            plain_text: None,
            romanized_text: None,
            translation_text: None,
            updated_at: 1,
        }));
        let mut line_tops = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                ui.horizontal(|ui| {
                    ui.set_width(700.0);
                    let _ = draw_lyrics_panel(
                        ui,
                        PALETTES[0],
                        &mut st,
                        LyricsPanelProps {
                            position_sec: 12.5,
                            playing: true,
                            has_track: true,
                            immersive: true,
                            height: 460.0,
                        },
                    );
                });
            },
        );
        for shape in &out.shapes {
            if let egui::epaint::Shape::Text(text) = &shape.shape {
                let s = text.galley.text();
                if matches!(s, "First line" | "Second line" | "Third line") {
                    line_tops.push((s.to_owned(), text.pos.y));
                }
            }
        }
        out.textures_delta.clear();
        assert_eq!(line_tops.len(), 3, "expected all 3 lyric lines rendered");
        assert!(
            line_tops[1].1 > line_tops[0].1 + 10.0 && line_tops[2].1 > line_tops[1].1 + 10.0,
            "lyric lines must stack vertically, got {line_tops:?}"
        );
    }
}
