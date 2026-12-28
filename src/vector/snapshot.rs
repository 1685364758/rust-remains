//! Freeze a multipart sprite once. No GPU readback or per-frame recomposition.
use super::Artwork;
use crate::room::TILE;
use bevy::{
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems,
        render_asset::RenderAssets,
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
    },
};
use std::sync::Mutex;
use vello::wgpu::{self, util::DeviceExt};

pub(crate) struct Layer {
    source: Handle<Image>,
    frame: Rect,
    center: Vec2,
    size: Vec2,
    angle: Vec2,
    alpha: f32,
    depth: f32,
    blend: f32,
    pub offset: Vec3,
}

impl Layer {
    pub fn new(
        sprite: &Sprite,
        pose: &Transform,
        images: &Assets<Image>,
        blend: crate::creature::ParticleBlend,
    ) -> Option<Self> {
        let mut frame = sprite.rect.or_else(|| {
            images
                .get(&sprite.image)
                .map(|i| Rect::from_corners(Vec2::ZERO, i.size_f32()))
        })?;
        let size = sprite.custom_size.unwrap_or(frame.size()) * pose.scale.truncate().abs();
        if size.min_element() <= 0. || sprite.color.alpha() == 0. {
            return None;
        }
        if sprite.flip_x ^ (pose.scale.x < 0.) {
            std::mem::swap(&mut frame.min.x, &mut frame.max.x);
        }
        if sprite.flip_y ^ (pose.scale.y < 0.) {
            std::mem::swap(&mut frame.min.y, &mut frame.max.y);
        }
        Some(Self {
            source: sprite.image.clone(),
            frame,
            center: pose.translation.truncate(),
            size,
            angle: (pose.rotation * Vec3::X).truncate(),
            alpha: sprite.color.alpha(),
            offset: Vec3::ZERO,
            depth: pose.translation.z,
            blend: match blend {
                crate::creature::ParticleBlend::Normal => 0.,
                crate::creature::ParticleBlend::Multiply => 1.,
                crate::creature::ParticleBlend::Screen => 2.,
            },
        })
    }
    fn bounds(&self) -> Rect {
        let axis = self.angle.abs();
        Rect::from_center_size(self.center, axis * self.size.x + axis.yx() * self.size.y)
    }
}

struct Job {
    output: AssetId<Image>,
    layers: Vec<Layer>,
    center: Vec2,
}
#[derive(Default)]
pub(super) struct Requests(Mutex<Vec<Job>>);

impl Artwork {
    pub(crate) fn snapshot(
        &self,
        mut layers: Vec<Layer>,
        color: Color,
    ) -> Option<(Sprite, Transform)> {
        if layers.is_empty() {
            return None;
        }
        debug_assert!(layers.len() <= 5);
        layers.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        let bounds = layers.iter().map(Layer::bounds).reduce(|a, b| a.union(b))?;
        let pixels = (bounds.size() * TILE).ceil().max(Vec2::ONE);
        let center = bounds.center();
        let output = self.animation_canvas(pixels.as_uvec2());
        let pose = Transform::from_translation(center.extend(layers[0].depth));
        self.snapshots.0.lock().unwrap().push(Job {
            output: output.id(),
            layers,
            center,
        });
        Some((
            Sprite {
                image: output,
                custom_size: Some(pixels / TILE),
                color,
                ..default()
            },
            pose,
        ))
    }
}

#[derive(Resource, Default)]
struct Pending(Vec<Job>);
#[derive(Resource)]
struct Pipeline(wgpu::ComputePipeline);

pub(super) fn install(app: &mut App) {
    app.sub_app_mut(RenderApp)
        .init_resource::<Pending>()
        .add_systems(
            ExtractSchedule,
            |art: Extract<Res<Artwork>>,
             images: Extract<Res<Assets<Image>>>,
             mut jobs: ResMut<Pending>| {
                // A room switch can retire the destination while inputs are loading.
                jobs.0.retain(|job| images.contains(job.output));
                jobs.0.append(&mut art.snapshots.0.lock().unwrap());
            },
        )
        .add_systems(
            RenderStartup,
            |mut commands: Commands, device: Res<RenderDevice>| {
                let d = device.wgpu_device();
                let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Sprite snapshot"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("snapshot.wgsl").into()),
                });
                commands.insert_resource(Pipeline(d.create_compute_pipeline(
                    &wgpu::ComputePipelineDescriptor {
                        label: Some("Sprite snapshot"),
                        layout: None,
                        module: &module,
                        entry_point: Some("main"),
                        compilation_options: default(),
                        cache: None,
                    },
                )));
            },
        )
        .add_systems(
            Render,
            paint
                .in_set(RenderSystems::PrepareResources)
                .after(super::gpu::render),
        );
}

fn paint(
    mut jobs: ResMut<Pending>,
    images: Res<RenderAssets<GpuImage>>,
    pipeline: Res<Pipeline>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    if jobs.0.is_empty() {
        return;
    }
    let device = device.wgpu_device();
    let mut encoder = device.create_command_encoder(&default());
    jobs.0.retain(|job| {
        let Some(dst) = images.get(job.output) else {
            return true;
        };
        if job
            .layers
            .iter()
            .any(|l| images.get(l.source.id()).is_none())
        {
            return true;
        }
        let view = dst.texture.create_view(&wgpu::TextureViewDescriptor {
            usage: Some(wgpu::TextureUsages::STORAGE_BINDING),
            ..default()
        });
        // Three structural layers and two optional workshop blend overlays.
        let mut params = [[0f32; 16]; 5];
        let mut bindings = Vec::with_capacity(8);
        for (i, values) in params.iter_mut().enumerate() {
            let layer = &job.layers[i.min(job.layers.len() - 1)];
            if i < job.layers.len() {
                let delta = (layer.center - job.center) * TILE;
                let size = layer.size * TILE;
                *values = [
                    delta.x,
                    delta.y,
                    size.x,
                    size.y,
                    layer.angle.x,
                    layer.angle.y,
                    layer.alpha,
                    layer.blend,
                    layer.frame.min.x,
                    layer.frame.min.y,
                    layer.frame.max.x,
                    layer.frame.max.y,
                    layer.offset.x,
                    layer.offset.y,
                    layer.offset.z,
                    0.,
                ];
            }
            bindings.push(wgpu::BindGroupEntry {
                binding: i as u32,
                resource: wgpu::BindingResource::TextureView(
                    &images.get(layer.source.id()).unwrap().texture_view,
                ),
            });
        }
        let bytes: Vec<_> = params
            .into_iter()
            .flatten()
            .flat_map(f32::to_ne_bytes)
            .collect();
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Snapshot poses"),
            usage: wgpu::BufferUsages::UNIFORM,
            contents: &bytes,
        });
        bindings.push(wgpu::BindGroupEntry {
            binding: 5,
            resource: buffer.as_entire_binding(),
        });
        bindings.push(wgpu::BindGroupEntry {
            binding: 6,
            resource: wgpu::BindingResource::TextureView(&view),
        });
        bindings.push(wgpu::BindGroupEntry {
            binding: 7,
            resource: wgpu::BindingResource::Sampler(
                &images.get(job.layers[0].source.id()).unwrap().sampler,
            ),
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.0.get_bind_group_layout(0),
            entries: &bindings,
        });
        let mut pass = encoder.begin_compute_pass(&default());
        pass.set_pipeline(&pipeline.0);
        pass.set_bind_group(0, &group, &[]);
        let size = dst.size_2d();
        pass.dispatch_workgroups(size.x.div_ceil(8), size.y.div_ceil(8), 1);
        false
    });
    queue.submit([encoder.finish()]);
}

#[test]
fn rotated_snapshot_respects_pivot_and_flip() {
    let sprite = Sprite {
        rect: Some(Rect::new(5., 8., 15., 28.)),
        custom_size: Some(vec2(1., 2.)),
        flip_x: true,
        ..default()
    };
    let mut pose = Transform::from_xyz(3., 4., 5.);
    pose.rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let layer = Layer::new(
        &sprite,
        &pose,
        &Assets::default(),
        crate::creature::ParticleBlend::Normal,
    )
    .unwrap();
    assert!(layer.bounds().size().abs_diff_eq(vec2(2., 1.), 0.00001));
    assert_eq!(layer.bounds().center(), vec2(3., 4.));
    assert_eq!(layer.frame.min.x, 15.);
    assert_eq!(layer.frame.max.x, 5.);
}
