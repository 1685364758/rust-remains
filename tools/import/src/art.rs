//! UI layouts, item and weapon previews and filtered sprite atlases.
//! The vector packer uses the same resolved layers as the bitmap exporter.
mod effects;
mod hud;
mod panels;
pub mod pip;
pub mod pixels;
mod previews;
pub mod stage;
pub mod title;

use crate::{
    Context,
    swf::{self, Matrix, Movie, Stream, labels, movie_tags, placements, rect_size, tag, tags, u16},
    xml::Node,
};
use anyhow::{Context as _, Result, bail, ensure};
use image::{Rgba, RgbaImage, imageops};
use indexmap::IndexMap;
use pixels::{bbox, composite, resize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

pub use effects::flash;
pub use hud::{loot_frame, status_layers};
pub use panels::{dialog_layers, sats};
pub use previews::{kor_layer, label_filter, previews};

pub fn run(cx: &Context, assets: &crate::Assets) -> Result<()> {
    let crate::Assets { ui, data, .. } = assets;
    let art = Art { cx, ui, data };
    panels::export(&art).context("HUD overlays, cursors and dialogue")?;
    pip::export(&art).context("Pip-Buck")?;
    title::export(&art).context("title menu")?;
    let weapons = previews::export(&art).context("inventory and equipped models")?;
    effects::export(&art, &weapons).context("weapons and traps")?;
    hud::export(&art).context("status bars and quick items")
}

struct Art<'a> {
    cx: &'a Context,
    ui: &'a Movie,
    data: &'a Node,
}

impl Art<'_> {
    fn dest(&self, folder: &str) -> Result<PathBuf> {
        let path = self.cx.out.join("art").join(folder);
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn work(&self, name: &str) -> Result<PathBuf> {
        let path = self.cx.out.join("work").join(name);
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn shapes(&self, ids: impl IntoIterator<Item = u16>, zoom: u32) -> Result<PathBuf> {
        shapes(self.cx, ids, zoom)
    }

    fn sprites(&self, ids: impl IntoIterator<Item = u16>, zoom: u32) -> Result<PathBuf> {
        let dir = self.work(&format!("ui/sprites-{zoom}"))?;
        select(
            self.cx,
            &self.cx.input.join("pfeUI.swf"),
            &dir,
            "sprite",
            zoom,
            ids,
        )?;
        Ok(dir)
    }
}

pub(crate) fn shapes(
    cx: &Context,
    ids: impl IntoIterator<Item = u16>,
    zoom: u32,
) -> Result<PathBuf> {
    let dir = cx.out.join(format!("work/ui/shapes-{zoom}"));
    let missing = ids
        .into_iter()
        .filter(|id| !png(&dir, *id).is_file())
        .collect::<BTreeSet<_>>();
    if !missing.is_empty() {
        fs::create_dir_all(&dir)?;
        select(
            cx,
            &cx.input.join("pfeUI.swf"),
            &dir,
            "shape",
            zoom,
            missing,
        )?;
    }
    Ok(dir)
}

fn select(
    cx: &Context,
    input: &Path,
    dir: &Path,
    kind: &str,
    zoom: u32,
    ids: impl IntoIterator<Item = u16>,
) -> Result<()> {
    let ids = ids
        .into_iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let format = format!("{kind}:png");
    let zoom = zoom.to_string();
    let args = [
        "-selectid",
        &ids,
        "-format",
        &format,
        "-zoom",
        &zoom,
        "-export",
        kind,
    ];
    cx.ffdec(
        args.into_iter().map(Path::new).chain([dir, input]),
        &dir.with_extension("log"),
    )
}

fn frame_dir(dir: &Path, number: u16) -> Result<PathBuf> {
    let prefix = format!("DefineSprite_{number}");
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .strip_prefix(&prefix)
            .is_some_and(|s| s.is_empty() || s.starts_with('_'))
        {
            return Ok(entry.path());
        }
    }
    bail!("no frames for sprite {number} in {}", dir.display())
}

pub(crate) fn png(dir: &Path, key: impl std::fmt::Display) -> PathBuf {
    dir.join(format!("{key}.png"))
}

pub(crate) fn read(dir: &Path, key: impl std::fmt::Display) -> Result<RgbaImage> {
    let path = png(dir, key);
    Ok(image::open(&path)
        .with_context(|| path.display().to_string())?
        .into_rgba8())
}

pub(crate) fn table(path: PathBuf, columns: &str) -> Result<csv::Writer<fs::File>> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut w = csv::WriterBuilder::new()
        .has_headers(false)
        .terminator(csv::Terminator::CRLF)
        .from_path(path)?;
    w.write_record(columns.split_whitespace())?;
    Ok(w)
}

// Round at the table boundary only. Keep full precision while composing
// nested transforms or locating subpixel edges.
fn decimal(n: f64, digits: usize) -> String {
    if digits == 0 {
        return format!("{n:?}");
    }
    let value = format!("{n:.digits$}");
    let value = value.trim_end_matches('0');
    if value.ends_with('.') {
        format!("{value}0")
    } else {
        value.into()
    }
}

type Layout = IndexMap<String, [f64; 4]>;
fn save_layout(path: PathBuf, columns: &str, layout: &Layout, digits: usize) -> Result<()> {
    let mut rows = table(path, columns)?;
    for (name, rect) in layout {
        rows.serialize((name, rect.map(|n| decimal(n, digits))))?;
    }
    Ok(rows.flush()?)
}

pub type Layers = IndexMap<String, Layer>;

#[derive(Clone, Copy)]
pub struct Layer {
    pub shape: u16,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl Layer {
    fn rect(self) -> [f64; 4] {
        [self.left, self.top, self.width, self.height]
    }
}

// UI panels contain simple chains of one-child sprites. Resolve the
// original path once, keeping its shape id alongside the stage coordinates.
pub fn shape_layer(ui: &Movie, mut number: u16, transforms: &[Matrix]) -> Result<Layer> {
    let mut chain = transforms.to_vec();
    while !ui.shapes.contains_key(&number) {
        let parts = ui.children(number)?;
        let [(_, child, local)] = parts.as_slice() else {
            bail!("expected one UI shape in {number}")
        };
        chain.push(*local);
        number = *child;
    }
    let [mut left, mut right, mut top, mut bottom] = ui.shapes[&number];
    for m in chain.into_iter().rev() {
        ensure!(
            m.skew_x == 0.0 && m.skew_y == 0.0 && m.sx > 0.0 && m.sy > 0.0,
            "rotated or mirrored UI shape {number}"
        );
        (left, top) = m.apply(left, top);
        (right, bottom) = m.apply(right, bottom);
    }
    Ok(Layer {
        shape: number,
        left,
        top,
        width: right - left,
        height: bottom - top,
    })
}

pub type Fields = IndexMap<String, Field>;

#[derive(Clone, Copy)]
pub struct Field {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub size: f64,
    pub color: u32,
    pub align: &'static str,
}

impl Field {
    fn rect(self) -> [f64; 4] {
        [self.x, self.y, self.width, self.height]
    }
    fn check(self, size: f64, color: u32, align: &str) -> Result<[f64; 4]> {
        ensure!(
            (self.size, self.color, self.align) == (size, color, align),
            "unexpected text style"
        );
        Ok(self.rect())
    }
}

// Read DefineEditText geometry, font height, RGB and alignment without
// importing authored sample content. Title inputs also carry MaxLength.
pub fn field(ui: &Movie, num: u16, x: f64, y: f64) -> Result<Field> {
    let body = ui
        .texts
        .get(&num)
        .with_context(|| format!("missing text field {num}"))?;
    let [left, right, top, bottom] = swf::rect(body)?;
    let pos = rect_size(body[0]);
    let style = body.get(pos..).context("truncated DefineEditText")?;
    ensure!(style.len() >= 11, "truncated field {num}");
    let flags = u16::from_be_bytes([style[0], style[1]]);
    ensure!(
        flags & 0x05a0 == 0x0520,
        "unexpected field flags {flags:#06x} on {num}"
    );
    let color = u32::from_be_bytes([0, style[6], style[7], style[8]]);
    let alignment = if flags & 0x0200 != 0 { 12 } else { 10 };
    let align = *["left", "right", "center", "justify"]
        .get(usize::from(
            *style.get(alignment).context("missing alignment")?,
        ))
        .context("invalid alignment")?;
    Ok(Field {
        x: x + left,
        y: y + top,
        width: right - left,
        height: bottom - top,
        size: f64::from(u16(&style[4..])) / 20.,
        color,
        align,
    })
}

fn save_fields(path: PathBuf, fields: &Fields, digits: usize, hex: bool) -> Result<()> {
    let mut rows = table(path, "id x y width height size color align")?;
    for (key, f) in fields {
        let color = if hex {
            format!("{:06X}", f.color)
        } else {
            f.color.to_string()
        };
        rows.serialize((
            key,
            f.rect().map(|n| decimal(n, digits)),
            decimal(f.size, digits),
            color,
            f.align,
        ))?;
    }
    Ok(rows.flush()?)
}

// Icons and button backgrounds occupy the lowest depth by default. Retain
// held frames and genuine empty frames so labels stay one-based.
type Placement = (u16, Matrix);
pub fn depth_frames(sprite: &[u8], depth: Option<u16>) -> Result<Vec<Option<Placement>>> {
    let timeline = tags(sprite, 4)?;
    let depth = depth
        .or_else(|| {
            timeline
                .iter()
                .filter(|(k, _)| matches!(k, 26 | 70))
                .map(|(k, b)| u16(&b[if *k == 70 { 2 } else { 1 }..]))
                .min()
        })
        .context("empty timeline")?;
    let mut placed = placements(sprite, false)?.into_iter();
    let mut layer = None;
    let mut frames = Vec::new();
    for (k, b) in timeline {
        match k {
            26 | 70 => {
                let (d, id, _) = swf::placement_header(k, b)?;
                let next = id.and_then(|_| placed.next());
                if d == depth {
                    ensure!(
                        next.is_some() && b[0] & 8 == 0,
                        "unexpected move or tint on icon"
                    );
                    layer = next;
                }
            }
            28 if u16(b) == depth => layer = None,
            1 => frames.push(layer),
            _ => {}
        }
    }
    Ok(frames)
}

pub(crate) fn count(ui: &Movie, num: u16) -> u16 {
    u16(&ui.sprites[&num][2..])
}

pub(crate) fn item<'a>(data: &'a Node, tag: &str, id: &str) -> Option<&'a Node> {
    data.children
        .iter()
        .find(|n| n.tag == tag && n.attr("id") == id)
}

pub(crate) fn particle<'a>(data: &'a Node, id: &str) -> Result<&'a Node> {
    item(data, "part", id).with_context(|| format!("missing particle {id}"))
}
