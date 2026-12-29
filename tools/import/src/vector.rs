//! Compile the authored display lists into the game's shared drawing library.
mod actor;
mod cinema;
mod creatures;
mod hud;
mod npc;
mod pack;
mod poses;
mod shape;
mod timeline;
mod weapons;
mod world;

use crate::{
    Context,
    stage::Fields,
    swf::{self, Stream},
    xml::Node,
};
use anyhow::{Context as _, Result, bail, ensure};
use image::RgbaImage;
use indexmap::{IndexMap, IndexSet};
use ordered_float::OrderedFloat;
use pack::{Glow, Op, Pack, Paint, Rgba, Segment, Stops};
pub use poses::{Pose, poses};
pub(crate) use shape::single_bitmap;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
pub use timeline::Movie;
use timeline::{Effect, Placement};

type Id = usize;
type Point = [f64; 2];
type Bounds = [f64; 4];
type Matrix = [f64; 6];
type Color = ([f64; 4], [f64; 4]);
const WHITE: Color = ([1.; 4], [0.; 4]);
const ID: Matrix = [1., 0., 0., 1., 0., 0.];
const EMPTY: Bounds = [
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::INFINITY,
    f64::NEG_INFINITY,
];
fn expand(b: &mut Bounds, [x, y]: Point) {
    b[0] = b[0].min(x);
    b[1] = b[1].max(x);
    b[2] = b[2].min(y);
    b[3] = b[3].max(y);
}
fn compose([a, b, c, d, x, y]: Matrix, [e, f, g, h, u, v]: Matrix) -> Matrix {
    [
        a * e + c * f,
        b * e + d * f,
        a * g + c * h,
        b * g + d * h,
        a * u + c * v + x,
        b * u + d * v + y,
    ]
}
fn apply([a, b, c, d, x, y]: Matrix, [u, v]: Point) -> Point {
    [a * u + c * v + x, b * u + d * v + y]
}
fn scale(z: f64, x: f64, y: f64) -> Matrix {
    [z, 0., 0., z, x, y]
}
fn shift(x: f64, y: f64) -> Matrix {
    scale(1., x, y)
}
fn fit([l, r, t, b]: Bounds, w: f64, h: f64, x: f64, y: f64) -> Matrix {
    let (a, d) = (w / (r - l), h / (b - t));
    [a, 0., 0., d, x - a * l, y - d * t]
}
fn tint((m, a): Color, (n, b): Color) -> Color {
    (
        std::array::from_fn(|i| m[i] * n[i]),
        std::array::from_fn(|i| m[i] * b[i] + a[i]),
    )
}
fn fade(alpha: f64) -> Color {
    ([1., 1., 1., alpha], [0.; 4])
}
fn period(a: u16, b: u16) -> Result<u16> {
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    ensure!(a != 0 && b != 0, "empty animation");
    (a / x).checked_mul(b).context("animation period overflow")
}
fn writer(path: impl AsRef<Path>, header: &str) -> Result<csv::Writer<fs::File>> {
    let mut w = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_path(path)?;
    w.write_record(header.split_whitespace())?;
    Ok(w)
}
type Row = HashMap<String, String>;
fn read_rows<T: serde::de::DeserializeOwned>(path: impl AsRef<Path>) -> Result<Vec<T>> {
    let path = path.as_ref();
    csv::Reader::from_path(path)
        .and_then(|mut r| r.deserialize().collect())
        .with_context(|| path.display().to_string())
}
fn rows(path: impl AsRef<Path>) -> Result<Vec<Row>> {
    read_rows(path)
}
fn table(path: impl AsRef<Path>) -> Result<IndexMap<String, Row>> {
    Ok(rows(path)?
        .into_iter()
        .map(|r| (r["id"].clone(), r))
        .collect())
}
fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = fs::read_dir(dir)?
        .map(|f| Ok(f?.path()))
        .collect::<Result<Vec<_>>>()?;
    files.retain(|p| p.extension().is_some_and(|s| s == "png"));
    files.sort_by_cached_key(|p| p.file_name().unwrap().to_ascii_lowercase());
    Ok(files)
}
#[derive(Debug, PartialEq)]
enum Raster {
    Bitmap,
    Effect,
}
impl std::fmt::Display for Raster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "requires raster artwork ({self:?})")
    }
}
impl std::error::Error for Raster {}
fn bitmap_error(e: &anyhow::Error) -> bool {
    e.downcast_ref() == Some(&Raster::Bitmap)
}

impl Movie<'_> {
    fn atlas(
        &mut self,
        art: &Path,
        name: &str,
        draw: impl FnOnce(&mut Self, u32, u32) -> Result<Vec<Op>>,
    ) -> Result<Option<Id>> {
        let key = format!("{name}.png");
        let path = art.join(&key);
        let (w, h) = image::image_dimensions(&path).with_context(|| path.display().to_string())?;
        match draw(self, w, h) {
            Err(e) if e.is::<Raster>() => Ok(None),
            Err(e) => Err(e.context(key)),
            Ok(ops) if ops.is_empty() => Ok(None),
            Ok(ops) => Ok(Some(self.pack.sheet(key, ops, (w, h))?)),
        }
    }
    fn layer(&mut self, art: &Path, key: &str, id: u16) -> Result<()> {
        self.atlas(art, key, |s, w, h| {
            let matrix = fit(s.ui.shapes[&id], w as f64, h as f64, 0., 0.);
            Ok(vec![Op::Child(s.node(id, 1)?, matrix)])
        })?;
        Ok(())
    }
    fn centered(
        &mut self,
        key: &str,
        id: u16,
        frames: impl IntoIterator<Item = u16>,
        z: u32,
    ) -> Result<[i32; 4]> {
        let poses = frames
            .into_iter()
            .map(|i| Ok((i, self.node(id, i)?)))
            .collect::<Result<Vec<_>>>()?;
        let (x, y) = self.pack.extent(poses.iter().map(|p| p.1))?;
        let m = scale(z as f64, (x * z) as f64, (y * z) as f64);
        for (frame, node) in poses {
            self.pack.sheet(
                format!("{key}/{frame}"),
                vec![Op::Child(node, m)],
                (2 * x * z, 2 * y * z),
            )?;
        }
        let (x, y) = (x as i32, y as i32);
        Ok([-x, -y, 2 * x, 2 * y])
    }
}

pub fn run(cx: &Context, assets: &crate::Assets, residents: crate::stage::Residents) -> Result<()> {
    let crate::Assets { ui, data, game } = assets;
    let mut m = Movie::new(ui)?;
    actor::compile(cx, &mut m).context("player")?;
    let art = cx.out.join("art");
    m.interface(&art).context("interface")?;
    m.cinema().context("cinema")?;
    m.indicators(&art, data).context("indicators")?;
    m.world(cx, data).context("world")?;
    m.creatures(cx, &art, data).context("creatures")?;
    m.npcs(residents, game, data).context("NPCs")?;
    m.fields(cx, data).context("fields")?;
    m.weapons(&art, data).context("weapons")?;
    m.panels(cx).context("panels")?;
    m.pack.write(cx)
}
