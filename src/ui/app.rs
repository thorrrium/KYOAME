use std::sync::Arc;

use eframe::egui::{self, Color32, FontFamily, FontId, RichText, vec2};

use super::{
    layers::Quad,
    theme::{self, PALETTES},
};

pub struct Shell {
    palette: usize,
    applied_palette: Option<usize>,
    scale: Option<f32>,
    background: Arc<Quad>,
    foreground: Arc<Quad>,
    show_background: bool,
    show_foreground: bool,
}

impl Shell {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        cc.egui_ctx.set_fonts(theme::fonts());
        theme::apply(&cc.egui_ctx, PALETTES[0], 100);
        let state = cc
            .wgpu_render_state
            .as_ref()
            .ok_or("wgpu не инициализирован")?;
        Ok(Self {
            palette: 0,
            applied_palette: Some(0),
            scale: None,
            background: Quad::new(state),
            foreground: Quad::new(state),
            show_background: true,
            show_foreground: true,
        })
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pair_keys = [
            egui::Key::Num1,
            egui::Key::Num2,
            egui::Key::Num3,
            egui::Key::Num4,
            egui::Key::Num5,
            egui::Key::Num6,
            egui::Key::Num7,
            egui::Key::Num8,
            egui::Key::Num9,
            egui::Key::Num0,
        ];
        ctx.input(|input| {
            for event in &input.events {
                if let egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && !modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.command
                {
                    let key = physical_key.unwrap_or(*key);
                    let light = self.palette % 2;
                    if let Some(pair) = pair_keys.iter().position(|candidate| *candidate == key) {
                        self.palette = pair * 2 + light;
                    } else if matches!(key, egui::Key::Minus | egui::Key::Equals | egui::Key::OpenBracket) {
                        self.palette ^= 1;
                    }
                }
            }
        });
    }
}

impl eframe::App for Shell {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        let scale = self.scale.unwrap_or(if native < 1.5 { 1.0 } else { 2.0 });
        // Compensate native fractional DPI so final physical pixels per point is exactly 1 or 2.
        ctx.set_zoom_factor(scale / native);
        if self.applied_palette != Some(self.palette) {
            theme::apply(&ctx, PALETTES[self.palette], 100);
            self.applied_palette = Some(self.palette);
        }
        let p = PALETTES[self.palette];
        let screen = ui.max_rect();
        let bg = ctx.layer_painter(egui::LayerId::background());
        bg.rect_filled(screen, 0.0, p.bg);
        // Reserve the background slot before any panel; fill its geometry after layout.
        let background_slot = bg.add(egui::Shape::Noop);
        let mut foreground_rect = None;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(p.pan.gamma_multiply(0.65)).inner_margin(24))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let (mark_rect, _) =
                            ui.allocate_exact_size(vec2(24.0, 25.0), egui::Sense::hover());
                        super::player::paint_kyoame_mark(ui.painter(), mark_rect, p);
                        ui.label(
                            RichText::new("KYOAME")
                                .font(FontId::new(18.0, FontFamily::Name("pixel".into())))
                                .color(p.hi),
                        );
                        ui.label(
                            RichText::new("響雨 · Кёамэ · キョウアメ")
                                .font(theme::label_font(18.0))
                                .color(p.dim),
                        );
                    });
                    ui.add_space(10.0);
                    ui.heading("КАРКАС · СТАДИЯ 0");
                    ui.label("Палитры: 1–9, 0 — пара тем   ·   − / = / [ — тёмная/светлая");
                    ui.horizontal_wrapped(|ui| {
                        let light = self.palette % 2;
                        for pair in 0..PALETTES.len() / 2 {
                            let index = pair * 2 + light;
                            let palette = PALETTES[index];
                            let color = if self.palette == index { p.hi } else { palette.acc };
                            let label = RichText::new(palette.glyph).font(theme::label_font(18.0)).color(color);
                            if ui.add(egui::Button::new(label).selected(self.palette == index)).on_hover_text(format!("{} · {}", palette.family, palette.variant)).clicked() {
                                self.palette = index;
                                ctx.request_repaint();
                            }
                        }
                        if ui.button(if light == 1 { "СВЕТЛАЯ" } else { "ТЁМНАЯ" }).clicked() {
                            self.palette ^= 1;
                            ctx.request_repaint();
                        }
                        ui.label(format!("{} · {} ({} / {})", p.family, p.variant, self.palette + 1, PALETTES.len()));
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("МАСШТАБ");
                        if ui.selectable_label(scale == 1.0, "1×").clicked() { self.scale = Some(1.0); }
                        if ui.selectable_label(scale == 2.0, "2×").clicked() { self.scale = Some(2.0); }
                        if ui.button("АВТО").clicked() { self.scale = None; }
                        ui.label(format!("{} физических пикс. / точку", ctx.pixels_per_point()));
                    });
                    ui.separator();
                    ui.label(RichText::new("ПРОВЕРКА СЛОЁВ").font(theme::label_font(16.0)).color(p.hi));
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut self.show_background, "ФОН · ПОД ПАНЕЛЬЮ");
                        ui.checkbox(&mut self.show_foreground, "ОВЕРЛЕЙ · ПОВЕРХ ВСЕГО");
                    });
                    let width = ui.available_width().min(440.0);
                    let ratio = width / 440.0;
                    let (demo, _) = ui.allocate_exact_size(vec2(width, 200.0), egui::Sense::hover());
                    let back_rect = egui::Rect::from_min_size(demo.min + vec2(12.0 * ratio, 0.0), vec2(280.0 * ratio, 160.0)).intersect(ui.clip_rect());
                    let front_rect = egui::Rect::from_min_size(demo.min + vec2(220.0 * ratio, 84.0), vec2(180.0 * ratio, 100.0)).intersect(ui.clip_rect());
                    if self.show_background && back_rect.is_positive() {
                        bg.set(background_slot, self.background.callback(back_rect, p.acc));
                    }
                    if self.show_foreground && front_rect.is_positive() {
                        foreground_rect = Some(front_rect);
                    }
                    // Text and opaque strip witness occlusion by the final foreground callback.
                    let witness = egui::Rect::from_min_size(demo.min + vec2(12.0 * ratio, 110.0), vec2(410.0 * ratio, 38.0));
                    ui.painter().rect_filled(witness, 0.0, p.line);
                    ui.painter().text(witness.center(), egui::Align2::CENTER_CENTER, "ПАНЕЛЬ И ТЕКСТ ПОД ОВЕРЛЕЕМ", theme::label_font(16.0), p.hi);
                    ui.label("Слева цветной квадрат просвечивает через панель. Справа второй квадрат закрывает полосу и текст.");
                    ui.add_space(18.0);
                    ui.separator();
                    ui.heading("ШРИФТЫ");
                    ui.label(RichText::new("АБВГДЕЁ · абвгдеё · 日本語 · 初音ミク · 信号残響").font(theme::label_font(20.0)));
                    ui.label(RichText::new("KYOAME 0123456789").font(FontId::new(14.0, FontFamily::Name("pixel".into()))));
                    ui.label("IBM Plex Mono · Основной текст · (´･ω･`) · 62 %");
                    ui.colored_label(p.dim, "Воспроизведение, очередь, эквалайзер и эффекты появятся на следующих стадиях.");
                    ui.label(format!("Палитра: зерно {:.2} · скан {:.2} (эффекты пока выключены)", p.grain, p.scan));
                });
            });
        if let Some(front_rect) = foreground_rect {
            ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("stage-0 overlay"),
            ))
            .add(self.foreground.callback(
                front_rect,
                Color32::from_rgb(p.ac2.r(), p.ac2.g(), p.ac2.b()),
            ));
        }
    }
}
