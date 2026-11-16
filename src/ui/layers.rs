use std::sync::Arc;

use eframe::{egui, egui_wgpu, wgpu};

pub struct Quad {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl Quad {
    pub fn new(state: &egui_wgpu::RenderState) -> Arc<Self> {
        let device = &state.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-0 quad"),
            source: wgpu::ShaderSource::Wgsl(include_str!("quad.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stage-0 layers"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: state.target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("palette color"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("quad color"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Arc::new(Self {
            pipeline,
            uniform,
            bind_group,
        })
    }

    pub fn callback(
        self: &Arc<Self>,
        rect: egui::Rect,
        color: egui::Color32,
    ) -> egui::PaintCallback {
        egui_wgpu::Callback::new_paint_callback(
            rect,
            QuadCallback {
                quad: Arc::clone(self),
                color: color.to_normalized_gamma_f32(),
            },
        )
    }
}

struct QuadCallback {
    quad: Arc<Quad>,
    color: [f32; 4],
}

impl egui_wgpu::CallbackTrait for QuadCallback {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        // Separate uniforms prevent the foreground upload from replacing the background color.
        let mut bytes = [0_u8; 16];
        for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(self.color) {
            chunk.copy_from_slice(&value.to_ne_bytes());
        }
        queue.write_buffer(&self.quad.uniform, 0, &bytes);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        pass.set_pipeline(&self.quad.pipeline);
        pass.set_bind_group(0, &self.quad.bind_group, &[]);
        pass.draw(0..6, 0..1);
    }
}
