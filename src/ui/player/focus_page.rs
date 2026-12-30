use std::time::Duration;

use eframe::egui::{self, Align, Align2, Color32, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::{
    Player,
    effects::EffectFrame,
    layout::{
        catalog::{artist, format_label},
        depth_shadow, drawer, horizontal_line, panel,
    },
    time_label, viz,
    widgets::{self, button, cover, label, trim},
};
use crate::{
    persist::SpectrumMode,
    ui::theme::{self, Palette, label_font, mono_font, pixel_font},
};

fn focus_palette(base: Palette, scene_color: Color32) -> Palette {
    let mut p = base;
    if base.is_light {
        let dark_tint = scene_color.lerp_to_gamma(Color32::BLACK, 0.35);
        p.acc = base.acc.lerp_to_gamma(dark_tint, 0.30);
        p.line = base.line.lerp_to_gamma(p.acc, 0.20);
    } else {
        p.bg = base
            .bg
            .lerp_to_gamma(Color32::from_rgb(8, 10, 16), 0.35)
            .lerp_to_gamma(scene_color, 0.06);
        p.pan = base.pan.lerp_to_gamma(scene_color, 0.08);
        p.raised = base.raised.lerp_to_gamma(scene_color, 0.10);
        p.acc = base
            .acc
            .lerp_to_gamma(scene_color.lerp_to_gamma(Color32::WHITE, 0.25), 0.40);
        p.line = base.line.lerp_to_gamma(p.acc, 0.35);
    }
    p
}

fn paint_corner_brackets(painter: &egui::Painter, rect: Rect, color: Color32) {
    let r = rect.expand(5.0);
    let len = 10.0;
    let stroke = Stroke::new(2.0, color);
    // Top-left
    painter.hline(r.left()..=r.left() + len, r.top(), stroke);
    painter.vline(r.left(), r.top()..=r.top() + len, stroke);
    // Top-right
    painter.hline(r.right() - len..=r.right(), r.top(), stroke);
    painter.vline(r.right(), r.top()..=r.top() + len, stroke);
    // Bottom-left
    painter.hline(r.left()..=r.left() + len, r.bottom(), stroke);
    painter.vline(r.left(), r.bottom() - len..=r.bottom(), stroke);
    // Bottom-right
    painter.hline(r.right() - len..=r.right(), r.bottom(), stroke);
    painter.vline(r.right(), r.bottom() - len..=r.bottom(), stroke);
}

impl Player {
    pub(super) fn focus_page(&mut self, ui: &mut Ui, base_p: Palette, screen: Rect) {
        let ctx = ui.ctx().clone();
        let target = self
            .layout
            .embedded_cover
            .color
            .map_or(base_p.acc, |[r, g, b]| Color32::from_rgb(r, g, b));
        let seconds = ctx.input(|input| input.stable_dt).min(0.1);
        let scene_color = self
            .layout
            .scene_color
            .unwrap_or(target)
            .lerp_to_gamma(target, 1.0 - (-2.8 * seconds).exp());
        self.layout.scene_color = Some(scene_color);

        let focus_p = focus_palette(base_p, scene_color);
        if self.layout.applied_theme
            != Some((self.state.palette, true, self.state.appearance.font_scale))
        {
            theme::apply(&ctx, focus_p, self.state.appearance.font_scale);
            self.layout.applied_theme =
                Some((self.state.palette, true, self.state.appearance.font_scale));
        }
        ui.set_style(ctx.global_style());

        let pointer = ctx.pointer_latest_pos();
        let cursor = self.layout.ambient.smoothed_cursor(screen, pointer);
        let elapsed = self.animation_start.elapsed().as_secs_f32();
        let audio_energy = if self.playing && !self.spectrum.bands.is_empty() {
            self.spectrum.bands.iter().sum::<f32>() / self.spectrum.bands.len() as f32
        } else {
            0.0
        };
        let bass = if self.spectrum.live {
            self.spectrum
                .bands
                .iter()
                .take(5)
                .copied()
                .fold(0.0, f32::max)
        } else {
            0.0
        };
        let fog_ratio = f32::from(self.state.appearance.fog) / 100.0;

        let mut overlay_frame = EffectFrame::new(
            &self.state,
            focus_p,
            screen.size(),
            ctx.pixels_per_point(),
            elapsed,
            true,
            cursor,
            &self.spectrum.bands,
        );
        if let Some(effects) = &self.effects {
            if !base_p.is_light && self.state.appearance.fog > 0 {
                let fog_frame =
                    EffectFrame::focus(screen.size(), elapsed, scene_color, fog_ratio, bass);
                effects.background(&ctx, screen, &fog_frame);
            } else {
                effects.background(&ctx, screen, &overlay_frame);
            }
        } else {
            let bg_painter = ctx.layer_painter(egui::LayerId::background());
            bg_painter.rect_filled(screen, 0.0, focus_p.bg);
        }

        let bg_painter = ctx.layer_painter(egui::LayerId::background());
        if base_p.is_light && self.state.appearance.fog > 0 {
            let radius = screen.width().max(screen.height()) * 0.42;
            bg_painter.circle_filled(
                pos2(screen.left() + screen.width() * 0.25, screen.center().y),
                radius,
                scene_color.gamma_multiply(0.06 * fog_ratio),
            );
            bg_painter.circle_filled(
                pos2(screen.left() + screen.width() * 0.72, screen.top() + screen.height() * 0.35),
                radius * 0.85,
                focus_p.acc.gamma_multiply(0.05 * fog_ratio),
            );
        }
        self.layout.ambient.step_and_paint(
            &bg_painter,
            screen,
            &self.state,
            focus_p,
            true,
            pointer,
            audio_energy,
        );

        let top_h = (42.0 * theme::font_scale().clamp(1.0, 1.25)).round();
        let top_fill = focus_p.pan.gamma_multiply(if base_p.is_light { 0.82 } else { 0.72 });
        let width = screen.width();
        let queue_len = self.state.queue.len();
        let queue_pos = self.state.track + 1;
        let current_path = self.state.queue.get(self.state.track).cloned();
        let is_fav = current_path
            .as_ref()
            .is_some_and(|path| self.catalog.favorites.contains(path));

        // 1. Minimal Top HUD
        egui::Panel::top("focus-top")
            .exact_size(top_h)
            .frame(egui::Frame::NONE.fill(top_fill).inner_margin(egui::Margin::symmetric(16, 0)))
            .show(ui, |ui| {
                ui.set_height(top_h - 1.0);
                if self.state.appearance.custom_titlebar {
                    widgets::titlebar_drag_area(ui, ui.max_rect(), "focus-titlebar-drag");
                }
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (mark_rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    widgets::paint_kyoame_mark(ui.painter(), mark_rect, focus_p);
                    ui.label(
                        RichText::new("KYŌAME · В ФОКУСЕ")
                            .font(label_font(11.0))
                            .color(focus_p.hi),
                    );
                    if width >= 680.0 {
                        ui.label(
                            RichText::new(format!("{} {}", base_p.glyph, base_p.family))
                                .font(label_font(10.0))
                                .color(focus_p.dim),
                        );
                    }
                    if width >= 960.0 {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(self.layout.clock.label())
                                .font(pixel_font(9.0))
                                .color(focus_p.dim),
                        );
                        if queue_len > 0 {
                            ui.label(
                                RichText::new(format!("{queue_pos} / {queue_len}"))
                                    .font(pixel_font(9.0))
                                    .color(focus_p.dim),
                            );
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if self.state.appearance.custom_titlebar {
                            widgets::window_controls(ui, focus_p);
                        }
                        if button(ui, focus_p, "ВЫЙТИ · ESC", false).clicked() {
                            self.layout.focus = false;
                        }
                        if button(ui, focus_p, "НАСТРОЙКИ", self.layout.settings).clicked() {
                            self.layout.settings = !self.layout.settings;
                        }
                        if button(ui, focus_p, "EQ", self.layout.eq_open)
                            .on_hover_text("Эквалайзер")
                            .clicked()
                        {
                            self.layout.eq_open = !self.layout.eq_open;
                        }
                        if button(ui, focus_p, "ТЕКСТ", self.layout.lyrics_view.open)
                            .on_hover_text("Текст песни · T")
                            .clicked()
                        {
                            self.layout.lyrics_view.open = !self.layout.lyrics_view.open;
                        }
                        if width >= 560.0 {
                            let light = self.state.palette % 2;
                            let polarity_text = if light == 1 { "СВЕТ" } else { "ТЁМН" };
                            if widgets::button_with_height(
                                ui,
                                focus_p,
                                polarity_text,
                                light == 1,
                                22.0,
                            )
                            .on_hover_text("Тёмная / светлая (− / = / [)")
                            .clicked()
                            {
                                self.set_palette(self.state.palette ^ 1);
                            }
                        }
                    });
                });
                horizontal_line(ui, ui.max_rect().bottom(), focus_p);
            });

        // 2. Bottom Docked Console
        let dock_fill = focus_p.pan.gamma_multiply(if base_p.is_light { 0.86 } else { 0.80 });
        egui::Panel::bottom("focus-dock")
            .frame(egui::Frame::NONE.fill(dock_fill).inner_margin(egui::Margin::symmetric(20, 10)))
            .show(ui, |ui| {
                horizontal_line(ui, ui.max_rect().top() + 0.5, focus_p);
                ui.add_space(4.0);
                // Row 1: full-width seek-48 bar
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let left_time = time_label(self.state.position);
                    let remaining = (self.total - self.state.position).max(0.0);
                    let right_time = if self.total > 0.0 {
                        format!("−{} · {}", time_label(remaining), time_label(self.total))
                    } else {
                        "--:--".into()
                    };
                    let right_w = ui
                        .painter()
                        .layout_no_wrap(right_time.clone(), pixel_font(10.0), focus_p.dim)
                        .size()
                        .x
                        .max(54.0);
                    ui.label(
                        RichText::new(left_time)
                            .font(pixel_font(10.0))
                            .color(focus_p.hi),
                    );
                    let seek_w = (ui.available_width() - right_w - 14.0).max(80.0);
                    self.seek_control(ui, focus_p, seek_w, 16.0);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(right_time)
                                .font(pixel_font(10.0))
                                .color(focus_p.dim),
                        );
                    });
                });
                ui.add_space(6.0);
                // Row 2: transport, favorite, volume
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    self.transport(ui, focus_p, width < 640.0);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if width >= 720.0 {
                            self.volume_control(ui, focus_p);
                        }
                        if ui
                            .add_enabled_ui(current_path.is_some(), |ui| {
                                button(
                                    ui,
                                    focus_p,
                                    if is_fav { "В ИЗБРАННОМ" } else { "ИЗБРАННОЕ" },
                                    is_fav,
                                )
                                .on_hover_text("Избранное · L")
                            })
                            .inner
                            .clicked()
                        {
                            self.favorite();
                        }
                        if ui
                            .add_enabled_ui(current_path.is_some(), |ui| {
                                button(ui, focus_p, "НЕ НРАВИТСЯ", false)
                                    .on_hover_text("Меньше такого · X")
                            })
                            .inner
                            .clicked()
                        {
                            self.dislike_current();
                        }
                    });
                });
            });

        // 3. Centered Showcase Stage
        let path_for_meta = self.state.queue.get(self.state.track).cloned();
        let title = path_for_meta.as_ref().map_or_else(
            || "Ничего не играет".into(),
            |path| self.display_title(path).into_owned(),
        );
        let metadata = path_for_meta
            .as_ref()
            .and_then(|path| self.catalog.track(path));
        let artist_text = metadata.and_then(|t| t.artist.clone());
        let album_line = metadata.and_then(|t| {
            let year = t.year.map(|y| y.to_string());
            let parts: Vec<&str> = [t.album.as_deref(), year.as_deref()]
                .into_iter()
                .flatten()
                .collect();
            (!parts.is_empty()).then(|| parts.join(" · "))
        });
        let format_text = path_for_meta
            .as_ref()
            .map_or_else(|| "—".into(), |path| format_label(path, metadata));
        let glyph = metadata
            .map_or(base_p.glyph, |track| track.glyph.as_str())
            .to_owned();
        let texture_info = self.current_cover_handle().map(|(handle, snap_60)| {
            (
                widgets::CoverArt {
                    texture: handle.id(),
                    snap_60,
                },
                !snap_60,
            )
        });
        let (texture, is_embedded) = match texture_info {
            Some((art, embedded)) => (Some(art), embedded),
            None => (None, false),
        };
        let next_up = self.next_track_path().map(|next_path| {
            let next_title = self.display_title(next_path).into_owned();
            let next_meta = self.catalog.track(next_path);
            match next_meta {
                Some(meta) => format!("ДАЛЕЕ · {} — {next_title}", artist(meta)),
                None => format!("ДАЛЕЕ · {next_title}"),
            }
        });
        let tick = (self.animation_start.elapsed().as_millis() / 90) as usize;
        let depth = self.state.appearance.depth;

        let mut toggle_play = false;
        let mut advance_next = false;
        let mut lyrics_action = super::lyrics_view::LyricsAction::default();
        let lyrics_open = self.layout.lyrics_view.open;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT))
            .show(ui, |ui| {
                let avail = ui.available_size();
                let wide = avail.x >= 840.0;
                if lyrics_open {
                    let frame_fill = focus_p
                        .pan
                        .gamma_multiply(if base_p.is_light { 0.80 } else { 0.62 });
                    if wide {
                        let stage_w = (avail.x * 0.92)
                            .clamp(780.0, 1960.0)
                            .min((avail.x - 32.0).max(200.0));
                        let left_w = (stage_w * 0.34).clamp(250.0, 420.0);
                        let gap = (stage_w * 0.032).clamp(18.0, 36.0);
                        let right_w = (stage_w - left_w - gap).max(300.0);
                        let art_side = left_w.min(avail.y * 0.44).clamp(180.0, 340.0);
                        let stage_h = (avail.y - 24.0).max(220.0);
                        let left_pad = ((avail.x - stage_w) * 0.5).max(16.0);

                        ui.add_space(12.0);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(left_pad);
                            ui.allocate_ui_with_layout(
                                vec2(left_w, stage_h),
                                egui::Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(left_w);
                                    let left_top_pad =
                                        ((stage_h - (art_side + 220.0)) * 0.35).max(8.0);
                                    ui.add_space(left_top_pad);
                                    let resp = cover(
                                        ui,
                                        focus_p,
                                        art_side,
                                        Some(&glyph),
                                        texture,
                                        Sense::click(),
                                    )
                                    .on_hover_text("Играть / пауза · Space");
                                    paint_corner_brackets(ui.painter(), resp.rect, focus_p.acc);
                                    if resp.clicked() {
                                        toggle_play = true;
                                    }
                                    ui.add_space(8.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&title)
                                                .font(label_font(22.0))
                                                .color(focus_p.hi),
                                        )
                                        .wrap(),
                                    );
                                    if let Some(artist_name) = &artist_text {
                                        ui.label(
                                            RichText::new(artist_name)
                                                .font(label_font(14.0))
                                                .color(focus_p.fg),
                                        );
                                    }
                                    if let Some(album_text) = &album_line {
                                        label(ui, focus_p, album_text, 11.0);
                                    }
                                    ui.add_space(10.0);
                                    viz::spectrum(
                                        ui,
                                        focus_p,
                                        &self.spectrum,
                                        self.state.spectrum_mode,
                                        tick,
                                        84.0,
                                        self.state.appearance.glyphs,
                                    );
                                    if let Some(next_label) = &next_up {
                                        ui.add_space(10.0);
                                        let (next_rect, next_resp) =
                                            ui.allocate_exact_size(vec2(left_w, 32.0), Sense::click());
                                        let hovered = next_resp.hovered();
                                        let painter = ui.painter();
                                        painter.rect_filled(
                                            next_rect,
                                            0.0,
                                            if hovered {
                                                focus_p.pan.lerp_to_gamma(focus_p.acc, 0.20)
                                            } else {
                                                focus_p.pan.gamma_multiply(if base_p.is_light {
                                                    0.85
                                                } else {
                                                    0.68
                                                })
                                            },
                                        );
                                        painter.rect_stroke(
                                            next_rect,
                                            0.0,
                                            Stroke::new(
                                                1.0,
                                                if hovered { focus_p.acc } else { focus_p.line },
                                            ),
                                            StrokeKind::Inside,
                                        );
                                        trim(
                                            painter,
                                            next_rect.shrink2(vec2(10.0, 0.0)),
                                            next_label,
                                            mono_font(10.0),
                                            if hovered { focus_p.hi } else { focus_p.fg },
                                        );
                                        if next_resp.clicked() {
                                            advance_next = true;
                                        }
                                    }
                                },
                            );
                            ui.add_space(gap);
                            ui.allocate_ui_with_layout(
                                vec2(right_w, stage_h),
                                egui::Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(right_w);
                                    egui::Frame::NONE
                                        .fill(frame_fill)
                                        .stroke(Stroke::new(1.0, focus_p.line))
                                        .inner_margin(egui::Margin::symmetric(16, 12))
                                        .show(ui, |ui| {
                                            ui.vertical(|ui| {
                                                ui.set_width((right_w - 32.0).max(200.0));
                                                ui.set_height((stage_h - 24.0).max(160.0));
                                                lyrics_action =
                                                    super::lyrics_view::draw_lyrics_panel(
                                                        ui,
                                                        focus_p,
                                                        &mut self.layout.lyrics_view,
                                                        super::lyrics_view::LyricsPanelProps {
                                                            position_sec: self.state.position,
                                                            playing: self.playing,
                                                            has_track: path_for_meta.is_some(),
                                                            immersive: true,
                                                            height: (stage_h - 28.0).max(160.0),
                                                        },
                                                    );
                                            });
                                        });
                                },
                            );
                        });
                    } else {
                        let pad_x = 14.0;
                        let col_w = (avail.x - pad_x * 2.0).max(200.0);
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.add_space(pad_x);
                            let resp = cover(ui, focus_p, 52.0, Some(&glyph), texture, Sense::click());
                            if resp.clicked() {
                                toggle_play = true;
                            }
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&title)
                                            .font(label_font(15.0))
                                            .color(focus_p.hi),
                                    )
                                    .truncate(),
                                );
                                if let Some(artist_name) = &artist_text {
                                    ui.label(
                                        RichText::new(artist_name)
                                            .font(label_font(12.0))
                                            .color(focus_p.dim),
                                    );
                                }
                            });
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.add_space(pad_x);
                            let panel_h = (avail.y - 104.0).max(180.0);
                            ui.allocate_ui_with_layout(
                                vec2(col_w, panel_h + 24.0),
                                egui::Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(col_w);
                                    egui::Frame::NONE
                                        .fill(frame_fill)
                                        .stroke(Stroke::new(1.0, focus_p.line))
                                        .inner_margin(egui::Margin::symmetric(12, 10))
                                        .show(ui, |ui| {
                                            ui.vertical(|ui| {
                                                ui.set_width((col_w - 24.0).max(160.0));
                                                lyrics_action =
                                                    super::lyrics_view::draw_lyrics_panel(
                                                        ui,
                                                        focus_p,
                                                        &mut self.layout.lyrics_view,
                                                        super::lyrics_view::LyricsPanelProps {
                                                            position_sec: self.state.position,
                                                            playing: self.playing,
                                                            has_track: path_for_meta.is_some(),
                                                            immersive: true,
                                                            height: panel_h,
                                                        },
                                                    );
                                            });
                                        });
                                },
                            );
                        });
                    }
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("focus-stage-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let draw_artwork = |ui: &mut Ui, side: f32, toggle_play: &mut bool| {
                            let shadow = depth_shadow(focus_p, depth, true);
                            let shadow_idx = (shadow != egui::Shadow::NONE)
                                .then(|| ui.painter().add(egui::Shape::Noop));
                            let resp = cover(
                                ui,
                                focus_p,
                                side,
                                Some(&glyph),
                                texture,
                                Sense::click(),
                            )
                            .on_hover_text("Играть / пауза · Space");
                            let art_rect = resp.rect;
                            if let Some(idx) = shadow_idx {
                                ui.painter().set(idx, shadow.as_shape(art_rect, 0.0));
                            }
                            paint_corner_brackets(ui.painter(), art_rect, focus_p.acc);
                            if resp.clicked() {
                                *toggle_play = true;
                            }
                            ui.add_space(10.0);
                            let (meta_rect, _) =
                                ui.allocate_exact_size(vec2(side, 16.0), Sense::hover());
                            ui.painter().with_clip_rect(meta_rect).text(
                                meta_rect.left_center(),
                                Align2::LEFT_CENTER,
                                if is_embedded { "ОБЛОЖКА" } else { "ГЛИФ" },
                                pixel_font(9.0),
                                focus_p.dim,
                            );
                            ui.painter().with_clip_rect(meta_rect).text(
                                meta_rect.right_center(),
                                Align2::RIGHT_CENTER,
                                &format_text,
                                pixel_font(9.0),
                                focus_p.dim,
                            );
                        };

                        let draw_details =
                            |self_: &mut Self,
                             ui: &mut Ui,
                             col_w: f32,
                             spec_h: f32,
                             title_size: f32,
                             advance_next: &mut bool| {
                                ui.horizontal(|ui| {
                                    let (bar_rect, _) =
                                        ui.allocate_exact_size(vec2(20.0, 14.0), Sense::hover());
                                    ui.painter().rect_filled(
                                        Rect::from_center_size(bar_rect.center(), vec2(20.0, 2.0)),
                                        0.0,
                                        focus_p.acc,
                                    );
                                    let eyebrow = if self_.wave_session.active {
                                        let reason = path_for_meta
                                            .as_deref()
                                            .map(|p| self_.wave_session.reason_for(p))
                                            .unwrap_or("микс коллекции");
                                        format!("ВОЛНА · {reason} · 響雨")
                                    } else if self_.playing {
                                        "СЕЙЧАС ЗВУЧИТ · 響雨".into()
                                    } else {
                                        "ПАУЗА · 響雨".into()
                                    };
                                    ui.label(
                                        RichText::new(eyebrow)
                                            .font(label_font(11.0))
                                            .color(focus_p.acc),
                                    );
                                });
                                ui.add_space(8.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&title)
                                            .font(label_font(title_size))
                                            .color(focus_p.hi),
                                    )
                                    .wrap(),
                                );
                                if let Some(artist_name) = &artist_text {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(artist_name)
                                            .font(label_font(if wide { 16.0 } else { 14.0 }))
                                            .color(focus_p.fg),
                                    );
                                }
                                if let Some(album_text) = &album_line {
                                    label(ui, focus_p, album_text, 12.0);
                                }
                                ui.add_space(16.0);
                                ui.horizontal_wrapped(|ui| {
                                    let status = if self_.spectrum.live {
                                        "LIVE"
                                    } else if self_.spectrum.error.is_some()
                                        || self_.engine.is_none()
                                    {
                                        "ВЫКЛ"
                                    } else {
                                        "DEMO"
                                    };
                                    label(ui, focus_p, format!("СПЕКТР · {status}"), 10.0);
                                    for (caption, mode) in [
                                        ("БАРЫ", SpectrumMode::Bars),
                                        ("ГЛИФЫ", SpectrumMode::Glyphs),
                                        ("ШАГ", SpectrumMode::Step),
                                    ] {
                                        if button(
                                            ui,
                                            focus_p,
                                            caption,
                                            mode == self_.state.spectrum_mode,
                                        )
                                        .clicked()
                                        {
                                            self_.state.spectrum_mode = mode;
                                            self_.dirty = true;
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                                viz::spectrum(
                                    ui,
                                    focus_p,
                                    &self_.spectrum,
                                    self_.state.spectrum_mode,
                                    tick,
                                    spec_h,
                                    self_.state.appearance.glyphs,
                                );
                                if let Some(next_label) = &next_up {
                                    ui.add_space(12.0);
                                    let (next_rect, next_resp) =
                                        ui.allocate_exact_size(vec2(col_w, 34.0), Sense::click());
                                    let hovered = next_resp.hovered();
                                    let painter = ui.painter();
                                    painter.rect_filled(
                                        next_rect,
                                        0.0,
                                        if hovered {
                                            focus_p.pan.lerp_to_gamma(focus_p.acc, 0.20)
                                        } else {
                                            focus_p
                                                .pan
                                                .gamma_multiply(if base_p.is_light { 0.85 } else { 0.68 })
                                        },
                                    );
                                    painter.rect_stroke(
                                        next_rect,
                                        0.0,
                                        Stroke::new(
                                            1.0,
                                            if hovered { focus_p.acc } else { focus_p.line },
                                        ),
                                        StrokeKind::Inside,
                                    );
                                    painter.rect_filled(
                                        Rect::from_min_size(
                                            next_rect.min,
                                            vec2(3.0, next_rect.height()),
                                        ),
                                        0.0,
                                        focus_p.acc,
                                    );
                                    trim(
                                        painter,
                                        next_rect.shrink2(vec2(12.0, 0.0)),
                                        next_label,
                                        mono_font(11.0),
                                        if hovered { focus_p.hi } else { focus_p.fg },
                                    );
                                    let next_resp =
                                        next_resp.on_hover_text("Переключить на следующий трек");
                                    next_resp.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::Role::Button,
                                            true,
                                            next_label,
                                        )
                                    });
                                    if next_resp.clicked() {
                                        *advance_next = true;
                                    }
                                }
                            };

                        if wide {
                            let stage_w = (avail.x * 0.88)
                                .clamp(760.0, 1840.0)
                                .min((avail.x - 32.0).max(200.0));
                            let art_side = (stage_w * 0.36)
                                .min(avail.y * 0.64)
                                .clamp(220.0, 520.0);
                            let spec_h = (avail.y * 0.24).clamp(110.0, 185.0);
                            let gap = (stage_w * 0.045).clamp(24.0, 52.0);
                            let right_w = (stage_w - art_side - gap).max(260.0);
                            let title_size = if stage_w >= 1200.0 { 40.0 } else { 32.0 };
                            let top_pad = ((avail.y - (art_side + 36.0)) * 0.44).max(16.0);
                            let left_pad = ((avail.x - stage_w) * 0.5).max(16.0);

                            ui.add_space(top_pad);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.add_space(left_pad);
                                ui.allocate_ui_with_layout(
                                    vec2(art_side, 0.0),
                                    egui::Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(art_side);
                                        draw_artwork(ui, art_side, &mut toggle_play);
                                    },
                                );
                                ui.add_space(gap);
                                ui.allocate_ui_with_layout(
                                    vec2(right_w, 0.0),
                                    egui::Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(right_w);
                                        draw_details(
                                            self,
                                            ui,
                                            right_w,
                                            spec_h,
                                            title_size,
                                            &mut advance_next,
                                        );
                                    },
                                );
                            });
                            ui.add_space(16.0);
                        } else {
                            let col_w = (avail.x - 32.0).max(200.0);
                            let art_side = (avail.x * 0.56)
                                .min(avail.y * 0.40)
                                .clamp(140.0, 320.0);
                            ui.add_space(14.0);
                            ui.vertical_centered(|ui| {
                                ui.allocate_ui_with_layout(
                                    vec2(art_side, 0.0),
                                    egui::Layout::top_down(Align::Center),
                                    |ui| {
                                        draw_artwork(ui, art_side, &mut toggle_play);
                                    },
                                );
                            });
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.add_space(16.0);
                                ui.allocate_ui_with_layout(
                                    vec2(col_w, 0.0),
                                    egui::Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(col_w);
                                        draw_details(
                                            self,
                                            ui,
                                            col_w,
                                            96.0,
                                            24.0,
                                            &mut advance_next,
                                        );
                                    },
                                );
                            });
                            ui.add_space(16.0);
                        }
                    });
            });

        if toggle_play {
            self.set_playing(!self.playing);
        }
        if advance_next {
            self.step(1);
        }
        if let Some(sec) = lyrics_action.seek_to {
            self.seek(sec);
        }
        if lyrics_action.refresh
            && let Some(target) = self.current_lyrics_target()
        {
            self.layout.lyrics_view.force_refresh(target);
        }

        // 4. Overlays & Post-Processing
        let anim_on = self.state.appearance.animations;
        let (focus_t, focus_dir) = self.layout.transition.step(
            &ctx,
            super::anim::ScreenKey::Focus,
            super::anim::FOCUS,
            anim_on,
        );
        if focus_t < 0.999 {
            super::anim::paint_transition_sweep(ui, screen, focus_p, focus_t, focus_dir);
        }
        let fs_t = super::anim::toggle(
            &ctx,
            egui::Id::unique("focus-settings-anim"),
            self.layout.settings,
            super::anim::VIEW,
            anim_on,
        );
        if self.layout.settings || fs_t > 0.01 {
            let slide_y = (1.0 - fs_t) * 18.0;
            let rect = Rect::from_min_size(screen.min + vec2(0.0, slide_y), screen.size());
            let drawer_frame = if self.layout.settings_tab
                == super::settings_page::SettingsTab::Effects
            {
                egui::Frame::NONE
                    .fill(base_p.bg.gamma_multiply(if base_p.is_light { 0.42 } else { 0.34 }))
                    .inner_margin(egui::Margin::symmetric(20, 18))
            } else {
                panel(base_p, 20, 18)
            };
            drawer(&ctx, "focus-settings", rect, drawer_frame, |ui| {
                ui.multiply_opacity(fs_t);
                self.settings_page(ui, base_p);
            });
        }
        self.equalizer(&ctx, focus_p, screen);
        self.volume_osd(&ctx, focus_p, screen);
        self.draw_toast(&ctx, focus_p, screen);
        let glitch = self.layout_glitch(&ctx);
        super::effects::style_text(&ctx, ui.layer_id(), focus_p, self.state.optics.glow, glitch);
        if let Some(effects) = &self.effects {
            overlay_frame.set_glitch(glitch);
            effects.overlay(&ctx, screen, &overlay_frame);
        }
        if self.state.appearance.custom_titlebar {
            widgets::window_resize_and_border(&ctx, focus_p, screen);
        }
        if self.state.appearance.fog > 0
            || self.playing
            || scene_color != target
            || self.state.optics.ambient_opacity > 0
        {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Snapshot, Track};
    use crate::persist::PlayerState;
    use crate::ui::theme::PALETTES;

    fn sample_focus_player() -> Player {
        let mut player = Player::with_state(PlayerState::default());
        let tracks = vec![
            Track {
                path: "first.flac".into(),
                title: "Resonating Rain".into(),
                artist: Some("Kyoame".into()),
                album: Some("Glass Terminal".into()),
                year: Some(2026),
                bitrate: Some(980),
                duration: Some(215.0),
                glyph: "響".into(),
                ..Track::default()
            },
            Track {
                path: "second.opus".into(),
                title: "After Image".into(),
                artist: Some("Echo".into()),
                duration: Some(185.0),
                glyph: "雨".into(),
                ..Track::default()
            },
        ];
        player.catalog = Snapshot::new(tracks, Vec::new(), Default::default(), Default::default());
        player.state.queue = vec!["first.flac".into(), "second.opus".into()];
        player.state.track = 0;
        player.state.position = 42.0;
        player.total = 215.0;
        player.layout.focus = true;
        player
    }

    #[test]
    fn focus_palette_preserves_dark_and_light_luminance() {
        let scene = Color32::from_rgb(200, 60, 80);
        let dark = focus_palette(PALETTES[0], scene);
        let light = focus_palette(PALETTES[1], scene);
        let lum = |c: Color32| {
            0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())
        };
        assert!(lum(dark.bg) < 80.0, "dark focus bg should stay dark");
        assert!(lum(light.bg) > 180.0, "light focus bg should stay light");
    }

    #[test]
    fn focus_page_renders_across_themes_sizes_and_settings_overlay() {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts());
        let mut player = sample_focus_player();
        for (size, palette_idx, settings, custom_titlebar) in [
            (vec2(2560.0, 1440.0), 0, false, false),
            (vec2(2560.0, 1440.0), 1, false, true),
            (vec2(700.0, 640.0), 0, false, true),
            (vec2(700.0, 640.0), 1, false, false),
            (vec2(1440.0, 900.0), 0, true, false),
        ] {
            player.state.palette = palette_idx;
            player.layout.settings = settings;
            player.state.appearance.custom_titlebar = custom_titlebar;
            player.layout.applied_theme = None;
            let screen = Rect::from_min_size(pos2(0.0, 0.0), size);
            let p = PALETTES[palette_idx];
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    player.focus_page(ui, p, screen);
                },
            );
            output.textures_delta.clear();
        }
        // Verify split-stage lyrics view renders in wide and narrow windows.
        player.layout.lyrics_view.open = true;
        player.layout.settings = false;
        for size in [vec2(1920.0, 1080.0), vec2(700.0, 640.0)] {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), size);
            let p = PALETTES[0];
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    player.focus_page(ui, p, screen);
                },
            );
            output.textures_delta.clear();
        }
    }

    #[test]
    fn focus_cover_shadow_renders_behind_cover_art() {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts());
        let mut player = sample_focus_player();
        player.state.appearance.depth = crate::persist::DepthLevel::Deep;
        player.layout.lyrics_view.open = false;
        player.layout.settings = false;
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1440.0, 900.0));
        let p = PALETTES[0];
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                player.focus_page(ui, p, screen);
            },
        );
        let mut shadow_idx = None;
        let mut cover_bg_idx = None;
        for (idx, clipped) in output.shapes.iter().enumerate() {
            if let egui::Shape::Rect(rect_shape) = &clipped.shape
                && (rect_shape.rect.width() - rect_shape.rect.height()).abs() < 1.0
                && rect_shape.rect.width() >= 220.0
                && rect_shape.rect.width() <= 540.0
            {
                if rect_shape.blur_width > 0.0 && shadow_idx.is_none() {
                    shadow_idx = Some(idx);
                } else if rect_shape.blur_width == 0.0
                    && rect_shape.fill != Color32::TRANSPARENT
                    && cover_bg_idx.is_none()
                {
                    cover_bg_idx = Some(idx);
                }
            }
        }
        output.textures_delta.clear();
        let (shadow_idx, cover_bg_idx) = (
            shadow_idx.expect("expected cover drop shadow shape"),
            cover_bg_idx.expect("expected cover background rect shape"),
        );
        assert!(
            shadow_idx < cover_bg_idx,
            "cover shadow (idx {shadow_idx}) must render behind cover art (idx {cover_bg_idx})"
        );
    }
}
