//! Resolve the UI faces once, then let Bevy handle missing glyphs within mixed runs.
use bevy::{
    prelude::*,
    text::{FontSource, LineHeight},
};

#[derive(Resource)]
#[cfg_attr(not(target_arch = "wasm32"), derive(Default))]
pub(crate) struct UiFont {
    body: FontSource,
    console: FontSource,
    prompt: FontSource,
    cjk: Option<Handle<Font>>,
    #[cfg(windows)]
    families: HashMap<u32, &'static str>,
    #[cfg(target_arch = "wasm32")]
    web: web::WebFonts,
}

impl UiFont {
    // The authored 14/16/20 px fields are 19.6/21.9/26.35 px high,
    // including two-pixel gutters above and below the type.
    pub(crate) const LINE: f32 = 1.12;
    pub(crate) const DENSE: LineHeight = LineHeight::RelativeToFont(Self::LINE);

    #[cfg(windows)]
    fn install_windows_faces(app: &mut App) {
        use std::{env, fs, path::PathBuf};

        let dir =
            PathBuf::from(env::var_os("WINDIR").expect("Windows system folder")).join("Fonts");
        let mut fonts = app.world_mut().resource_mut::<Assets<Font>>();
        let mut families = HashMap::new();
        let mut load = |names: &[&str]| {
            names.iter().find_map(|name| {
                let data = fs::read(dir.join(name)).ok()?;
                let font = Font::from_bytes(data);
                let family = match *name {
                    "arial.ttf" => Some("Arial"),
                    "tahoma.ttf" => Some("Tahoma"),
                    "segoeui.ttf" => Some("Segoe UI"),
                    "lucon.ttf" => Some("Lucida Console"),
                    "consola.ttf" => Some("Consolas"),
                    _ => None,
                };
                if let Some(family) = family {
                    families.insert(font.data.id() as u32, family);
                }
                Some(fonts.add(font))
            })
        };
        // Keep Latin, Cyrillic and counters on the same face even in mixed labels.
        let sans = load(&["arial.ttf", "tahoma.ttf", "segoeui.ttf"]).unwrap_or_default();
        let mut body = vec![sans];
        // The device fields have no embedded CJK. Follow the Windows
        // simplified-Chinese font link order for the sans-serif face.
        let cjk = load(&["simsun.ttc", "msyh.ttc", "simhei.ttf", "Deng.ttf"]);
        body.extend(cjk.iter().cloned());
        body.extend(load(&["seguisym.ttf"]));
        body.extend(load(&["ebrima.ttf"]));
        let body = FontSource::list(body);
        // The menu buttons and advice in MainMenu use Lucida Console.
        // Keep the normal fallback chain for Chinese and missing faces.
        let console = FontSource::list(
            load(&["lucon.ttf"])
                .map(FontSource::Handle)
                .into_iter()
                .chain([body.clone()]),
        );
        let prompt = load(&["consola.ttf"])
            .map(FontSource::Handle)
            .unwrap_or_else(|| console.clone());
        app.insert_resource(Self {
            body,
            console,
            prompt,
            cjk,
            families,
        });
    }

    #[cfg(target_arch = "wasm32")]
    fn install_web_faces(app: &mut App) -> std::io::Result<()> {
        let mut fonts = app.world_mut().resource_mut::<Assets<Font>>();
        let mut load = |path| -> std::io::Result<_> {
            Ok(fonts.add(Font::from_bytes(crate::content::web_asset(path)?.to_vec())))
        };
        let sans = load("data/Arimo.ttf")?;
        let cjk = load("data/NotoSerifSC.ttf")?;
        let symbols = load("data/NotoSansSymbols.ttf")?;
        let extra = load("data/NotoSansEthiopic.ttf")?;
        let web = web::WebFonts::new(app, &sans, &cjk)?;
        let body = FontSource::list([sans, cjk.clone(), symbols, extra]);
        let console = FontSource::list([FontSource::default(), body.clone()]);
        app.insert_resource(Self {
            body,
            console,
            prompt: default(),
            cjk: Some(cjk),
            web,
        });
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn install_system_faces(app: &mut App) {
        // System font discovery resolves these families through the platform
        // font database and supplies the CJK fallback.
        let body = FontSource::sans_serif();
        let console = FontSource::list([FontSource::monospace(), body.clone()]);
        app.insert_resource(Self {
            body,
            console: console.clone(),
            prompt: console,
            cjk: None,
        });
    }

    pub(super) fn install(app: &mut App) -> std::io::Result<()> {
        #[cfg(windows)]
        Self::install_windows_faces(app);
        #[cfg(target_arch = "wasm32")]
        Self::install_web_faces(app)?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Self::install_system_faces(app);
        #[cfg(not(any(
            windows,
            target_arch = "wasm32",
            target_os = "linux",
            target_os = "macos"
        )))]
        app.init_resource::<Self>();
        app.init_resource::<GlyphPages>()
            .add_systems(
                PostUpdate,
                align_glyphs.after(bevy::ui::widget::text_system),
            )
            .add_systems(Last, release_old_sizes);
        Ok(())
    }

    /// Round only after applying both the UI scale and Windows display scale.
    pub(crate) fn snap(size: f32, density: f32) -> f32 {
        (size * density).round().max(1.) / density
    }

    pub(crate) fn text(&self, size: f32) -> TextFont {
        TextFont {
            font: self.body.clone(),
            font_size: FontSize::Px(size),
            ..default()
        }
    }

    pub(super) fn prompt(&self, size: f32) -> TextFont {
        TextFont {
            font: self.prompt.clone(),
            font_size: FontSize::Px(size),
            ..default()
        }
    }

    pub(super) fn console(&self, size: f32) -> TextFont {
        TextFont {
            font: self.console.clone(),
            font_size: FontSize::Px(size),
            ..default()
        }
    }
}

// Preserve Bevy shaping, wrapping, span colors and advances. Only replace
// glyph ink, using hinted Latin masks and native Chinese bitmap strikes.
#[cfg(windows)]
mod gdi;
#[cfg(target_arch = "wasm32")]
mod web;

struct Ink {
    width: u32,
    height: u32,
    coverage: Vec<u8>,
    offset: Vec2,
}
use bevy::{
    image::ImageSampler,
    text::{
        FontAtlas, FontAtlasSet, FontSmoothing, GlyphAtlasInfo, TextLayoutInfo,
        get_glyph_atlas_info,
    },
};
use skrifa::{
    FontRef, GlyphId,
    bitmap::{BitmapData, BitmapFormat, BitmapGlyph, BitmapStrikes},
};
use std::collections::HashMap;
use vello::wgpu::{Extent3d, TextureDimension, TextureFormat};

/// One physical pixel of black around the ink, including all child spans.
#[derive(Component)]
pub(crate) struct InkOutline;

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Variant {
    Face { italic: bool, bold: bool },
    Outline,
}

// Each Bevy source page owns all masks derived from it, including
// outlines of styled native strikes. They expire together.
#[derive(Resource, Default, Deref, DerefMut)]
struct GlyphPages(HashMap<AssetId<Image>, Page>);

#[derive(Default)]
struct Page {
    seen: usize,
    glyphs: HashMap<UVec2, Option<GlyphAtlasInfo>>,
    strikes: Vec<FontAtlas>,
    styled: Vec<FontAtlas>,
    variants: HashMap<(AssetId<Image>, UVec2, Variant), GlyphAtlasInfo>,
}

// Bevy keys a font atlas by the exact floating point size. A window
// drag can create a new set for each pixel. Layouts store only texture
// IDs, so include static and hidden labels before dropping any handles.
fn release_old_sizes(
    window: Single<&Window, With<bevy::window::PrimaryWindow>>,
    mut previous: Local<Option<bevy::window::WindowResolution>>,
    labels: Query<&TextLayoutInfo>,
    mut atlases: ResMut<FontAtlasSet>,
    mut cache: ResMut<GlyphPages>,
) {
    if previous.as_ref() == Some(&window.resolution) {
        return;
    }
    *previous = Some(window.resolution.clone());
    let live: std::collections::HashSet<_> = labels
        .iter()
        .flat_map(|layout| layout.glyphs.iter().map(|glyph| glyph.atlas_info.texture))
        .collect();
    atlases.retain(|_, pages| {
        pages.retain(|page| {
            let id = page.texture.id();
            if live.contains(&id)
                || cache.get(&id).is_some_and(|p| {
                    p.strikes
                        .iter()
                        .chain(&p.styled)
                        .any(|mask| live.contains(&mask.texture.id()))
                })
            {
                return true;
            }
            cache.remove(&id);
            false
        });
        !pages.is_empty()
    });
}

impl Page {
    // Native masks have one weight. Style their ink without changing
    // the advances or wrapping of the original text spans.
    fn styled_glyph(
        &mut self,
        glyph: &GlyphAtlasInfo,
        variant: Variant,
        images: &mut Assets<Image>,
    ) -> Option<GlyphAtlasInfo> {
        let at = glyph.rect.min.as_uvec2();
        let variant_key = (glyph.texture, at, variant);
        if let Some(info) = self.variants.get(&variant_key) {
            return Some(info.clone());
        }
        let size = glyph.rect.size().as_uvec2();
        if size.min_element() == 0 || !glyph.is_alpha_mask {
            return None;
        }
        let source = images.get(glyph.texture)?;
        let (italic, bold, pad) = match variant {
            Variant::Face { italic, bold } => (italic, bold, 0),
            Variant::Outline => (false, false, 1),
        };
        let lean = |row: u32| {
            if italic {
                (size.y - 1 - row + 2) / 5
            } else {
                0
            }
        };
        let width = size.x + lean(0) + u32::from(bold) + 2 * pad;
        let height = size.y + 2 * pad;
        let mut data = vec![0; (4 * width * height) as usize];
        for y in 0..size.y {
            for x in 0..size.x {
                let pixel = source.pixel_bytes((at + UVec2::new(x, y)).extend(0)).ok()?;
                if pixel[3] == 0 {
                    continue;
                }
                if variant == Variant::Outline {
                    for row in y..=y + 2 {
                        for col in x..=x + 2 {
                            let a = &mut data[((row * width + col) * 4 + 3) as usize];
                            *a = (*a).max(pixel[3]);
                        }
                    }
                    continue;
                }
                let i = ((y * width + lean(y) + x) * 4) as usize;
                for offset in 0..=usize::from(bold) {
                    let j = i + 4 * offset;
                    if pixel[3] > data[j + 3] {
                        data[j..j + 4].copy_from_slice(pixel.get(..4)?);
                    }
                }
            }
        }
        let tile = Image::new(
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            data,
            TextureFormat::Rgba8UnormSrgb,
            default(),
        );
        let key = bevy::text::GlyphCacheKey {
            glyph_id: self.variants.len().try_into().ok()?,
        };
        let offset = glyph.offset - Vec2::X * (lean(0) / 2) as f32 - Vec2::splat(pad as f32);
        if self
            .styled
            .last_mut()
            .is_none_or(|a| a.add_glyph(images, key, &tile, offset, true).is_err())
        {
            let mut page = FontAtlas::new(images, UVec2::splat(512), FontSmoothing::None);
            page.add_glyph(images, key, &tile, offset, true).ok()?;
            self.styled.push(page);
        }
        let info = get_glyph_atlas_info(&mut self.styled, key)?;
        self.variants.insert(variant_key, info.clone());
        Some(info)
    }
}

// A strike can contain a blank, zero-width entry. Keep Bevy's glyph
// and advance if there is no ink or the strike is truncated.
fn glyph_mask(glyph: &BitmapGlyph<'_>) -> Option<Vec<u8>> {
    let BitmapData::Mask(mask) = &glyph.data else {
        return None;
    };
    if glyph.width == 0 || glyph.height == 0 {
        return None;
    }
    mask.decode(glyph.width, glyph.height).ok()
}

#[test]
fn glyph_mask_ignores_blank_bitmap_entries() {
    use skrifa::bitmap::{MaskData, Origin};
    let mut glyph = BitmapGlyph {
        data: BitmapData::Mask(MaskData {
            bpp: 1,
            is_packed: false,
            data: &[],
        }),
        width: 0,
        height: 12,
        bearing_x: 0.,
        bearing_y: 0.,
        inner_bearing_x: 0.,
        inner_bearing_y: 0.,
        ppem_x: 12.,
        ppem_y: 12.,
        advance: None,
        placement_origin: Origin::TopLeft,
    };
    assert!(glyph_mask(&glyph).is_none());
    glyph.width = 12;
    glyph.height = 0;
    assert!(glyph_mask(&glyph).is_none());
}

fn align_glyphs(
    face: Res<UiFont>,
    fonts: Res<Assets<Font>>,
    atlases: Res<FontAtlasSet>,
    mut images: ResMut<Assets<Image>>,
    mut cache: ResMut<GlyphPages>,
    styles: Query<&TextFont>,
    mut text: Query<
        (
            &mut TextLayoutInfo,
            &bevy::text::ComputedTextBlock,
            Has<InkOutline>,
        ),
        (With<Text>, Changed<TextLayoutInfo>),
    >,
) {
    if text.is_empty() {
        return;
    }
    let cjk = face.cjk.as_ref().and_then(|id| fonts.get(id));
    if atlases.is_changed() || cache.is_empty() {
        for (font_key, pages) in atlases.iter() {
            for page in pages {
                let id = page.texture.id();
                let entry = cache.entry(id).or_insert_with(|| {
                    if let Some(mut image) = images.get_mut(id) {
                        image.sampler = ImageSampler::nearest();
                    }
                    Page::default()
                });
                if entry.seen == page.glyph_to_atlas_index.len() {
                    continue;
                }
                entry.seen = page.glyph_to_atlas_index.len();
                let size = f32::from_bits(font_key.font_size_bits).round().max(1.);
                #[cfg(windows)]
                let native = face
                    .families
                    .get(&font_key.id)
                    .and_then(|family| gdi::Face::new(family, size as i32));
                let reference = cjk
                    .filter(|f| f.data.id() as u32 == font_key.id)
                    .and_then(|font| FontRef::from_index(font.data.as_ref(), font_key.index).ok());
                let strike = reference
                    .as_ref()
                    .and_then(|r| BitmapStrikes::with_format(r, BitmapFormat::Ebdt))
                    .and_then(|strikes| strikes.iter().find(|s| s.ppem() == size));
                let ink = |id: u16| {
                    #[cfg(windows)]
                    if let Some(native) = &native {
                        return native.glyph(id);
                    }
                    #[cfg(target_arch = "wasm32")]
                    if let Some(bitmap) = face.web.ink(font_key.id, size, id) {
                        return Some(bitmap);
                    }
                    let p = strike.as_ref()?.get(GlyphId::new(id.into()))?;
                    Some(Ink {
                        width: p.width,
                        height: p.height,
                        coverage: glyph_mask(&p)?,
                        offset: vec2(p.inner_bearing_x, -p.inner_bearing_y),
                    })
                };
                for (&key, where_) in &page.glyph_to_atlas_index {
                    let rect = page.texture_atlas.textures[where_.glyph_index];
                    let at = rect.min;
                    if entry.glyphs.contains_key(&at) {
                        continue;
                    }
                    let info = ink(key.glyph_id).and_then(|p| {
                        let tile = Image::new(
                            Extent3d {
                                width: p.width,
                                height: p.height,
                                depth_or_array_layers: 1,
                            },
                            TextureDimension::D2,
                            p.coverage
                                .into_iter()
                                .flat_map(|a| [255, 255, 255, a])
                                .collect(),
                            TextureFormat::Rgba8UnormSrgb,
                            default(),
                        );
                        let offset = p.offset;
                        if entry.strikes.last_mut().is_none_or(|a| {
                            a.add_glyph(&mut images, key, &tile, offset, true).is_err()
                        }) {
                            let mut a =
                                FontAtlas::new(&mut images, UVec2::splat(512), FontSmoothing::None);
                            a.add_glyph(&mut images, key, &tile, offset, true).ok()?;
                            entry.strikes.push(a);
                        }
                        get_glyph_atlas_info(&mut entry.strikes, key)
                    });
                    #[cfg(target_arch = "wasm32")]
                    if info.is_none() && where_.is_alpha_mask {
                        face.web.prepare(
                            &mut images.get_mut(&page.texture).unwrap(),
                            rect,
                            font_key.id,
                            size,
                            key.glyph_id,
                        );
                    }
                    entry.glyphs.insert(at, info);
                }
            }
        }
    }
    for (mut layout, block, outlined) in &mut text {
        let glyphs = &mut layout.bypass_change_detection().glyphs;
        let n = glyphs.len();
        if outlined {
            glyphs.reserve(n);
        }
        for i in 0..n {
            let glyph = &mut glyphs[i];
            let font = block
                .entities()
                .get(glyph.section_index as usize)
                .and_then(|run| styles.get(run.entity).ok());
            let info = &mut glyph.atlas_info;
            let page = cache.get_mut(&info.texture).expect("registered font page");
            let origin = glyph.position - info.rect.half_size() - info.offset;
            let italic = font.is_some_and(|f| f.style == bevy::text::FontStyle::Italic);
            let mut bold = false;
            if let Some(Some(strike)) = page.glyphs.get(&info.rect.min.as_uvec2()) {
                *info = strike.clone();
                bold = font.is_some_and(|f| f.weight == bevy::text::FontWeight::BOLD);
            }
            if (italic || bold)
                && let Some(styled) =
                    page.styled_glyph(info, Variant::Face { italic, bold }, &mut images)
            {
                *info = styled;
            }
            glyph.position = (origin + info.offset).round() + info.rect.half_size();
            if outlined && let Some(border) = page.styled_glyph(info, Variant::Outline, &mut images)
            {
                let mut underlay = glyph.clone();
                underlay.atlas_info = border;
                glyphs.push(underlay);
            }
        }
        if outlined {
            // Keep all underlays behind all ink, even for tightly kerned text.
            glyphs.rotate_left(n);
        }
    }
}

#[test]
#[ignore = "requires Windows SimSun"]
fn ui_glyphs_align_to_pixels_and_keep_their_outlines_across_resize() {
    use bevy::{
        ecs::system::RunSystemOnce,
        text::{
            ComputedTextBlock, FontCx, LayoutCx, ScaleCx, TextBounds, TextElement, TextPipeline,
            load_font_assets_into_font_collection,
        },
    };
    let mut app = App::new();
    app.init_resource::<Assets<Font>>()
        .init_resource::<FontCx>();
    UiFont::install(&mut app).unwrap();
    let world = app.world_mut();
    world
        .run_system_once(load_font_assets_into_font_collection)
        .unwrap();
    let mut cx = world.remove_resource::<FontCx>().unwrap();
    let mut images = Assets::default();
    let mut atlases = FontAtlasSet::default();
    let mut labels = Vec::new();
    for (name, size, scale) in [
        ("E", 12., 1.),
        ("R", 16., 0.75),
        ("R", 16., 1.),
        ("英R7", 16., 1.),
    ] {
        let face = world.resource::<UiFont>().text(size);
        let label = world.spawn(Text::new(name)).id();
        let mut pipeline = TextPipeline::default();
        let mut computed = ComputedTextBlock::default();
        let mut layout = TextLayoutInfo::default();
        let item = TextElement::Text {
            text: name,
            font: &face,
            color: Color::WHITE,
            line_height: UiFont::DENSE,
            letter_spacing: default(),
        };
        pipeline
            .update_buffer(
                world.resource(),
                std::iter::once((label, 0, item)),
                LineBreak::NoWrap,
                Justify::Left,
                TextBounds::default(),
                scale,
                &mut computed,
                &mut cx,
                &mut LayoutCx::default(),
                Vec2::splat(500.),
                default(),
            )
            .unwrap();
        pipeline
            .update_text_layout_info(
                &mut layout,
                &mut atlases,
                &mut images,
                &mut computed,
                &mut ScaleCx::default(),
                TextBounds::default(),
                Justify::Left,
                FontHinting::Enabled,
            )
            .unwrap();
        world.entity_mut(label).insert(layout);
        if name == "英R7" {
            world.entity_mut(label).insert(InkOutline);
        }
        labels.push((label, (size * scale).round()));
    }
    world.insert_resource(images);
    world.insert_resource(atlases);
    world.run_system_once(align_glyphs).unwrap();
    for &(label, px_size) in &labels {
        let glyphs = &world.get::<TextLayoutInfo>(label).unwrap().glyphs;
        if world.get::<InkOutline>(label).is_some() {
            assert_eq!(glyphs.len(), 6);
            for (edge, ink) in glyphs.iter().zip(&glyphs[3..]) {
                assert_eq!(edge.position, ink.position);
                assert_eq!(
                    edge.atlas_info.rect.size(),
                    ink.atlas_info.rect.size() + Vec2::splat(2.)
                );
            }
        }
        for (index, glyph) in glyphs.iter().enumerate() {
            let rect = glyph.atlas_info.rect;
            let corner = glyph.position - rect.half_size();
            assert_eq!(corner, corner.round());
            let image = world
                .resource::<Assets<Image>>()
                .get(glyph.atlas_info.texture)
                .unwrap();
            let mut opaque = false;
            let mut smooth = false;
            for y in rect.min.y as u32..rect.max.y as u32 {
                for x in rect.min.x as u32..rect.max.x as u32 {
                    let px = image.pixel_bytes(UVec3::new(x, y, 0)).unwrap();
                    if glyphs.len() == 6 && index < 3 {
                        assert_eq!(&px[..3], &[0; 3]);
                    }
                    opaque |= px[3] != 0;
                    smooth |= px[3] != 0 && px[3] != 255;
                }
            }
            assert!(opaque);
            if glyphs.len() == 1 {
                assert_eq!(smooth, px_size > 12.);
            }
        }
    }

    // Keep a hidden outlined label across a resize. Its derived masks
    // are the only references to the underlying source pages.
    world.spawn((Window::default(), bevy::window::PrimaryWindow));
    let before = world.resource::<FontAtlasSet>().len();
    let (kept, _) = labels.pop().unwrap();
    world.entity_mut(kept).insert(Visibility::Hidden);
    for (label, _) in labels {
        world.despawn(label);
    }
    world.run_system_once(release_old_sizes).unwrap();
    assert!((1..before).contains(&world.resource::<FontAtlasSet>().len()));
    world.despawn(kept);
    world.run_system_once(release_old_sizes).unwrap();
    assert!(world.resource::<GlyphPages>().is_empty());
    assert!(world.resource::<FontAtlasSet>().is_empty());
}
