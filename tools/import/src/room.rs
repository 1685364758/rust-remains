//! Stage reusable scenery and serialize terrain recipes. The renderer
//! resolves procedural passages, damage and lighting from these primitives.
mod bank;
mod decor;
mod props;

use crate::{
    Context,
    art::{
        self, count, loot_frame, particle,
        pixels::{bbox, blur, composite, resize},
        png, table,
    },
    grid,
    stage::{self, Room},
    swf::{self, Matrix, Movie, labels, placements},
    xml::Node,
};
use anyhow::{Context as _, Result, ensure};
use image::{GrayImage, Rgba, RgbaImage, imageops};
use indexmap::IndexMap;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::Path,
};

const TILE: u32 = crate::model::TILE as u32;
const ZOOM: f64 = 2.;
pub(crate) type Props<'a> = BTreeMap<&'a str, &'a Node>;

fn natural(image: &RgbaImage) -> RgbaImage {
    let half = |n: u32| (f64::from(n) / ZOOM).round_ties_even() as u32;
    resize(image, half(image.width()), half(image.height()))
}

fn opacity(image: &mut RgbaImage, factor: f64) {
    for p in image.pixels_mut() {
        p[3] = (f64::from(p[3]) * factor).round_ties_even() as u8;
    }
}

fn textures(
    cx: &Context,
    data: &Node,
    rooms: &[Room],
    originals: &mut swf::Originals,
) -> Result<HashMap<String, swf::Bitmap>> {
    let texture = Movie::open(cx, "texture")?;
    let mut images = texture.bitmaps()?;
    let cutouts = data
        .named("back")
        .filter(|b| b.get("er").is_some())
        .map(|b| b.attr("id"))
        .collect();
    let mut names = BTreeSet::new();
    for r in rooms {
        let name = stage::sky_for(r.land, &r.room, &cutouts)?;
        if !name.is_empty() {
            names.insert(name);
        }
    }
    if !names.is_empty() {
        let dir = cx.out.join("art/skies");
        fs::create_dir_all(&dir)?;
        let shapes: HashMap<_, _> = swf::movie_tags(&texture.raw)?
            .into_iter()
            .filter(|(tag, _)| matches!(tag, 2 | 22 | 32 | 83))
            .map(|(tag, data)| (swf::u16(data), (tag, data)))
            .collect();
        for name in names {
            let id = texture.symbols[name];
            let children = texture.children(id)?;
            // A sky is usually one untransformed bitmap. Render composite skies as authored.
            let image = if let [(_, shape, m)] = children.as_slice()
                && *m == Matrix::default()
                && let Some(&record) = shapes.get(shape)
                && let Ok((bitmap, fill)) = crate::vector::single_bitmap(record)
                && fill == Matrix::default().array()
                && let Some(source) = images.get(&bitmap)
                && let image = source.decode()?
                && texture.shapes[shape] == [0., image.width() as f64, 0., image.height() as f64]
            {
                source.retain_jpeg(format!("skies/{name}.rgba"), &image, originals);
                image
            } else {
                natural(&texture.image(id, 1)?)
            };
            image.save(png(&dir, name))?;
        }
    }
    Ok(texture
        .symbols
        .into_iter()
        .filter_map(|(key, id)| Some((key, images.remove(&id)?)))
        .collect())
}

pub fn run(
    cx: &Context,
    assets: &crate::Assets,
    rooms: &[Room],
    originals: &mut swf::Originals,
) -> Result<()> {
    let crate::Assets { ui, data, .. } = assets;
    let scenery = Movie::open(cx, "texture1")?;
    let dir = cx.out.join("art/room");
    fs::create_dir_all(&dir)?;
    let mut wanted: HashSet<_> = rooms
        .iter()
        .flat_map(|r| r.room.named("obj"))
        .map(|obj| obj.attr("id"))
        .collect();
    if rooms.iter().any(|r| !stage::trial_nodes(r.land).is_empty()) {
        wanted.extend(["doorprob", "doorboss"]);
    }
    let props: Props = data
        .named("obj")
        .filter(|n| {
            wanted.contains(n.attr("id")) && matches!(n.attr("tip"), "box" | "door" | "checkpoint")
        })
        .map(|n| (n.attr("id"), n))
        .collect();
    let scenery_ids = props
        .iter()
        .filter(|(_, p)| p.attr("tip") != "checkpoint")
        .map(|(name, _)| scenery.symbols[&format!("vis{name}")]);
    let decorations = decor::collect(data, rooms, &scenery)?;
    scenery.prepare(
        scenery_ids.chain(
            decorations
                .values()
                .flat_map(|d| d.symbols.iter().map(|&(_, n)| n)),
        ),
    )?;
    props::export(&dir, ui, &scenery, &props).context("scenery and props")?;
    props::loot(cx, &dir, ui, data, rooms).context("loot art")?;
    props::debris(&dir, ui, data).context("breakage decals")?;
    bank::compile(cx, assets, &scenery, &props, &decorations, rooms, originals)
}
