use std::time::Instant;

use eframe::egui::{self, Rect, Stroke, Ui, pos2, vec2};

use crate::ui::theme::Palette;

pub(super) const FAST: f32 = 0.14;
pub(super) const PANEL: f32 = 0.18;
pub(super) const VIEW: f32 = 0.21;
pub(super) const FOCUS: f32 = 0.24;

const ANIM_ENABLED_ID: &str = "kyoame-animations-enabled";

pub(super) fn set_enabled(ctx: &egui::Context, enabled: bool) {
    let id = egui::Id::unique(ANIM_ENABLED_ID);
    ctx.data_mut(|d| d.insert_temp(id, enabled));
}

pub(super) fn enabled(ctx: &egui::Context) -> bool {
    let id = egui::Id::unique(ANIM_ENABLED_ID);
    ctx.data(|d| d.get_temp::<bool>(id).unwrap_or(true))
}

pub(super) fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

pub(super) fn toggle(
    ctx: &egui::Context,
    id: egui::Id,
    active: bool,
    duration: f32,
    is_enabled: bool,
) -> f32 {
    if !is_enabled {
        return if active { 1.0 } else { 0.0 };
    }
    ctx.animate_bool_with_time(id, active, duration)
}

pub(super) fn value(
    ctx: &egui::Context,
    id: egui::Id,
    target: f32,
    duration: f32,
    is_enabled: bool,
) -> f32 {
    if !is_enabled {
        return target;
    }
    ctx.animate_value_with_time(id, target, duration)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ScreenKey {
    Home,
    Library(u8),
    Now,
    Settings(u8),
    Focus,
}

impl ScreenKey {
    fn depth(self) -> u8 {
        match self {
            Self::Home => 0,
            Self::Library(_) => 1,
            Self::Now => 2,
            Self::Settings(_) => 3,
            Self::Focus => 4,
        }
    }
}

#[derive(Default)]
pub(super) struct ViewTransition {
    last: Option<ScreenKey>,
    started: Option<Instant>,
    dir: f32,
}

impl ViewTransition {
    pub(super) fn step(
        &mut self,
        ctx: &egui::Context,
        current: ScreenKey,
        duration: f32,
        is_enabled: bool,
    ) -> (f32, f32) {
        if !is_enabled {
            self.last = Some(current);
            self.started = None;
            return (1.0, 1.0);
        }
        if self.last != Some(current) {
            if let Some(prev) = self.last {
                self.dir = if current.depth() >= prev.depth() {
                    1.0
                } else {
                    -1.0
                };
            } else {
                self.dir = 1.0;
                self.last = Some(current);
                self.started = None;
                return (1.0, 1.0);
            }
            self.last = Some(current);
            self.started = Some(Instant::now());
        }
        let raw = self.started.map_or(1.0, |started| {
            (started.elapsed().as_secs_f32() / duration.max(0.01)).clamp(0.0, 1.0)
        });
        if raw < 1.0 {
            ctx.request_repaint();
        } else {
            self.started = None;
        }
        (ease_out_cubic(raw), self.dir)
    }
}

pub(super) fn paint_transition_sweep(ui: &Ui, rect: Rect, p: Palette, t: f32, dir: f32) {
    if t >= 0.999 {
        return;
    }
    let alpha = (1.0 - t).clamp(0.0, 1.0) * 0.85;
    let color = p.acc.gamma_multiply(alpha);
    let y = rect.top() + 1.0;
    let (start_x, end_x) = if dir >= 0.0 {
        (rect.left(), rect.left() + rect.width() * t)
    } else {
        (rect.right() - rect.width() * t, rect.right())
    };
    ui.painter()
        .line_segment([pos2(start_x, y), pos2(end_x, y)], Stroke::new(2.0, color));
}

pub(super) fn begin_view_transition(ui: &mut Ui, p: Palette, t: f32, dir: f32, slide_px: f32) {
    if t >= 0.999 {
        return;
    }
    paint_transition_sweep(ui, ui.max_rect(), p, t, dir);
    ui.multiply_opacity(0.28 + 0.72 * t);
    let offset = (1.0 - t) * slide_px;
    if offset > 0.25 {
        ui.add_space(offset);
    }
    let _ = vec2(0.0, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_bounds_and_monotonic() {
        assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-6);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-6);
        assert!(ease_out_cubic(0.25) > 0.25);
        assert!(ease_out_cubic(0.75) > ease_out_cubic(0.5));
        assert!(ease_out_cubic(0.5) > ease_out_cubic(0.25));
    }

    #[test]
    fn view_transition_triggers_on_key_change_and_respects_disabled_flag() {
        let ctx = egui::Context::default();
        let mut vt = ViewTransition::default();

        // First view starts settled without flicker
        let (t0, _) = vt.step(&ctx, ScreenKey::Home, VIEW, true);
        assert!((t0 - 1.0).abs() < 1e-6);

        // Switching to Settings triggers forward animation
        let (t1, dir1) = vt.step(&ctx, ScreenKey::Settings(0), VIEW, true);
        assert!(t1 < 1.0);
        assert_eq!(dir1, 1.0);

        // Returning to Home reverses direction
        let (_, dir2) = vt.step(&ctx, ScreenKey::Home, VIEW, true);
        assert_eq!(dir2, -1.0);

        // Disabled flag settles immediately
        let (t_off, _) = vt.step(&ctx, ScreenKey::Now, VIEW, false);
        assert!((t_off - 1.0).abs() < 1e-6);
    }
}
