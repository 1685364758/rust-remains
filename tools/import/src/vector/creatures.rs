//! Scripted creatures and shared particle sheets.
use super::*;
use crate::{art, creature, stage::SPECIES};

/// A cropped cell on a mixed vector and bitmap sheet. The three source
/// tables use different column names for the same placement data.
#[derive(serde::Deserialize)]
struct Cell {
    #[serde(default)]
    id: String,
    #[serde(alias = "key")]
    clip: String,
    frame: u16,
    x: u32,
    y: u32,
    #[serde(alias = "w")]
    width: u32,
    #[serde(alias = "h")]
    height: u32,
    #[serde(alias = "anchor_x")]
    ax: f64,
    #[serde(alias = "anchor_y")]
    ay: f64,
    scale: f64,
}

impl Movie<'_> {
    fn portrait_node(&mut self, id: u16, color: Color) -> Result<Id> {
        match self.draw(id, 1, 0, color) {
            Err(e) if e.is::<Raster>() && self.ui.sprites.contains_key(&id) => {}
            result => return result,
        }
        let mut parts = Vec::new();
        for layer in self.layers(id, 1)? {
            ensure!(layer.end == 0, "masked portrait {id}");
            parts.push(
                match self.portrait_node(layer.number, tint(color, layer.color)) {
                    Err(e) if bitmap_error(&e) => self.bitmap(&layer)?,
                    other => layer.simple(other?),
                },
            );
        }
        Ok(self.pack.node(parts))
    }
    fn bestiary(&mut self, art: &Path, data: &Node) -> Result<()> {
        let mut csv = writer(
            art.join("creatures/bestiary.csv"),
            "id path x y width height",
        )?;
        for unit in data.named("unit").filter(|n| n.attr("cat") == "3") {
            let name = unit.attr("id");
            let vis = unit.child("vis").context("missing bestiary icon")?;
            if vis.get("blit").is_some() {
                let sheet = if name == "bossencl" {
                    "bossencl1"
                } else {
                    name
                };
                let w = vis.attr("sprX").parse::<u32>()?;
                let h = vis.get("sprY").unwrap_or(vis.attr("sprX")).parse::<u32>()?;
                let x = w * vis.get("icoX").unwrap_or("0").parse::<u32>()?;
                let y = h * vis.get("icoY").unwrap_or("0").parse::<u32>()?;
                let path = format!("creatures/{sheet}");
                let size = image::image_dimensions(art.join(format!("{path}.png")))?;
                ensure!(
                    x + w <= size.0 && y + h <= size.1,
                    "missing portrait {name}"
                );
                csv.serialize((name, path, x, y, w, h))?;
            } else {
                let path = format!("bestiary/{name}");
                let node = self.portrait_node(self.ui.symbols[vis.attr("vclass")], WHITE)?;
                let [l, r, t, b] = self.pack.bounds(node, ID)?;
                let (w, h) = (
                    (r.ceil() - l.floor() + 2.) as u32,
                    (b.ceil() - t.floor() + 2.) as u32,
                );
                self.pack.sheet(
                    &path,
                    vec![Op::Child(node, shift(1. - l.floor(), 1. - t.floor()))],
                    (w, h),
                )?;
                csv.serialize((name, path, 0, 0, w, h))?;
            }
        }
        Ok(csv.flush()?)
    }
    fn lightning(&mut self) -> Result<()> {
        let clip = self.ui.symbols["ThunderHeadMoln"];
        let mut frames = Vec::new();
        let (mut x, mut y) = (0f64, 0f64);
        for i in 1..=self.count(clip) {
            let mut parts = Vec::new();
            for layer in self.layers(clip, i)? {
                let (j, m) = self.bitmap(&layer)?.image()?;
                ensure!(m[..4] == ID[..4], "rotated bolt");
                let (w, h, _) = self.pack.images[j];
                x = x.max(-m[4]).max(m[4] + w as f64);
                y = y.max(-m[5]).max(m[5] + h as f64);
                parts.push((j, m));
            }
            frames.push(parts);
        }
        for (i, parts) in frames.into_iter().enumerate() {
            let ops = parts
                .into_iter()
                .map(|(j, m)| Op::Image(j, compose(shift(x, y), m)))
                .collect();
            self.pack.sheet(
                format!("creatures/thunder_bolt/{i}"),
                ops,
                ((2. * x) as u32, (2. * y) as u32),
            )?;
        }
        let body = self.one(self.ui.symbols["visualStolp"], 1)?;
        for (state, name) in [(1, "live"), (2, "spent")] {
            let light = self
                .layers(body.number, state)?
                .into_iter()
                .find(|p| p.effect == Effect::Blend(4))
                .context("reactor light")?;
            let center = compose(shift(82., 442.), light.matrix);
            for i in 1..=self.count(light.number) {
                let mut ops = Vec::new();
                for p in self.layers(light.number, i)? {
                    ops.push(Op::Child(self.child(&p, 1)?, compose(center, p.matrix)));
                }
                let node = self.pack.node(ops);
                self.pack.root(format!("reactor/{name}/{i:03}"), node)?;
            }
        }
        Ok(())
    }
    fn captive(&mut self, art: &Path) -> Result<()> {
        let body = self.one(self.ui.symbols["visualCaptive"], 1)?;
        let initial = self.layers(body.number, 1)?;
        let [rear, pony, ..] = initial.as_slice() else {
            bail!("missing captive layers")
        };
        let mut glow = None;
        let mut filters = Vec::new();
        for (k, b) in swf::tags(self.record(body.number)?.1, 4)? {
            if k == 70 && b[1] & 1 != 0 {
                ensure!(swf::u16(&b[2..]) == 4, "unexpected captive glow");
                let raw = b.last_chunk::<17>().context("missing captive glow")?;
                ensure!(raw[..2] == [1, 2], "expected captive glow");
                let mut s = Stream::new(raw, 2);
                let color = s.color(true)?;
                let radius = (timeline::fixed(&mut s)? + timeline::fixed(&mut s)?) / 2.;
                glow = Some(Glow(color, radius, s.word()? as f64 / 256.));
            }
            if k == 1 {
                filters.push(glow);
            }
        }
        let labels = self.labels(body.number)?;
        ensure!(
            labels["open"] == 2 && labels["opened"] as usize == filters.len(),
            "captive opening timeline"
        );
        let Glow(rgba, blur, peak) = glow.context("missing captive glow")?;
        let mut uses = IndexMap::<_, Vec<_>>::new();
        let mut resting = HashSet::new();
        let mut register = |id, at: Matrix, usage| {
            uses.entry((id, at.map(OrderedFloat)))
                .or_default()
                .push(usage)
        };
        for i in 1..=self.count(rear.number) {
            let n = self.node(rear.number, i)?;
            register(
                n,
                compose(body.matrix, rear.matrix),
                ("rear", 0, i, String::from("1"), String::from("0")),
            );
        }
        for variant in 1..=12 {
            let layers = self.layers(pony.number, variant)?;
            let mut eyes = layers
                .iter()
                .filter(|p| self.ui.sprites.contains_key(&p.number));
            let eye = eyes.next().context("missing captive eye")?;
            ensure!(eyes.next().is_none(), "multiple eye timelines");
            let mut poses = Vec::new();
            for tick in 1..=self.count(eye.number) {
                let mut ops = Vec::new();
                for p in &layers {
                    ops.push(Op::Child(
                        self.child(p, if p == eye { tick } else { 1 })?,
                        p.matrix,
                    ));
                }
                poses.push(self.pack.node(ops));
            }
            resting.insert(poses[0]);
            let mut end = 0;
            for group in poses.chunk_by(|a, b| a == b) {
                end += group.len() as u16;
                register(
                    group[0],
                    compose(body.matrix, pony.matrix),
                    ("pony", variant, end, "1".into(), "0".into()),
                );
            }
        }
        for (i, fx) in filters.into_iter().enumerate() {
            let f = i as u16 + 1;
            let parts = self.layers(body.number, f)?;
            let [_, resident, front @ ..] = parts.as_slice() else {
                bail!("missing cage door")
            };
            let node = self.grouped(front)?;
            let opacity = format!("{:?}", resident.color.0[3]);
            let amount = fx.map_or_else(|| "0".into(), |g| format!("{:?}", g.2 / peak));
            register(node, body.matrix, ("door", 0, f, opacity, amount));
        }
        let mut rects = Vec::new();
        for &(n, m) in uses.keys() {
            let [l, r, t, b] = self.pack.bounds(n, m.map(|x| x.0))?;
            let pad = if resting.contains(&n) { blur / 2. } else { 0. };
            rects.push(poses::crop([l - pad, r + pad, t - pad, b + pad], 2.));
        }
        poses::shelves(&mut rects)?;
        let (mut width, mut height) = (0, 0);
        let mut cells = Vec::new();
        let mut rows = Vec::new();
        for (((n, m), usage), rect) in uses.into_iter().zip(rects) {
            let m = m.map(|x| x.0);
            let [x, y, w, h, ax, ay] = rect;
            cells.push(Op::Child(
                n,
                compose(scale(2., (x + ax) as f64, (y + ay) as f64), m),
            ));
            width = width.max(x + w + 1);
            height = height.max(y + h + 1);
            let (kind, variant, ..) = usage[0];
            if kind == "pony" && resting.contains(&n) {
                let local = compose(scale(2., ax as f64, ay as f64), m);
                let root = self.pack.sheet(
                    format!("creatures/captive-glow-{variant}"),
                    vec![Op::Child(n, local)],
                    (w as u32, h as u32),
                )?;
                self.pack.glows.insert(root, Glow(rgba, blur * 2., peak));
            }
            rows.extend(usage.into_iter().map(|u| (u, rect)));
        }
        self.pack
            .sheet("creatures/captive", cells, (width as u32, height as u32))?;
        rows.sort();
        let mut csv = writer(
            art.join("creatures/captive.csv"),
            "kind variant end alpha glow x y w h ax ay scale",
        )?;
        for row in rows {
            csv.serialize((row, 0.5))?;
        }
        Ok(csv.flush()?)
    }
    fn turret(&mut self, key: &str, ops: Vec<Op>, extent: Option<(u32, u32)>) -> Result<()> {
        let n = self.pack.node(ops);
        let (x, y) = match extent {
            Some(s) => s,
            None => self.pack.extent([n])?,
        };
        let m = scale(2., (x * 2) as f64, (y * 2) as f64);
        self.pack.sheet(
            format!("creatures/turrets/{key}"),
            vec![Op::Child(n, m)],
            (x * 4, y * 4),
        )?;
        Ok(())
    }
    fn turrets(&mut self, data: &Node) -> Result<()> {
        let variants = creature::turret_profiles(data);
        let mut arm = 0;
        for i in 0..6 {
            let key = format!("turret{i}");
            let vis = data.def("unit", &key)?.child("vis").context("turret vis")?;
            let selector = self.one(self.ui.symbols[vis.attr("vclass")], 1)?;
            arm = self.ui.child(selector.number, "puha")?.0;
            if i == 0 {
                for f in 2..=self.count(selector.number) {
                    let parts = self.layers(selector.number, f)?;
                    let mask = parts
                        .iter()
                        .find(|p| p.end != 0)
                        .context("missing turret mask")?;
                    let node = self.node(mask.number, 1)?;
                    let clip = self.pack.place(node, compose(selector.matrix, mask.matrix));
                    let extent = self.pack.extent([clip])?;
                    for &v in &variants {
                        let head = self.one(arm, v)?;
                        let mut layers = parts.clone();
                        for p in &mut layers {
                            if p.number == arm {
                                p.number = head.number;
                                p.matrix = compose(p.matrix, head.matrix);
                            }
                        }
                        let n = self.grouped(&layers)?;
                        self.turret(
                            &format!("fold{v}/{f}"),
                            vec![Op::Child(n, selector.matrix)],
                            Some(extent),
                        )?;
                    }
                }
            }
            let mut base = Vec::new();
            let mut cover = Vec::new();
            let mut rear = true;
            let mut light = None;
            let layers = self.ui.children(selector.number)?;
            let poses = self.layers(selector.number, 1)?;
            ensure!(layers.len() == poses.len(), "turret parts changed");
            for ((name, _, _), mut p) in layers.into_iter().zip(poses) {
                if name.as_deref() == Some("puha") {
                    rear = false;
                    continue;
                }
                p.matrix = compose(selector.matrix, p.matrix);
                if name.as_deref() == Some("light") {
                    light = Some((p.number, p.matrix));
                } else if p.effect == Effect::Blend(14) {
                    // Split HardLight at the RGB midpoint for the two supported passes.
                    for (suffix, bias) in [("multiply", 0.), ("screen", -255.)] {
                        let color = ([2., 2., 2., 1.], [bias, bias, bias, 0.]);
                        let n = self.draw(p.number, 1, p.ratio, tint(color, p.color))?;
                        self.turret(
                            &format!("{key}/{suffix}"),
                            vec![Op::Child(n, p.matrix)],
                            None,
                        )?;
                    }
                } else {
                    let ops = if rear { &mut base } else { &mut cover };
                    ops.push(p.simple(self.child(&p, 1)?));
                }
            }
            self.turret(&key, base, None)?;
            let (id, m) = light.context("missing turret light")?;
            for state in 0..5 {
                let mut ops = cover.clone();
                if state > 0 {
                    ops.push(Op::Child(self.node(id, state + 1)?, m));
                }
                if !ops.is_empty() {
                    self.turret(&format!("{key}/{state}"), ops, None)?;
                }
            }
        }
        for v in variants {
            let pose = self.one(arm, v)?;
            for i in 1..=self.count(pose.number) {
                let node = self.node(pose.number, i)?;
                self.turret(
                    &format!("head{v}/{i}"),
                    vec![Op::Child(node, pose.matrix)],
                    None,
                )?;
            }
        }
        Ok(())
    }
    fn summons(&mut self) -> Result<()> {
        let moon = self.one(self.ui.symbols["visualMoon"], 1)?;
        self.centered("spells/moon", moon.number, 1..=2, 2)?;
        let laser = self.ui.symbols["visowllaser"];
        ensure!(
            self.layers(laser, 1)?.is_empty() && self.count(laser) == 5,
            "unexpected owl muzzle timeline"
        );
        let mut nodes = Vec::new();
        for i in 2..=5 {
            let layers = self.layers(laser, i)?;
            nodes.push(self.frame_node(&layers, i)?);
        }
        let (x, y) = self.pack.extent(nodes.iter().copied())?;
        let ops = nodes
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                Op::Child(
                    n,
                    scale(2., (x * 2) as f64, ((2 + 4 * i as u32) * y) as f64),
                )
            })
            .collect();
        self.pack.sheet("spells/owllaser", ops, (4 * x, 16 * y))?;
        let tile = self.one(self.ui.symbols["tileGwall"], 1)?;
        let op = self.bitmap(&tile)?;
        let (index, matrix) = op.image()?;
        let (w, h, _) = self.pack.images[index];
        self.pack.sheet("spells/gwall", vec![op], (w, h))?;
        for (name, symbol, height, pivot) in [
            ("mwall", "vismwall", 150, 60.),
            ("gwall", "visualGwall", 40, 0.),
        ] {
            let id = self.ui.symbols[symbol];
            let mut glows = Vec::new();
            let mut radius = 0f64;
            for (tag, b) in swf::tags(self.record(id)?.1, 4)? {
                if tag == 70 && b[1] & 1 != 0 {
                    let tail = (b[1] & 6).count_ones() as usize;
                    let glow = timeline::glow(
                        b[..b.len() - tail]
                            .last_chunk::<17>()
                            .context("missing wall filter")?,
                        None,
                    )?;
                    radius = radius.max(glow.1);
                    glows.push(glow);
                }
            }
            ensure!(
                glows.len() == self.count(id) as usize,
                "incomplete {symbol}"
            );
            let pad = 1 + (radius / 2.).ceil() as u32;
            let (width, height) = ((40 + 2 * pad) * 2, (height + 2 * pad) * 2);
            let origin = scale(2., width as f64 / 2., height as f64 / 2. + pivot * 2.);
            if name == "gwall" {
                glows.pop();
            }
            for (i, Glow(c, r, strength)) in glows.into_iter().enumerate() {
                let p = self.one(id, i as u16 + 1)?;
                let at = compose(origin, p.matrix);
                let op = if name == "gwall" {
                    let mut img = self.pack.pixels(index);
                    for v in img.pixels_mut() {
                        v[3] = (v[3] as f64 * p.color.0[3]).round_ties_even() as u8;
                    }
                    Op::Image(self.pack.image(img), compose(at, matrix))
                } else {
                    Op::Child(self.child(&p, 1)?, at)
                };
                let node = self.pack.independent(vec![op]);
                self.pack
                    .canvas(format!("spells/{name}/{}", i + 1), node, (width, height))?;
                if r != 0. && strength != 0. {
                    self.pack.glows.insert(node, Glow(c, r * 2., strength));
                }
            }
        }
        Ok(())
    }
    fn frame_node(&mut self, layers: &[Placement], frame: u16) -> Result<Id> {
        // A single multiply or screen layer on clear pixels contributes only
        // its source color. World blending belongs to the particle emitter.
        if let [p] = layers
            && p.end == 0
            && matches!(p.effect, Effect::Blend(3 | 4))
        {
            let child = self.child(p, 1 + (frame - 1) % self.count(p.number))?;
            return Ok(self.pack.place(child, p.matrix));
        }
        self.grouped(layers)
    }
    fn hazard(&mut self, row: &Cell) -> Result<Id> {
        let mut name = row.clip.as_str();
        let mut frame = row.frame;
        if name == "visualHealBonusFade" {
            name = "visualHealBonus";
            frame += 21;
        }
        let root = self.ui.symbols[name];
        let state = match name {
            "vistrigcans" => 2,
            "vistriglaser" => 1,
            _ => return self.node(root, frame),
        };
        if frame < state {
            return self.node(root, frame);
        }
        let layers = self.layers(root, state)?;
        let p = layers
            .iter()
            .find(|p| self.count(p.number) > 1)
            .context("no animated hazard")?;
        let duration = self.count(p.number);
        if frame >= state + duration {
            return self.node(root, frame - duration + 1);
        }
        let mut ops = Vec::new();
        for layer in &layers {
            let n = if layer != p {
                self.child(layer, 1)?
            } else {
                let mut children = Vec::new();
                for c in self.layers(layer.number, frame - state + 1)? {
                    let tick = (frame - state) % self.count(c.number) + 1;
                    children.push(c.simple(self.child(&c, tick)?));
                }
                self.pack.node(children)
            };
            ops.push(Op::Child(n, layer.matrix));
        }
        Ok(self.pack.node(ops))
    }
    fn mixed<'a>(
        &mut self,
        art: &Path,
        key: &str,
        samples: impl IntoIterator<Item = &'a Cell>,
        mut resolve: impl FnMut(&mut Self, &Cell) -> Result<Id>,
    ) -> Result<()> {
        self.atlas(art, key, |s, w, h| {
            let mut atlas = None;
            let mut seen = HashSet::new();
            let mut ops = Vec::new();
            for row in samples {
                let Cell {
                    x,
                    y,
                    width,
                    height,
                    ax,
                    ay,
                    scale: unit,
                    ..
                } = *row;
                ensure!(
                    x <= w && y <= h && width <= w - x && height <= h - y && unit > 0.,
                    "{key} cell outside canvas"
                );
                if !seen.insert((x, y)) {
                    continue;
                }
                let at = shift(x as f64, y as f64);
                let n = match resolve(s, row) {
                    Err(e) if e.is::<Raster>() => {
                        if atlas.is_none() {
                            atlas = Some(image::open(art.join(format!("{key}.png")))?.into_rgba8());
                        }
                        let im =
                            image::imageops::crop_imm(atlas.as_ref().unwrap(), x, y, width, height)
                                .to_image();
                        ops.push(Op::Image(s.pack.image(im), at));
                        continue;
                    }
                    other => other?,
                };
                let clip = s.pack.rect(width as f64, height as f64, 0.);
                let z = 1. / unit;
                ops.extend([
                    Op::Clip(clip, at),
                    Op::Child(n, scale(z, x as f64 + ax, y as f64 + ay)),
                    Op::Pop,
                ]);
            }
            Ok(ops)
        })?;
        Ok(())
    }
    fn actions(&mut self, cx: &Context, art: &Path, parts: &BTreeMap<String, Node>) -> Result<()> {
        let player = self.ui.symbols["visualPlayer"];
        for (key, child, n) in [
            ("fetter", "fetter", 1),
            ("inhibitor", "inh", 30),
            ("shield", "shit", 20),
        ] {
            self.centered(
                &format!("spells/{key}"),
                self.ui.child(player, child)?.0,
                1..=n,
                2,
            )?;
        }
        self.centered("spells/blast", self.ui.symbols["visualBlast"], 1..=7, 1)?;
        self.centered(
            "spells/crystal",
            self.ui.child(player, "cryst")?.0,
            [1, 2, 3, 4, 5, 10, 11, 12, 13],
            2,
        )?;
        let mut flashes = HashMap::new();
        self.mixed(
            art,
            "pulse",
            &read_rows::<Cell>(cx.out.join("pulse/frames.csv"))?,
            |s, row| {
                let key = &row.clip;
                let frame = row.frame;
                if let Some(symbol) = key.strip_suffix("/flash") {
                    if !flashes.contains_key(symbol) {
                        let (_, count, tags) = art::flash(&s.ui.sprites[&s.ui.symbols[symbol]])?;
                        let mut data = vec![0, 0];
                        data.extend(count.to_le_bytes());
                        data.extend(tags);
                        data.extend([0, 0]);
                        flashes.insert(symbol.to_owned(), timeline::timeline(&data)?);
                    }
                    return s.frame_node(&flashes[symbol][frame as usize - 1], frame);
                }
                let id = if let Some(&n) = s.ui.symbols.get(key) {
                    n
                } else {
                    let part = &parts[key];
                    if part.get("blit").is_some() {
                        return Err(Raster::Bitmap.into());
                    }
                    creature::symbol(s.ui, part)?
                };
                let layers = s.layers(id, frame)?;
                s.frame_node(&layers, 1)
            },
        )?;
        self.mixed(
            art,
            "hazards",
            &read_rows::<Cell>(art.join("hazards.csv"))?,
            Self::hazard,
        )?;
        let swing = self.ui.symbols["visVzz"];
        ensure!(self.count(swing) == 2, "unexpected swing timeline");
        let [_, _, w, h, ax, ay] = poses::crop(self.ui.bounds(swing, false)?, 3.);
        let m = scale(3., ax as f64, ay as f64);
        let p = self.one(swing, 1)?;
        let op = self.bitmap(&p)?;
        let node = self.pack.node(vec![op]);
        let size = (w as u32, h as u32);
        self.pack
            .sheet("held/swing", vec![Op::Child(node, m)], size)?;
        self.register("held/swing_empowered", swing, 2, m, size)?;
        let mut csv = writer(art.join("held/swing.csv"), "id x y w h")?;
        csv.serialize(("swing", [-ax, -ay, w, h].map(|n| n as f64 / 3.)))?;
        Ok(csv.flush()?)
    }
    fn particles(&mut self, art: &Path, parts: &BTreeMap<String, Node>) -> Result<()> {
        for &name in creature::BURSTS {
            let part = &parts[name];
            ensure!(
                part.attr("anim") == "1"
                    && part
                        .attrs
                        .keys()
                        .all(|k| matches!(k.as_str(), "id" | "vis" | "minliv" | "anim" | "imp")),
                "unsupported burst motion {name}"
            );
            let id = creature::symbol(self.ui, part)?;
            for i in 1..=part.attr("minliv").parse()? {
                let n = self.node(id, i)?;
                self.pack.root(format!("creatures/{name}/{i:03}"), n)?;
            }
        }
        let mut seen = HashSet::new();
        for row in rows(art.join("creatures/secretions.csv"))? {
            let name = &row["symbol"];
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            let id = self.ui.symbols[name];
            self.atlas(art, &format!("creatures/{name}"), |s, _, _| {
                let z = 1. / row["scale"].parse::<f64>()?;
                let (x, y, w) = (
                    row["ax"].parse::<f64>()?,
                    row["ay"].parse()?,
                    row["width"].parse::<f64>()?,
                );
                (0..row["frames"].parse()?)
                    .map(|i| Ok(Op::Child(s.node(id, i + 1)?, scale(z, x + i as f64 * w, y))))
                    .collect()
            })?;
        }
        for row in rows(art.join("creatures/effects.csv"))? {
            let key = &row["id"];
            let part = &parts[key];
            if part.get("blit").is_some()
                || key == "visencl"
                || crate::stage::COMMANDER_GEAR
                    .iter()
                    .any(|id| key.strip_prefix("vis") == Some(*id))
            {
                continue;
            }
            let id = creature::symbol(self.ui, part)?;
            self.atlas(art, &format!("creatures/{key}"), |s, w, h| {
                let cols = row["columns"].parse::<u32>()?;
                let (cw, ch) = (row["w"].parse::<u32>()?, row["h"].parse::<u32>()?);
                let count = row["count"].parse::<u32>()?;
                ensure!(
                    cols * cw == w && count.div_ceil(cols) * ch == h,
                    "mismatched particle sheet {key}"
                );
                let z = 1. / row["scale"].parse::<f64>()?;
                let (x, y) = (row["ax"].parse::<f64>()?, row["ay"].parse::<f64>()?);
                let mut ops = Vec::new();
                for i in 0..count {
                    let layers = s.layers(id, i as u16 + 1)?;
                    if layers.is_empty() {
                        continue;
                    }
                    let m = scale(z, (i % cols * cw) as f64 + x, (i / cols * ch) as f64 + y);
                    ops.push(Op::Child(s.frame_node(&layers, 1)?, m));
                }
                Ok(ops)
            })?;
        }
        self.atlas(art, "hud/sign", |s, w, h| {
            let part = &parts["sign1"];
            let id = creature::symbol(s.ui, part)?;
            let slots = table(art.join("hud/sign.csv"))?;
            let slot = &slots["sign"];
            let unit = |k: &str| -> Result<f64> { Ok(slot[k].parse::<f64>()? * 2.) };
            let (x, y, cw, ch) = (unit("x")?, unit("y")?, unit("width")?, unit("height")?);
            let cols = (w as f64 / cw) as u16;
            let count = part.attr("minliv").parse::<u16>()?;
            ensure!(
                cols as f64 * cw == w as f64 && cols as f64 * h as f64 == count as f64 * ch,
                "mismatched tutorial sign"
            );
            let mut ops = Vec::new();
            for i in 0..count {
                let n = s.node(id, i + 1)?;
                if !s.pack.ops(n).is_empty() {
                    ops.push(Op::Child(
                        n,
                        scale(2., (i % cols) as f64 * cw - x, (i / cols) as f64 * ch - y),
                    ));
                }
            }
            Ok(ops)
        })?;
        Ok(())
    }
    pub(super) fn creatures(&mut self, cx: &Context, art: &Path, data: &Node) -> Result<()> {
        self.bestiary(art, data).context("bestiary")?;
        self.lightning().context("lightning")?;
        let parts = creature::parts(data, self.ui)?;
        self.actions(cx, art, &parts).context("action sheets")?;
        self.turrets(data).context("turrets")?;
        self.summons().context("summons")?;
        self.pose_sheet(data, "ebloat")?;
        self.captive(art).context("captive")?;
        for &name in SPECIES {
            if name != "ebloat" {
                self.pose_sheet(data, name)
                    .with_context(|| format!("creature {name}"))?;
            }
        }
        let frames = read_rows::<Cell>(art.join("creatures/frames.csv"))?;
        for &name in ["bloodwing", "bloodwing2", "sentinel"]
            .iter()
            .chain(crate::stage::COMMANDERS)
        {
            let symbol = match name.strip_prefix("bossencl") {
                Some(n) => format!("visualEnclBoss{n}"),
                None => creature::body(name, data.def("unit", name)?),
            };
            let poses: HashMap<_, _> = creature::flight_states(self.ui, &symbol)?
                .into_iter()
                .map(|(k, n, m)| (k, (n, m)))
                .collect();
            let samples = frames.iter().filter(|r| r.id == name && r.clip != "death");
            self.mixed(art, &format!("creatures/{name}"), samples, |s, row| {
                let (id, m) = poses[&row.clip];
                let mut layers = s.layers(id, row.frame)?;
                // Keep the moving wing joints instead of baking motion blur into a bitmap.
                for p in &mut layers {
                    if p.blur.is_some() && matches!(p.name.as_str(), "lwing" | "rwing") {
                        p.effect = Effect::Normal;
                    }
                }
                let body = s.grouped(&layers)?;
                let node = s.pack.place(body, m);
                s.pack
                    .root(format!("motion/{name}/{}/{}", row.x, row.y), node)?;
                Ok(node)
            })?;
        }
        self.particles(art, &parts).context("particles")
    }
}
