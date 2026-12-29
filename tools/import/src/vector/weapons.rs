//! Held poses, cyclic melee attachments and firearm tracks. Keep emitter masks
//! registered to the same origin as the body, even when the body disappears.
use super::*;
use crate::art::{self, pixels};
const Z: u32 = 3;

fn inserts(pack: &Pack, node: Id, m: Matrix, cells: &mut Vec<(Id, f64, f64)>) -> Result<()> {
    for op in pack.ops(node) {
        match *op {
            Op::Child(n, at) => inserts(pack, n, compose(m, at), cells)?,
            Op::Image(i, at) => {
                let tr = compose(m, at);
                ensure!(tr[..4] == ID[..4], "scaled gun blur");
                cells.push((i, tr[4], tr[5]));
            }
            _ => bail!("unexpected gun blur layer"),
        }
    }
    Ok(())
}
fn blur(pack: &mut Pack, root: Id, (x, y, passes): (f64, f64, u8)) -> Result<Id> {
    // Composite the moving inserts before filtering. The weapon outline and
    // muzzle remain sharp, and transparent pixels cannot introduce dark rims.
    let mut cells = Vec::new();
    inserts(pack, root, ID, &mut cells)?;
    let z = Z as f64;
    let radius = |n: f64| ((n * z - 1.) / 2.).max(0.);
    let padding = |r: f64| (r * passes as f64).ceil() + 1.;
    let (rx, ry) = (radius(x), radius(y));
    let (px, py) = (padding(rx), padding(ry));
    let mut bounds = EMPTY;
    for &(i, x, y) in &cells {
        let (w, h, _) = pack.images[i];
        expand(&mut bounds, [x, y]);
        expand(&mut bounds, [x + w as f64, y + h as f64]);
    }
    let [l, r, t, b] = bounds;
    let (l, t) = (l - px / z, t - py / z);
    let mut group = RgbaImage::new(
        (((r - l) * z).ceil() + px) as u32,
        (((b - t) * z).ceil() + py) as u32,
    );
    for (i, x, y) in cells {
        let img = pack.pixels(i);
        let resized = pixels::linear(&img, img.width() * Z, img.height() * Z);
        pixels::composite(
            &mut group,
            &resized,
            ((x - l) * z).round_ties_even() as i64,
            ((y - t) * z).round_ties_even() as i64,
        );
    }
    group.pixels_mut().for_each(pixels::premultiply);
    for _ in 0..passes {
        group = pixels::box_blur(&group, rx, ry);
    }
    group.pixels_mut().for_each(pixels::straight);
    let index = pack.image(group);
    Ok(pack.node(vec![Op::Image(index, scale(1. / z, l, t))]))
}
#[derive(Default)]
struct Guns {
    cache: HashMap<timeline::Key, Id>,
    images: HashMap<timeline::Key, Id>,
    filtered: HashMap<(Id, OrderedFloat<f64>, OrderedFloat<f64>, u8), Id>,
}
impl Guns {
    fn shape(&mut self, m: &mut Movie, id: u16, color: Color) -> Result<Id> {
        let mut ops = Vec::new();
        for (path, brush, width) in shape::decode(m.record(id)?, 0, true)? {
            match brush {
                shape::Brush::Paint(p) => ops.push(Op::Draw(
                    m.pack.path(path),
                    m.pack.paint(p.tinted(color)),
                    width,
                )),
                shape::Brush::Bitmap(n, matrix) => {
                    let key = timeline::key(n, 1, 0, color);
                    let i = if let Some(&i) = self.images.get(&key) {
                        i
                    } else {
                        let (k, b) = m.record(n)?;
                        let mut img = if k == 35 {
                            swf::bitmap(b)?
                        } else {
                            swf::lossless(b, true)?
                        };
                        if color != WHITE {
                            for p in img.pixels_mut() {
                                p.0 = shape::colorize(p.0.map(f64::from), color);
                            }
                        }
                        let i = m.pack.image(img);
                        self.images.insert(key, i);
                        i
                    };
                    let (w, h, _) = m.pack.images[i];
                    let twips = |p: Point| p.map(|x| (x * 20.).round_ties_even() as i32);
                    let mut corners = HashSet::new();
                    for x in [0., w as f64] {
                        for y in [0., h as f64] {
                            corners.insert(twips(apply(matrix, [x, y])));
                        }
                    }
                    let vertices: HashSet<_> = path
                        .iter()
                        .filter_map(|p| match *p {
                            Segment::Move(p) | Segment::Line(p) => Some(twips(p)),
                            _ => None,
                        })
                        .collect();
                    ensure!(
                        path.len() == 6 && vertices == corners,
                        "gun image {n} needs clipping"
                    );
                    ops.push(Op::Image(i, matrix));
                }
            }
        }
        Ok(m.pack.node(ops))
    }
    fn body(
        &mut self,
        m: &mut Movie,
        layers: &[Placement],
        clock: u16,
        color: Color,
    ) -> Result<Id> {
        let mut ops = Vec::new();
        for p in layers {
            ensure!(
                p.end == 0
                    && matches!(p.effect, Effect::Normal | Effect::Filter | Effect::Blend(4)),
                "unsupported gun layer"
            );
            let frame =
                1 + (clock as i32 - p.ratio as i32).rem_euclid(m.count(p.number) as i32) as u16;
            let shade = tint(color, p.color);
            let key = timeline::key(p.number, frame, p.ratio, shade);
            let mut n = if let Some(&n) = self.cache.get(&key) {
                n
            } else {
                let n = if m.ui.sprites.contains_key(&p.number) {
                    let sub = m.layers(p.number, frame)?;
                    self.body(m, &sub, frame - 1, shade)?
                } else {
                    match m.draw(p.number, frame, p.ratio, shade) {
                        Err(e) if bitmap_error(&e) => self.shape(m, p.number, shade)?,
                        other => other?,
                    }
                };
                self.cache.insert(key, n);
                n
            };
            if m.pack.ops(n).is_empty() {
                continue;
            }
            if let Some((x, y, count)) = p.blur
                && count != 0
                && (x != 0. || y != 0.)
            {
                let key = (n, OrderedFloat(x), OrderedFloat(y), count);
                if let Some(&id) = self.filtered.get(&key) {
                    n = id
                } else {
                    n = blur(&mut m.pack, n, (x, y, count))?;
                    self.filtered.insert(key, n);
                }
            }
            ops.push(p.simple(n));
        }
        Ok(m.pack.node(ops))
    }
    fn gun(&mut self, m: &mut Movie, symbol: &str) -> Result<()> {
        let number = m.ui.symbols[symbol];
        let labels = m.labels(number)?;
        let mut names = HashMap::new();
        for (tag, b) in swf::tags(m.record(number)?.1, 4)? {
            if matches!(tag, 26 | 70)
                && let Some(name) = swf::instance_name(tag, b)?
            {
                names.insert(name, swf::placement_header(tag, b)?.0);
            }
        }
        let idle = m.layers(number, 1)?;
        let reload = labels["reload"];
        let last = m.layers(number, reload - 1)?;
        let mut pose = |m: &mut Movie, f| -> Result<Id> {
            let mut layers = m.layers(number, f)?;
            layers.retain(|p| {
                names.get("emit") != Some(&p.depth)
                    && !(f >= reload
                        && p.effect == Effect::Blend(4)
                        && last.contains(p)
                        && !idle.contains(p))
            });
            self.body(m, &layers, f - 1, WHITE)
        };
        let first = pose(m, 1)?;
        let mut tracks = Vec::new();
        let mut ranges = vec![("reload", reload..=m.count(number))];
        if let Some(&ready) = labels.get("ready") {
            ranges.push(("prep", 1..=ready));
            let duration = m
                .layers(number, ready)?
                .iter()
                .try_fold(1, |n, p| period(n, m.count(p.number)))?;
            if duration > 1 {
                ranges.push(("ready", ready..=ready + duration - 1));
            }
        }
        // This clip stops after firing instead of returning to its first pose.
        if symbol == "vissawgun" {
            ranges.push(("spent", 4..=4));
        }
        for (name, frames) in ranges {
            let poses = frames.map(|f| pose(m, f)).collect::<Result<Vec<_>>>()?;
            if poses.iter().any(|&i| !m.pack.ops(i).is_empty()) && poses.iter().any(|&i| i != first)
            {
                tracks.push((name, poses));
            }
        }
        if tracks.is_empty() {
            return Ok(());
        }
        if let Some(depth) = names.get("kor") {
            let mask = idle
                .iter()
                .find(|p| p.depth == *depth)
                .context("missing idle mask")?;
            tracks.push((
                "mask",
                vec![self.body(m, std::slice::from_ref(mask), 0, WHITE)?],
            ));
        }
        let (x, y) = m.pack.extent(
            tracks
                .iter()
                .flat_map(|t| t.1.iter().copied())
                .filter(|&id| !m.pack.ops(id).is_empty()),
        )?;
        let at = scale(Z as f64, (x * Z) as f64, (y * Z) as f64);
        for (track, nodes) in tracks {
            for (index, id) in nodes.into_iter().enumerate() {
                let key = format!("held/gun/{symbol}/{track}/{:04}", index + 1);
                m.pack
                    .sheet(key, vec![Op::Child(id, at)], (2 * x * Z, 2 * y * Z))?;
            }
        }
        Ok(())
    }
}

impl Movie<'_> {
    fn moving(&mut self, layers: &[Placement], clock: u16) -> Result<Id> {
        let mut ops = Vec::new();
        for p in layers {
            ensure!(
                p.end == 0
                    && matches!(p.effect, Effect::Normal | Effect::Filter | Effect::Blend(4)),
                "invalid melee layer"
            );
            let n = if self.ui.sprites.contains_key(&p.number) {
                let parts = self.layers(p.number, 1 + clock % self.count(p.number))?;
                self.moving(&parts, clock)?
            } else {
                match self.child(p, 1) {
                    Err(e) if bitmap_error(&e) => {
                        ops.push(self.bitmap(p)?);
                        continue;
                    }
                    other => other?,
                }
            };
            ops.push(p.simple(n));
        }
        Ok(self.pack.node(ops))
    }
    fn powered(&mut self, id: u16, symbol: &str) -> Result<()> {
        let [l, r, t, b] = self.ui.bounds(id, false)?;
        let side = |a: f64, b: f64| (a.abs().max(b.abs()) + 1.).ceil() as u32 * Z;
        let (x, y) = (side(l, r), side(t, b));
        let at = scale(Z as f64, x as f64, y as f64);
        let size = (2 * x, 2 * y);
        let key = format!("held/action/{symbol}");
        if let Some((depth, _)) = art::kor_layer(self.ui, id)? {
            let mask = self
                .layers(id, 1)?
                .into_iter()
                .find(|p| p.depth == depth)
                .context("missing action mask")?;
            let n = self.moving(&[mask], 0)?;
            self.pack
                .sheet(format!("{key}/mask"), vec![Op::Child(n, at)], size)?;
        }
        for pose in 2..=3 {
            let layers = self.layers(id, pose)?;
            let duration = layers
                .iter()
                .try_fold(1, |n, p| period(n, self.count(p.number)))?;
            for i in 0..duration {
                let n = self.moving(&layers, i)?;
                self.pack.sheet(
                    format!("{key}/{pose}/{}", i + 1),
                    vec![Op::Child(n, at)],
                    size,
                )?;
            }
        }
        Ok(())
    }
    pub(super) fn weapons(&mut self, art: &Path, data: &Node) -> Result<()> {
        let mut powered = HashSet::new();
        for weapon in data.named("weapon").filter(|n| n.attr("tip") == "1") {
            let lasm = weapon
                .child("vis")
                .and_then(|v| v.get("lasm"))
                .unwrap_or("0")
                .parse::<i32>()?;
            if lasm != 0 {
                for i in 0..weapon.named("char").count() {
                    powered.insert(crate::weapon_model(weapon, i, &self.ui.symbols).0);
                }
            }
        }
        let mut masks: HashSet<String> = rows(art.join("held/masks.csv"))?
            .into_iter()
            .map(|r| r["path"].clone())
            .collect();
        let mut firearms = Vec::new();
        for row in rows(art.join("held/index.csv"))? {
            let symbol = &row["symbol"];
            let number = self.ui.symbols[symbol];
            let path = &row["path"];
            let unit = |k: &str| -> Result<f64> {
                Ok((row[k].parse::<f64>()? * Z as f64).round_ties_even())
            };
            let size = (unit("width")? as u32, unit("height")? as u32);
            let at = scale(Z as f64, unit("anchor_x")?, unit("anchor_y")?);
            let layers = self.layers(number, row["frame"].parse()?)?;
            let canvas = |s: &mut Self, name: &str, layers: &[Placement]| -> Result<()> {
                s.atlas(
                    art,
                    &format!("held/{}", name.trim_end_matches(".png")),
                    |s, w, h| {
                        ensure!((w, h) == size, "stale held canvas {name}");
                        Ok(vec![Op::Child(s.grouped(layers)?, at)])
                    },
                )?;
                Ok(())
            };
            canvas(self, path, &layers)?;
            if masks.remove(path) {
                let (depth, _) = art::kor_layer(self.ui, number)?.context("missing held mask")?;
                let mask = layers
                    .iter()
                    .find(|p| p.depth == depth)
                    .context("missing mask layer")?;
                canvas(self, &format!("mask/{path}"), std::slice::from_ref(mask))?;
            }
            let n = self.count(number);
            if row["pose"] == "toss" && n > 1 {
                self.centered(&format!("held/flight/{symbol}"), number, 1..=n, Z)?;
            } else if powered.contains(symbol) {
                self.powered(number, symbol)?;
            } else if row["pose"] == "follow" {
                firearms.push(symbol.clone());
            }
        }
        ensure!(masks.is_empty(), "unknown held masks {masks:?}");
        let mut guns = Guns::default();
        for symbol in firearms {
            guns.gun(self, &symbol)
                .with_context(|| format!("gun {symbol}"))?;
        }
        Ok(())
    }
}
