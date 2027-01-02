//! Grafon.drawSats and Grafon.specEffect share one optional scene pass.
//! Plan the world and projected effects under the sharp interface.
use crate::{play::sats::BlastPreview, story::StoryState};
use bevy::{
    asset::{embedded_asset, load_embedded_asset},
    core_pipeline::{Core2d, Core2dSystems, FullscreenShader, tonemapping::tonemapping},
    prelude::*,
    render::{
        GpuResourceAppExt, Render, RenderApp, RenderStartup, RenderSystems,
        extract_component::{ExtractComponent, ExtractComponentPlugin},
        render_resource::{
            binding_types::{sampler, texture_2d, uniform_buffer},
            *,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        view::{PostProcessBindGroupCache, ViewTarget},
    },
    shader::load_shader_library,
};

pub(super) fn install(app: &mut App) {
    app.add_systems(PostUpdate, toggle.after(super::Projected));
}

pub(super) struct FilterPlugin;

impl Plugin for FilterPlugin {
    fn build(&self, app: &mut App) {
        load_shader_library!(app, "sats_color.wesl");
        embedded_asset!(app, "scene_filter.wesl");
        app.add_plugins(ExtractComponentPlugin::<SceneFilter>::default());
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render
            .init_gpu_resource::<SpecializedRenderPipelines<FilterPipeline>>()
            .add_systems(RenderStartup, init)
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareBindGroups))
            .add_systems(
                Core2d,
                draw.in_set(Core2dSystems::PostProcess).after(tonemapping),
            );
    }
}

// Removing this component also drops cached references to both scene textures.
#[derive(Component, Clone, PartialEq, ExtractComponent)]
#[extract_app(RenderApp)]
#[extract_component_sync_target((Self, Bindings))]
pub(super) enum SceneFilter {
    Planning { blur: f32, ring: Vec3 },
    Color([[f32; 4]; 3]),
}

fn toggle(
    story: Res<StoryState>,
    cameras: Query<(
        Entity,
        &Camera,
        &Projection,
        &BlastPreview,
        Option<&super::GuestView>,
        Option<&SceneFilter>,
    )>,
    mut commands: Commands,
) {
    for (entity, camera, projection, blast, guest, current) in &cameras {
        let script = story.for_actor(super::GuestView::seat(guest));
        let filter = if let Some(matrix) = script.and_then(|s| s.scene_color) {
            Some(SceneFilter::Color(matrix))
        } else if let Some(ring) = blast.0 {
            let blur = match projection {
                Projection::Orthographic(ortho) => {
                    let dpi = camera.target_scaling_factor().unwrap_or(1.);
                    dpi / (crate::room::TILE * ortho.scale)
                }
                _ => 1.,
            };
            Some(SceneFilter::Planning { blur, ring })
        } else {
            None
        };
        if filter.as_ref() != current {
            if let Some(filter) = filter {
                commands.entity(entity).insert(filter);
            } else {
                commands.entity(entity).remove::<SceneFilter>();
            }
        }
    }
}

#[derive(ShaderType, Default)]
struct ColorTransform {
    rows: [Vec4; 3],
    ring: Vec4,
    enabled: u32,
    blur: f32,
}

// Each effect has a different uniform and bind layout. Keep their caches
// distinct while sharing the full-screen vertex, sampler and output contract.
#[derive(Resource)]
pub(super) struct ScenePass<U> {
    pub(super) layout: BindGroupLayoutDescriptor,
    pub(super) sampler: Sampler,
    vertex: FullscreenShader,
    fragment: Handle<Shader>,
    uniform: std::marker::PhantomData<fn() -> U>,
}

impl<U> ScenePass<U> {
    pub(super) fn new(
        device: &RenderDevice,
        vertex: &FullscreenShader,
        layout: BindGroupLayoutDescriptor,
        fragment: Handle<Shader>,
    ) -> Self {
        Self {
            layout,
            sampler: device.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..default()
            }),
            vertex: vertex.clone(),
            fragment,
            uniform: default(),
        }
    }
}

type FilterPipeline = ScenePass<ColorTransform>;

fn init(
    mut commands: Commands,
    device: Res<RenderDevice>,
    assets: Res<AssetServer>,
    vertex: Res<FullscreenShader>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "scene_filter",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<ColorTransform>(false),
            ),
        ),
    );
    commands.insert_resource(FilterPipeline::new(
        &device,
        &vertex,
        layout,
        load_embedded_asset!(assets.as_ref(), "scene_filter.wesl"),
    ));
}

impl<U: Send + Sync + 'static> SpecializedRenderPipeline for ScenePass<U> {
    type Key = TextureFormat;

    fn specialize(&self, format: TextureFormat) -> RenderPipelineDescriptor {
        RenderPipelineDescriptor {
            label: Some(self.layout.label.clone()),
            layout: vec![self.layout.clone()],
            vertex: self.vertex.to_vertex_state(),
            fragment: Some(FragmentState {
                shader: self.fragment.clone(),
                targets: vec![Some(ColorTargetState {
                    format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            ..default()
        }
    }
}

#[derive(Component)]
pub(super) struct Bindings {
    pipeline: CachedRenderPipelineId,
    effect: SceneFilter,
    groups: PostProcessBindGroupCache,
}

fn prepare(
    mut commands: Commands,
    views: Query<(Entity, &ViewTarget, &SceneFilter, Option<&Bindings>)>,
    pipeline: Res<FilterPipeline>,
    mut variants: ResMut<SpecializedRenderPipelines<FilterPipeline>>,
    cache: Res<PipelineCache>,
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
) {
    for (entity, target, effect, previous) in &views {
        if let Some(previous) = previous
            && &previous.effect == effect
            && !previous.groups.should_update(target)
        {
            continue;
        }
        let mut buffer = UniformBuffer::from(match *effect {
            SceneFilter::Planning { blur, ring } => ColorTransform {
                ring: ring.extend(0.),
                blur,
                ..default()
            },
            SceneFilter::Color(rows) => ColorTransform {
                rows: rows.map(Vec4::from_array),
                enabled: 1,
                ..default()
            },
        });
        buffer.write_buffer(&device, &queue);
        let layout = cache.get_bind_group_layout(&pipeline.layout);
        let groups = PostProcessBindGroupCache::new(target, |source: &TextureView| {
            let group = device.create_bind_group(
                "scene_filter",
                &layout,
                &BindGroupEntries::sequential((source, &pipeline.sampler, &buffer)),
            );
            (source.id(), group)
        });
        commands.entity(entity).insert(Bindings {
            pipeline: variants.specialize(&cache, &pipeline, target.main_texture_format()),
            effect: effect.clone(),
            groups,
        });
    }
}

fn draw(
    view: ViewQuery<(&ViewTarget, &Bindings), With<SceneFilter>>,
    cache: Res<PipelineCache>,
    mut context: RenderContext,
) {
    let (target, bindings) = view.into_inner();
    let Some(pipeline) = cache.get_render_pipeline(bindings.pipeline) else {
        return;
    };
    // Only swap the render target when the shader is ready.
    let pass = target.post_process_write();
    let mut render = context
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("scene_filter"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: pass.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            ..default()
        });
    render.set_pipeline(pipeline);
    render.set_bind_group(0, bindings.groups.get_current_bind_group(pass.source), &[]);
    render.draw(0..3, 0..1);
}
