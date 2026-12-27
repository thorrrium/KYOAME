use eframe::egui::{self, Align, Id, Sense, ViewportBuilder, ViewportCommand, ViewportId, vec2};
use std::time::Instant;

use super::{
    Player,
    widgets::{self, Icon, icon_button},
};
use crate::ui::theme::{PALETTES, Palette, raw_label_font};

const WIDTH: f32 = 336.0;
const HEIGHT: f32 = 54.0;

#[derive(Clone, Copy)]
enum Action {
    Toggle,
    Next,
    Previous,
    Restore,
    Hide,
}

struct WidgetView {
    palette: Palette,
    title: String,
    artwork: Option<(egui::TextureHandle, bool)>,
    playing: bool,
    ready: bool,
}

impl Player {
    pub(super) fn taskbar_widget(&mut self, ctx: &egui::Context) {
        let id = ViewportId::from_hash_of("pslsvt-taskbar-widget");
        let actions = Id::unique("taskbar-widget-actions");
        let position_state = Id::unique("taskbar-widget-position");
        let pending = ctx
            .data_mut(|data| std::mem::take(data.get_temp_mut_or_default::<Vec<Action>>(actions)));
        for action in pending {
            match action {
                Action::Toggle => self.set_playing(!self.playing),
                Action::Next => self.step(1),
                Action::Previous => self.previous(),
                Action::Restore => {
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
                }
                Action::Hide => {
                    self.state.appearance.taskbar_widget = false;
                    self.dirty = true;
                }
            }
        }
        if !self.state.appearance.taskbar_widget {
            return;
        }
        if let Some(position) = ctx.data(|data| data.get_temp::<[f32; 2]>(position_state))
            && self.state.appearance.widget_position != Some(position)
        {
            self.state.appearance.widget_position = Some(position);
            self.dirty = true;
        }
        let monitor_size = ctx.input(|input| input.viewport().monitor_size);
        let stored_position = self.state.appearance.widget_position.filter(|&[x, y]| {
            if !x.is_finite() || !y.is_finite() {
                return false;
            }
            match monitor_size {
                Some(monitor) => {
                    x >= -monitor.x * 3.0
                        && x <= monitor.x * 3.0
                        && y >= -monitor.y * 2.0
                        && y <= monitor.y * 2.0
                }
                None => true,
            }
        });
        let position = stored_position.or_else(|| {
            monitor_size.map(|monitor| {
                [
                    (monitor.x - WIDTH - 20.0).max(0.0),
                    (monitor.y - HEIGHT - 60.0).max(0.0),
                ]
            })
        });
        let mut builder = ViewportBuilder::default()
            .with_title("PSLSVT // SND · Виджет")
            .with_inner_size([WIDTH, HEIGHT])
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_always_on_top();
        if let Some(position) = position {
            builder = builder.with_position(position);
        }

        let palette = PALETTES
            .get(self.state.palette)
            .copied()
            .unwrap_or(PALETTES[0]);
        self.prepare_cover(ctx, palette);
        let view = WidgetView {
            palette,
            title: self.state.queue.get(self.state.track).map_or_else(
                || "Ничего не играет".into(),
                |path| self.display_title(path).into_owned(),
            ),
            artwork: self
                .current_cover_handle()
                .map(|(handle, snap_60)| (handle.clone(), snap_60)),
            playing: self.playing,
            ready: self.engine.is_some() && !self.state.queue.is_empty(),
        };
        // The same texture may be recolored in place, so include the cover settings.
        let key = (
            view.title.clone(),
            view.artwork.as_ref().map(|(handle, _)| handle.id()),
            self.state.palette,
            view.playing,
            view.ready,
            self.state.appearance.cover,
        );
        let changed = ctx.data_mut(|data| {
            let revision = Id::unique("taskbar-widget-view");
            let previous = data.get_temp(revision);
            let changed = previous.as_ref() != Some(&key);
            data.insert_temp(revision, key);
            changed
        });
        ctx.show_viewport_deferred(id, builder, move |ui, _| {
            view.draw(ui, actions, position_state)
        });
        if changed {
            ctx.request_repaint_of(id);
        }
    }
}

impl WidgetView {
    fn draw(&self, ui: &mut egui::Ui, actions: Id, position_state: Id) {
        let ctx = ui.ctx().clone();
        let viewport = ctx.input(|input| input.viewport().clone());
        if let Some(rect) = viewport.outer_rect {
            ctx.data_mut(|data| data.insert_temp(position_state, [rect.min.x, rect.min.y]));
        }
        let send = |action| {
            ctx.data_mut(|data| {
                data.get_temp_mut_or_default::<Vec<Action>>(actions)
                    .push(action)
            });
            ctx.request_repaint_of(ViewportId::ROOT);
        };
        if viewport.close_requested() {
            send(Action::Hide);
            return;
        }
        let p = self.palette;
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0, p.bg);
        widgets::border(ui.painter(), rect.shrink(0.5), p.line);
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(8, 7))
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let art = self.artwork.as_ref().map(|(handle, snap_60)| widgets::CoverArt {
                        texture: handle.id(),
                        snap_60: *snap_60,
                    });
                    widgets::cover(ui, p, 36.0, Some(p.glyph), art, Sense::hover());
                    let (text, response) =
                        ui.allocate_exact_size(vec2(151.0, 35.0), Sense::click_and_drag());
                    let elapsed = ctx.data_mut(|data| {
                        let (title, since) = data.get_temp_mut_or_insert_with(
                            Id::unique("taskbar-widget-title"),
                            || (self.title.clone(), Instant::now()),
                        );
                        if *title != self.title {
                            title.clone_from(&self.title);
                            *since = Instant::now();
                        }
                        since.elapsed().as_secs_f32()
                    });
                    widgets::marquee(ui, text, &self.title, raw_label_font(12.0), p.hi, elapsed);
                    if response.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    } else if response.clicked() {
                        send(Action::Restore);
                    }
                    let checked = |ui: &mut egui::Ui, icon, title, action, selected| {
                        if icon_button(ui, p, icon, title, vec2(25.0, 28.0), selected).clicked() {
                            send(action);
                        }
                    };
                    ui.add_enabled_ui(self.ready, |ui| {
                        checked(ui, Icon::Previous, "Предыдущий", Action::Previous, false);
                        checked(
                            ui,
                            if self.playing {
                                Icon::Pause
                            } else {
                                Icon::Play
                            },
                            if self.playing {
                                "Пауза"
                            } else {
                                "Играть"
                            },
                            Action::Toggle,
                            self.playing,
                        );
                        checked(ui, Icon::Next, "Следующий", Action::Next, false);
                    });
                    checked(ui, Icon::Close, "Скрыть виджет", Action::Hide, false);
                });
            });
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 1.0,
            egui::Stroke::new(1.0, p.acc),
        );
    }
}
