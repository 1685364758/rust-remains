//! The trap and projectile sheets share the same padded, variable-size
//! packing. Keep registration on each sample even when pixels are shared.
use super::*;
use indexmap::IndexSet;
use stage::{CENTER, Crop, SCALE, Stage};
use std::cmp::Reverse;

const BITMAPS: [&str; 5] = ["iskr_bul", "kap", "iskr", "expl", "react"];
const MOVIES: [&str; 4] = ["steam", "gilza", "flare", "laser2"];

struct Cell {
    key: String,
    index: u16,
    image: RgbaImage,
    anchor: (f64, f64),
    scale: f64,
    screen: bool,
}

fn pack(cells: &[Cell]) -> Result<(RgbaImage, Vec<(u32, u32)>)> {
    let mut order: Vec<_> = (0..cells.len()).collect();
    order.sort_by_key(|&i| Reverse(cells[i].image.height()));
    let mut unique = HashMap::new();
    let mut slots = Vec::new();
    let mut aliases = vec![0; cells.len()];
    for i in order {
        let c = &cells[i];
        let sig = (c.image.dimensions(), c.image.as_raw(), c.screen);
        let slot = unique.entry(sig).or_insert_with(|| {
            let id = slots.len();
            slots.push(&c.image);
            id
        });
        aliases[i] = *slot;
    }
    for width in [1024, 2048, 4096] {
        let (mut x, mut y, mut line) = (0, 0, 0);
        let mut positions = Vec::new();
        for img in &slots {
            let (w, h) = (img.width() + 2, img.height() + 2);
            if w > width {
                break;
            }
            if x + w > width {
                x = 0;
                y += line;
                line = 0;
            }
            positions.push((x + 1, y + 1));
            x += w;
            line = line.max(h);
        }
        if y + line > 4096 || positions.len() != slots.len() {
            continue;
        }
        let mut out = RgbaImage::new(width, y + line);
        for (&image, &(x, y)) in slots.iter().zip(&positions) {
            imageops::replace(&mut out, image, x.into(), y.into());
        }
        return Ok((out, aliases.into_iter().map(|i| positions[i]).collect()));
    }
    bail!("effect atlas exceeds 4096 × 4096")
}

struct Batch<'a> {
    stage: Stage<'a>,
    samples: Vec<(String, u16, f64, bool)>,
}

impl<'a> Batch<'a> {
    fn new(ui: &'a Movie) -> Result<Self> {
        Ok(Self {
            stage: Stage::new(ui, true)?,
            samples: Vec::new(),
        })
    }
    fn add(&mut self, key: &str, len: u16, body: &[u8], screen: bool) -> Result<()> {
        let n = self.stage.add(len, body)?;
        self.play(key, n, len, screen)
    }
    fn play(&mut self, key: &str, n: u16, len: u16, screen: bool) -> Result<()> {
        // Large transparent particles use smaller raster fallbacks. Preserve
        // source registration at every scale, including the broad eclipse.
        let scale = match key {
            "steam" | "quake" | "flare" | "visbulrail" => 0.5,
            "eclipse" => 0.2,
            _ => 1.,
        };
        self.stage.play(n, len, CENTER, scale, &[0])?;
        self.samples
            .extend((1..=len).map(|i| (key.into(), i, scale, screen)));
        Ok(())
    }
    fn render(self, cx: &Context, name: &str) -> Result<Vec<Cell>> {
        let dir = self.stage.finish(cx, name)?;
        let mut out = Vec::new();
        for (i, (mut key, mut index, zoom, screen)) in self.samples.into_iter().enumerate() {
            // Bonus.step skips the clear/reset frames when starting the fade.
            if key == "visualHealBonus" && index >= 20 {
                if index < 22 {
                    continue;
                }
                key.push_str("Fade");
                index -= 21;
            }
            let frame = Crop::read(&dir, (i + 1) as u16, &key)?;
            let (l, t) = frame.origin();
            let anchor = (
                ((CENTER.0 - l) * SCALE).round_ties_even(),
                ((CENTER.1 - t) * SCALE).round_ties_even(),
            );
            out.push(Cell {
                key,
                index,
                image: frame.image,
                anchor,
                scale: 1. / (SCALE * zoom),
                screen,
            });
        }
        Ok(out)
    }
}

fn hazards(art: &Art) -> Result<()> {
    let ui = art.ui;
    let mut batch = Batch::new(ui)?;
    for key in [
        "vistrapspikes",
        "vistrapspikes2",
        "vistrapfspikes",
        "vistrapfspikes2",
        "vismtrap",
        "vistrigcans",
        "vistrigridge",
        "vistriglaser",
        "vistrigplate",
        "visdamgren",
        "visdamshot",
        "visualBonus",
        "visualHealBonus",
    ] {
        let n = ui.symbols[key];
        let sprite = &ui.sprites[&n];
        let mut len = count(ui, n);
        let hold = match key {
            "vistrigcans" => Some(2),
            "vistriglaser" => Some(1),
            _ => None,
        };
        // gotoAndStop holds the outer state while its nested timeline plays.
        if let Some(hold) = hold {
            let mut layers = Vec::new();
            let active: Vec<_> = placements(sprite, false)?
                .into_iter()
                .filter_map(|(id, _)| ui.sprites.get(&id))
                .map(|b| u16(&b[2..]))
                .filter(|&f| f > 1)
                .collect();
            let [nested] = active.as_slice() else {
                bail!("unexpected animated state on {key}")
            };
            let extra = nested - 1;
            let mut frame = 0;
            for (k, b) in tags(sprite, 4)? {
                layers.extend(tag(k, b));
                if k == 1 {
                    frame += 1;
                    if frame == hold {
                        layers.extend(tag(1, &[]).repeat(usize::from(extra)));
                    }
                }
            }
            batch.add(key, len + extra, &layers, false)?;
        } else {
            // Both bonus clips remove their last child before stopping.
            if matches!(key, "visualBonus" | "visualHealBonus") {
                len -= 1;
            }
            batch.stage.include_clip(n)?;
            batch.play(key, n, len, false)?;
        }
    }
    let cells = batch.render(art.cx, "hazards")?;
    let (sheet, positions) = pack(&cells)?;
    let out = art.dest("")?;
    let mut rows = table(
        out.join("hazards.csv"),
        "clip frame x y width height ax ay scale",
    )?;
    for (cell, xy) in cells.iter().zip(positions) {
        rows.serialize((
            &cell.key,
            cell.index,
            xy,
            cell.image.dimensions(),
            cell.anchor.0 as i32,
            cell.anchor.1 as i32,
            cell.scale,
        ))?;
    }
    rows.flush()?;
    Ok(sheet.save(out.join("hazards.png"))?)
}

// Only extract changes in the shoot state. A pre-existing Screen layer
// may move during firing. Exclude movement of the stationary weapon itself.
type Flash = (Option<(f64, f64)>, u16, Vec<u8>);
pub fn flash(sprite: &[u8]) -> Result<Flash> {
    let mut body = Vec::new();
    let mut marker = None;
    let mut started = false;
    let mut active = HashSet::new();
    let mut glows = HashMap::<u16, Vec<u8>>::new();
    let mut frames = 0;
    for (kind, b) in tags(sprite, 4)? {
        match kind {
            43 if started => break,
            43 => started = b.split(|v| *v == 0).next() == Some(b"shoot"),
            26 | 70 => {
                let (layer, _, at) = swf::placement_header(kind, b)?;
                if swf::instance_name(kind, b)? == Some("emit") {
                    let m = swf::transform(&b[at..])?;
                    marker = Some((m.x, m.y));
                } else if !started {
                    if kind == 70 && b[0] & 2 != 0 && b[1] & 2 != 0 && b.last() == Some(&4) {
                        glows.insert(layer, tag(kind, b));
                    }
                } else {
                    if !active.contains(&layer) && b[0] & 1 != 0 {
                        let Some(previous) = glows.get(&layer) else {
                            continue;
                        };
                        body.extend(previous);
                    }
                    active.insert(layer);
                    body.extend(tag(kind, b));
                }
            }
            28 => {
                let depth = u16(b);
                glows.remove(&depth);
                if active.remove(&depth) {
                    body.extend(tag(kind, b));
                }
            }
            1 if started => {
                if active.is_empty() {
                    break;
                }
                frames += 1;
                body.extend(tag(1, &[]));
            }
            _ => {}
        }
    }
    ensure!(started, "missing shoot timeline");
    Ok((marker, frames, body))
}

struct Effects<'a> {
    ui: &'a Movie,
    batch: Batch<'a>,
    rendered: HashMap<String, (u16, u16, bool)>,
}

impl Effects<'_> {
    fn clip(&mut self, key: &str, symbol: &str, length: u16, screen: bool) -> Result<()> {
        let n = self.ui.symbols[symbol];
        let timeline = tags(&self.ui.sprites[&n], 4)?;
        // A mixture of Screen and HardLight cannot use Screen for the whole
        // flattened image. The optional cache byte follows the blend field.
        let modes: HashSet<_> = timeline
            .iter()
            .filter(|(k, b)| *k == 70 && b[1] & 2 != 0)
            .map(|(_, b)| b[b.len() - 1 - usize::from(b[1] & 4 != 0)])
            .collect();
        let screen = screen || modes == HashSet::from([4]);
        let signature = (n, length, screen);
        if let Some(prev) = self.rendered.insert(key.into(), signature) {
            ensure!(prev == signature, "incompatible effect {key}");
            return Ok(());
        }
        let mut body = Vec::new();
        let mut depths = HashSet::new();
        let (mut frame, mut last, mut end) = (0, 0, 0);
        for (k, b) in timeline {
            body.extend(tag(k, b));
            match k {
                26 | 70 => {
                    depths.insert(swf::placement_header(k, b)?.0);
                }
                28 => {
                    depths.remove(&u16(b));
                }
                1 => {
                    frame += 1;
                    if !depths.is_empty() {
                        last = frame;
                        end = body.len();
                    }
                    if frame == length {
                        break;
                    }
                }
                _ => bail!("unknown effect timeline tag {k} on {symbol}"),
            }
        }
        ensure!(frame == length && last > 0, "missing frames for {symbol}");
        self.batch.add(key, last, &body[..end], screen)
    }
}

#[derive(PartialEq, Eq)]
struct Profile {
    visual: String,
    impact: String,
    shell: bool,
    beam: bool,
}

fn profile(ui: &Movie, data: &Node, vis: &Node) -> Result<Profile> {
    let visual = if vis.attr("vbul").is_empty() {
        "visualBullet".into()
    } else {
        format!("visbul{}", vis.attr("vbul"))
    };
    let key = vis
        .get("visexpl")
        .or_else(|| vis.get("flare"))
        .unwrap_or(vis.attr("vbul"));
    let impact = if !key.is_empty() && item(data, "part", key).is_some() {
        key.into()
    } else {
        String::new()
    };
    let mut beam = false;
    if vis.get("spring").unwrap_or("1").parse::<i32>()? >= 2 {
        for (k, b) in tags(&ui.sprites[&ui.symbols[&visual]], 4)? {
            if matches!(k, 26 | 70) && swf::instance_name(k, b)? == Some("laser") {
                beam = true;
                break;
            }
        }
    }
    Ok(Profile {
        visual,
        impact,
        shell: vis.get("shell").is_some(),
        beam,
    })
}

fn weapons(
    art: &Art,
    models: &previews::Appearances,
    fx: &mut Effects,
) -> Result<IndexSet<String>> {
    use crate::stage::{direct_weapons, variants};
    let ui = art.ui;
    let mut profiles = HashMap::new();
    let mut impacts = IndexSet::new();
    let mut rows = table(
        art.cx.out.join("pulse/emit.csv"),
        "symbol x y visual impact shell beam flash",
    )?;
    for node in direct_weapons(art.data) {
        let name = node.attr("id");
        let magic = node.attr("tip") == "5";
        for tier in 0..node.named("char").count() {
            let symbol = if magic {
                node.child("vis")
                    .context("missing spell art")?
                    .get("vweap")
                    .map_or_else(|| format!("vis{name}"), str::to_owned)
            } else {
                let (symbol, fallback) = crate::weapon_model(node, tier, &ui.symbols);
                let known = models
                    .get(name)
                    .with_context(|| format!("no held appearance for {name}"))?;
                if fallback || !known.contains(&symbol) {
                    continue;
                }
                symbol
            };
            let vis = variants(node, "vis", tier);
            let state = profile(ui, art.data, &vis)?;
            let key = match profiles.get(&symbol) {
                Some(old) if old == &state => continue,
                Some(_) => format!("{symbol}#{tier}"),
                None => symbol.clone(),
            };
            let (marker, len, sequence) = flash(&ui.sprites[&ui.symbols[&symbol]])?;
            // WMagic emits at the horn. Other weapons embed a named marker.
            let (x, y) = if magic {
                (0., 0.)
            } else {
                marker.with_context(|| format!("missing emitter on {symbol}"))?
            };
            if len > 0 && key == symbol {
                fx.batch
                    .add(&format!("{symbol}/flash"), len, &sequence, true)?;
            }
            rows.serialize((
                &key,
                x,
                y,
                &state.visual,
                &state.impact,
                u8::from(state.shell),
                u8::from(state.beam),
                u8::from(len > 0),
            ))?;
            let length = if state.visual == "visualBullet" {
                3
            } else if vis.get("bulanim").is_some() || vis.attr("spring") == "3" {
                count(ui, ui.symbols[&state.visual])
            } else {
                1
            };
            fx.clip(&state.visual, &state.visual, length, true)?;
            if !state.impact.is_empty() {
                let part = particle(art.data, &state.impact)?;
                impacts.insert(state.impact.clone());
                if let Some(clip) = part.get("vis").filter(|s| !s.is_empty()) {
                    let len = part
                        .attr("minliv")
                        .parse::<u16>()?
                        .min(count(ui, ui.symbols[clip]));
                    fx.clip(&state.impact, clip, len, part.attr("blend") == "screen")?;
                }
            }
            profiles.insert(key, state);
        }
    }
    fx.clip("visualRainbow", "visualRainbow", 3, true)?;
    rows.serialize(("visualRainbow", 0., 0., "visualRainbow", "", 0, 0, 0))?;
    rows.flush()?;
    Ok(impacts)
}

fn particles(art: &Art, cells: &mut Vec<Cell>) -> Result<()> {
    let movie = Movie::open(art.cx, "sprite1")?;
    let blobs: HashMap<_, _> = movie_tags(&movie.raw)?
        .into_iter()
        .filter(|(k, _)| matches!(k, 35 | 36))
        .map(|(k, b)| (u16(b), (k, b)))
        .collect();
    for key in BITMAPS {
        let part = particle(art.data, key)?;
        let (k, b) = blobs[&movie.symbols[part.attr("blit")]];
        let strip = if k == 35 {
            swf::bitmap(b)?
        } else {
            swf::lossless(b, true)?
        };
        let w = part.attr("blitx").parse::<u32>()?;
        let h = part.attr("blity").parse::<u32>()?;
        ensure!(
            w > 0 && strip.width() % w == 0 && strip.height() == h,
            "uneven {key} strip"
        );
        for i in 0..strip.width() / w {
            let tile = imageops::crop_imm(&strip, i * w, 0, w, h).to_image();
            let [l, t, r, b] = bbox(&tile).context("empty particle")?;
            let image = imageops::crop_imm(&tile, l, t, r - l, b - t).to_image();
            let anchor = (w as f64 / 2. - l as f64, h as f64 / 2. - t as f64);
            cells.push(Cell {
                key: key.into(),
                index: u16::try_from(i + 1)?,
                image,
                anchor,
                scale: 1.,
                screen: part.attr("blend") == "screen",
            });
        }
    }
    Ok(())
}

fn emitters(art: &Art, impacts: &IndexSet<String>) -> Result<()> {
    let fields = "minliv rliv minv rv dy rx ry rdx rdy grav rsc rot alph";
    let mut rows = table(
        art.cx.out.join("pulse/effects.csv"),
        &format!("id random_frame tint cloud {fields}"),
    )?;
    let keys = BITMAPS
        .into_iter()
        .chain(MOVIES)
        .chain(["quake"])
        .chain(impacts.iter().map(String::as_str))
        .collect::<IndexSet<_>>();
    for name in keys {
        let p = particle(art.data, name)?;
        let random = p.get("blit").is_some() && p.get("anim").unwrap_or("0").parse::<i32>()? == 0;
        let timing = fields
            .split_whitespace()
            .map(|key| p.get(key).unwrap_or("0"))
            .collect::<Vec<_>>();
        rows.serialize((
            name,
            u8::from(random),
            p.get("ctrans").is_some(),
            p.attr("maxkol") == "1",
            timing,
        ))?;
    }
    Ok(rows.flush()?)
}

pub(super) fn export(art: &Art, models: &previews::Appearances) -> Result<()> {
    hazards(art)?;
    let ui = art.ui;
    let mut fx = Effects {
        ui,
        batch: Batch::new(ui)?,
        rendered: HashMap::new(),
    };
    let impacts = weapons(art, models, &mut fx)?;
    emitters(art, &impacts)?;
    for key in MOVIES {
        let part = particle(art.data, key)?;
        let count = if part.attr("anim").is_empty() {
            1
        } else {
            part.attr("minliv").parse()?
        };
        fx.clip(key, part.attr("vis"), count, part.attr("blend") == "screen")?;
    }
    let quake = particle(art.data, "quake")?.attr("vis");
    let len = tags(&ui.sprites[&ui.symbols[quake]], 4)?
        .into_iter()
        .take_while(|(k, _)| *k != 28)
        .filter(|(k, _)| *k == 1)
        .count();
    fx.clip("quake", quake, u16::try_from(len)?, true)?;
    let mut cells = fx.batch.render(art.cx, "pulse")?;
    particles(art, &mut cells)?;
    let (sheet, positions) = pack(&cells)?;
    let mut rows = table(
        art.cx.out.join("pulse/frames.csv"),
        "key frame x y width height ax ay scale screen",
    )?;
    for (cell, xy) in cells.iter().zip(positions) {
        rows.serialize((
            &cell.key,
            cell.index,
            xy,
            cell.image.dimensions(),
            cell.anchor,
            cell.scale,
            u8::from(cell.screen),
        ))?;
    }
    rows.flush()?;
    Ok(sheet.save(art.cx.out.join("art/pulse.png"))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shoot_reuses_prepared_glow_without_moving_the_gun() -> Result<()> {
        let glow = tag(70, &[2, 2, 7, 0, 2, 0, 4]);
        let move_glow = tag(26, &[1, 7, 0]);
        let body = [
            tag(26, &[2, 6, 0, 1, 0]),
            glow.clone(),
            tag(1, &[]),
            tag(43, b"shoot\0"),
            tag(26, &[1, 6, 0]),
            move_glow.clone(),
            tag(1, &[]),
            tag(28, &7u16.to_le_bytes()),
            tag(1, &[]),
        ]
        .concat();
        let sprite = stage::clip(1, 3, &body);
        let (_, frames, sequence) = flash(&sprite)?;
        assert_eq!(frames, 1);
        assert!(sequence.starts_with(&[glow, move_glow, tag(1, &[])].concat()));
        Ok(())
    }

    #[test]
    fn atlas_aliases_share_pixels_only_with_the_same_blend_mode() -> Result<()> {
        let cells = [(1., true), (3., true), (1., false)].map(|(x, screen)| Cell {
            key: "spark".into(),
            index: 1,
            image: RgbaImage::from_pixel(2, 2, Rgba([255; 4])),
            anchor: (x, 1.),
            scale: 1.,
            screen,
        });
        let (atlas, slots) = pack(&cells)?;
        assert_eq!(slots[0], slots[1]);
        assert_ne!(slots[0], slots[2]);
        assert_eq!(atlas.get_pixel(slots[0].0 - 1, slots[0].1)[3], 0);
        Ok(())
    }
}
