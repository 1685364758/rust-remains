//! The main menu and visualWait share the same outer glow kernel.
use super::*;
use bevy::{
    asset::RenderAssetUsages,
    color::Srgba,
    image::ToExtents,
    render::render_resource::{TextureDimension, TextureFormat},
    text::TextLayoutInfo,
};

const BLUR: Vec2 = vec2(10., 5.);
const STRENGTH: f32 = 348. / 256.;
const WAIT_STRENGTH: f32 = 391. / 256.;
const WAIT_COLOR: Color = Color::srgb_u8(51, 204, 102);

fn kernel_radius(padding: Vec2) -> UVec2 {
    // Quantize the full kernel before halving it. The exported 60%
    // transform is just under 0.6 and would truncate a 3px radius to 2.
    (2. * padding).round().as_uvec2() / 2
}

#[derive(Component)]
pub(super) struct Glow {
    name: &'static str,
    image: Entity,
    padding: Vec2,
    strength: f32,
}

#[derive(Component)]
pub(super) struct Illustration(Handle<Image>);

pub(super) struct Cached {
    text: String,
    size: UVec2,
    offset: IVec2,
    radius: UVec2,
    handle: Handle<Image>,
}

type Cache = std::collections::HashMap<&'static str, Cached>;

pub(super) fn spawn(
    parent: &mut ChildSpawnerCommands,
    stage: Stage,
    name: &'static str,
    bounds: Rect,
    scale: f32,
) -> Glow {
    let pad = BLUR * (scale * 0.5);
    let image = parent
        .spawn((
            stage.node(Rect::from_corners(bounds.min - pad, bounds.max + pad)),
            backlight(Color::srgb_u8(0, 255, 153)),
        ))
        .id();
    Glow {
        name,
        image,
        padding: pad * stage.scale,
        strength: STRENGTH,
    }
}

fn backlight(color: Color) -> ImageNode {
    ImageNode {
        image_mode: bevy::ui::widget::NodeImageMode::Stretch,
        color,
        ..default()
    }
}

fn centered(area: Rect) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: percent(50.),
        top: percent(50.),
        margin: UiRect::left(px(area.min.x)).with_top(px(area.min.y)),
        width: px(area.width()),
        height: px(area.height()),
        ..default()
    }
}

pub(super) fn waiting(parent: &mut ChildSpawnerCommands, area: Rect, image: Handle<Image>) {
    let pad = kernel_radius(BLUR * 0.5).as_vec2();
    parent.spawn((
        centered(Rect::from_corners(area.min - pad, area.max + pad)),
        backlight(WAIT_COLOR),
        Illustration(image.clone()),
    ));
    parent.spawn((centered(area), ImageNode::new(image)));
}

pub(super) fn caption(parent: &mut ChildSpawnerCommands) -> Glow {
    let area = Rect::from_center_size(vec2(0., 114.), vec2(232., 40.));
    let image = parent.spawn((centered(area), backlight(WAIT_COLOR))).id();
    Glow {
        name: "loading",
        image,
        padding: BLUR * 0.5,
        strength: WAIT_STRENGTH,
    }
}

pub(super) fn update(
    mut cache: Local<Cache>,
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    illustrations: Query<(Entity, &Illustration)>,
    labels: Query<
        (
            &Glow,
            &Text,
            &TextLayoutInfo,
            &ComputedNode,
            &UiGlobalTransform,
        ),
        Changed<TextLayoutInfo>,
    >,
    mut halos: Query<(&mut ImageNode, &ComputedNode, &UiGlobalTransform)>,
) {
    // Filter the illustration once when its pixels arrive. Its PipBuck
    // counterpart keeps the original, unfiltered image.
    for (entity, source) in &illustrations {
        let Some(image) = images.get(&source.0) else {
            continue;
        };
        let Some(data) = image.data.as_ref() else {
            continue;
        };
        let radius = kernel_radius(BLUR * 0.5);
        let size = image.size() + 2 * radius;
        let stride = (size.x + 1) as usize;
        let mut pixels = vec![0; stride * (size.y + 1) as usize];
        for (y, row) in data.chunks_exact(image.width() as usize * 4).enumerate() {
            let start = (y + radius.y as usize + 1) * stride + radius.x as usize + 1;
            for (pixel, rgba) in pixels[start..].iter_mut().zip(row.as_chunks::<4>().0) {
                *pixel = u32::from(rgba[3]);
            }
        }
        if let Ok((mut halo, ..)) = halos.get_mut(entity) {
            halo.image = images.add(blur(pixels, size, radius, WAIT_STRENGTH));
        }
        commands.entity(entity).remove::<Illustration>();
    }
    for (glow, text, layout, label, pos) in &labels {
        let Ok((mut halo, node, at)) = halos.get_mut(glow.image) else {
            continue;
        };
        let size = node.size().as_uvec2();
        if size.min_element() == 0 || layout.glyphs.is_empty() {
            continue;
        }
        let offset =
            (pos.translation + label.content_box().min - at.translation - node.content_box().min)
                .round()
                .as_ivec2();
        let radius = kernel_radius(glow.padding / node.inverse_scale_factor());
        if let Some(entry) = cache.get(glow.name)
            && entry.text == text.0
            && entry.size == size
            && entry.offset == offset
            && entry.radius == radius
        {
            halo.image = entry.handle.clone();
            continue;
        }
        let Some(pixels) = mask(&images, layout, size, offset) else {
            continue;
        };
        let handle = images.add(blur(pixels, size, radius, glow.strength));
        halo.image = handle.clone();
        cache.insert(
            glow.name,
            Cached {
                text: text.0.clone(),
                size,
                offset,
                radius,
                handle,
            },
        );
    }
}

fn mask(
    images: &Assets<Image>,
    layout: &TextLayoutInfo,
    size: UVec2,
    offset: IVec2,
) -> Option<Vec<u32>> {
    // One empty row and column for the summed-area table below.
    let stride = size.x + 1;
    let mut pixels = vec![0; (stride * (size.y + 1)) as usize];
    for glyph in &layout.glyphs {
        let atlas = images.get(glyph.atlas_info.texture)?;
        let rgba = atlas.data.as_ref()?;
        let rect = glyph.atlas_info.rect;
        let origin = offset + (glyph.position - rect.half_size()).round().as_ivec2();
        let start = origin.max(IVec2::ZERO);
        let end = (origin + rect.size().as_ivec2()).min(size.as_ivec2());
        for y in start.y..end.y {
            for x in start.x..end.x {
                let p = rect.min.as_uvec2() + (ivec2(x, y) - origin).as_uvec2();
                let a = rgba[((p.y * atlas.width() + p.x) * 4 + 3) as usize];
                let pixel = &mut pixels[((y as u32 + 1) * stride + x as u32 + 1) as usize];
                *pixel = (*pixel).max(u32::from(a));
            }
        }
    }
    Some(pixels)
}

fn blur(mut sums: Vec<u32>, size: UVec2, radius: UVec2, strength: f32) -> Image {
    let [w, h] = size.as_usizevec2().to_array();
    let [rx, ry] = radius.as_usizevec2().to_array();
    let stride = w + 1;
    let gain = strength / (255. * ((2 * rx + 1) * (2 * ry + 1)) as f32);
    for y in 1..=h {
        let mut row = 0;
        for x in 1..=w {
            let i = y * stride + x;
            row += sums[i];
            sums[i] = row + sums[i - stride];
        }
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let top = y.saturating_sub(ry) * stride;
        let bottom = h.min(y + ry + 1) * stride;
        for x in 0..w {
            let l = x.saturating_sub(rx);
            let r = w.min(x + rx + 1);
            let sum = (sums[bottom + r] - sums[bottom + l]) - (sums[top + r] - sums[top + l]);
            // Flash blends the green halo in display space. Linear UI
            // blending otherwise makes even sparse ink look like a bar.
            let alpha = Srgba::gamma_function((sum as f32 * gain).min(1.));
            rgba.extend([255, 255, 255, (alpha * 255.).round() as u8]);
        }
    }
    Image::new(
        size.to_extents(),
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

#[test]
fn title_button_glow_uses_the_glyph_mask_and_source_filter() {
    use bevy::text::{GlyphAtlasInfo, PositionedGlyph};

    let mut images = Assets::default();
    // One opaque atlas neighbour outside the selected glyph, then a space
    // and one ink pixel. Only this last pixel should contribute to the halo.
    let atlas = images.add(Image::new(
        uvec2(3, 1).to_extents(),
        TextureDimension::D2,
        vec![255, 255, 255, 255, 255, 255, 255, 0, 255, 255, 255, 255],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::MAIN_WORLD,
    ));
    let mut layout = TextLayoutInfo::default();
    layout.glyphs.push(PositionedGlyph {
        position: vec2(1., 0.5),
        atlas_info: GlyphAtlasInfo {
            texture: atlas.id(),
            rect: Rect::new(1., 0., 3., 1.),
            offset: Vec2::ZERO,
            is_alpha_mask: true,
        },
        section_index: 0,
        line_index: 0,
    });
    let size = uvec2(13, 7);
    let pixels = mask(&images, &layout, size, ivec2(5, 3)).unwrap();
    // A 60% menu button uses a 7 by 3 kernel. At this density a single
    // opaque ink pixel gives one display-corrected unit in the alpha mask.
    assert_eq!(kernel_radius(BLUR * 0.5), uvec2(5, 2));
    let rgba = blur(
        pixels,
        size,
        kernel_radius(BLUR * 0.5 * (16.7997 / 28.)),
        STRENGTH,
    )
    .data
    .unwrap();
    let alpha = |x: usize, y: usize| rgba[(y * 13 + x) * 4 + 3];
    assert_eq!(alpha(6, 3), 1);
    assert_eq!((alpha(3, 3), alpha(9, 3), alpha(2, 3)), (1, 1, 0));
    assert_eq!((alpha(6, 2), alpha(6, 4), alpha(6, 1)), (1, 1, 0));
}
