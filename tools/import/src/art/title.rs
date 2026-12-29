//! Title controls use the 1280 × 800 coordinates of MainMenu.setMenuSize.
//! Keep paths for interactive controls and separate the rotating highlights
//! from their stationary filtered silhouettes.
use super::*;

pub struct Control {
    pub number: u16,
    pub frame: u16,
    pub bounds: [f64; 4],
    pub flip: bool,
    pub width: u32,
    pub height: u32,
}

pub struct Title<'a> {
    ui: &'a Movie,
    pub vectors: IndexMap<String, Control>,
    pub portraits: IndexMap<String, Placement>,
    layout: Layout,
    fields: Fields,
    shapes: IndexMap<String, u16>,
    sprites: IndexMap<String, (u16, u16)>,
    rings: IndexMap<String, (u16, Matrix)>,
    glow: u16,
    clouds: u16,
    bolt: Placement,
    modulation: u16,
}

fn pos(x: f64, y: f64) -> Matrix {
    Matrix {
        x,
        y,
        ..Matrix::default()
    }
}
fn compose(parent: Matrix, local: Matrix) -> Result<Matrix> {
    ensure!(
        local.skew_x == 0. && local.skew_y == 0.,
        "rotated interactive control"
    );
    let (x, y) = parent.apply(local.x, local.y);
    Ok(Matrix {
        sx: parent.sx * local.sx,
        sy: parent.sy * local.sy,
        ..pos(x, y)
    })
}
fn child(ui: &Movie, (id, at): Placement, name: &str) -> Result<Placement> {
    let (n, local) = ui.child(id, name)?;
    Ok((n, compose(at, local)?))
}
fn region(m: Matrix, [l, r, t, b]: [f64; 4]) -> [f64; 4] {
    let (x, y) = m.apply(l, t);
    let (right, bottom) = m.apply(r, b);
    [
        x.min(right),
        y.min(bottom),
        (right - x).abs(),
        (bottom - y).abs(),
    ]
}

fn arrow(ui: &Movie) -> Result<u16> {
    let (id, _) = ui.child(ui.symbols["dialVid"], "b2Eye")?;
    let (_, body) = movie_tags(&ui.raw)?
        .into_iter()
        .find(|(k, b)| *k == 34 && u16(b) == id)
        .context("missing menu arrow button")?;
    let mut stream = Stream::new(body, 5);
    loop {
        let flags = stream.byte()?;
        if flags == 0 {
            bail!("missing up-state triangle");
        }
        let n = stream.word()?;
        stream.word()?;
        stream.matrix(false)?;
        stream.cx()?;
        if flags & 1 != 0 && ui.shapes.contains_key(&n) {
            return Ok(n);
        }
    }
}

const W: f64 = 1280.;
const H: f64 = 800.;

impl Title<'_> {
    fn text(&mut self, key: &str, parent: Placement, name: &str) -> Result<()> {
        let (id, m) = child(self.ui, parent, name)?;
        let mut f = field(self.ui, id, 0., 0.)?;
        (f.x, f.y) = m.apply(f.x, f.y);
        if key == "dialLoad_info" {
            f.y += child(self.ui, parent, "pers")?.1.y + 25. - m.y;
        }
        f.width *= m.sx;
        f.height *= m.sy;
        f.size *= m.sy;
        self.fields.insert(key.into(), f);
        Ok(())
    }
    fn path(&mut self, key: &str, (number, m): Placement, frame: u16) -> Result<()> {
        let bounds = self.ui.bounds(number, false)?;
        let rect = region(m, bounds);
        self.layout.insert(key.into(), rect);
        self.vectors.insert(
            key.into(),
            Control {
                number,
                frame,
                bounds,
                flip: m.sx < 0.,
                width: rect[2].ceil() as u32,
                height: rect[3].ceil() as u32,
            },
        );
        Ok(())
    }
    fn bitmap(&mut self, key: &str, mut item: Placement) -> Result<()> {
        while self.ui.sprites.contains_key(&item.0) {
            item = child(self.ui, item, "")?;
        }
        self.shapes.insert(key.into(), item.0);
        self.layout
            .insert(key.into(), region(item.1, self.ui.bounds(item.0, false)?));
        Ok(())
    }

    fn anonymous_images(&mut self, parent: Placement, keys: &[&str]) -> Result<()> {
        let layers = self.ui.children(parent.0)?;
        let mut anonymous = layers.into_iter().filter(|(name, _, _)| name.is_none());
        for &key in keys {
            let (_, id, m) = anonymous
                .next()
                .with_context(|| format!("missing landscape image {key}"))?;
            self.bitmap(key, (id, compose(parent.1, m)?))?;
        }
        ensure!(anonymous.next().is_none(), "unexpected landscape layers");
        Ok(())
    }

    fn background(&mut self, main: Placement) -> Result<()> {
        let ui = self.ui;
        self.anonymous_images(main, &["sky", "city", "logo"])?;
        let pony = child(ui, main, "pipka")?;
        let (eye, m) = child(ui, pony, "eye")?;
        let bounds = region(m, ui.bounds(eye, false)?);
        for frame in 1..=count(ui, eye) {
            let name = format!("eye{frame}");
            self.layout.insert(name.clone(), bounds);
            self.sprites.insert(name, (eye, frame));
        }
        for key in ["displ1", "displ2"] {
            self.bitmap(key, child(ui, pony, key)?)?;
        }
        self.anonymous_images(pony, &["mane", "ear"])?;
        for key in ["horn", "pistol"] {
            let item = child(ui, pony, key)?;
            self.sprites.insert(key.into(), (item.0, 1));
            for suffix in ["", "2"]
                .into_iter()
                .take(if key == "pistol" { 2 } else { 1 })
            {
                let (effect, m) = child(ui, item, &format!("magic{suffix}"))?;
                let (shape, _) = ui.child(effect, "")?;
                let (texture, transform) = ui.child(effect, "krug")?;
                let modulation = ui.child(texture, "")?.0;
                ensure!(
                    self.modulation == 0 || self.modulation == modulation,
                    "inconsistent menu ring textures"
                );
                self.modulation = modulation;
                let name = format!("{key}_ring{suffix}");
                let rect = region(m, ui.bounds(effect, false)?);
                self.layout.insert(name.clone(), rect);
                self.layout.insert(key.into(), rect);
                self.rings.insert(name, (shape, transform));
            }
        }
        let (storm, _) = ui.child(main.0, "groza")?;
        let (glow, m) = ui.child(storm, "")?;
        self.glow = ui.child(glow, "")?.0;
        self.clouds = ui.child(ui.child(storm, "tuchi")?.0, "")?.0;
        let (lightning, at) = ui.child(storm, "moln")?;
        self.bolt = (ui.child(lightning, "moln")?.0, at);
        let rect = region(m, ui.bounds(self.glow, false)?);
        for i in 1..=count(ui, self.bolt.0) {
            self.layout.insert(format!("storm{i}"), rect);
        }
        Ok(())
    }

    fn menu(&mut self, main: Placement) -> Result<()> {
        let ui = self.ui;
        for key in [
            "butContGame",
            "butLoadGame",
            "butNewGame",
            "butOpt",
            "butAbout",
        ] {
            let button = child(ui, main, key)?;
            self.text(key, button, "glow")?;
            let (hit, m) = child(ui, button, "")?;
            self.layout
                .insert(format!("{key}_hit"), region(m, ui.bounds(hit, false)?));
            let (face, m) = child(ui, button, "fon")?;
            self.path(key, (face, m), 1)?;
            self.path(
                &format!("{key}_active"),
                (
                    face,
                    Matrix {
                        sx: button.1.sx,
                        ..m
                    },
                ),
                1,
            )?;
        }
        let language = (ui.symbols["butLang"], pos(W - 30., H - 50.));
        self.text("lang", language, "lang")?;
        let (_, id, m) = ui
            .children(language.0)?
            .into_iter()
            .find(|(name, n, _)| name.is_none() && ui.sprites.contains_key(n))
            .context("missing language control")?;
        self.path("lang", (id, compose(language.1, m)?), 1)?;
        for name in ["loading", "version", "adv"] {
            self.text(name, main, name)?;
        }
        self.fields["version"].y = H - 58.;
        self.fields["adv"].y = H - self.fields["adv"].height - 40.;
        let mut links = child(ui, main, "link")?;
        links.1.y = H - 125.;
        self.bitmap("link", child(ui, links, "")?)?;
        for name in ["l1", "l2"] {
            self.text(&format!("link_{name}"), links, name)?;
        }
        let info = child(ui, main, "info")?;
        self.text("info", info, "txt")?;
        self.fields["info"].height = links.1.y - info.1.y - 20.;
        Ok(())
    }

    fn prologue(&mut self) -> Result<()> {
        let ui = self.ui;
        let story = ui.child(ui.symbols["visualWait"], "story")?;
        self.bitmap("prologue", child(ui, story, "")?)?;
        self.text("prologue_text", story, "txt")?;
        let (mouse, at) = child(ui, story, "lmb")?;
        let mut visible = None;
        let mut frame = 0;
        for (k, b) in tags(&ui.sprites[&mouse], 4)? {
            match k {
                26 | 70 => {
                    let (depth, n, _) = swf::placement_header(k, b)?;
                    if depth == 1 && n.is_some() {
                        visible = n;
                    }
                }
                28 if u16(b) == 1 => visible = None,
                1 => {
                    frame += 1;
                    if matches!(frame, 1 | 16) {
                        self.bitmap(
                            if frame == 1 {
                                "prologue_down"
                            } else {
                                "prologue_up"
                            },
                            (visible.context("missing mouse drawing")?, at),
                        )?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn dialog(&mut self, name: &str, root: Placement, arrow: u16) -> Result<()> {
        let ui = self.ui;
        let (id, origin) = root;
        let entries = ui.children(id)?;
        let (_, panel, m) = entries[0];
        self.bitmap(name, (panel, compose(origin, m)?))?;
        let shape = self
            .shapes
            .shift_remove(name)
            .context("missing dialog skin")?;
        self.shapes.insert("panel".into(), shape);
        for (i, (label, n, m)) in entries.into_iter().skip(1).enumerate() {
            let m = compose(origin, m)?;
            let item = (n, m);
            let Some(label) = label else {
                let key = if name == "dialNew" {
                    "dialNew_inputName".into()
                } else {
                    format!("dialVid_frame{i}")
                };
                self.path(&key, item, 1)?;
                continue;
            };
            let key = format!("{name}_{label}");
            if ui.texts.contains_key(&n) {
                self.text(&key, root, &label)?;
            } else if label == "pers" {
                self.portraits.insert(name.into(), (id, m));
            } else if label.starts_with("slot") {
                self.path(&key, child(ui, item, "back")?, 1)?;
                for column in ["nazv", "ggName", "land", "date"] {
                    self.text(&format!("{key}_{column}"), item, column)?;
                }
            } else if label.starts_with("dif") || label == "butVid" {
                self.text(&key, item, "mode")?;
                let face = child(ui, item, "fon")?;
                self.path(&key, face, 1)?;
                self.path(&format!("{key}_active"), face, 2)?;
            } else if label.starts_with("but") {
                self.text(&key, item, "text")?;
                self.path(&key, child(ui, item, "")?, 1)?;
            } else if label.starts_with("check") {
                // The 22 px component includes an empty text label. Align
                // the unscaled checkbox icon on the left of its bounds.
                for (suffix, skin) in [
                    ("", "CheckBox_upIcon"),
                    ("_active", "CheckBox_selectedUpIcon"),
                ] {
                    self.path(
                        &format!("{key}{suffix}"),
                        (ui.symbols[skin], pos(m.x, m.y + 4.)),
                        1,
                    )?;
                }
            } else if ["color", "sl", "scroll"]
                .iter()
                .any(|p| label.starts_with(p))
            {
                let (shape, at) = child(ui, item, "")?;
                self.layout
                    .insert(key, region(at, ui.bounds(shape, false)?));
            } else if label.starts_with("b1") || label.starts_with("b2") {
                self.path(&key, (arrow, m), 1)?;
            } else {
                bail!("unknown title control {key}");
            }
        }
        Ok(())
    }
}

pub fn describe(ui: &Movie) -> Result<Title<'_>> {
    let main = (ui.symbols["visMainMenu"], Matrix::default());
    let mut stage = Title {
        ui,
        vectors: IndexMap::new(),
        portraits: IndexMap::new(),
        layout: Layout::new(),
        fields: Fields::new(),
        shapes: IndexMap::new(),
        sprites: IndexMap::new(),
        rings: IndexMap::new(),
        glow: 0,
        clouds: 0,
        bolt: (0, Matrix::default()),
        modulation: 0,
    };
    stage.background(main)?;
    stage.menu(main)?;
    stage.prologue()?;
    let triangle = arrow(ui)?;
    for name in ["dialNew", "dialLoad", "dialAbout", "dialVid"] {
        let center = pos(W / 2., (H - 400.).max(280.));
        let root = match name {
            "dialVid" => (ui.symbols[name], center),
            "dialAbout" => child(ui, main, name)?,
            _ => (ui.child(main.0, name)?.0, center),
        };
        stage.dialog(name, root, triangle)?;
    }
    Ok(stage)
}

// The horn and pistol have animated Screen layers. Isolate their other
// placements with the original filters and omit executable tags entirely.
fn clips(art: &Art, menu: &Title, out: &Path) -> Result<PathBuf> {
    let work = art.work("title-art")?;
    let input = work.join("layers.swf");
    let frames = art.work("title-art/frames")?;
    let ids = menu
        .sprites
        .values()
        .map(|s| s.0)
        .chain([menu.bolt.0])
        .collect::<BTreeSet<_>>();
    let hidden = [menu.sprites["horn"].0, menu.sprites["pistol"].0];
    let mut filtered = HashMap::new();
    let raw = &art.ui.raw;
    let mut stage = raw[8..10 + rect_size(raw[8])].to_vec();
    stage.extend(1u16.to_le_bytes());
    for (k, b) in movie_tags(raw)? {
        match k {
            39 if hidden.contains(&u16(b)) => {
                let mut body = b[..4].to_vec();
                for (kind, part) in tags(b, 4)? {
                    if kind == 70
                        && swf::instance_name(kind, part)?.is_some_and(|s| s.starts_with("magic"))
                    {
                        continue;
                    }
                    body.extend(tag(kind, part));
                }
                body.extend(tag(0, &[]));
                filtered.insert(u16(b), art.ui.sprite_bounds(&body, false)?);
                stage.extend(tag(39, &body));
            }
            2 | 6 | 8 | 20 | 21 | 22 | 32 | 35 | 36 | 39 | 83 => stage.extend(tag(k, b)),
            _ => {}
        }
    }
    stage.extend(tag(1, &[]));
    stage.extend(tag(0, &[]));
    stage::save(&input, &stage)?;
    select(art.cx, &input, &frames, "sprite", 1, ids)?;
    for (key, &(id, frame)) in &menu.sprites {
        let dir = frames.join(format!("DefineSprite_{id}"));
        let path = png(out, key);
        if key.starts_with("eye") {
            fs::copy(png(&dir, frame), path)?;
        } else {
            // FFDec adds symmetric filter margins. Center the original
            // pivot in the effect's canvas, preserving that padding.
            let [_, _, w, h] = menu.layout[key];
            let (w, h) = (w.round_ties_even() as u32, h.round_ties_even() as u32);
            let [l, r, t, b] = filtered[&id];
            let image = read(&dir, frame)?;
            let x = ((w as f64 - image.width() as f64 + r + l) / 2.).round_ties_even();
            let y = ((h as f64 - image.height() as f64 + b + t) / 2.).round_ties_even();
            let mut layer = RgbaImage::new(w, h);
            imageops::replace(&mut layer, &image, x as i64, y as i64);
            layer.save(path)?;
        }
    }
    Ok(frames.join(format!("DefineSprite_{}", menu.bolt.0)))
}

fn storm(out: &Path, menu: &Title, bolts: &Path, shapes: &Path) -> Result<()> {
    let clouds = read(shapes, menu.clouds)?;
    let mask = read(shapes, menu.glow)?;
    let (w, h) = mask.dimensions();
    let (bolt, at) = menu.bolt;
    let n = count(menu.ui, bolt);
    ensure!(n > 1, "missing lightning sequence");
    for i in 0..n {
        let x = (f64::from(i) * f64::from(clouds.width() - w) / f64::from(n - 1)).round_ties_even()
            as u32;
        let y = (f64::from((i + 1) % n) * f64::from(clouds.height() - h) / f64::from(n - 1))
            .round_ties_even() as u32;
        let mut flash = mask.clone();
        for (u, v, p) in flash.enumerate_pixels_mut() {
            let cloud = clouds.get_pixel(x + u, y + v);
            for c in 0..3 {
                p[c] = 255 - (u16::from(255 - p[c]) * u16::from(255 - cloud[c]) / 255) as u8;
            }
        }
        let source = read(bolts, i + 1)?;
        let streak = resize(
            &source,
            source.width(),
            (f64::from(source.height()) * at.sy).round_ties_even() as u32,
        );
        let (bw, bh) = streak.dimensions();
        let alpha =
            image::GrayImage::from_fn(bw, bh, |u, v| image::Luma([streak.get_pixel(u, v)[3]]));
        let halo = pixels::blur(&alpha, 6., 2.);
        let glow = RgbaImage::from_fn(bw, bh, |u, v| Rgba([255, 102, 0, halo.get_pixel(u, v)[0]]));
        let left = ((w as f64 - bw as f64) / 2. + at.x).round_ties_even() as i64;
        let top = (h as f64 - bh as f64 / 2. + at.y).round_ties_even() as i64;
        composite(&mut flash, &glow, left, top);
        composite(&mut flash, &streak, left, top);
        flash.save(png(out, format!("storm{}", i + 1)))?;
    }
    Ok(())
}

// Rotate the square modulation texture about its center. Keep exact quarter
// turns lossless. For other angles sample premultiplied pixel centers.
fn turn(texture: &RgbaImage, step: u32) -> RgbaImage {
    match step % 12 {
        0 => return texture.clone(),
        3 => return imageops::rotate90(texture),
        6 => return imageops::rotate180(texture),
        9 => return imageops::rotate270(texture),
        _ => {}
    }
    let (sin, cos) = (f64::from(step * 30).to_radians()).sin_cos();
    let half = f64::from(texture.width()) / 2.;
    let reach = half * (sin.abs() + cos.abs());
    let side = ((half + reach).ceil() - (half - reach).floor()) as u32;
    let mut src = texture.clone();
    src.pixels_mut().for_each(pixels::premultiply);
    RgbaImage::from_fn(side, side, |u, v| {
        let dx = f64::from(u) + 0.5 - side as f64 / 2.;
        let dy = f64::from(v) + 0.5 - side as f64 / 2.;
        let x = half + cos * dx + sin * dy;
        let y = half - sin * dx + cos * dy;
        if x < 0. || x >= half * 2. || y < 0. || y >= half * 2. {
            return Rgba([0; 4]);
        }
        let x = (x - 0.5).max(0.);
        let y = (y - 0.5).max(0.);
        let x0 = x as u32;
        let y0 = y as u32;
        let x1 = (x0 + 1).min(src.width() - 1);
        let y1 = (y0 + 1).min(src.height() - 1);
        let mut p = Rgba(std::array::from_fn(|c| {
            let row = |v| {
                let a = f64::from(src.get_pixel(x0, v)[c]);
                let b = f64::from(src.get_pixel(x1, v)[c]);
                a + (b - a) * x.fract()
            };
            let a = row(y0);
            (a + (row(y1) - a) * y.fract()) as u8
        }));
        pixels::straight(&mut p);
        p
    })
}

fn rings(out: &Path, menu: &Title, shapes: &Path) -> Result<()> {
    let texture = read(shapes, menu.modulation)?;
    for (name, &(id, m)) in &menu.rings {
        let base = read(shapes, id)?;
        let width = (m.sx.hypot(m.skew_y) * texture.width() as f64).round_ties_even() as u32;
        let modulation = pixels::linear(&texture, width, width);
        for i in 0..12 {
            let rotated = turn(&modulation, i + if m.skew_y != 0. { 3 } else { 0 });
            let left = (base.width() as i64 - rotated.width() as i64).div_euclid(2);
            let top = (base.height() as i64 - rotated.height() as i64).div_euclid(2);
            let mut layer = base.clone();
            for (x, y, p) in layer.enumerate_pixels_mut() {
                let (u, v) = (x as i64 - left, y as i64 - top);
                if u >= 0
                    && v >= 0
                    && u < i64::from(rotated.width())
                    && v < i64::from(rotated.height())
                {
                    let factor = rotated.get_pixel(u as u32, v as u32);
                    let a = u32::from(factor[3]);
                    for c in 0..3 {
                        let value = (255 * (255 - a) + u32::from(factor[c]) * a + 127) / 255;
                        p[c] = (u32::from(p[c]) * value / 255) as u8;
                    }
                }
                // Encode Screen over black as a transparent additive glow.
                p[3] = p[0].max(p[1]).max(p[2]);
                pixels::straight(p);
            }
            layer.save(png(out, format!("{name}{}", i + 1)))?;
        }
    }
    Ok(())
}

pub(super) fn export(art: &Art) -> Result<()> {
    let menu = describe(art.ui)?;
    let out = art.dest("title")?;
    save_layout(
        out.join("layout.csv"),
        "name x y width height",
        &menu.layout,
        4,
    )?;
    save_fields(out.join("fields.csv"), &menu.fields, 4, false)?;
    let ids = menu
        .shapes
        .values()
        .copied()
        .chain([menu.glow, menu.clouds, menu.modulation])
        .chain(menu.rings.values().map(|r| r.0));
    let shapes = art.shapes(ids, 1)?;
    for (key, id) in &menu.shapes {
        fs::copy(png(&shapes, id), png(&out, key))?;
    }
    let bolts = clips(art, &menu, &out)?;
    storm(&out, &menu, &bolts, &shapes)?;
    rings(&out, &menu, &shapes)
}
