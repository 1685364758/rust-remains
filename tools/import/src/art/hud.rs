//! Status bars and counters share authored registration and animation timing.
use super::*;
use panels::vertical_gradient;

const RASTER: f64 = 3.;
const FRAME: f64 = 2.;

pub fn status_layers(ui: &Movie) -> Result<Layers> {
    let gui = ui.symbols["visualGUI"];
    let mut layers = Layers::new();
    for (name, parts) in [
        ("hp", &["hp", "rad", "drad"][..]),
        ("mana", &["mana"][..]),
        ("xp", &["xp"][..]),
    ] {
        let (bar, base) = ui.child(gui, &format!("{name}Bar"))?;
        for key in parts.iter().copied().chain([""]) {
            let (id, m) = ui.child(bar, key)?;
            let key = if key.is_empty() {
                format!("{name}_frame")
            } else {
                key.into()
            };
            layers.insert(key, shape_layer(ui, id, &[base, m])?);
        }
    }
    let (id, _) = ui.child(gui, "levit_poss")?;
    layers.insert("levit_poss".into(), shape_layer(ui, id, &[])?);
    Ok(layers)
}

// Ground art has its own labels and fallback rules, independent of itemIco.
pub fn loot_frame(ui: &Movie, data: &Node, key: &str) -> Result<(u16, u16)> {
    let (base, variant) = key.split_once('^').unwrap_or((key, ""));
    let item_node = item(data, "item", base);
    let weapon = item(data, "weapon", base);
    let tip = item_node.map(|n| n.attr("tip")).unwrap_or_default();
    let (symbol, label) = if tip == "a" {
        (
            "visualAmmo",
            item_node.and_then(|n| n.get("base")).unwrap_or(base),
        )
    } else if tip == "e" || weapon.is_some() && item_node.is_none() {
        let vis = weapon.and_then(|n| n.child("vis"));
        if let Some(label) = vis.and_then(|v| v.get("loot")) {
            ("visualItem", label)
        } else {
            let mut symbol = format!("vis{base}");
            if !ui.symbols.contains_key(&symbol)
                && let Some(v) = vis.and_then(|v| v.get("vweap"))
            {
                symbol = v.into();
            }
            if !variant.is_empty() {
                let alternate = format!("{symbol}_{variant}");
                if ui.symbols.contains_key(&alternate) {
                    symbol = alternate;
                }
            }
            return Ok((
                *ui.symbols
                    .get(&symbol)
                    .with_context(|| format!("unknown loot {symbol}"))?,
                1,
            ));
        }
    } else {
        ("visualItem", if tip == "scheme" { "scheme" } else { base })
    };
    let n = ui.symbols[symbol];
    let frames = labels(&ui.sprites[&n])?;
    let fallback = if matches!(
        tip,
        "compa" | "compw" | "compe" | "compp" | "key" | "paint" | "food"
    ) {
        frames.get(tip)
    } else {
        None
    };
    Ok((n, frames.get(label).or(fallback).copied().unwrap_or(1)))
}

type Rows = csv::Writer<fs::File>;

// Equal frames share a slot but retain distinct table entries. Repeat the
// upper and lower edge pixels into the gutters for texture filtering.
fn atlas(
    out: &Path,
    rows: &mut Rows,
    key: &str,
    frames: Vec<RgbaImage>,
    names: Option<Vec<String>>,
) -> Result<()> {
    let (w, h) = frames
        .first()
        .context("empty status timeline")?
        .dimensions();
    let cols = if names.is_some() {
        (frames.len() as f64).sqrt().ceil() as u32
    } else {
        1
    };
    let mut slots = IndexMap::new();
    for (i, frame) in frames.iter().enumerate() {
        ensure!(frame.dimensions() == (w, h), "inconsistent {key} frames");
        let slot = slots.len() as u32;
        let slot = *slots.entry(frame.as_raw()).or_insert(slot);
        let name = names
            .as_ref()
            .map_or_else(|| (i + 1).to_string(), |keys| keys[i].clone());
        rows.serialize((
            format!("{key}/{name}"),
            slot % cols * (w + 2),
            slot / cols * (h + 2) + 1,
            w,
            h,
        ))?;
    }
    let lines = (slots.len() as u32).div_ceil(cols);
    let mut result = RgbaImage::new(cols * (w + 2) - 2, lines * (h + 2));
    for (pixels, slot) in slots {
        let x = slot % cols * (w + 2);
        let y = slot / cols * (h + 2);
        let data = result.as_mut();
        let pitch = cols * (w + 2) - 2;
        for j in 0..h + 2 {
            let src = (j.saturating_sub(1).min(h - 1) * w * 4) as usize;
            let dst = (((y + j) * pitch + x) * 4) as usize;
            let len = w as usize * 4;
            data[dst..dst + len].copy_from_slice(&pixels[src..src + len]);
        }
    }
    result.save(png(out, key))?;
    Ok(())
}

fn icons(ui: &Movie, wrapper: u16) -> Result<Layers> {
    let (n, at) = ui.child(wrapper, "vis")?;
    let sprite = &ui.sprites[&n];
    let frames = depth_frames(sprite, None)?;
    labels(sprite)?
        .into_iter()
        .map(|(key, index)| {
            let (n, m) = frames[usize::from(index) - 1].context("empty status icon")?;
            Ok((key, shape_layer(ui, n, &[at, m])?))
        })
        .collect()
}

fn effects(
    ui: &Movie,
    out: &Path,
    shapes: &Path,
    rows: &mut Rows,
    wrapper: u16,
    icons: Layers,
) -> Result<()> {
    let left = icons
        .values()
        .map(|l| l.left)
        .fold(f64::INFINITY, f64::min)
        .floor();
    let top = icons
        .values()
        .map(|l| l.top)
        .fold(f64::INFINITY, f64::min)
        .floor();
    let w = (icons
        .values()
        .map(|l| l.left + l.width)
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        - left) as u32;
    let h = (icons
        .values()
        .map(|l| l.top + l.height)
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        - top) as u32;
    let mut frames = Vec::new();
    for layer in icons.values() {
        let mut img = RgbaImage::new(w * RASTER as u32, h * RASTER as u32);
        let x = ((layer.left - left) * RASTER).round_ties_even() as i64;
        let y = ((layer.top - top) * RASTER).round_ties_even() as i64;
        composite(&mut img, &read(shapes, layer.shape)?, x, y);
        frames.push(img);
    }
    atlas(
        out,
        rows,
        "effects",
        frames,
        Some(icons.into_keys().collect()),
    )?;
    let (text, m) = ui.child(wrapper, "txt")?;
    let [x, y, tw, th] = field(ui, text, m.x, m.y)?.check(12., 0x00ff99, "left")?;
    rows.serialize(("effect_timer", x - left, y - top, tw, th))?;
    for (name, id, m) in ui.children(ui.symbols["visualGUI"])? {
        if id == wrapper {
            let index = name
                .as_deref()
                .and_then(|name| name.strip_prefix("eff"))
                .context("invalid effect slot")?
                .parse::<usize>()?;
            rows.serialize((format!("effect_slot/{index}"), m.x + left, m.y + top, w, h))?;
        }
    }
    Ok(())
}

fn blood(art: &Art, out: &Path, rows: &mut Rows) -> Result<()> {
    let ui = art.ui;
    let (blood, at) = ui.child(ui.symbols["visualGUI"], "blood")?;
    let layer = shape_layer(ui, blood, &[at])?;
    let folder = frame_dir(&art.sprites([blood], 1)?, blood)?;
    let mut frames = (1..=count(ui, blood))
        .map(|i| read(&folder, i))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        frames.pop().is_some_and(|f| bbox(&f).is_none()),
        "missing blank blood frame"
    );
    let (w, h) = frames[0].dimensions();
    let x = layer.left - (f64::from(w) - layer.width) / 2.;
    let y = layer.top - (f64::from(h) - layer.height) / 2.;
    rows.serialize(("blood", x, y, w, h))?;
    atlas(out, rows, "blood", frames, None)
}

fn quick(art: &Art, out: &Path, rows: &mut Rows) -> Result<()> {
    use crate::stage::{droppable, quick_items};
    let ui = art.ui;
    let gui = ui.symbols["visualGUI"];
    let (_, base) = ui.child(gui, "textItem")?;
    for (key, name, child, color) in [
        ("quick_name", "textItem", "kolItem", 0x00ff99),
        ("quick_status", "textMana", "mana", 0x9999ff),
    ] {
        let (wrapper, m) = ui.child(gui, name)?;
        let (id, at) = ui.child(wrapper, child)?;
        let f = field(ui, id, m.x + at.x, base.y + at.y)?;
        rows.serialize((key, f.check(16., color, "left")?))?;
    }
    let (clip, at) = ui.child(gui, "vItem")?;
    let frames = labels(&ui.sprites[&clip])?;
    let mut aliases = table(out.join("quick_item.csv"), "id art")?;
    let mut assets = HashMap::new();
    for node in quick_items(art.data).filter(|node| droppable(node)) {
        let id = node.attr("id");
        let pair = loot_frame(ui, art.data, id)?;
        assets
            .entry(pair)
            .or_insert_with(|| format!("room/loot/{id}"));
    }
    let mut paths = crate::vector::Movie::new(ui)?;
    for node in quick_items(art.data) {
        let id = node.attr("id");
        let frame = frames.get(id).copied().unwrap_or(1);
        let key = assets
            .get(&(clip, frame))
            .with_context(|| format!("no quick-item image for {id}"))?;
        let (w, h) = image::image_dimensions(art.cx.out.join(format!("art/{key}.png")))?;
        let (w, h) = (f64::from(w) / 2., f64::from(h) / 2.);
        // Undo the tight crop around the original vItem registration point.
        let [l, r, t, b] = paths.bounds(clip, frame)?;
        rows.serialize((
            format!("quick_item/{id}"),
            at.x + (l + r - w) / 2.,
            70. + (t + b - h) / 2.,
            w,
            h,
        ))?;
        aliases.serialize((id, key))?;
    }
    Ok(aliases.flush()?)
}

pub(super) fn export(art: &Art) -> Result<()> {
    let ui = art.ui;
    let out = art.dest("hud")?;
    let gui = ui.symbols["visualGUI"];
    let layers = status_layers(ui)?;
    let (wrapper, _) = ui.child(gui, "eff0")?;
    let icons = icons(ui, wrapper)?;
    let (bar, _) = ui.child(gui, "hpBar")?;
    let hp = ui.child(bar, "hp")?;
    ensure!(hp == ui.child(bar, "healhp")?, "HP preview fill differs");
    let fills = placements(&ui.sprites[&hp.0], false)?;
    ensure!(
        fills.len() + 1 == usize::from(count(ui, hp.0)),
        "unexpected HP timeline"
    );
    let shapes = art.shapes(
        layers
            .values()
            .chain(icons.values())
            .map(|l| l.shape)
            .chain(fills.iter().map(|s| s.0)),
        RASTER as u32,
    )?;
    let mut rows = table(out.join("layout.csv"), "id x y width height")?;
    let mut columns = Vec::new();
    for (n, _) in fills {
        let img = read(&shapes, n)?;
        vertical_gradient(&img)?;
        columns.push(imageops::crop_imm(&img, 0, 0, 1, img.height()).to_image());
    }
    atlas(&out, &mut rows, "hp", columns, None)?;
    blood(art, &out, &mut rows)?;
    effects(ui, &out, &shapes, &mut rows, wrapper, icons)?;
    let (mut width, mut height) = (0, 0);
    for (key, l) in &layers {
        if key.ends_with("_frame") {
            width = width.max(((l.left + l.width) / 2.).ceil() as u32 * 2);
            height = height.max(((l.top + l.height) / 2.).ceil() as u32 * 2);
        }
    }
    let mut overlay = RgbaImage::new(width * FRAME as u32, height * FRAME as u32);
    for (key, l) in layers {
        if key.ends_with("_frame") {
            let [x, y, r, b] = [l.left, l.top, l.left + l.width, l.top + l.height]
                .map(|v| (v * FRAME).round_ties_even() as i64);
            let image = resize(&read(&shapes, l.shape)?, (r - x) as u32, (b - y) as u32);
            composite(&mut overlay, &image, x, y);
        } else {
            if key != "hp" {
                fs::copy(png(&shapes, l.shape), png(&out, &key))?;
            }
            rows.serialize((key, l.rect()))?;
        }
    }
    overlay.save(out.join("frame.png"))?;
    rows.serialize(("frame", 0, 0, width, height))?;
    quick(art, &out, &mut rows)?;
    Ok(rows.flush()?)
}
