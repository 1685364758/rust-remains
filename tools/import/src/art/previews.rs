//! Resolve inventory images and held models from the same validated catalog.
use super::*;
use stage::{Crop, HEIGHT, LEFT, SCALE, Stage, TOP, WIDTH};

#[derive(serde::Deserialize)]
struct Entry {
    kind: String,
    id: String,
    variant: usize,
    preview: String,
    symbol: String,
    frame: u16,
    scale: f64,
}

fn inventory(cx: &Context) -> Result<Vec<Entry>> {
    let mut reader = csv::Reader::from_path(cx.out.join("inventory.csv"))?;
    Ok(reader.deserialize().collect::<csv::Result<_>>()?)
}

pub struct Preview {
    pub symbol: String,
    pub frame: u16,
    pub scale: f64,
    pub x: f64,
    pub y: f64,
    pub label: bool,
    caption: f64,
    layers: Vec<u8>,
}

// Capture the display list at each itemIco label. Replacement tags inherit
// the previous matrix, tint and filters at their depth.
fn label_frames(sprite: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut state = BTreeMap::<u16, Vec<u8>>::new();
    let mut frames = Vec::new();
    for (k, b) in tags(sprite, 4)? {
        match k {
            26 => {
                let d = u16(&b[1..]);
                match b[0] {
                    3 => state.get_mut(&d).context("missing replaced icon")?[3..5]
                        .copy_from_slice(&b[3..5]),
                    6 | 22 => {
                        state.insert(d, b.to_vec());
                    }
                    _ => bail!("unknown itemIco placement"),
                }
            }
            28 => {
                state.remove(&u16(b)).context("missing removed icon")?;
            }
            1 => frames.push(state.values().flat_map(|b| tag(26, b)).collect()),
            43 => {}
            _ => bail!("unknown itemIco tag {k}"),
        }
    }
    Ok(frames)
}

pub fn label_filter(ui: &Movie) -> Result<Vec<u8>> {
    let sprite = &ui.sprites[&ui.symbols["visPipInv"]];
    for (k, b) in tags(sprite, 4)? {
        if k == 70 && b[1] == 1 && swf::instance_name(k, b)? == Some("item") {
            let pos = b
                .windows(5)
                .position(|s| s == b"item\0")
                .context("missing item instance")?;
            return Ok(b[pos + 5..].to_vec());
        }
    }
    bail!("no itemIco filter")
}

// Preview layout uses Flash's getBounds for size but getRect for the
// attachment. Empty emission markers have neither rectangle.
fn extent(ui: &Movie, sprite: &[u8], shapes: &BTreeMap<u16, [f64; 4]>) -> Result<Option<[f64; 4]>> {
    let mut l = f64::INFINITY;
    let mut r = f64::NEG_INFINITY;
    let mut t = l;
    let mut b = r;
    for (child, m) in placements(sprite, true)? {
        let bounds = if let Some(rect) = shapes.get(&child) {
            *rect
        } else if let Some(rect) = extent(ui, &ui.sprites[&child], shapes)? {
            rect
        } else {
            continue;
        };
        for x in [bounds[0], bounds[1]] {
            for y in [bounds[2], bounds[3]] {
                let (x, y) = m.apply(x, y);
                l = l.min(x);
                r = r.max(x);
                t = t.min(y);
                b = b.max(y);
            }
        }
    }
    Ok((l <= r).then_some([l, r, t, b]))
}

pub fn previews(cx: &Context, ui: &Movie) -> Result<Vec<Preview>> {
    select(ui, &inventory(cx)?)
}

fn select(ui: &Movie, entries: &[Entry]) -> Result<Vec<Preview>> {
    let page = ui.symbols["visPipInv"];
    let (_, ico) = ui.child(page, "ico")?;
    let (item, label) = ui.child(page, "item")?;
    let sprite = &ui.sprites[&item];
    let labels = labels(sprite)?;
    let frames = label_frames(sprite)?;
    let mut edges = ui.shapes.clone();
    for (k, b) in movie_tags(&ui.raw)? {
        if k == 83 {
            edges.insert(u16(b), swf::rect(&b[2 + rect_size(b[2])..])?);
        }
    }
    let mut views = BTreeMap::new();
    for row in entries {
        match row.preview.as_str() {
            "label" => ensure!(
                row.symbol == "itemIco" && labels.get(&row.id) == Some(&row.frame),
                "invalid label {}",
                row.id
            ),
            "model" => ensure!(
                row.frame == 1 && ui.symbols.contains_key(&row.symbol),
                "missing model {}",
                row.symbol
            ),
            "unresolved" => {
                eprintln!("Unresolved inventory preview {} {}", row.id, row.symbol);
                continue;
            }
            _ => continue,
        }
        let key = (row.symbol.as_str(), row.frame);
        let style = (row.preview == "label", row.scale);
        if let Some(old) = views.insert(key, style) {
            ensure!(old == style, "inconsistent preview {}", row.symbol);
        }
    }
    let mut result = Vec::new();
    for ((symbol, frame), (is_label, scale)) in views {
        let mut layers = Vec::new();
        let (x, y, caption) = if is_label {
            layers = frames[usize::from(frame) - 1].clone();
            layers.extend(tag(1, &[]));
            let body = stage::clip(item, 1, &layers);
            let [_, _, top, bottom] = extent(ui, &body, &ui.shapes)?.context("empty preview")?;
            (label.x, label.y, label.y + (bottom - top) * scale + 25.)
        } else {
            let body = &ui.sprites[&ui.symbols[symbol]];
            let [l, r, t, b] = extent(ui, body, &ui.shapes)?.context("empty model")?;
            let [x0, _, y0, _] = extent(ui, body, &edges)?.context("no model edges")?;
            // PipPage.setIco scales only the horizontal getRect offset.
            (
                ico.x + 140. - (x0 + (r - l) / 2.) * scale,
                ico.y - y0,
                ico.y + (b - t) * scale + 10.,
            )
        };
        result.push(Preview {
            symbol: symbol.into(),
            frame,
            scale,
            x,
            y,
            label: is_label,
            caption,
            layers,
        });
    }
    Ok(result)
}

fn details(art: &Art, entries: &[Entry]) -> Result<()> {
    let ui = art.ui;
    let mut stage = Stage::new(ui, false)?;
    let views = select(ui, entries)?;
    let filter = label_filter(ui)?;
    // GlowFilter(0x00ff88, 1, 3, 3, 3, 1) from PipPage.itemFilter.
    let model_filter = [1, 2, 0, 255, 136, 255, 0, 0, 3, 0, 0, 0, 3, 0, 0, 3, 33];
    for view in &views {
        let (id, glow) = if view.label {
            (stage.add(1, &view.layers)?, filter.as_slice())
        } else {
            let id = ui.symbols[&view.symbol];
            stage.include(id)?;
            (id, model_filter.as_slice())
        };
        stage.play(id, 1, (view.x, view.y), view.scale, glow)?;
    }
    let dir = stage.finish(art.cx, "detail-art")?;
    let out = art.dest("details")?;
    let mut rows = table(
        out.join("index.csv"),
        "symbol frame path width height x y info_y",
    )?;
    for (i, v) in views.into_iter().enumerate() {
        let path = format!("{}-{}.png", v.symbol, v.frame);
        let frame = Crop::read(&dir, (i + 1) as u16, &path)?;
        let (x, y) = frame.origin();
        let unit = v.scale * SCALE;
        let rect = [
            frame.image.width() as f64 / unit,
            frame.image.height() as f64 / unit,
            x,
            y,
            v.caption,
        ];
        frame.image.save(out.join(&path))?;
        rows.serialize((v.symbol, v.frame, path, rect.map(|n| decimal(n, 6))))?;
    }
    Ok(rows.flush()?)
}

#[derive(Clone, Copy, PartialEq)]
struct Pose {
    name: &'static str,
    reach: Option<(f64, f64)>,
}

fn posture(node: &Node) -> Result<Pose> {
    if node.attr("tip") != "1" {
        return Ok(Pose {
            name: if node.attr("tip") == "4" {
                "toss"
            } else {
                "follow"
            },
            reach: None,
        });
    }
    let name = match node.get("mtip").unwrap_or("0") {
        "0" => "swing",
        "1" => "point",
        "2" => "center",
        other => bail!("unknown melee posture {other}"),
    };
    let phis = node.child("phis").context("missing melee geometry")?;
    let length = phis.get("long").unwrap_or("50").parse()?;
    let inset = phis
        .get("minlong")
        .map(str::parse)
        .transpose()?
        .unwrap_or(length);
    Ok(Pose {
        name,
        reach: Some((length, inset)),
    })
}

pub fn kor_layer(ui: &Movie, number: u16) -> Result<Option<(u16, Vec<u8>)>> {
    let mut layer = None;
    for (k, b) in tags(&ui.sprites[&number], 4)? {
        if k == 1 {
            break;
        }
        if matches!(k, 26 | 70) && swf::instance_name(k, b)? == Some("kor") {
            let (depth, id, _) = swf::placement_header(k, b)?;
            ensure!(
                layer.is_none() && b[0] & 1 == 0 && id.is_some(),
                "unsupported kor layer {number}"
            );
            layer = Some((depth, tag(k, b)));
        }
    }
    Ok(layer)
}

// Keep the body's crop for the glow mask. Cropping the mask independently
// would shift the glow relative to the prop while it rotates.
fn mask(frame: &Crop, source: &RgbaImage) -> Result<Option<RgbaImage>> {
    let [l, t, r, b] = bbox(source).context("empty kor mask")?;
    let (w, h) = frame.image.dimensions();
    ensure!(
        l >= frame.left && t >= frame.top && r <= frame.left + w && b <= frame.top + h,
        "clipped kor mask"
    );
    let mut differs = false;
    let mask = RgbaImage::from_fn(w, h, |x, y| {
        let a = source.get_pixel(frame.left + x, frame.top + y)[3];
        differs |= a != frame.image.get_pixel(x, y)[3];
        Rgba([255, 255, 255, a])
    });
    Ok(differs.then_some(mask))
}

fn held(art: &Art, models: BTreeMap<String, Pose>) -> Result<()> {
    let ui = art.ui;
    let mut stage = Stage::new(ui, false)?;
    let mut frames = Vec::new();
    for (key, pose) in models {
        let id = ui.symbols[&key];
        stage.include(id)?;
        let [l, r, t, b] = extent(ui, &ui.sprites[&id], &ui.shapes)?.context("empty held model")?;
        let origin = (
            LEFT + ((WIDTH - l - r) / 2.).round_ties_even(),
            TOP + ((HEIGHT - t - b) / 2.).round_ties_even(),
        );
        let body = stage.play(id, 1, origin, 1., &[0])?;
        let kor = if let Some((_, mut layer)) = kor_layer(ui, id)? {
            layer.extend(tag(1, &[]));
            let n = stage.add(1, &layer)?;
            Some(stage.play(n, 1, origin, 1., &[0])?)
        } else {
            None
        };
        frames.push((key, pose, origin, body, kor));
    }
    let dir = stage.finish(art.cx, "held-art")?;
    let out = art.dest("held")?;
    let masks = art.dest("held/mask")?;
    let mut rows = table(
        out.join("index.csv"),
        "symbol frame path width height anchor_x anchor_y pose length inset",
    )?;
    let mut list = table(out.join("masks.csv"), "path")?;
    for (key, pose, (x, y), body, kor) in frames {
        let frame = Crop::read(&dir, body, &key)?;
        let path = format!("{key}-1.png");
        frame.image.save(out.join(&path))?;
        if let Some(n) = kor
            && let Some(region) = mask(&frame, &read(&dir, n)?)?
        {
            region.save(masks.join(&path))?;
            list.write_record([&path])?;
        }
        let (l, t) = frame.origin();
        let dims = [
            frame.image.width() as f64 / SCALE,
            frame.image.height() as f64 / SCALE,
            x - l,
            y - t,
        ];
        let reach = pose.reach.map_or_else(
            || ["0".to_string(), "0".to_string()],
            |(a, b)| [format!("{a:?}"), format!("{b:?}")],
        );
        rows.serialize((key, 1, path, dims.map(|n| decimal(n, 6)), pose.name, reach))?;
    }
    rows.flush()?;
    Ok(list.flush()?)
}

pub(super) type Appearances = HashMap<String, HashSet<String>>;
pub(super) fn export(art: &Art) -> Result<Appearances> {
    let entries = inventory(art.cx)?;
    let mut models = BTreeMap::new();
    let mut appearances = Appearances::new();
    for row in &entries {
        if row.kind != "weapon" || row.preview != "model" {
            continue;
        }
        let weapon = item(art.data, "weapon", &row.id).context("unknown weapon")?;
        let (symbol, fallback) = crate::weapon_model(weapon, row.variant, &art.ui.symbols);
        ensure!(
            symbol == row.symbol && row.frame == 1 && art.ui.symbols.contains_key(&symbol),
            "missing held mapping for {}",
            row.id
        );
        let pose = posture(weapon)?;
        ensure!(
            models.entry(symbol.clone()).or_insert(pose) == &pose,
            "conflicting held poses for {symbol}"
        );
        // The owner defines a shared symbol's muzzle profile.
        let owned = appearances.entry(row.id.clone()).or_default();
        if !fallback {
            owned.insert(symbol);
        }
    }
    details(art, &entries)?;
    held(art, models)?;
    Ok(appearances)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_inherits_the_authored_icon_offset() -> Result<()> {
        let initial = tag(26, &[6, 1, 0, 8, 0, 0x0a, 0x00]);
        let changed = tag(26, &[3, 1, 0, 9, 0]);
        let sprite = stage::clip(2, 2, &[initial, tag(1, &[]), changed, tag(1, &[])].concat());
        let frames = label_frames(&sprite)?;
        assert_eq!(frames[1], tag(26, &[6, 1, 0, 9, 0, 0x0a, 0x00]));
        Ok(())
    }

    #[test]
    fn aura_must_fit_the_exact_body_crop() -> Result<()> {
        let frame = Crop {
            image: RgbaImage::from_pixel(3, 2, Rgba([255; 4])),
            left: 2,
            top: 1,
        };
        let mut aura = RgbaImage::new(8, 4);
        aura.put_pixel(4, 2, Rgba([255; 4]));
        let region = mask(&frame, &aura)?.unwrap();
        assert_eq!(region.dimensions(), frame.image.dimensions());
        assert_eq!(region.get_pixel(2, 1)[3], 255);
        aura.put_pixel(5, 2, Rgba([255; 4]));
        assert!(mask(&frame, &aura).is_err());
        Ok(())
    }
}
