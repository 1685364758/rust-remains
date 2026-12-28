//! Source-authored UI filters run once per new density on the same queue as
//! Vello. This pass sees the original undisturbed shape, including gradients.
use super::scene::Glow;
use vello::wgpu::{self, util::DeviceExt};

pub(super) struct Outline(wgpu::ComputePipeline);

impl Outline {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Inventory outline"),
            source: wgpu::ShaderSource::Wgsl(include_str!("outline.wgsl").into()),
        });
        Self(
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Inventory outline"),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            }),
        )
    }

    pub(super) fn apply(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        src: &wgpu::TextureView,
        dest: &wgpu::TextureView,
        fx: Glow,
        scale: f32,
    ) {
        let [r, g, b, a] = fx.rgba.map(|c| f32::from(c) / 255.);
        let data = [r, g, b, a, fx.blur * scale, fx.strength, 0., 0.];
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Outline parameters"),
            usage: wgpu::BufferUsages::UNIFORM,
            contents: data.map(f32::to_ne_bytes).as_flattened(),
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Outline views"),
            layout: &self.0.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(dest),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.0);
            pass.set_bind_group(0, &bindings, &[]);
            let size = src.texture().size();
            pass.dispatch_workgroups(size.width.div_ceil(8), size.height.div_ceil(8), 1);
        }
        queue.submit([encoder.finish()]);
    }
}
