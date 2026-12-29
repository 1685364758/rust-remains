//! Author-space controls, status tracks and inventory previews.
use super::*;
use crate::art;
use timeline::glow;
const Z: u32 = 3;
const HEADER: &str = "id x y width height";
fn round(x: f64) -> u32 {
    x.round_ties_even() as u32
}

fn named_filter(ui: &swf::Movie, id: u16, name: &str) -> Result<Option<Glow>> {
    for (tag, b) in swf::tags(&ui.sprites[&id], 4)? {
        if matches!(tag, 26 | 70) && swf::instance_name(tag, b)? == Some(name) {
            if name == "pers" {
                ensure!(
                    swf::placement_header(tag, b)?.1 == Some(ui.symbols["visBodyStay"]),
                    "unexpected portrait"
                );
            }
            if tag == 26 || b[1] & 1 == 0 {
                return Ok(None);
            }
            let raw = b.last_chunk::<17>().context("truncated glow")?;
            return Ok(Some(glow(
                raw,
                Some(if name == "pon" { 0x23 } else { 0x21 }),
            )?));
        }
    }
    bail!("missing {name} in {id}")
}
impl Movie<'_> {
    fn portrait(&mut self, key: &str, page: u16, m: swf::Matrix) -> Result<()> {
        let pose = if matches!(key, "dialNew" | "dialVid") {
            "portrait/customize"
        } else {
            "portrait"
        };
        let id = self.pack.place(self.pack.roots[pose], m.array());
        self.pack.root(format!("portrait/{key}"), id)?;
        if let Some(Glow(c, r, s)) = named_filter(self.ui, page, "pers")? {
            ensure!(m.sx == m.sy, "nonuniform portrait");
            self.pack.glows.insert(id, Glow(c, r * m.sy, s));
        }
        Ok(())
    }
    pub(super) fn interface(&mut self, art: &Path) -> Result<()> {
        let pip = art::pip::describe(self.ui)?;
        for (key, l) in pip.layers.iter().chain(&pip.skills) {
            if !art::pip::raster_icon(key) {
                self.layer(art, &format!("pip/{key}"), l.shape)?;
            }
        }
        let shape = pip.layers["tab"].shape;
        for (i, &clip) in pip.signs.iter().enumerate() {
            self.atlas(art, &format!("pip/tab_sign{}", i + 1), |s, w, h| {
                let n = s.count(clip);
                (0..n)
                    .map(|i| {
                        let p = s.one(clip, i + 1)?;
                        let node = s.draw(shape, 1, 0, p.color)?;
                        Ok(Op::Child(
                            node,
                            fit(
                                s.ui.shapes[&shape],
                                w as f64,
                                h as f64 / n as f64,
                                0.,
                                i as f64 * h as f64 / n as f64,
                            ),
                        ))
                    })
                    .collect()
            })?;
        }
        for (name, l) in art::sats(self.ui)?.0 {
            if !matches!(name.as_str(), "satsOd" | "satsOd2" | "satsMask") {
                self.layer(art, &format!("sats/{name}"), l.shape)?;
            }
        }
        let page = self.ui.symbols["visPipInv"];
        let (_, mut m) = self.ui.child(page, "pers")?;
        m.x += 165.;
        m.y += 72.;
        self.portrait("pip", page, m)?;
        let gui = self.ui.symbols["visualGUI"];
        self.status(art, gui)?;
        self.vitals(art, gui)?;
        self.maps(art)
    }

    fn visibility(&mut self, art: &Path, gui: u16) -> Result<()> {
        let (clip, _) = self.ui.child(gui, "visibility")?;
        let cross = self.one(clip, 40)?;
        ensure!(
            self.count(clip) == 90
                && cross.effect == Effect::Normal
                && cross.end == 0
                && self.count(cross.number) == 30
                && self.layers(cross.number, 30)?.is_empty(),
            "unexpected visibility timeline"
        );
        for frame in 41..=90 {
            ensure!(self.one(clip, frame)? == cross, "moving detection cross");
        }
        let brackets = (1..40)
            .map(|f| self.node(clip, f))
            .collect::<Result<Vec<_>>>()?;
        let pulse = (1..30)
            .map(|f| {
                let n = self.child(&cross, f)?;
                Ok(self.pack.place(n, cross.matrix))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut csv = writer(art.join("hud/visibility.csv"), HEADER)?;
        let mut ops = Vec::new();
        let (mut width, mut top) = (0, 0);
        for (name, frames) in [("visibility", brackets), ("detected", pulse)] {
            let (x, y) = self.pack.extent(frames.iter().copied())?;
            csv.serialize((name, -(x as i32), -(y as i32), 2 * x, 2 * y))?;
            let (w, h) = (2 * x * Z, 2 * y * Z);
            if width == 0 {
                width = w * (frames.len() as f64 * h as f64 / w as f64).sqrt().ceil() as u32;
            }
            let columns = width / w;
            let mut slots = IndexSet::new();
            for (i, n) in frames.into_iter().enumerate() {
                let (index, new) = slots.insert_full(n);
                let (left, row) = (index as u32 % columns * w, top + index as u32 / columns * h);
                if new {
                    ops.push(Op::Child(
                        n,
                        scale(Z as f64, (left + x * Z) as f64, (row + y * Z) as f64),
                    ));
                }
                csv.serialize((format!("{name}/{}", i + 1), left, row, w, h))?;
            }
            top += (slots.len() as u32).div_ceil(columns) * h;
        }
        csv.flush()?;
        self.pack.sheet("hud/visibility", ops, (width, top))?;
        Ok(())
    }
    fn condition(&mut self, art: &Path, gui: u16) -> Result<()> {
        let (status, outer) = self.ui.child(gui, "status")?;
        let (pon, inner) = self.ui.child(status, "pon")?;
        let origin = compose(outer.array(), inner.array());
        let Glow(c, r, s) = named_filter(self.ui, status, "pon")?.context("status glow")?;
        // The independent body tracks need a gutter large enough for the blur.
        let blur = r * origin[3].abs();
        let pad = (blur / 2.).ceil() + 1.;
        let mut csv = writer(art.join("hud/status.csv"), HEADER)?;
        let mut cells = Vec::new();
        for (name, id, at) in self.ui.children(pon)? {
            let key = format!("status/{}", name.as_deref().unwrap_or("tail"));
            let n = if name.is_some() { self.count(id) } else { 1 };
            let m = compose(origin, at.array());
            let mut visible: IndexMap<Id, Vec<String>> = IndexMap::new();
            let mut hidden = Vec::new();
            let mut bounds = EMPTY;
            for i in 1..=n {
                let node = self.node(id, i)?;
                let tag = format!("{key}/{i}");
                if self.pack.ops(node).is_empty() {
                    hidden.push(tag);
                    continue;
                }
                self.pack.visit(node, m, &mut |p| expand(&mut bounds, p))?;
                visible.entry(node).or_default().push(tag);
            }
            let [l, r, t, b] = bounds;
            let (x, y) = (l.floor() - pad, t.floor() - pad);
            let (w, h) = ((r.ceil() + pad - x) as u32, (b.ceil() + pad - y) as u32);
            csv.serialize((key, x as i32, y as i32, w, h))?;
            let z = Z as f64;
            for (node, ids) in visible {
                cells.push((
                    w * Z,
                    h * Z,
                    node,
                    compose(scale(z, -x * z, -y * z), m),
                    ids,
                ));
            }
            for tag in hidden {
                csv.serialize((tag, 0, 0, 0, 0))?;
            }
        }
        let area = cells.iter().map(|c| c.0 * c.1).sum::<u32>();
        let width = cells
            .iter()
            .map(|c| c.0)
            .max()
            .context("missing status icons")?
            .max((area as f64).sqrt().ceil() as u32);
        cells.sort_by_key(|c| std::cmp::Reverse(c.1));
        let (mut x, mut y, mut bottom) = (0, 0, 0);
        let mut ops = Vec::new();
        for (w, h, node, m, ids) in cells {
            if x + w > width {
                x = 0;
                y = bottom;
            }
            for key in ids {
                csv.serialize((key, x, y, w, h))?;
            }
            ops.push(Op::Child(node, compose(shift(x as f64, y as f64), m)));
            x += w;
            bottom = bottom.max(y + h);
        }
        csv.flush()?;
        let root = self.pack.sheet("hud/status", ops, (width, bottom))?;
        self.pack.glows.insert(root, Glow(c, blur * Z as f64, s));
        Ok(())
    }
    fn status(&mut self, art: &Path, gui: u16) -> Result<()> {
        let layout = table(art.join("hud/layout.csv"))?;
        let mut layers = art::status_layers(self.ui)?;
        for (key, l) in &layers {
            if !key.ends_with("_frame") && key != "hp" {
                self.layer(art, &format!("hud/{key}"), l.shape)?;
            }
        }
        let xp = layers.shift_remove("xp_frame").context("XP divider")?;
        let (w, h) = (round(xp.width), round(xp.height));
        let m = fit(self.ui.shapes[&xp.shape], w as f64, h as f64, 0.5, 0.5);
        self.register("hud/xp_frame", xp.shape, 1, m, (w + 1, h + 1))?;
        self.atlas(art, "hud/frame", |s, _, _| {
            let mut ops = vec![];
            for (key, l) in &layers {
                if !key.ends_with("_frame") {
                    continue;
                }
                let edge = |n: f64| (n * 2.).round_ties_even();
                let (x, y) = (edge(l.left), edge(l.top));
                let (w, h) = (edge(l.left + l.width) - x, edge(l.top + l.height) - y);
                ops.push(Op::Child(
                    s.node(l.shape, 1)?,
                    fit(s.ui.shapes[&l.shape], w, h, x, y),
                ));
            }
            Ok(ops)
        })?;
        self.visibility(art, gui)?;
        self.condition(art, gui)?;
        let z = Z as f64;
        self.atlas(art, "hud/hp", |s, w, _| {
            let (bar, _) = s.ui.child(gui, "hpBar")?;
            let (hp, _) = s.ui.child(bar, "hp")?;
            let mut slots = HashSet::new();
            let mut ops = Vec::new();
            for (i, (shape, _)) in swf::placements(&s.ui.sprites[&hp], false)?
                .into_iter()
                .enumerate()
            {
                let slot = &layout[&format!("hp/{}", i + 1)];
                let y = slot["y"].parse::<i32>()?;
                if !slots.insert(y) {
                    continue;
                }
                let paths = s.paths(shape, 0)?;
                let Some((_, shape::Brush::Paint(Paint::Linear(m, stops)), 0.)) = paths.first()
                else {
                    bail!("missing HP gradient")
                };
                ensure!(m[0] == 0., "HP gradient not vertical");
                let path = s.pack.rect(w as f64, slot["height"].parse()?, 1.);
                let [l, _, t, _] = s.ui.shapes[&shape];
                let paint = s.pack.paint(Paint::Linear(
                    compose(scale(z, -l * z, -t * z), *m),
                    stops.clone(),
                ));
                let node = s.pack.node(vec![Op::Draw(path, paint, 0.)]);
                ops.push(Op::Child(node, shift(0., y as f64)));
            }
            Ok(ops)
        })?;
        self.atlas(art, "hud/effects", |s, _, _| {
            let (clip, _) = s.ui.child(gui, "eff0")?;
            let (icon, pos) = s.ui.child(clip, "vis")?;
            let frames = art::depth_frames(&s.ui.sprites[&icon], None)?;
            let mut icons = Vec::new();
            let (mut l, mut t) = (f64::INFINITY, f64::INFINITY);
            for (key, i) in s.labels(icon)? {
                let (n, at) = frames[i as usize - 1].context("empty effect icon")?;
                let layer = art::shape_layer(s.ui, n, &[pos, at])?;
                l = l.min(layer.left.floor());
                t = t.min(layer.top.floor());
                icons.push((key, layer));
            }
            let mut slots = HashSet::new();
            let mut ops = Vec::new();
            for (key, layer) in icons {
                let slot = &layout[&format!("effects/{key}")];
                let (x, y) = (slot["x"].parse::<i32>()?, slot["y"].parse::<i32>()?);
                if !slots.insert((x, y)) {
                    continue;
                }
                let [left, _, top, _] = s.ui.shapes[&layer.shape];
                let x = x as f64 + ((layer.left - l) * z).round_ties_even() - left * z;
                let y = y as f64 + ((layer.top - t) * z).round_ties_even() - top * z;
                ops.push(Op::Child(s.node(layer.shape, 1)?, scale(z, x, y)));
            }
            Ok(ops)
        })?;
        Ok(())
    }
    fn vitals(&mut self, art: &Path, gui: u16) -> Result<()> {
        let (boss, at) = self.ui.child(gui, "hpbarboss")?;
        let unit = self.ui.symbols["hpBar"];
        let mut csv = writer(art.join("hud/vitals.csv"), HEADER)?;
        for (key, source, child, y, count) in [
            ("boss_hp", boss, "bar", at.y, 1),
            ("boss_frame", boss, "", at.y, 1),
            ("unit_hp", unit, "bar", 0., 20),
            ("unit_field", unit, "armor", 0., 20),
            ("unit_star", unit, "goldstar", 0., 1),
        ] {
            let (clip, at) = self.ui.child(source, child)?;
            let [l, r, t, b] = self.ui.bounds(clip, true)?;
            let (w, h) = (r - l, b - t);
            csv.serialize((key, at.x + l, y + at.y + t, w, h))?;
            let mut ops = Vec::new();
            for i in 0..count {
                let n = if child == "goldstar" {
                    let p = self.one(clip, 1)?;
                    let op = self.bitmap(&p)?;
                    self.pack.node(vec![op])
                } else {
                    self.node(clip, i + 1)?
                };
                ops.push(Op::Child(n, shift(-l, i as f64 * h - t)));
            }
            self.pack.sheet(
                format!("hud/{key}"),
                ops,
                (round(w), round(h * count as f64)),
            )?;
        }
        let (pet, origin) = self.ui.child(gui, "hpPet")?;
        for (key, name) in [("pet_icon", "ico"), ("pet_hp", "hp"), ("pet_frame", "")] {
            let (clip, m) = self.ui.child(pet, name)?;
            let l = art::shape_layer(self.ui, clip, &[origin, m])?;
            csv.serialize((key, l.left, l.top, l.width, l.height))?;
            let size = (round(l.width * Z as f64), round(l.height * Z as f64));
            self.register(
                format!("hud/{key}"),
                l.shape,
                1,
                fit(
                    self.ui.shapes[&l.shape],
                    size.0 as f64,
                    size.1 as f64,
                    0.,
                    0.,
                ),
                size,
            )?;
        }
        let (text, m) = self.ui.child(pet, "txt")?;
        let field = art::field(self.ui, text, origin.x + m.x, origin.y + m.y)?;
        ensure!(
            (field.size, field.color, field.align) == (12., 0x00ff99, "left"),
            "unexpected pet timer style"
        );
        csv.serialize(("pet_timer", field.x, field.y, field.width, field.height))?;
        Ok(csv.flush()?)
    }
    pub(super) fn indicators(&mut self, art: &Path, data: &Node) -> Result<()> {
        self.centered("paint/can", self.ui.symbols["visualpaint"], [1], 2)?;
        for name in ["paintbrush", "paintaero"] {
            let node = self.draw(
                self.ui.symbols[name],
                1,
                0,
                ([0., 0., 0., 1.], [255., 255., 255., 0.]),
            )?;
            let (x, y) = self.pack.extent([node])?;
            self.pack.sheet(
                format!("paint/{name}"),
                vec![Op::Child(node, scale(2., (2 * x) as f64, (2 * y) as f64))],
                (4 * x, 4 * y),
            )?;
        }
        let gui = self.ui.symbols["visualGUI"];
        let (arrow, _) = self.ui.child(gui, "tharrow")?;
        let (port, _) = self.ui.child(gui, "portCel")?;
        let gain = (1. - 0.08) / (1. - 0.20);
        let mut color = fade(gain);
        color.1[3] = 255. * (1. - gain);
        let post = self.draw(self.ui.symbols["signPost"], 1, 0, color)?;
        let sx = 5. / 5.1;
        let pivot = 27. - 12.5 + 15.2 * sx;
        self.pack.sheet(
            "hud/signpost/1",
            vec![Op::Child(post, [sx, 0., 0., 1., pivot, 11.])],
            (54, 22),
        )?;
        let part = data.def("part", "throw")?;
        let duration = part.attr("minliv").parse()?;
        ensure!(
            self.count(port) == 3
                && self.count(arrow) == 2
                && duration == 5
                && part.attr("anim") == "1",
            "unexpected indicator timeline"
        );
        let marker = self.centered("hud/port", port, 1..=3, Z)?;
        let aim = self.centered("hud/throw_arrow", arrow, 1..=2, Z)?;
        let burst = self.centered(
            "fx/throw",
            self.ui.symbols[part.attr("vis")],
            1..=duration,
            2,
        )?;
        let mut csv = writer(art.join("hud/throw.csv"), HEADER)?;
        for row in [("throw_arrow", aim), ("throw", burst), ("port", marker)] {
            csv.serialize(row)?;
        }
        Ok(csv.flush()?)
    }
    fn button(&mut self, id: u16, over: bool) -> Result<Id> {
        let (_, data) = self.record(id)?;
        let mut s = Stream::new(data, 5);
        let mut layers = Vec::new();
        loop {
            let flags = s.byte()?;
            if flags == 0 {
                break;
            }
            let (shape, depth) = (s.word()?, s.word()?);
            let (m, color) = (s.matrix(false)?, s.cx()?);
            if flags & (if over { 2 } else { 1 }) != 0 {
                layers.push((depth, Op::Child(self.draw(shape, 1, 0, color)?, m)));
            }
        }
        layers.sort_by_key(|p| p.0);
        Ok(self.pack.node(layers.into_iter().map(|p| p.1).collect()))
    }
    fn map_strip(&mut self, key: &str, id: u16, count: u16, size: u32) -> Result<()> {
        let mut ops = Vec::new();
        for i in 0..count {
            let n = if key == "player" {
                let mut layers = self.layers(id, i + 1)?;
                for p in &mut layers {
                    if p.effect == Effect::Blend(10) {
                        p.effect = Effect::Normal;
                    }
                }
                self.grouped(&layers)?
            } else {
                self.node(id, i + 1)?
            };
            ops.push(Op::Child(
                n,
                shift(
                    (f64::from(i % 2) + 0.5) * size as f64,
                    (f64::from(i / 2) + 0.5) * size as f64,
                ),
            ));
        }
        self.pack.sheet(
            format!("pip/map_{key}"),
            ops,
            (size * 2, size * u32::from(count / 2)),
        )?;
        Ok(())
    }
    fn map_icon(&mut self, key: &str, node: Id, w: u32) -> Result<()> {
        let pivot = w as f64 / 2.;
        self.pack.sheet(
            format!("pip/map_{key}"),
            vec![Op::Child(node, shift(pivot, pivot))],
            (w, w),
        )?;
        Ok(())
    }
    fn maps(&mut self, art: &Path) -> Result<()> {
        let ui = self.ui;
        let (world, local) = (ui.symbols["visPipWMap"], ui.symbols["visPipMap"]);
        let mut csv = writer(art.join("pip/maps.csv"), HEADER)?;
        let bg = self
            .layers(world, 1)?
            .into_iter()
            .next()
            .context("map background")?;
        let op = self.bitmap(&bg)?;
        let (w, h, _) = self.pack.images[op.image()?.0];
        self.pack.sheet("pip/map_world", vec![op], (w, h))?;
        csv.serialize(("map_world", 182, 152, w, h))?;
        let positions = ui.children(world)?;
        let marker = positions
            .iter()
            .find(|p| p.0.is_some())
            .context("map marker")?
            .1;
        let base = ui.child(marker, "zad")?.0;
        let icon = ui.child(marker, "sim")?.0;
        let sign = ui.child(marker, "sign")?.0;
        let frames = self.labels(icon)?;
        for (name, _, at) in positions {
            let Some(name) = name else { continue };
            let Some(&frame) = frames.get(&name) else {
                continue;
            };
            let size = 42. * at.sx;
            csv.serialize((
                format!("map_{name}"),
                182. + at.x - size / 2.,
                152. + at.y - size / 2.,
                size,
                size,
            ))?;
            let node = self.node(icon, frame)?;
            self.map_icon(&name, node, 42)?;
        }
        for i in 1..=2 {
            let node = self.node(base, i)?;
            self.map_icon(&format!("ring{i}"), node, 42)?;
        }
        self.map_strip("new", sign, 40, 120)?;
        let (frame, at) = ui.child(local, "fon")?;
        let [l, r, t, b] = ui.bounds(frame, true)?;
        let (w, h) = ((r - l) * at.sx, (b - t) * at.sy);
        csv.serialize((
            "map_local",
            177. + at.x + l * at.sx,
            147. + at.y + t * at.sy,
            w,
            h,
        ))?;
        let m = [at.sx, 0., 0., at.sy, -l * at.sx, -t * at.sy];
        let n = self.node(frame, 1)?;
        self.pack
            .sheet("pip/map_local", vec![Op::Child(n, m)], (round(w), round(h)))?;
        for (key, name) in [
            ("in", "butZoomP"),
            ("out", "butZoomM"),
            ("center", "butCenter"),
        ] {
            let (id, m) = ui.child(local, name)?;
            csv.serialize((
                format!("map_{key}"),
                177. + m.x - 13.,
                147. + m.y - 13.,
                26,
                26,
            ))?;
            for (suffix, over) in [("", false), ("_over", true)] {
                let node = self.button(id, over)?;
                self.map_icon(&format!("{key}{suffix}"), node, 26)?;
            }
        }
        let layer = ui.child(local, "vmap")?.0;
        self.map_strip("player", ui.child(layer, "plTag")?.0, 30, 200)?;
        Ok(csv.flush()?)
    }
    pub(super) fn panels(&mut self, cx: &Context) -> Result<()> {
        let ui = self.ui;
        let art = cx.out.join("art");
        let reload = ui.symbols["reloadBar"];
        let count = self.count(reload);
        let bounds = ui.bounds(reload, false)?;
        self.atlas(&art, "hud/reload", |s, w, h| {
            ensure!(w % u32::from(count) == 0, "misaligned reload strip");
            let step = w as f64 / count as f64;
            (0..count)
                .map(|i| {
                    Ok(Op::Child(
                        s.node(reload, i + 1)?,
                        fit(bounds, step, h as f64, i as f64 * step, 0.),
                    ))
                })
                .collect()
        })?;
        for (key, layer) in art::dialog_layers(ui)? {
            self.layer(&art, &format!("story/{key}"), layer.shape)?;
        }
        let gui = ui.symbols["visualGUI"];
        let (bar, _) = ui.child(gui, "pr_bar")?;
        for (name, key, inset) in [("pr", "work", 0.), ("", "work_frame", 0.5)] {
            let (id, m) = ui.child(bar, name)?;
            let l = art::shape_layer(ui, id, &[m])?;
            let (w, h) = (round(l.width), round(l.height));
            let matrix = fit(
                ui.shapes[&l.shape],
                w as f64 - 2. * inset,
                h as f64 - 2. * inset,
                inset,
                inset,
            );
            self.register(format!("story/{key}.png"), l.shape, 1, matrix, (w, h))?;
        }
        let (dial, _) = ui.child(gui, "dial")?;
        let (mouse, _) = ui.child(dial, "lmb")?;
        let bounds = ui.bounds(mouse, false)?;
        for (i, frame) in [1, 16].into_iter().enumerate() {
            self.atlas(&art, &format!("story/mouse{i}"), |s, w, h| {
                Ok(vec![Op::Child(
                    s.node(mouse, frame)?,
                    fit(bounds, w as f64, h as f64, 0., 0.),
                )])
            })?;
        }
        let Glow(c, r, strength) = glow(&art::label_filter(ui)?, Some(33))?;
        let views: HashMap<_, _> = art::previews(cx, ui)?
            .into_iter()
            .map(|v| ((v.symbol.clone(), v.frame), v))
            .collect();
        let z = art::stage::SCALE;
        for row in rows(art.join("details/index.csv"))? {
            let v = &views[&(row["symbol"].clone(), row["frame"].parse()?)];
            let id = ui.symbols[&v.symbol];
            let key = format!("details/{}", row["path"]);
            let root = self.atlas(&art, key.trim_end_matches(".png"), |s, w, h| {
                let unit = v.scale * z;
                ensure!(
                    (w, h)
                        == (
                            round(row["width"].parse::<f64>()? * unit),
                            round(row["height"].parse::<f64>()? * unit)
                        ),
                    "stale preview {key}"
                );
                // FFDec rounds placement to twips, then crops at pixel boundaries.
                let offset = |x: f64, origin: f64, crop: f64| {
                    ((x - origin) * 20.).round_ties_even() * z / 20.
                        - ((crop - origin) * z).round_ties_even()
                };
                let x = offset(v.x, art::stage::LEFT, row["x"].parse()?);
                let y = offset(v.y, art::stage::TOP, row["y"].parse()?);
                let m = scale(z * (v.scale * 65536.).round_ties_even() / 65536., x, y);
                Ok(vec![Op::Child(s.node(id, v.frame)?, m)])
            })?;
            if let Some(root) = root {
                let params = if v.label {
                    Glow(c, r * z, strength)
                } else {
                    Glow([0, 255, 136, 255], 3. * z, 3.)
                };
                ensure!(
                    *self.pack.glows.entry(root).or_insert(params) == params,
                    "conflicting preview glow {key}"
                );
            }
        }
        let stage = art::title::describe(ui)?;
        for (key, (page, m)) in stage.portraits {
            self.portrait(&key, page, m)?;
        }
        for (key, v) in stage.vectors {
            let [left, right, top, bottom] = v.bounds;
            let sx = v.width as f64 / (right - left);
            let sy = v.height as f64 / (bottom - top);
            let m = if v.flip {
                [-sx, 0., 0., sy, sx * right, -sy * top]
            } else {
                [sx, 0., 0., sy, -sx * left, -sy * top]
            };
            self.register(
                format!("title/{key}"),
                v.number,
                v.frame,
                m,
                (v.width, v.height),
            )?;
        }
        Ok(())
    }
}
