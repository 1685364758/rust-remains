//! Particle and pulse atlases share one shader with two blend pipelines.
use bevy::prelude::*;
use bevy::{
    asset::{AssetPath, embedded_asset, embedded_path},
    mesh::MeshVertexBufferLayoutRef,
    render::render_resource::{
        AsBindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState,
        RenderPipelineDescriptor, SpecializedMeshPipelineError,
    },
    shader::ShaderRef,
    sprite_render::{Material2dKey, Material2dPipeline},
};

pub(crate) fn set_blend(descriptor: &mut RenderPipelineDescriptor, blend: BlendState) {
    if let Some(fragment) = &mut descriptor.fragment
        && let Some(Some(target)) = fragment.targets.first_mut()
    {
        target.blend = Some(blend);
    }
}

// Screen is S + D * (1 - S) for premultiplied source S.
pub(super) const SCREEN_BLEND: BlendState = BlendState {
    color: BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::OneMinusSrc,
        operation: BlendOperation::Add,
    },
    alpha: BlendComponent::OVER,
};

/// Premultiplied color is shared. The blend choice only affects pipeline
/// specialization, so sprite instances carry no additional uniforms.
#[derive(Asset, Reflect, Clone, AsBindGroup)]
#[bind_group_data(bool)]
pub(crate) struct Screen {
    multiply: bool,
}

impl From<&Screen> for bool {
    fn from(material: &Screen) -> Self {
        material.multiply
    }
}

impl MaterialExtension2d for Screen {
    fn fragment_shader() -> Option<ShaderRef> {
        Some(ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("screen.wesl")).with_source("embedded"),
        ))
    }

    fn specialize(
        _: &Material2dPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: Material2dKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        set_blend(
            descriptor,
            if key.bind_group_data {
                // Multiply is D * (S + 1 - alpha).
                BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::Dst,
                        dst_factor: BlendFactor::OneMinusSrcAlpha,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent::OVER,
                }
            } else {
                SCREEN_BLEND
            },
        );
        Ok(())
    }
}

#[derive(Resource)]
pub(crate) struct ScreenBlend(pub Handle<Screen>, pub Handle<Screen>);

/// Flash compositing for particles and unit color transforms.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Reflect)]
#[repr(u32)]
pub(crate) enum Mode {
    Normal,
    Screen,
    HardLight,
    HardDark,
    Elite,
}

#[derive(Asset, Reflect, Clone, AsBindGroup)]
#[bind_group_data(Mode)]
pub(crate) struct FlashBlend {
    #[uniform(20)]
    offset: Vec3,
    #[uniform(20)]
    mode: u32,
    kind: Mode,
}

/// An overlay that redraws a sprite from its atlas also needs its source color.
#[derive(bevy::ecs::query::QueryData)]
pub(super) struct SpriteSource {
    pub sprite: &'static Sprite,
    pub transform: &'static Transform,
    material: Option<&'static SpriteMaterial<FlashBlend>>,
}

impl SpriteSourceItem<'_, '_> {
    pub fn elite_offset(&self, materials: &Assets<FlashBlend>) -> Vec3 {
        self.material
            .map_or(Vec3::ZERO, |m| materials.get(&m.0).unwrap().offset)
    }
}

impl From<&FlashBlend> for Mode {
    fn from(material: &FlashBlend) -> Self {
        material.kind
    }
}

impl MaterialExtension2d for FlashBlend {
    fn fragment_shader() -> Option<ShaderRef> {
        Some(ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("flash_blend.wesl")).with_source("embedded"),
        ))
    }

    fn specialize(
        _: &Material2dPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: Material2dKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        set_blend(
            descriptor,
            match key.bind_group_data {
                Mode::Normal | Mode::Elite => BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                Mode::Screen | Mode::HardLight => SCREEN_BLEND,
                Mode::HardDark => BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::Src,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                },
            },
        );
        Ok(())
    }
}

#[derive(Resource)]
pub(crate) struct FlashSprites {
    pub arrival: Handle<FlashBlend>,
    pub departure: Handle<FlashBlend>,
    /// Multiply dark channels first, then screen the highlights.
    pub hard_light: [Handle<FlashBlend>; 2],
    pub elite: [Handle<FlashBlend>; 4],
}

impl FlashSprites {
    // Unit.heroTransforms, in sRGB bytes. Use the same offsets when
    // freezing the last visible frame without cloning the entire atlas.
    pub const ELITE: [Vec3; 4] = [
        vec3(64., 0., 0.),
        vec3(0., 32., 64.),
        vec3(32., 0., 64.),
        vec3(0., 64., 0.),
    ];

    pub(super) fn new(materials: &mut Assets<FlashBlend>) -> Self {
        let mut add = |kind, offset| {
            materials.add(FlashBlend {
                offset,
                mode: kind as u32,
                kind,
            })
        };
        Self {
            arrival: add(Mode::Normal, Vec3::ZERO),
            departure: add(Mode::Screen, Vec3::ZERO),
            hard_light: [
                add(Mode::HardDark, Vec3::ZERO),
                add(Mode::HardLight, Vec3::ZERO),
            ],
            elite: Self::ELITE.map(|offset| add(Mode::Elite, offset / 255.)),
        }
    }
}

/// Soft UI gradients authored against a dark backdrop, including the
/// title buttons and the teleport reticle.
#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub(crate) struct FlashFill {
    #[texture(0)]
    #[sampler(1)]
    pub image: Handle<Image>,
    #[uniform(2)]
    pub opacity: f32,
}

impl UiMaterial for FlashFill {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("flash_fill.wgsl")).with_source("embedded"),
        )
    }
}

pub(super) struct ScreenPlugin;
impl Plugin for ScreenPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "screen.wesl");
        bevy::shader::load_shader_library!(app, "sprite_color.wesl");
        embedded_asset!(app, "flash_blend.wesl");
        embedded_asset!(app, "flash_fill.wgsl");
        app.add_plugins((
            UiMaterialPlugin::<FlashFill>::default(),
            SpriteMaterialPlugin::<Screen>::default(),
            SpriteMaterialPlugin::<FlashBlend>::default(),
        ));
        let mut materials = app.world_mut().resource_mut::<Assets<Screen>>();
        let screen = materials.add(Screen { multiply: false });
        let multiply = materials.add(Screen { multiply: true });
        app.insert_resource(ScreenBlend(screen, multiply));
        let sprites = FlashSprites::new(&mut app.world_mut().resource_mut::<Assets<FlashBlend>>());
        app.insert_resource(sprites);
    }
}
