use std::sync::Arc;

use eframe::{egui, egui_wgpu, wgpu};

use crate::{
    persist::{
        AmbientColorMode, AmbientMode, BackgroundSpectrum, LibraryRain, NoiseMode, PlayerState,
        RainSet, SpectrumMode,
    },
    ui::theme::{self, Palette, RAIN_POOLS},
};

const UNIFORM_FLOATS: usize = 112;
const ATLAS_COLUMNS: usize = 16;
const ATLAS_CELL: usize = 18;

pub(super) struct Effects {
    background: Arc<Layer>,
    overlay: Arc<Layer>,
}

struct Layer {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bindings: wgpu::BindGroup,
}

impl Effects {
    pub(super) fn new(state: &egui_wgpu::RenderState) -> Self {
        let atlas = glyph_atlas(state);
        let shader = state
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("PSLSVT optics"),
                source: wgpu::ShaderSource::Wgsl(include_str!("optics.wgsl").into()),
            });
        Self {
            background: Arc::new(Layer::new(state, &shader, "background", Some(&atlas))),
            overlay: Arc::new(Layer::new(state, &shader, "overlay", None)),
        }
    }

    pub(super) fn background(&self, ctx: &egui::Context, rect: egui::Rect, data: &EffectFrame) {
        ctx.layer_painter(egui::LayerId::background())
            .add(self.background.callback(rect, data.params));
    }

    pub(super) fn overlay(&self, ctx: &egui::Context, rect: egui::Rect, data: &EffectFrame) {
        let scan_off = data.params[38] == 0.0;
        let noise_off = data.params[39] == 0.0 || data.params[41] == 0.0;
        let vignette_off = data.params[40] == 0.0;
        let glitch_off = data.params[42] == 0.0;
        if scan_off && noise_off && vignette_off && glitch_off {
            return;
        }
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("optics-overlay"));
        ctx.move_to_top(layer);
        ctx.layer_painter(layer)
            .add(self.overlay.callback(rect, data.params));
    }
}

pub(super) struct EffectFrame {
    params: [f32; UNIFORM_FLOATS],
}

impl EffectFrame {
    pub(super) fn focus(
        size: egui::Vec2,
        time: f32,
        color: egui::Color32,
        density: f32,
        bass: f32,
    ) -> Self {
        let mut params = [0.0; UNIFORM_FLOATS];
        params[..4].copy_from_slice(&[size.x, size.y, 1.0, time]);
        params[12..16].copy_from_slice(&color.to_normalized_gamma_f32());
        params[28..32].copy_from_slice(&[-1.0, density, bass, 0.0]);
        Self { params }
    }

    pub(super) fn set_glitch(&mut self, level: f32) {
        self.params[42] = level;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        state: &PlayerState,
        palette: Palette,
        size: egui::Vec2,
        scale: f32,
        clock: f32,
        now_playing: bool,
        cursor: egui::Pos2,
        bands: &[f32],
    ) -> Self {
        let settings = &state.optics;
        let depth = if background_enabled(state, now_playing) {
            f32::from(settings.depth) / 100.0
        } else {
            0.0
        };
        let (first, count) = glyph_range(settings.rain_set);
        let noise_mode = match settings.noise_mode {
            NoiseMode::Off => 0.0,
            NoiseMode::Snow => 1.0,
            NoiseMode::Film => 2.0,
            NoiseMode::Both => 3.0,
        };
        let mut params = [0.0; UNIFORM_FLOATS];
        let uniforms = [
            [size.x, size.y, scale, clock],
            palette.bg.to_normalized_gamma_f32(),
            palette.fg.to_normalized_gamma_f32(),
            palette.acc.to_normalized_gamma_f32(),
            palette.ac2.to_normalized_gamma_f32(),
            palette.hi.to_normalized_gamma_f32(),
            palette.warn.to_normalized_gamma_f32(),
            [
                f32::from(settings.grid),
                f32::from(settings.grid_pitch),
                f32::from(settings.grid_alpha) / 100.0,
                f32::from(settings.ambient_color == AmbientColorMode::Mono),
            ],
            [cursor.x, cursor.y, depth, settings.ambient_speed],
            [
                bands.len().min(64) as f32,
                f32::from(state.spectrum_mode == SpectrumMode::Glyphs),
                (palette.scan * settings.scan).clamp(0.0, 1.0),
                noise_mode,
            ],
            [
                f32::from(settings.vignette),
                f32::from(settings.noise_intensity) / 100.0,
                0.0,
                f32::from(palette.is_light),
            ],
            [
                f32::from(settings.rays),
                f32::from(settings.creases),
                first as f32,
                count as f32,
            ],
        ];
        for (slot, values) in params.as_chunks_mut::<4>().0.iter_mut().zip(uniforms) {
            *slot = values;
        }
        let count = bands.len().min(64);
        params[48..48 + count].copy_from_slice(&bands[..count]);
        Self { params }
    }
}

pub(super) fn style_text(
    ctx: &egui::Context,
    root: egui::LayerId,
    palette: Palette,
    glow: f32,
    glitch: f32,
) {
    if glow == 0.0 && glitch == 0.0 {
        return;
    }
    let mut layers = ctx.memory(|memory| memory.areas().visible_layer_ids());
    layers.insert(root);
    let tick = ctx.input(|input| (input.time * 48.0) as i32);
    ctx.graphics_mut(|graphics| {
        for layer in layers {
            if let Some(list) = graphics.get_mut(layer) {
                for index in 0..list.next_idx().0 {
                    list.mutate_shape(egui::layers::ShapeIdx(index), |clipped| {
                        style_shape(&mut clipped.shape, palette, glow, glitch, tick);
                    });
                }
            }
        }
    });
}

fn style_shape(shape: &mut egui::Shape, palette: Palette, glow: f32, glitch: f32, tick: i32) {
    let text = match shape {
        egui::Shape::Text(text) => text,
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                style_shape(shape, palette, glow, glitch, tick);
            }
            return;
        }
        _ => return,
    };
    if glitch > 0.0 {
        let band = (text.pos.y / 13.0) as i32;
        let phase = (band + tick).rem_euclid(5);
        let shift = match phase {
            0 => -7.0,
            2 => 5.0,
            _ => 0.0,
        };
        text.pos.x += (shift * glitch).round();
    }
    if glow > 0.0 {
        let color = text.override_text_color.unwrap_or(text.fallback_color);
        let prominent = text.galley.rect.height() >= 15.0
            || color == palette.hi
            || color == palette.acc
            || color == palette.ac2;
        if prominent {
            let strength = if glow <= 5.0 {
                glow / 5.0
            } else {
                1.0 + (glow - 5.0) / 9.0 * 1.9
            };
            let radius = (glow * 0.28).max(0.9);
            let opacity = if palette.is_light { 0.075 } else { 0.14 };
            let mut shapes = Vec::with_capacity(if palette.is_light { 5 } else { 7 });
            if !palette.is_light {
                // Subtle ARISETSU-G horizontal phosphor smear with secondary accent.
                let smear_offset = 1.2 * (strength * 0.6).min(1.4);
                for x in [smear_offset, -smear_offset] {
                    let mut smear = text.clone();
                    smear.pos.x += x;
                    smear.underline = egui::Stroke::NONE;
                    smear.override_text_color =
                        Some(palette.ac2.gamma_multiply(0.08 * strength));
                    shapes.push(egui::Shape::Text(smear));
                }
            }
            for (x, y) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let mut halo = text.clone();
                halo.pos += egui::vec2(x, y) * radius;
                halo.underline = egui::Stroke::NONE;
                halo.override_text_color = Some(palette.acc.gamma_multiply(opacity * strength));
                shapes.push(egui::Shape::Text(halo));
            }
            shapes.push(egui::Shape::Text(text.clone()));
            *shape = egui::Shape::Vec(shapes);
        }
    }
}

pub(super) fn background_enabled(state: &PlayerState, now_playing: bool) -> bool {
    match state.background_spectrum {
        BackgroundSpectrum::Off => false,
        BackgroundSpectrum::NowPlaying => now_playing,
        BackgroundSpectrum::Everywhere => true,
    }
}

pub(super) fn animation_active(state: &PlayerState, now_playing: bool) -> bool {
    let optics = &state.optics;
    (optics.ambient_mode != AmbientMode::Static
        && optics.ambient_opacity > 0
        && (now_playing || state.library_rain != LibraryRain::Off))
        || (optics.noise_mode != NoiseMode::Off && optics.noise_intensity > 0)
        || background_enabled(state, now_playing)
}

fn glyph_range(set: RainSet) -> (usize, usize) {
    let [kana, kanji, latin, _] = RAIN_POOLS.map(|(_, glyphs)| glyphs.chars().count());
    match set {
        RainSet::Mixed => (0, kana + kanji + latin),
        RainSet::Kana => (0, kana),
        RainSet::Kanji => (kana, kanji),
        RainSet::Latin => (kana + kanji, latin),
    }
}

fn glyph_atlas(state: &egui_wgpu::RenderState) -> wgpu::TextureView {
    use egui::epaint::text::{Fonts, TextOptions};

    let glyphs: Vec<_> = RAIN_POOLS[..3]
        .iter()
        .flat_map(|(_, pool)| pool.chars())
        .collect();
    let width = ATLAS_COLUMNS * ATLAS_CELL;
    let height = glyphs.len().div_ceil(ATLAS_COLUMNS) * ATLAS_CELL;
    let mut data = vec![0_u8; width * height];
    let mut fonts = Fonts::new(TextOptions::default(), theme::fonts());
    for (index, ch) in glyphs.into_iter().enumerate() {
        fonts.begin_pass(TextOptions::default(), Default::default());
        let galley = fonts.with_pixels_per_point(1.0).layout_no_wrap(
            ch.to_string(),
            theme::raw_label_font(16.0),
            egui::Color32::WHITE,
        );
        let atlas = fonts.texture_atlas().image();
        for glyph in galley.rows.iter().flat_map(|row| &row.glyphs) {
            let [left, top] = glyph.uv_rect.min.map(usize::from);
            let [right, bottom] = glyph.uv_rect.max.map(usize::from);
            let w = (right - left).min(ATLAS_CELL);
            let h = (bottom - top).min(ATLAS_CELL);
            let x = index % ATLAS_COLUMNS * ATLAS_CELL + (ATLAS_CELL - w) / 2;
            let y = index / ATLAS_COLUMNS * ATLAS_CELL + (ATLAS_CELL - h) / 2;
            for row in 0..h {
                for column in 0..w {
                    data[(y + row) * width + x + column] =
                        atlas.pixels[(top + row) * atlas.size[0] + left + column].a();
                }
            }
        }
    }
    let size = wgpu::Extent3d {
        width: width as u32,
        height: height as u32,
        depth_or_array_layers: 1,
    };
    let texture = state.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("optics glyph atlas"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    state.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width),
            rows_per_image: Some(size.height),
        },
        size,
    );
    texture.create_view(&Default::default())
}

impl Layer {
    fn new(
        state: &egui_wgpu::RenderState,
        shader: &wgpu::ShaderModule,
        fragment: &str,
        atlas: Option<&wgpu::TextureView>,
    ) -> Self {
        let device = &state.device;
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(fragment),
            layout: None,
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: state.target_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("optics uniforms"),
            size: (UNIFORM_FLOATS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        }];
        if let Some(atlas) = atlas {
            entries.push(wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(atlas),
            });
        }
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(fragment),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Self {
            pipeline,
            uniform,
            bindings,
        }
    }

    fn callback(
        self: &Arc<Self>,
        rect: egui::Rect,
        params: [f32; UNIFORM_FLOATS],
    ) -> egui::PaintCallback {
        egui_wgpu::Callback::new_paint_callback(
            rect,
            Draw {
                layer: Arc::clone(self),
                params,
            },
        )
    }
}

struct Draw {
    layer: Arc<Layer>,
    params: [f32; UNIFORM_FLOATS],
}

impl egui_wgpu::CallbackTrait for Draw {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let mut bytes = [0; UNIFORM_FLOATS * 4];
        for (slot, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(self.params) {
            *slot = value.to_ne_bytes();
        }
        queue.write_buffer(&self.layer.uniform, 0, &bytes);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        pass.set_pipeline(&self.layer.pipeline);
        pass.set_bind_group(0, &self.layer.bindings, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_user_switches_control_each_effect_layer() {
        let mut state = PlayerState::default();
        let palette = theme::PALETTES[0];
        let frame = |state: &PlayerState, now| {
            EffectFrame::new(
                state,
                palette,
                egui::vec2(800.0, 600.0),
                1.0,
                3.0,
                now,
                egui::pos2(400.0, 180.0),
                &[0.5; 64],
            )
            .params
        };
        let library = frame(&state, false);
        let now = frame(&state, true);
        assert_eq!(library[28], 1.0);
        assert_eq!(library[29], 64.0);
        assert_eq!(library[34], 0.0);
        assert_eq!(now[34], 0.34);
        assert_eq!(now[39], 3.0); // NoiseMode::Both
        assert!((now[41] - 0.04).abs() < 1e-6);
        assert_eq!(now[111], 0.5);
        state.background_spectrum = BackgroundSpectrum::Everywhere;
        state.library_rain = LibraryRain::Off;
        assert_eq!(frame(&state, false)[34], 0.34);
        state.optics.grid = false;
        state.optics.scan = 0.0;
        state.optics.noise_mode = NoiseMode::Off;
        state.optics.noise_intensity = 0;
        state.optics.vignette = false;
        state.optics.ambient_mode = AmbientMode::Static;
        state.background_spectrum = BackgroundSpectrum::Off;
        let quiet = frame(&state, false);
        assert_eq!(quiet[28], 0.0);
        assert_eq!(quiet[38], 0.0);
        assert_eq!(quiet[39], 0.0);
        assert_eq!(quiet[40], 0.0);
        assert_eq!(quiet[41], 0.0);
        assert!(!animation_active(&state, false));
    }
}
