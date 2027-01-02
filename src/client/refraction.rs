//! Active camouflage samples only the part of the scene behind the current
//! pose. The second view texture is scratch space, never the new output.
use super::{AvatarLayers, AvatarView, Player, Projected, title::Title};
use crate::{creature::Senses, play::sats::Sats};
use bevy::{
    asset::{embedded_asset, load_embedded_asset},
    camera::CameraMainTextureUsages,
    core_pipeline::{Core2d, Core2dSystems, FullscreenShader, tonemapping::tonemapping},
    prelude::*,
    render::{
        GpuResourceAppExt, Render, RenderApp, RenderStartup, RenderSystems,
        extract_component::{ExtractComponent, ExtractComponentPlugin},
        render_asset::RenderAssets,
        render_resource::{
            binding_types::{sampler, texture_2d, uniform_buffer},
            *,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        texture::GpuImage,
        view::{PostProcessBindGroupCache, ViewTarget},
    },
};

pub(super) struct RefractionPlugin;

impl Plugin for RefractionPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "refraction.wgsl");
        app.add_plugins(ExtractComponentPlugin::<Field>::default())
            .add_systems(
                Update,
                |mut cameras: Query<&mut CameraMainTextureUsages, Added<Camera2d>>| {
                    for mut usage in &mut cameras {
                        usage.0 |= TextureUsages::COPY_DST;
                    }
                },
            );
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render
            .init_gpu_resource::<SpecializedRenderPipelines<Refraction>>()
            .add_systems(RenderStartup, init)
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareBindGroups))
            .add_systems(
                Core2d,
                draw.in_set(Core2dSystems::PostProcess).after(tonemapping),
            );
    }
}

#[derive(Clone, Copy, Default, PartialEq, ShaderType)]
struct Lens {
    center: Vec2,
    height: f32,
    radius: f32,
    inverse: Vec4,
    uv_rect: Vec4,
}

#[derive(Component, Clone, ExtractComponent)]
#[extract_app(RenderApp)]
#[extract_component_sync_target((Self, Bindings))]
pub(super) struct Field(Vec<Projection>);

pub(super) fn install(app: &mut App) {
    app.add_systems(PostUpdate, project.in_set(Projected));
}

#[derive(Clone)]
struct Projection {
    mask: Handle<Image>,
    lens: Lens,
    bounds: URect,
}

fn project(
    mut commands: Commands,
    title: Option<Res<Title>>,
    sats: Query<&Sats>,
    story: Res<crate::story::StoryState>,
    players: Query<(&Senses, &Player, &AvatarView, &super::PlayerId)>,
    avatars: Query<(&Sprite, &GlobalTransform, &Visibility)>,
    creatures: Query<(
        &crate::creature::view::Picture,
        &Sprite,
        &GlobalTransform,
        &Visibility,
    )>,
    enemies: Query<(&crate::creature::Brain, &crate::play::Health)>,
    images: Res<Assets<Image>>,
    cameras: Query<
        (
            Entity,
            &Camera,
            &GlobalTransform,
            Has<Field>,
            &super::PlayerView,
        ),
        With<Camera2d>,
    >,
) {
    // A screen-space pass would stamp the hidden silhouette on top of the
    // cabinet. Recesses leave the player in front of the scenery.
    use crate::room::CoverKind;

    for (entity, camera, camera_pose, active, view) in &cameras {
        let project_mask = |sprite: &Sprite, pose: &GlobalTransform, strength: f32, atlas: bool| {
            let mut uv_rect = vec4(0., 0., 1., 1.);
            let scale = camera.target_scaling_factor()?;
            let project_point = |p: Vec2| {
                camera
                    .world_to_viewport(camera_pose, pose.transform_point(p.extend(0.)))
                    .ok()
                    .map(|v| v * scale)
            };
            let mut size = sprite.custom_size?;
            // Dash::size adds symmetric transparent padding to the quad.
            if let Some(rect) = sprite.rect {
                let pixels = images.get(&sprite.image)?.size_f32();
                if atlas {
                    let min = rect.min / pixels;
                    let span = rect.size() / pixels;
                    uv_rect = vec4(min.x, min.y, span.x, span.y);
                } else {
                    size *= pixels / rect.size();
                }
            }
            let center = project_point(Vec2::ZERO)?;
            let x = project_point(Vec2::X * size.x)? - center;
            let y = project_point(Vec2::NEG_Y * size.y)? - center;
            let axes = Mat2::from_cols(
                if sprite.flip_x { -x } else { x },
                if sprite.flip_y { -y } else { y },
            );
            if !axes.is_finite() || axes.determinant().abs() < 1. {
                return None;
            }
            let height = y.length();
            let radius = (height * 0.025).clamp(1., 8.) * strength;
            let half = (x.abs() + y.abs()) * 0.5 + Vec2::splat(radius.ceil() + 2.);
            let limit = camera.physical_target_size()?.as_vec2();
            let min = (center - half).floor().clamp(Vec2::ZERO, limit).as_uvec2();
            let max = (center + half).ceil().clamp(Vec2::ZERO, limit).as_uvec2();
            (max.cmpgt(min).all()).then(|| Projection {
                mask: sprite.image.clone(),
                lens: Lens {
                    center,
                    height,
                    radius,
                    uv_rect,
                    inverse: Vec4::from_array(axes.inverse().to_cols_array()),
                },
                bounds: URect::from_corners(min, max),
            })
        };
        let mut masks = Vec::new();
        if title.is_none() && !sats.get(view.operator).is_ok_and(Sats::planning) {
            for (picture, sprite, pose, visible) in &creatures {
                if *visible != Visibility::Hidden
                    && let Ok((brain, hp)) = enemies.get(picture.0)
                    && hp.alive()
                    && let Some(strength) = brain.cloak_distortion()
                    && let Some(mask) = project_mask(sprite, pose, strength, true)
                {
                    masks.push(mask);
                }
            }
            for (senses, actor, avatar, &id) in &players {
                if senses.cloaked()
                    && !matches!(
                        AvatarLayers::cover(actor, &story, id),
                        Some(CoverKind::Edge | CoverKind::Center)
                    )
                    && let Ok((sprite, pose, visible)) = avatars.get(avatar.body)
                    && *visible != Visibility::Hidden
                    && sprite.color.alpha() > 0.
                    && let Some(mask) = project_mask(sprite, pose, 1., false)
                {
                    masks.push(mask);
                }
            }
        }
        if !masks.is_empty() {
            commands.entity(entity).insert(Field(masks));
        } else if active {
            commands.entity(entity).remove::<Field>();
        }
    }
}

type Refraction = super::scene_filter::ScenePass<Lens>;

fn init(
    mut commands: Commands,
    device: Res<RenderDevice>,
    assets: Res<AssetServer>,
    vertex: Res<FullscreenShader>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "refraction",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<Lens>(false),
            ),
        ),
    );
    commands.insert_resource(Refraction::new(
        &device,
        &vertex,
        layout,
        load_embedded_asset!(assets.as_ref(), "refraction.wgsl"),
    ));
}

#[derive(Component)]
pub(super) struct Bindings {
    pipeline: CachedRenderPipelineId,
    masks: Vec<MaskBinding>,
}

struct MaskBinding {
    index: usize,
    mask: TextureViewId,
    groups: PostProcessBindGroupCache,
    buffer: UniformBuffer<Lens>,
}

fn prepare(
    mut commands: Commands,
    mut views: Query<(Entity, &ViewTarget, &Field, Option<&mut Bindings>)>,
    images: Res<RenderAssets<GpuImage>>,
    pipeline: Res<Refraction>,
    mut variants: ResMut<SpecializedRenderPipelines<Refraction>>,
    cache: Res<PipelineCache>,
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
) {
    for (entity, target, field, previous) in &mut views {
        let mut bindings = previous
            .map(|mut old| std::mem::take(&mut old.masks))
            .unwrap_or_default();
        let mut count = 0;
        for (index, projection) in field.0.iter().enumerate() {
            let Some(mask) = images.get(&projection.mask) else {
                continue;
            };
            let id = mask.texture_view.id();
            let buffer = if let Some(old) = bindings.get_mut(count) {
                if *old.buffer.get() != projection.lens {
                    old.buffer.set(projection.lens);
                    old.buffer.write_buffer(&device, &queue);
                }
                if old.mask == id && !old.groups.should_update(target) {
                    old.index = index;
                    count += 1;
                    continue;
                }
                std::mem::take(&mut old.buffer)
            } else {
                let mut buffer = UniformBuffer::from(projection.lens);
                buffer.write_buffer(&device, &queue);
                buffer
            };
            let layout = cache.get_bind_group_layout(&pipeline.layout);
            let groups = PostProcessBindGroupCache::new(target, |source: &TextureView| {
                let group = device.create_bind_group(
                    "refraction",
                    &layout,
                    &BindGroupEntries::sequential((
                        source,
                        &mask.texture_view,
                        &pipeline.sampler,
                        &buffer,
                    )),
                );
                (source.id(), group)
            });
            let next = MaskBinding {
                index,
                mask: id,
                groups,
                buffer,
            };
            if count == bindings.len() {
                bindings.push(next);
            } else {
                bindings[count] = next;
            }
            count += 1;
        }
        bindings.truncate(count);
        commands.entity(entity).insert(Bindings {
            pipeline: variants.specialize(&cache, &pipeline, target.main_texture_format()),
            masks: bindings,
        });
    }
}

fn draw(
    view: ViewQuery<(&ViewTarget, &Field, &Bindings)>,
    cache: Res<PipelineCache>,
    mut context: RenderContext,
) {
    let (target, field, bindings) = view.into_inner();
    let Some(pipeline) = cache.get_render_pipeline(bindings.pipeline) else {
        return;
    };
    for binding in &bindings.masks {
        let region = field.0[binding.index].bounds;
        let main = target.main_texture();
        let scratch = target.main_texture_other();
        if !scratch.usage().contains(TextureUsages::COPY_DST)
            || region.max.x > main.width()
            || region.max.y > main.height()
        {
            return;
        }
        let origin = Origin3d {
            x: region.min.x,
            y: region.min.y,
            z: 0,
        };
        let encoder = context.command_encoder();
        encoder.copy_texture_to_texture(
            TexelCopyTextureInfo {
                origin,
                ..main.as_image_copy()
            },
            TexelCopyTextureInfo {
                origin,
                ..scratch.as_image_copy()
            },
            Extent3d {
                width: region.width(),
                height: region.height(),
                depth_or_array_layers: 1,
            },
        );
        let mut render = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("refraction"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target.main_texture_view(),
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            ..default()
        });
        render.set_scissor_rect(origin.x, origin.y, region.width(), region.height());
        render.set_pipeline(pipeline);
        render.set_bind_group(
            0,
            binding
                .groups
                .get_current_bind_group(target.main_texture_other_view()),
            &[],
        );
        render.draw(0..3, 0..1);
    }
}
