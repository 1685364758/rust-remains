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
    if pending.0.is_empty() {
        return;
    }
    let draw = &mut *draw;
    let mut batch = Batch::default();
    pending.draw_ready(
        |id| images.get(id).map(|image| (image, image.size_2d())),
        |request, image| {
            // Only cropped pose-cache entries accept copies. UI canvases
            // and glow passes have their own clipping and render targets.
            let group = image
                .texture_descriptor
                .usage
                .contains(wgpu::TextureUsages::COPY_DST)
                && request.size.max_element() <= SIDE
                && !draw.library.glows.contains_key(&request.pose.root);
            if !group || !batch.fits(request.size) {
                batch.flush(draw, &device, &queue);
            }
            if batch.copies.is_empty() {
                draw.scene.reset();
            }
            let transform = if group {
                batch.push(image, request.size) * request.transform
            } else {
                request.transform
            };
            request
                .pose
                .draw(&draw.library, &mut draw.scene, transform, &request.style);
            if !group {
                draw.paint(image, Some(request), &device, &queue);
            }
        },
    );
    batch.flush(draw, &device, &queue);
}

// Pack simultaneous misses into rows. Each pose already has a transparent
// texel of padding. The temporary surface is at most 4 MiB and a single
// miss still renders straight into its final texture.
const SIDE: u32 = 1024;

#[derive(Default)]
struct Batch<'a> {
    copies: Vec<(&'a GpuImage, UVec2)>,
    cursor: UVec2,
    size: UVec2,
}

impl<'a> Batch<'a> {
    fn fits(&mut self, size: UVec2) -> bool {
        if self.cursor.x + size.x > SIDE {
            self.cursor = uvec2(0, self.size.y);
        }
        self.cursor.y + size.y <= SIDE
    }

    fn push(&mut self, image: &'a GpuImage, size: UVec2) -> Affine {
        let origin = self.cursor;
        self.copies.push((image, origin));
        self.size = self.size.max(origin + size);
        self.cursor.x += size.x;
        Affine::translate((origin.x as f64, origin.y as f64))
    }

    fn flush(&mut self, draw: &mut Draw, device: &RenderDevice, queue: &RenderQueue) {
        let Some(&(first, _)) = self.copies.first() else {
            return;
        };
        if self.copies.len() == 1 {
            draw.paint(first, None, device, queue);
        } else {
            let device = device.wgpu_device();
            let mut desc = first.texture_descriptor.clone();
            desc.size.width = self.size.x;
            desc.size.height = self.size.y;
            desc.usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC;
            let sheet = device.create_texture(&desc);
            draw.submit(device, queue, &sheet.create_view(&default()), desc.size);
            let mut encoder = device.create_command_encoder(&default());
            for &(image, origin) in &self.copies {
                let mut src = sheet.as_image_copy();
                src.origin.x = origin.x;
                src.origin.y = origin.y;
                encoder.copy_texture_to_texture(
                    src,
                    image.texture.as_image_copy(),
                    image.texture_descriptor.size,
                );
            }
            queue.submit([encoder.finish()]);
        }
        self.copies.clear();
        self.cursor = UVec2::ZERO;
        self.size = UVec2::ZERO;
    }
}

impl Draw {
    fn submit(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        size: wgpu::Extent3d,
    ) {
        trace!(width = size.width, height = size.height, "Vello draw");
        let params = RenderParams {
            base_color: PaintColor::TRANSPARENT,
            width: size.width,
            height: size.height,
            antialiasing_method: AaConfig::Area,
        };
        self.renderer
            .get()
            .render_to_texture(device, queue, &self.scene, target, &params)
            .expect("draw vector image");
    }

    fn paint(
        &mut self,
        image: &GpuImage,
        request: Option<&Request>,
        device: &RenderDevice,
        queue: &RenderQueue,
    ) {
        let view = image.texture.create_view(&wgpu::TextureViewDescriptor {
            usage: Some(wgpu::TextureUsages::STORAGE_BINDING),
            ..default()
        });
        let device = device.wgpu_device();
        let filter = request.and_then(|r| {
            self.library
                .glows
                .get(&r.pose.root)
                .map(|&fx| (fx, r.transform))
        });
        let intermediate = filter.map(|_| {
            device
                .create_texture(&image.texture_descriptor)
                .create_view(&Default::default())
        });
        let target = intermediate.as_ref().unwrap_or(&view);
        self.submit(device, queue, target, image.texture_descriptor.size);
        if let Some((fx, transform)) = filter {
            self.outline.apply(
                device,
                queue,
                target,
                &view,
                fx,
                transform.as_coeffs()[0] as f32,
            );
        }
    }
}
