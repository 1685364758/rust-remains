//! The client owns one shared drawing library and a render-world queue.
//! World simulation has no rendering or asset-loader dependency.
pub(crate) mod actor;
mod gpu;
mod outline;
pub mod scene;
pub(crate) mod snapshot;

use bevy::{asset::RenderAssetUsages, image::ImageLoaderSettings, prelude::*};
use scene::{Library, PoseSample};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Bound::{Included, Unbounded},
    sync::{Arc, Mutex},
};
use vello::kurbo::Affine;

#[derive(Default)]
struct Canvases {
    handles: HashMap<String, Handle<Image>>,
    sources: HashMap<AssetId<Image>, (u32, UVec2)>,
}

impl Canvases {
    fn insert(&mut self, path: &str, image: Handle<Image>, node: u32, size: UVec2) {
        self.sources.insert(image.id(), (node, size));
        self.handles.insert(path.to_owned(), image);
    }

    // A land can reuse any of its sheets on backtracking. Across lands only
    // keep what sprites, UI nodes, snapshots or pending draws still own.
    fn release_unused(&mut self) {
        self.handles.retain(|_, handle| {
            if matches!(handle, Handle::Strong(image) if Arc::strong_count(image) == 1) {
                self.sources.remove(&handle.id());
                return false;
            }
            true
        });
    }
}

#[derive(Resource)]
pub(crate) struct Artwork {
    library: Arc<Library>,
    requests: gpu::Requests,
    snapshots: snapshot::Requests,
    server: AssetServer,
    canvases: Mutex<Canvases>,
    aliases: HashMap<String, String>,
}

/// A single animation target, reused across pose changes and repeated frames.
pub(crate) struct PoseCanvas {
    image: Handle<Image>,
    pixels: UVec2,
    drawn: Option<PoseSample>,
}

impl PoseCanvas {
    pub(crate) fn new(art: &Artwork, pixels: UVec2) -> Self {
        Self {
            image: art.animation_canvas(pixels),
            pixels,
            drawn: None,
        }
    }

    pub(crate) fn size(&self) -> Vec2 {
        self.pixels.as_vec2()
    }

    pub(crate) fn show(
        &mut self,
        art: &Artwork,
        sprite: &mut Sprite,
        sample: PoseSample,
        size: Vec2,
    ) -> bool {
        // AssetServer::add queues registration. Keep the previous sprite
        // and its matching mask until the first pose can draw.
        if self.drawn.is_none() && !art.canvas_ready(&self.image) {
            return false;
        }
        if self.drawn != Some(sample) {
            art.requests.styled(
                &self.image,
                art.library.pose(sample),
                self.pixels,
                Affine::IDENTITY,
                default(),
            );
            self.drawn = Some(sample);
        }
        if sprite.image != self.image {
            sprite.image.clone_from(&self.image);
            sprite.custom_size = Some(size);
        }
        true
    }
}

fn prefixed<'a, T>(
    map: &'a BTreeMap<String, T>,
    prefix: &'a str,
) -> impl Iterator<Item = (&'a String, &'a T)> {
    map.range::<str, _>((Included(prefix), Unbounded))
        .take_while(move |(key, _)| key.starts_with(prefix))
}

impl Artwork {
    pub(crate) fn node(&self, path: &str) -> u32 {
        self.library.roots[path]
    }

    pub(crate) fn find_node(&self, path: &str) -> Option<u32> {
        self.library.roots.get(path).copied()
    }

    pub(crate) fn centered_node(&self, path: &str) -> u32 {
        self.library
            .child(self.node(path))
            .expect("centered artwork")
            .0
    }

    pub(crate) fn moving_track(&self, frames: &[u32]) -> bool {
        frames
            .windows(2)
            .any(|pair| self.library.moves(pair[0], pair[1]))
    }

    /// Keep artwork swaps on their authored key. Only moving placements
    /// need the intermediate poses.
    pub(crate) fn motion_sample(&self, a: u32, b: u32, t: f32) -> PoseSample {
        let sample = PoseSample::new(a, b, t);
        if sample != a.into() && self.library.moves(a, b) {
            sample
        } else {
            a.into()
        }
    }

    pub(crate) fn cycle_sample(&self, a: u32, b: u32, t: f32) -> PoseSample {
        self.library.cycle_sample(a, b, t)
    }

    /// Zero-padded frame numbers sort in playback order.
    pub(crate) fn frames<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = u32> {
        prefixed(&self.library.roots, prefix).map(|(_, &node)| node)
    }

    pub(crate) fn track(&self, prefix: &str) -> Vec<u32> {
        self.frames(prefix).collect()
    }

    /// An animated full-screen layer needs one recyclable render target.
    /// Registering every frame through load() would keep each texture alive.
    pub(crate) fn animation_canvas(&self, size: UVec2) -> Handle<Image> {
        self.server.add(gpu::target(size.to_array()))
    }

    pub(crate) fn canvas_ready(&self, canvas: &Handle<Image>) -> bool {
        self.server.is_loaded(canvas.id())
    }

    pub(crate) fn draw_frame(
        &self,
        canvas: &Handle<Image>,
        sample: impl Into<PoseSample>,
        size: UVec2,
        stage: Vec2,
    ) {
        self.draw_story_frame(canvas, sample.into(), size, stage, Default::default());
    }

    pub(crate) fn draw_story_frame(
        &self,
        canvas: &Handle<Image>,
        sample: PoseSample,
        size: UVec2,
        stage: Vec2,
        appearance: crate::room::Appearance,
    ) {
        let scale = (size.as_vec2() / stage).min_element();
        let offset = (size.as_vec2() - stage * scale) * 0.5;
        let transform =
            Affine::translate((offset.x as f64, offset.y as f64)) * Affine::scale(scale as f64);
        self.requests.styled(
            canvas,
            self.library.pose(sample),
            size,
            transform,
            scene::ActorStyle {
                appearance,
                ..Default::default()
            },
        );
    }

    pub(crate) fn room_art(&self, suffixes: &[&str]) -> Vec<Handle<Image>> {
        prefixed(&self.library.sizes, "room/")
            .filter(|(key, _)| suffixes.iter().any(|suffix| key.ends_with(suffix)))
            .map(|(key, _)| self.load(key))
            .collect()
    }

    pub(crate) fn release_unused(&self) {
        self.canvases.lock().unwrap().release_unused();
    }

    /// The visual canvas can include padding for backlighting, while the
    /// physics and pointer bounds use the foreground drawing alone.
    pub(crate) fn canvas_size(&self, path: &str) -> Option<Vec2> {
        self.library
            .sizes
            .get(path)
            .map(|size| UVec2::from_array(*size).as_vec2())
    }

    pub(crate) fn optional(
        &self,
        media: &crate::content::Media,
        path: &str,
    ) -> Option<Handle<Image>> {
        (self.library.sizes.contains_key(path) || media.contains(&format!("{path}.rgba")))
            .then(|| self.load(path))
    }

    fn bitmap(&self, path: &str, usage: RenderAssetUsages) -> Handle<Image> {
        self.server
            .load_builder()
            .with_settings(move |settings: &mut ImageLoaderSettings| settings.asset_usage = usage)
            .load(format!("{path}.rgba"))
    }

    /// Native cursors and the wall eraser read the pixels without a GPU copy.
    pub(crate) fn pixels(&self, path: &str) -> Handle<Image> {
        self.bitmap(path, RenderAssetUsages::MAIN_WORLD)
    }

    /// Static canvases keep the artist's coordinate system, including atlas
    /// rectangles. Native bitmaps go through the ordinary Bevy asset loader.
    pub(crate) fn load(&self, path: impl AsRef<str>) -> Handle<Image> {
        let path = path.as_ref();
        let Some(&size) = self.library.sizes.get(path) else {
            // Bevy keeps size and sampler metadata after moving pixels to the GPU.
            let key = self.aliases.get(path).map_or(path, String::as_str);
            // The loading screen also reads the alpha mask of the active PipBuck illustration.
            let usage = if key.starts_with("pip/skill_") {
                RenderAssetUsages::default()
            } else {
                RenderAssetUsages::RENDER_WORLD
            };
            return self.bitmap(key, usage);
        };
        let mut canvases = self.canvases.lock().unwrap();
        if let Some(handle) = canvases.handles.get(path) {
            return handle.clone();
        }
        let handle = self.server.add(gpu::target(size));
        let node = self.library.roots[path];
        let size = UVec2::from_array(size);
        self.requests.push(&handle, node, size, Affine::IDENTITY);
        canvases.insert(path, handle.clone(), node, size);
        handle
    }
}

#[test]
fn unused_canvases_retire_with_their_ui_sources() {
    let images = Assets::<Image>::default();
    let mut cache = Canvases::default();
    let owner = images.reserve_handle();
    cache.insert("visible", owner.clone(), 0, UVec2::ONE);
    cache.insert("previous", images.reserve_handle(), 1, UVec2::ONE);
    cache.release_unused();
    assert_eq!(cache.handles.len(), 1);
    assert!(cache.sources.contains_key(&owner.id()));
    drop(owner);
    cache.release_unused();
    assert!(cache.handles.is_empty() && cache.sources.is_empty());
}

pub(crate) fn install(
    app: &mut App,
    graphics: &crate::content::Pack,
) -> Result<(), Box<dyn std::error::Error>> {
    let library = Library::decode(&graphics.read("vector")?)?;
    let motion = actor::Motion::index(&library)?;
    app.insert_resource(motion.cast_origins(&library)?);
    let library = Arc::new(library);
    let server = app.world().resource::<AssetServer>().clone();
    gpu::install(app, library.clone());
    app.insert_resource(Artwork {
        library,
        requests: default(),
        snapshots: default(),
        server,
        canvases: Mutex::default(),
        aliases: graphics.bitmap_aliases(),
    })
    .insert_resource(motion)
    .add_systems(PostUpdate, fit_ui.in_set(bevy::ui::UiSystems::PostLayout));
    Ok(())
}

// A whole UI image can be redrawn at the measured physical size. Atlas
// rectangles retain their authored pixels. Keep the largest density already
// requested so a window drag or two widgets sharing an icon cannot oscillate.
fn fit_ui(
    art: Res<Artwork>,
    images: Res<Assets<Image>>,
    nodes: Query<(Ref<ComputedNode>, Ref<ImageNode>)>,
    device: Res<bevy::render::renderer::RenderDevice>,
    mut retry: Local<bool>,
    mut commands: Commands,
) {
    let pending = std::mem::take(&mut *retry);
    let mut canvases = None;
    let mut larger = BTreeMap::new();
    for (layout, image) in &nodes {
        if !(pending || layout.is_changed() || image.is_changed())
            || image.rect.is_some()
            || image.texture_atlas.is_some()
        {
            continue;
        }
        let sources = canvases.get_or_insert_with(|| art.canvases.lock().unwrap());
        let id = image.image.id();
        let Some(&(node, base)) = sources.sources.get(&id) else {
            continue;
        };
        let Some(current) = images.get(id) else {
            *retry = true;
            continue;
        };
        let size = layout.size().ceil().as_uvec2();
        if size.cmple(current.size()).all() {
            continue;
        }
        let limit = device.limits().max_texture_dimension_2d / base.max_element();
        let scale = size
            .x
            .div_ceil(base.x)
            .max(size.y.div_ceil(base.y))
            .min(limit);
        if base.x * scale <= current.width() {
            continue;
        }
        let handle = image.image.clone();
        larger
            .entry(id)
            .and_modify(|(_, _, _, d): &mut (_, _, _, u32)| *d = (*d).max(scale))
            .or_insert((handle, node, base, scale));
    }
    drop(canvases);
    for (id, (handle, node, base, scale)) in larger {
        commands.queue(move |world: &mut World| {
            let size = base * scale;
            let mut images = world.resource_mut::<Assets<Image>>();
            if images.insert(id, gpu::target(size.to_array())).is_ok() {
                world.resource::<Artwork>().requests.push(
                    &handle,
                    node,
                    size,
                    Affine::scale(scale as f64),
                );
            }
        });
    }
}
