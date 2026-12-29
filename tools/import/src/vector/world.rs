//! World fixtures, pickup collision hulls, breakage particles and area fields.
use super::*;
use crate::art;
const Z: f64 = 2.;

fn silhouette(img: &RgbaImage) -> Result<Vec<Point>> {
    // Half the peak alpha includes translucent pickups but drops the fringe.
    // Only the two outer texels of each row can touch the convex hull.
    let peak = img.pixels().map(|p| p[3]).max().unwrap_or(0);
    ensure!(peak != 0, "empty pickup");
    let threshold = peak.div_ceil(2);
    let mut corners = Vec::new();
    for (i, row) in img.rows().enumerate() {
        let mut occupied = row
            .enumerate()
            .filter(|(_, p)| p[3] >= threshold)
            .map(|(x, _)| x);
        if let Some(l) = occupied.next() {
            let r = occupied.next_back().unwrap_or(l) + 1;
            let y = img.height() as f64 - i as f64;
            for x in [l as f64, r as f64] {
                corners.extend([[x, y], [x, y - 1.]]);
            }
        }
    }
    Ok(corners)
}

fn area(a: Point, b: Point, c: Point) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}
fn chain(points: impl Iterator<Item = Point>) -> Vec<Point> {
    let mut side = Vec::new();
    for p in points {
        while let [.., a, b] = side.as_slice()
            && area(*a, *b, p) <= f32::EPSILON as f64
        {
            side.pop();
        }
        side.push(p);
    }
    side.pop();
    side
}

fn hull(mut points: Vec<Point>) -> Result<Vec<Point>> {
    points.sort_by_key(|p| p.map(OrderedFloat));
    points.dedup();
    let mut hull = chain(points.iter().copied());
    hull.extend(chain(points.into_iter().rev()));
    ensure!(hull.len() >= 3, "degenerate pickup");
    let mut bounds = EMPTY;
    for &p in &hull {
        expand(&mut bounds, p);
    }
    // Remove the least area per step without moving any supporting plane.
    while hull.len() > 12 {
        let n = hull.len();
        let i = (0..n)
            .filter_map(|i| {
                let (a, b, c) = (hull[(i + n - 1) % n], hull[i], hull[(i + 1) % n]);
                let protected = (0..2).any(|axis| {
                    bounds[2 * axis..2 * axis + 2].contains(&b[axis])
                        && a[axis] != b[axis]
                        && c[axis] != b[axis]
                });
                (!protected).then_some((OrderedFloat(area(a, b, c)), i))
            })
            .min()
            .context("no removable pickup vertex")?
            .1;
        hull.remove(i);
    }
    Ok(hull)
}

type Body = (Vec<Point>, f64, f64);
impl Movie<'_> {
    fn glowing(&mut self, key: &str, mut layers: Vec<Placement>) -> Result<Body> {
        let (mut ops, mut body, mut canvas) = (Vec::new(), Vec::new(), Vec::new());
        for p in &mut layers {
            let light = p.effect == Effect::Blend(4);
            if light && ops.is_empty() {
                p.effect = Effect::Normal;
            }
            ensure!(p.end == 0, "masked glowing pickup {key}");
            let mut vertices = Vec::new();
            match self.group(std::slice::from_ref(p), WHITE) {
                Ok(layer) => {
                    let n = self.pack.node(layer.clone());
                    self.pack.visit(n, ID, &mut |p| vertices.push(p))?;
                    ops.extend(layer);
                }
                Err(e) if !light && bitmap_error(&e) => {
                    let op = self.bitmap(p)?;
                    let (index, m) = op.image()?;
                    let image = self.pack.pixels(index);
                    let h = image.height() as f64;
                    vertices.extend(
                        silhouette(&image)?
                            .into_iter()
                            .map(|[x, y]| apply(m, [x, h - y])),
                    );
                    ops.push(op);
                }
                Err(e) => return Err(e),
            }
            if !light {
                body.extend_from_slice(&vertices);
            }
            canvas.extend(vertices);
        }
        let mut b = EMPTY;
        for &p in &body {
            expand(&mut b, p);
        }
        let [l, r, t, b] = b;
        let (w, h, cx, cy) = (r - l, b - t, (l + r) / 2., (t + b) / 2.);
        let hull = hull(
            body.into_iter()
                .map(|[x, y]| [(x - cx) / w, (cy - y) / h])
                .collect(),
        )?;
        let (mut rx, mut ry) = (0f64, 0f64);
        for [x, y] in canvas {
            rx = rx.max((x - cx).abs());
            ry = ry.max((y - cy).abs());
        }
        let (rx, ry) = ((rx * Z).ceil(), (ry * Z).ceil());
        let node = self.pack.node(ops);
        self.pack.sheet(
            key,
            vec![Op::Child(node, scale(Z, rx - Z * cx, ry - Z * cy))],
            (2 * rx as u32, 2 * ry as u32),
        )?;
        Ok((hull, w, h))
    }
    fn loot(&mut self, cx: &Context, data: &Node) -> Result<()> {
        let shine = self.ui.symbols["lootShine"];
        for i in 0..self.count(shine) {
            let node = self.node(shine, i + 1)?;
            let root = self.pack.place(node, shift(40., 40.));
            self.pack.root(format!("loot-shine/{i:03}"), root)?;
        }
        let names: HashSet<_> = data
            .named("item")
            .chain(data.named("weapon"))
            .map(|n| n.attr("id"))
            .collect();
        let art = cx.out.join("art");
        let paths = files(&art.join("room/loot"))?;
        ensure!(!paths.is_empty(), "missing loot artwork");
        let mut csv = writer(cx.out.join("loot_shapes.csv"), "key x y width height")?;
        for path in paths {
            let name = path
                .file_stem()
                .unwrap()
                .to_str()
                .context("non-UTF8 loot path")?;
            let key = format!("room/loot/{name}");
            let mut body = None;
            if names.contains(name.split('^').next().unwrap()) {
                let (number, frame) = art::loot_frame(self.ui, data, name)?;
                if let Some(shape) = self.ui.single_shape(number, frame)? {
                    self.layer(&art, &key, shape)?;
                } else {
                    let layers = self.layers(number, frame)?;
                    if number == self.ui.symbols["visualItem"]
                        && layers.first().is_some_and(|p| p.effect == Effect::Blend(4))
                    {
                        body = Some(self.glowing(&format!("{key}.png"), layers)?);
                    } else {
                        self.atlas(&art, &key, |s, w, h| {
                            let n = s.grouped(&layers)?;
                            let [l, r, t, b] = s.pack.bounds(n, ID)?;
                            Ok(vec![Op::Child(
                                n,
                                scale(
                                    Z,
                                    (w as f64 - Z * (l + r)) / 2.,
                                    (h as f64 - Z * (t + b)) / 2.,
                                ),
                            )])
                        })?;
                    }
                }
            }
            let (poly, w, h) = if let Some(body) = body {
                body
            } else {
                let img = image::open(&path)?.into_rgba8();
                let (w, h) = (img.width() as f64, img.height() as f64);
                let mut p = hull(silhouette(&img)?)?;
                for v in &mut p {
                    v[0] = v[0] / w - 0.5;
                    v[1] = v[1] / h - 0.5;
                }
                (p, w / Z, h / Z)
            };
            for [x, y] in poly {
                csv.serialize((name, x, y, w, h))?;
            }
        }
        csv.flush()?;
        Ok(())
    }
    fn checkpoint(&mut self, sizes: &IndexMap<String, Row>) -> Result<()> {
        let (lock, at) = self.ui.child(self.ui.symbols["vischeckpoint"], "lock")?;
        ensure!(self.count(lock) == 5, "unexpected checkpoint lock timeline");
        let height = sizes["checkpoint"]["height"].parse::<f64>()?;
        let [l, r, t, b] = self.ui.bounds(lock, false)?;
        let (dx, dy) = (at.x, at.y + height / 2.);
        let side = |a: f64, b: f64| 2. * Z * (a.abs().max(b.abs()).ceil() + 1.);
        let (w, h) = (side(l + dx, r + dx), side(t + dy, b + dy));
        let mut cells = Vec::new();
        for i in 0..5 {
            let op = if i == 2 {
                let image = self.ui.image(lock, i + 1)?;
                Op::Image(self.pack.image(image), scale(1. / Z, l, t))
            } else {
                let layer = self.one(lock, i + 1)?;
                self.bitmap(&layer)?
            };
            cells.push(Op::Child(
                self.pack.node(vec![op]),
                scale(Z, (i as f64 + 0.5) * w + dx * Z, h / 2. + dy * Z),
            ));
        }
        self.pack
            .sheet("room/checkpoint_lock", cells, (5 * w as u32, h as u32))?;
        Ok(())
    }
    fn props(&mut self, cx: &Context, sizes: &IndexMap<String, Row>) -> Result<()> {
        let art = cx.out.join("art");
        for path in files(&art.join("room"))? {
            let stem = path
                .file_stem()
                .unwrap()
                .to_str()
                .context("non-UTF8 prop path")?;
            let Some((name, state)) = stem.rsplit_once('-') else {
                continue;
            };
            if !matches!(state, "closed" | "open" | "die" | "active") {
                continue;
            }
            let Some(size) = sizes.get(name) else {
                continue;
            };
            let id = self.ui.symbols[&format!("vis{name}")];
            let labels = self.labels(id)?;
            let frame = labels
                .get(state)
                .or_else(|| labels.get("close"))
                .copied()
                .unwrap_or(1);
            self.atlas(&art, &format!("room/{stem}"), |s, w, h| {
                let n = s.node(id, frame)?;
                let y = (h as f64 + Z * size["height"].parse::<f64>()?) / 2.;
                if s.pack.ops(n).is_empty() {
                    return Ok(vec![]);
                }
                Ok(vec![Op::Child(n, scale(Z, w as f64 / 2., y))])
            })?;
        }
        Ok(())
    }
    pub(super) fn world(&mut self, cx: &Context, data: &Node) -> Result<()> {
        self.loot(cx, data)?;
        let art = cx.out.join("art");
        let sizes = table(art.join("room/sizes.csv"))?;
        self.checkpoint(&sizes)?;
        let texture = swf::Movie::open(cx, "texture1")?;
        let mut props = Movie::new(&texture)?;
        std::mem::swap(&mut self.pack, &mut props.pack);
        props.props(cx, &sizes)?;
        std::mem::swap(&mut self.pack, &mut props.pack);
        for key in table(cx.out.join("scene/fixtures.csv"))?.keys() {
            if key.starts_with("turret") {
                continue;
            }
            let id = if key == "training_armor" {
                "training"
            } else {
                key
            };
            let unit = data.named("unit").find(|n| n.attr("id") == id);
            let symbol = match key.as_str() {
                "training" => "visualTrain".to_owned(),
                "training_armor" => "visualTrainArmor".to_owned(),
                _ => unit
                    .and_then(|n| n.child("vis"))
                    .and_then(|v| v.get("vclass"))
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("vis{key}")),
            };
            let physics = if let Some(unit) = unit {
                unit.child("phis").context("unit physics")?
            } else {
                data.def("weapon", key)?
            };
            let h = physics.attr("sY").parse::<f64>()?;
            let number = self.ui.symbols[&symbol];
            let [l, r, t, b] = self.ui.bounds(number, false)?;
            let (x, y) = (
                ((-l).max(r) * Z).ceil(),
                ((-t - h / 2.).max(b + h / 2.) * Z).ceil(),
            );
            let origin = |i: u16| scale(Z, x + i as f64 * 2. * x, y + Z * h / 2.);
            self.register(
                format!("room/{key}-closed"),
                number,
                if unit.is_none() { 2 } else { 1 },
                origin(0),
                (2 * x as u32, 2 * y as u32),
            )?;
            if unit.is_none() {
                let n = self.count(number);
                let ops = (0..n)
                    .map(|i| Ok(Op::Child(self.node(number, 1 + (i + 1) % n)?, origin(i))))
                    .collect::<Result<_>>()?;
                self.pack.sheet(
                    format!("room/{key}-open"),
                    ops,
                    (2 * x as u32 * n as u32, 2 * y as u32),
                )?;
            }
        }
        let debris = [
            "metal", "kusok", "schep", "kusokB", "steklo", "kusokD", "kusoch", "schepoch",
            "kusochB",
        ];
        self.atlas(&art, "room/debris", |s, w, h| {
            let atlas = image::open(art.join("room/debris.png"))?.into_rgba8();
            let size = w / 5;
            ensure!(
                size * 5 == w && size * debris.len() as u32 == h,
                "invalid debris sheet"
            );
            let mut cells = Vec::new();
            for (row, name) in debris.into_iter().enumerate() {
                let id = s.ui.symbols[data.def("part", name)?.attr("vis")];
                for i in 0..5 {
                    let (x, y) = (i * size, row as u32 * size);
                    let pivot = |n: u32| n as f64 + size as f64 / 2.;
                    cells.push(match s.node(id, i as u16 + 1) {
                        Ok(node) => Op::Child(node, shift(pivot(x), pivot(y))),
                        Err(e) if e.is::<Raster>() => {
                            let img =
                                image::imageops::crop_imm(&atlas, x, y, size, size).to_image();
                            Op::Image(s.pack.image(img), shift(x as f64, y as f64))
                        }
                        Err(e) => return Err(e),
                    });
                }
            }
            Ok(cells)
        })?;
        Ok(())
    }
    pub(super) fn fields(&mut self, cx: &Context, data: &Node) -> Result<()> {
        let spark = data.def("part", "purple_spark")?;
        for (key, clip, w, h, x, y) in [
            ("portal", "visPort", 126, 126, 13., 113.),
            ("necr", "visNecr", 126, 126, 13., 113.),
            ("purple_spark", spark.attr("vis"), 22, 31, 11., 15.5),
        ] {
            let id = self.ui.symbols[clip];
            let [l, r, t, b] = self.ui.bounds(id, false)?;
            ensure!(
                -x <= l && r <= w as f64 - x && -y <= t && b <= h as f64 - y,
                "geometry outside {clip}"
            );
            self.register(
                format!("area/{key}"),
                id,
                1,
                scale(2., 2. * x, 2. * y),
                (2 * w, 2 * h),
            )?;
        }
        for (key, name) in [("lift", "vislift"), ("jump", "visjmp")] {
            let layer = self.one(self.ui.symbols[name], 1)?;
            ensure!(
                layer.blur == Some((0., 10., 3))
                    && self.ui.bounds(layer.number, false)? == [-50., 50., -50., 50.],
                "unexpected lift field"
            );
            // Y-only blur of a horizontal gradient is constant across each band.
            let mut alpha = vec![0.; 130];
            alpha[15..115].fill(1.);
            for _ in 0..3 {
                let mut padded = vec![0.; 140];
                padded[5..135].copy_from_slice(&alpha);
                alpha = padded
                    .windows(11)
                    .map(|s| (s.iter().sum::<f64>() - (s[0] + s[10]) / 2.) / 10.)
                    .collect();
            }
            let mut y = 0;
            let mut bands = Vec::new();
            for rows in alpha.chunk_by(|a, b| a == b) {
                let h = rows.len() as f64;
                let n = self.draw(layer.number, 1, 0, fade(rows[0] * layer.color.0[3]))?;
                bands.push(Op::Child(
                    n,
                    [3., 0., 0., h / 100., 150., y as f64 + h / 2.],
                ));
                y += rows.len() as u32;
            }
            self.pack.sheet(format!("area/{key}"), bands, (300, y))?;
        }
        let part = data.def("part", "lift")?;
        let sprite = swf::Movie::open(cx, "sprite1")?;
        let id = sprite.symbols[part.attr("blit")];
        let (_, bytes) = swf::movie_tags(&sprite.raw)?
            .into_iter()
            .find(|(k, b)| *k == 36 && swf::u16(b) == id)
            .context("lift bitmap")?;
        let im = swf::lossless(bytes, true)?;
        let size = (part.attr("blitx").parse()?, part.attr("blity").parse()?);
        ensure!(im.dimensions() == size, "invalid lift spark size");
        let index = self.pack.image(im);
        self.pack
            .sheet("area/lift_spark", vec![Op::Image(index, ID)], size)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pickup_uses_relative_half_alpha_and_texel_edges() {
        let img = RgbaImage::from_fn(4, 1, |x, _| {
            image::Rgba([0, 0, 0, [14, 15, 30, 14][x as usize]])
        });
        assert_eq!(
            hull(silhouette(&img).unwrap()).unwrap(),
            [[1., 0.], [3., 0.], [3., 1.], [1., 1.]]
        );
    }
}
