//! Render vector cache misses on Bevy's existing wgpu device. Vello writes
//! straight RGBA bytes. Only the sampling view decodes sRGB in the sprite pass.
use super::scene::{ActorStyle, Pose};
use super::{outline::Outline, scene::Library};
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems,
        render_asset::RenderAssets,
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
    },
};
use std::sync::{Arc, Mutex};
use vello::{
    AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene, kurbo::Affine,
    peniko::Color as PaintColor, wgpu,
};

pub(super) fn target([width, height]: [u32; 2]) -> Image {
    let mut output = Image::new_uninit(
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        wgpu::TextureDimension::D2,
        wgpu::TextureFormat::Rgba8Unorm,
        RenderAssetUsages::default(),
    );
    output.texture_descriptor.usage =
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING;
    output.texture_descriptor.view_formats = &[wgpu::TextureFormat::Rgba8UnormSrgb];
    output.texture_view_descriptor = Some(wgpu::TextureViewDescriptor {
        format: Some(wgpu::TextureFormat::Rgba8UnormSrgb),
        usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
        ..default()
    });
    output
}

struct Request {
    dst: Handle<Image>,
    pose: Pose,
    size: UVec2,
    transform: Affine,
    style: ActorStyle,
}

#[derive(Default)]
pub(super) struct Requests(Mutex<Vec<Request>>);

impl Requests {
    pub(super) fn push(&self, target: &Handle<Image>, node: u32, size: UVec2, transform: Affine) {
        self.styled(target, node.into(), size, transform, ActorStyle::default());
    }

    pub(super) fn styled(
        &self,
        target: &Handle<Image>,
        pose: Pose,
        size: UVec2,
        transform: Affine,
        style: ActorStyle,
    ) {
        self.0.lock().unwrap().push(Request {
            dst: target.clone(),
            pose,
            size,
            transform,
            style,
        });
    }
}

// Take the same frame's snapshot as Bevy's image extraction. In pipelined
// rendering the main world can already be resizing a UI image for frame N+1
// while the render world is still preparing frame N under the same handle.
#[derive(Resource, Default)]
pub(super) struct Pending(Vec<Request>);

fn extract(art: Extract<Res<super::Artwork>>, mut pending: ResMut<Pending>) {
    pending.collect(&art.requests);
}

impl Pending {
    fn collect(&mut self, requests: &Requests) {
        self.0.append(&mut requests.0.lock().unwrap());
    }

    fn draw_ready<T>(
        &mut self,
        mut texture: impl FnMut(AssetId<Image>) -> Option<(T, UVec2)>,
        mut paint: impl FnMut(&Request, T),
    ) {
        self.0.retain(|request| {
            let Some((image, size)) = texture(request.dst.id()) else {
                return true;
            };
            if size == request.size {
                paint(request, image);
            }
            // fit_ui only grows a handle's canvas. Wait for a pending
            // upload but discard superseded draws after a larger resize.
            size.cmplt(request.size).any()
        });
    }
}

#[test]
fn work_bar_resize_waits_for_the_matching_gpu_canvas() {
    let requests = Requests::default();
    let mut pending = Pending::default();
    let bar = Handle::<Image>::default();
    let base = UVec2::new(50, 6);
    let submit = |scale: u32| {
        requests.push(&bar, 1, base * scale, Affine::scale(f64::from(scale)));
    };
    let render = |pending: &mut Pending, size: Option<UVec2>| {
        let mut painted = Vec::new();
        pending.draw_ready(
            |id| {
                assert_eq!(id, bar.id());
                size.map(|s| ((), s))
            },
            |request, ()| painted.push(request.size),
        );
        painted
    };
    submit(1);
    pending.collect(&requests);
    // Window scaling starts on the main thread before the first frame draws.
    submit(2);
    assert_eq!(render(&mut pending, Some(base)), [base]);
    pending.collect(&requests);
    assert!(render(&mut pending, None).is_empty());
    assert!(render(&mut pending, Some(base)).is_empty());
    assert_eq!(render(&mut pending, Some(base * 2)), [base * 2]);
    // A second resize before upload supersedes the intermediate density.
    submit(3);
    submit(4);
    pending.collect(&requests);
    assert_eq!(render(&mut pending, Some(base * 4)), [base * 4]);
    assert!(pending.0.is_empty());
}

#[derive(Resource)]
pub(super) struct Draw {
    library: Arc<Library>,
    renderer: bevy::platform::cell::SyncCell<Renderer>,
    outline: Outline,
    scene: Scene,
}

pub(super) fn install(app: &mut App, library: Arc<Library>) {
    super::snapshot::install(app);
    app.sub_app_mut(RenderApp)
        .init_resource::<Pending>()
        .add_systems(ExtractSchedule, extract)
        .add_systems(
            RenderStartup,
            move |mut commands: Commands, device: Res<RenderDevice>| {
                let options = RendererOptions {
                    antialiasing_support: AaSupport::area_only(),
                    ..default()
                };
                let renderer =
                    Renderer::new(device.wgpu_device(), options).expect("initialize Vello");
                commands.insert_resource(Draw {
                    outline: Outline::new(device.wgpu_device()),
                    renderer: bevy::platform::cell::SyncCell::new(renderer),
                    library: library.clone(),
                    scene: Scene::new(),
                });
            },
        )
        .add_systems(
            Render,
            render
                .in_set(RenderSystems::PrepareResources)
                .after(RenderSystems::PrepareAssets),
        );
}

pub(super) fn render(
    mut draw: ResMut<Draw>,
    mut pending: ResMut<Pending>,
    images: Res<RenderAssets<GpuImage>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    pending.draw_ready(
        |id| images.get(id).map(|image| (image, image.size_2d())),
        |request, image| draw.paint(request, image, &device, &queue),
    );
}

impl Draw {
    fn paint(
        &mut self,
        request: &Request,
        image: &GpuImage,
        device: &RenderDevice,
        queue: &RenderQueue,
    ) {
        let Self {
            renderer,
            outline,
            library,
            scene,
        } = self;
        let view = image.texture.create_view(&wgpu::TextureViewDescriptor {
            usage: Some(wgpu::TextureUsages::STORAGE_BINDING),
            ..default()
        });
        let size = image.texture_descriptor.size;
        let params = RenderParams {
            base_color: PaintColor::TRANSPARENT,
            width: size.width,
            height: size.height,
            antialiasing_method: AaConfig::Area,
        };
        scene.reset();
        request
            .pose
            .draw(library, scene, request.transform, &request.style);
        let device = device.wgpu_device();
        let filter = library.glows.get(&request.pose.root);
        let intermediate = filter.map(|_| {
            device
                .create_texture(&image.texture_descriptor)
                .create_view(&Default::default())
        });
        let target = intermediate.as_ref().unwrap_or(&view);
        renderer
            .get()
            .render_to_texture(device, queue, scene, target, &params)
            .expect("draw vector image");
        if let Some(fx) = filter {
            outline.apply(
                device,
                queue,
                target,
                &view,
                *fx,
                request.transform.as_coeffs()[0] as f32,
            );
        }
    }
}
