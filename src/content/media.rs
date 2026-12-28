//! Bevy keeps its normal async asset lifecycle and handle cache. The default
//! source resolves individual virtual paths against the appropriate immutable pack.
use super::{Pack, bitmap, terrain::Renderer};
use bevy::{
    asset::{
        AssetLoader, LoadContext, RenderAssetUsages,
        io::{
            AssetReader, AssetReaderError, AssetSourceBuilder, AssetSourceId, PathStream, Reader,
            VecReader,
        },
    },
    image::ImageLoaderSettings,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    tasks::futures_lite::stream,
};
use std::{
    borrow::Cow,
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) fn mount(app: &mut App, root: &Path) -> io::Result<RoomLoader> {
    let media = Media::open(root)?;
    let loader = RoomLoader(Renderer::new(media.terrain.clone()));
    app.insert_resource(media.clone());
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || Box::new(media.clone())),
    );
    Ok(loader)
}

#[derive(Clone, Resource)]
pub(crate) struct Media {
    terrain: Arc<Pack>,
    pub(crate) graphics: Arc<Pack>,
    audio: Arc<Pack>,
}

impl Media {
    fn open(root: &Path) -> io::Result<Self> {
        Ok(Self {
            terrain: Arc::new(Pack::terrain(root)?),
            graphics: Arc::new(Pack::graphics(root)?),
            audio: Arc::new(Pack::open(root.join(super::AUDIO))?),
        })
    }

    fn pack(&self, path: &str) -> &Pack {
        match path.split('/').next() {
            Some("rooms" | "terrain") => &self.terrain,
            Some("sounds" | "music") => &self.audio,
            _ => &self.graphics,
        }
    }

    fn keys(&self) -> impl Iterator<Item = &String> {
        [&self.terrain, &self.graphics, &self.audio]
            .into_iter()
            .flat_map(|p| p.entries.keys())
    }

    fn resolve<'a>(&self, path: &'a str) -> (&Pack, Cow<'a, str>) {
        match themed_room(path) {
            Some((_, source)) => (&self.terrain, Cow::Owned(format!("rooms/{source}"))),
            None => (self.pack(path), Cow::Borrowed(path)),
        }
    }

    pub(crate) fn contains(&self, path: &str) -> bool {
        let (pack, key) = self.resolve(path);
        pack.contains(&key)
    }
}

// The virtual asset key keeps Bevy's handles distinct. The pack contains
// the source geometry only, even when two regions light it differently.
fn themed_room(path: &str) -> Option<(&str, &str)> {
    let (palette, source) = path.strip_prefix("rooms/@")?.split_once('/')?;
    (!palette.is_empty() && source.ends_with(".room")).then_some((palette, source))
}

fn asset_path(path: &Path) -> Cow<'_, str> {
    let key = path.to_string_lossy();
    if key.contains('\\') {
        Cow::Owned(key.replace('\\', "/"))
    } else {
        key
    }
}

impl AssetReader for Media {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<VecReader, AssetReaderError> {
        let name = asset_path(path);
        let (pack, key) = self.resolve(&name);
        pack.read(&key).map(VecReader::new).map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                AssetReaderError::NotFound(path.to_owned())
            } else {
                err.into()
            }
        })
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<VecReader, AssetReaderError> {
        Err(AssetReaderError::NotFound(path.to_owned()))
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        let children: BTreeSet<PathBuf> = self
            .keys()
            .filter_map(|name| {
                let relative = Path::new(name).strip_prefix(path).ok()?;
                Some(path.join(relative.iter().next()?))
            })
            .collect();
        if children.is_empty() {
            return Err(AssetReaderError::NotFound(path.to_owned()));
        }
        Ok(Box::new(stream::iter(children)))
    }

    async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
        Ok(self.keys().any(|name| {
            Path::new(name)
                .parent()
                .is_some_and(|parent| parent.starts_with(path))
        }))
    }
}

fn image(width: u32, height: u32, rgba: Vec<u8>, usage: RenderAssetUsages) -> Image {
    Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        usage,
    )
}

/// Always request the root. Independent requests for individual labels can
/// otherwise start multiple loads (and full terrain draws) of the same file.
#[derive(Asset, TypePath)]
pub(crate) struct RoomImages {
    #[dependency]
    pub background: Handle<Image>,
    #[dependency]
    pub foreground: Handle<Image>,
    #[dependency]
    pub water: Option<Handle<Image>>,
    // Only the CPU patch compositor needs this plane.
    pub light: Vec<[u8; 3]>,
}

impl RoomImages {
    pub(crate) fn load(server: &AssetServer, artwork: &str) -> Handle<Self> {
        server.load(format!("rooms/{artwork}.room"))
    }
}

#[derive(TypePath)]
pub(crate) struct RoomLoader(Renderer);

impl AssetLoader for RoomLoader {
    type Asset = RoomImages;
    type Settings = ();
    type Error = io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &Self::Settings,
        context: &mut LoadContext<'_>,
    ) -> io::Result<RoomImages> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let path = asset_path(context.path().path());
        let theme = themed_room(&path).map(|(name, _)| name);
        let layers = self.0.draw_themed(&bytes, theme)?;
        let (w, h) = (layers.width, layers.height);
        let mut layer = |name: &'static str, rgba| {
            context.add_labeled_asset(name, image(w, h, rgba, RenderAssetUsages::default()))
        };
        Ok(RoomImages {
            background: layer("background", layers.background),
            foreground: layer("foreground", layers.foreground),
            // Flow only changes sprite crops. Unlike the breakable planes,
            // water never needs a CPU pixel copy after GPU extraction.
            water: layers.water.map(|rgba| {
                context
                    .add_labeled_asset("water", image(w, h, rgba, RenderAssetUsages::RENDER_WORLD))
            }),
            light: layers.light,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["room"]
    }
}

#[derive(TypePath)]
pub(crate) struct BitmapLoader;

impl AssetLoader for BitmapLoader {
    type Asset = Image;
    type Settings = ImageLoaderSettings;
    type Error = io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        settings: &Self::Settings,
        _: &mut LoadContext<'_>,
    ) -> io::Result<Image> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let (width, height, rgba) = bitmap::decode(&bytes)?;
        let mut image = image(width, height, rgba, settings.asset_usage);
        image.sampler = settings.sampler.clone();
        Ok(image)
    }

    fn extensions(&self) -> &[&str] {
        &["rgba"]
    }
}

#[test]
#[ignore = "requires the compiled media and expedition libraries"]
fn bunker_art_uses_one_source_with_distinct_illumination() {
    use crate::room::expedition::{Library, link_templates};
    use std::collections::BTreeMap;
    let path = Path::new(crate::content::TEST_ROOT);
    let game = Pack::game(path).unwrap();
    let mut books: BTreeMap<String, Library> = game.decode("libraries").unwrap();
    link_templates(&mut books).unwrap();
    let book = &books["bunker"];
    let plan = book.build(&book.start(24, 0)).unwrap();
    let key = format!("rooms/{}.room", plan.rooms[&plan.start].artwork());
    let (tint, source) = themed_room(&key).unwrap();
    let media = Media::open(path).unwrap();
    assert!(media.contains(&key) && !media.terrain.contains(&key));
    let original = media.terrain.read(&format!("rooms/{source}")).unwrap();
    let mut bytes = Vec::new();
    bevy::tasks::block_on(async {
        let mut reader = media.read(Path::new(&key)).await.unwrap();
        reader.read_to_end(&mut bytes).await.unwrap();
    });
    assert!(original == bytes);
    bevy::app::TaskPoolOptions::default().create_default_pools();
    let renderer = Renderer::new(media.terrain);
    let base = renderer.draw(&bytes).unwrap();
    let bunker = renderer.draw_themed(&bytes, Some(tint)).unwrap();
    assert_eq!((base.width, base.height), (bunker.width, bunker.height));
    // Location.colorFilter applies to the ground and water too. Geometry
    // and opacity must stay identical even where the RGB components change.
    let same_coverage =
        |a: &[u8], b: &[u8]| a.iter().skip(3).step_by(4).eq(b.iter().skip(3).step_by(4));
    assert!(same_coverage(&base.background, &bunker.background));
    assert!(same_coverage(&base.foreground, &bunker.foreground));
    assert!(same_coverage(
        base.water.as_deref().unwrap_or_default(),
        bunker.water.as_deref().unwrap_or_default()
    ));
    assert!(base.background != bunker.background);
    assert!(
        base.foreground
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bunker.foreground.as_chunks::<4>().0)
            .any(|(a, b)| a[3] > 0 && b[0] < a[0] && b[1] > a[1])
    );
}

#[test]
#[ignore = "requires the three compiled media packs"]
fn all_assets_resolve_to_their_own_pack() {
    let media = Media::open(Path::new(crate::content::TEST_ROOT)).unwrap();
    for pack in [&media.terrain, &media.graphics, &media.audio] {
        assert!(!pack.entries.is_empty());
        for key in pack.entries.keys() {
            assert!(std::ptr::eq(media.pack(key), pack.as_ref()), "{key}");
        }
    }
}
