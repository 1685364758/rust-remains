//! HUD panels with masks, runtime text, or sprite-specific registration.
use super::*;

pub(super) fn export(art: &Art) -> Result<()> {
    cursors(art)?;
    indicators(art)?;
    targeting(art)?;
    dialogue(art)
}

fn cursors(art: &Art) -> Result<()> {
    let dir = art.dest("cursors")?;
    let source = movie_tags(&art.ui.raw)?;
    let mut images = Vec::new();
    for name in [
        "visCurArrow",
        "visCurTarget",
        "visCurTarget1",
        "visCurTarget2",
    ] {
        let id = art.ui.symbols[name];
        let (_, body) = source
            .iter()
            .find(|(code, b)| *code == 36 && u16(b) == id)
            .context("missing cursor image")?;
        let icon = swf::lossless(body, true)?;
        let side = if images.is_empty() { 32 } else { 27 };
        ensure!(
            icon.dimensions() == (side, side) && bbox(&icon).is_some(),
            "check hotspot for {name}"
        );
        images.push(icon);
    }
    for percent in (100..=500).step_by(25) {
        // Odd crosshair extents keep the hotspot at a single center texel.
        let arrow = images[0].width() * percent / 100;
        let cross = 2 * (images[1].width() * percent / 200) + 1;
        let mut strip = RgbaImage::new(arrow + 3 * cross, arrow);
        let mut x = 0;
        for (i, image) in images.iter().enumerate() {
            let side = if i == 0 { arrow } else { cross };
            imageops::replace(&mut strip, &resize(image, side, side), x, 0);
            x += i64::from(side);
        }
        strip.save(png(&dir, percent))?;
    }
    Ok(())
}

// The tutorial marker and reload bar stay on a common canvas across frames.
// Include the original transparent first sign frame in the emitter lifetime.
fn indicators(art: &Art) -> Result<()> {
    let ui = art.ui;
    let out = art.dest("hud")?;
    let sign = particle(art.data, "sign1")?;
    ensure!(
        sign.attr("anim") == "1" && sign.attr("rliv").is_empty() && sign.attr("frame").is_empty(),
        "unexpected sign timing"
    );
    let marker = ui.symbols[sign.attr("vis")];
    let lifetime = sign.attr("minliv").parse::<u16>()?;
    let reload = ui.symbols["reloadBar"];
    ensure!(
        lifetime == 20 && count(ui, reload) == 12,
        "unexpected indicator timing"
    );
    let (readout, _) = ui.child(ui.symbols["visualGUI"], "textWeapon")?;
    for (key, id, len, cols, pad, zoom) in [
        ("sign", marker, lifetime, 5, 1, 2),
        ("reload", reload, count(ui, reload), 12, 0, 4),
    ] {
        let stage = frame_dir(&art.sprites([id], zoom)?, id)?;
        let (w, h) = image::image_dimensions(png(&stage, 1))?;
        let (cw, ch) = (w + 2 * pad, h + 2 * pad);
        let mut atlas = RgbaImage::new(cw * cols, ch * u32::from(len).div_ceil(cols));
        for i in 0..u32::from(len) {
            let frame = read(&stage, i + 1)?;
            ensure!(
                frame.dimensions() == (w, h) && bbox(&frame).is_none() == (id == marker && i == 0),
                "inconsistent {key} frame {}",
                i + 1
            );
            imageops::replace(
                &mut atlas,
                &frame,
                (i % cols * cw + pad).into(),
                (i / cols * ch + pad).into(),
            );
        }
        atlas.save(png(&out, key))?;
        let [l, r, t, b] = ui.bounds(id, false)?;
        let mut layout = Layout::new();
        if id == marker {
            layout.insert(
                "sign".into(),
                [l - 0.5, t - 0.5, cw as f64 / 2., ch as f64 / 2.],
            );
        } else {
            for (name, align) in [("weapon", "right"), ("holder", "center"), ("ammo", "left")] {
                let (n, m) = ui.child(readout, name)?;
                let rect = field(ui, n, m.x, m.y)?.check(16., 0x00ff99, align)?;
                layout.insert(format!("equipped_{name}"), rect);
            }
            layout.insert("equipped_reload".into(), [l, t, r - l, b - t]);
        }
        save_layout(
            out.join(if id == marker {
                "sign.csv"
            } else {
                "equipped.csv"
            }),
            "id x y width height",
            &layout,
            0,
        )?;
    }
    Ok(())
}

pub fn sats(ui: &Movie) -> Result<(Layers, Fields)> {
    let gui = ui.symbols["visualGUI"];
    let mut layers = Layers::new();
    let mut fields = Fields::new();
    for name in ["satsRadius", "satsCel", "satsUnCel"] {
        layers.insert(name.into(), shape_layer(ui, ui.symbols[name], &[])?);
    }
    let (overlay, _) = ui.child(gui, "sats")?;
    layers.insert("satsOverlay".into(), shape_layer(ui, overlay, &[])?);
    let (top, origin) = ui.child(gui, "toptext")?;
    let (panel, at) = ui.child(top, "")?;
    layers.insert("satsTop".into(), shape_layer(ui, panel, &[origin, at])?);
    let (n, at) = ui.child(top, "txt")?;
    let (x, y) = origin.apply(at.x, at.y);
    fields.insert("satsTopText".into(), field(ui, n, x, y)?);
    let (od, _) = ui.child(gui, "odBar")?;
    ensure!(
        ui.child(od, "maska")? == ui.child(od, "maska2")?,
        "AP bar masks differ"
    );
    for (name, key) in [
        ("bar", "satsOd"),
        ("bar2", "satsOd2"),
        ("maska", "satsMask"),
    ] {
        let (n, m) = ui.child(od, name)?;
        layers.insert(key.into(), shape_layer(ui, n, &[m])?);
    }
    let unit = ui.symbols["satsUnit"];
    for (key, parent, name) in [
        ("satsOdText", od, "txt"),
        ("satsUnit", unit, "txt"),
        ("satsInfo", unit, "info"),
    ] {
        let (n, m) = ui.child(parent, name)?;
        // Sats.getUnits resets the name's top before auto-sizing.
        fields.insert(
            key.into(),
            field(ui, n, m.x, if key == "satsUnit" { 3. } else { m.y })?,
        );
    }
    Ok((layers, fields))
}

pub(super) fn vertical_gradient(image: &RgbaImage) -> Result<()> {
    ensure!(
        image.rows().all(|mut row| {
            let first = row.next();
            row.all(|p| Some(p) == first)
        }),
        "gradient varies across its width"
    );
    Ok(())
}

fn targeting(art: &Art) -> Result<()> {
    let out = art.dest("sats")?;
    let (layers, fields) = sats(art.ui)?;
    let mut images = IndexMap::new();
    // Hairlines are one device pixel wide, even at high zoom. Preserve
    // their native coverage while supersampling the translucent overlays.
    for zoom in [4, 1] {
        let group: Vec<_> = layers
            .iter()
            .filter(|(key, _)| matches!(key.as_str(), "satsCel" | "satsUnCel") == (zoom == 1))
            .collect();
        let stage = art.shapes(group.iter().map(|(_, l)| l.shape), zoom)?;
        for (key, l) in group {
            let image = read(&stage, l.shape)?;
            ensure!(bbox(&image).is_some(), "empty {key}");
            images.insert(key.as_str(), image);
        }
    }
    let mut layout = Layout::new();
    let mask = layers["satsMask"];
    let stencil = &images["satsMask"];
    for (key, l) in &layers {
        let image = &images[key.as_str()];
        match key.as_str() {
            "satsMask" => {}
            "satsOd" | "satsOd2" => {
                // Width changes clip this static masked gradient from the right.
                vertical_gradient(image)?;
                let right = ((l.left + l.width - mask.left) * 4.).round_ties_even() as u32;
                let top = ((l.top - mask.top) * 4.).round_ties_even() as i64;
                let name = if key == "satsOd" {
                    "satsBar"
                } else {
                    "satsBar2"
                };
                let result = RgbaImage::from_fn(stencil.width(), stencil.height(), |x, y| {
                    let row = y as i64 - top;
                    if x >= right || row < 0 || row >= image.height() as i64 {
                        return Rgba([0; 4]);
                    }
                    let mut p = *image.get_pixel(0, row as u32);
                    p[3] = (u16::from(p[3]) * u16::from(stencil.get_pixel(x, y)[3]) / 255) as u8;
                    p
                });
                result.save(png(&out, name))?;
                layout.insert(name.into(), mask.rect());
            }
            _ => {
                image.save(png(&out, key))?;
                layout.insert(key.clone(), l.rect());
            }
        }
    }
    save_layout(out.join("layout.csv"), "id x y width height", &layout, 4)?;
    save_fields(art.cx.out.join("sats/text.csv"), &fields, 4, true)
}

pub fn dialog_layers(ui: &Movie) -> Result<Layers> {
    let mut out = Layers::new();
    for (name, keys) in [
        ("dial", &["dial_shade", "dial_frame"][..]),
        ("inform", &["info_frame"][..]),
        ("imp", &["imp_frame"][..]),
    ] {
        let (clip, _) = ui.child(ui.symbols["visualGUI"], name)?;
        let surfaces: Vec<_> = ui
            .children(clip)?
            .into_iter()
            .filter(|(label, n, _)| label.is_none() && ui.shapes.contains_key(n))
            .collect();
        ensure!(surfaces.len() == keys.len(), "unexpected {name} surfaces");
        for (key, (_, n, m)) in keys.iter().zip(surfaces) {
            out.insert((*key).into(), shape_layer(ui, n, &[m])?);
        }
    }
    Ok(out)
}

fn mouse_rect(ui: &Movie, parent: u16, origin: Option<(f64, f64)>) -> Result<[f64; 4]> {
    let (n, m) = ui.child(parent, "lmb")?;
    let [l, r, t, b] = ui.bounds(n, false)?;
    let (x, y) = origin.unwrap_or((m.x, m.y));
    Ok([x + l * m.sx, y + t * m.sy, (r - l) * m.sx, (b - t) * m.sy])
}

fn dialogue(art: &Art) -> Result<()> {
    let ui = art.ui;
    let gui = ui.symbols["visualGUI"];
    let (dial, _) = ui.child(gui, "dial")?;
    let (info, _) = ui.child(gui, "inform")?;
    let (lesson, _) = ui.child(gui, "imp")?;
    let (portrait, at) = ui.child(dial, "portret")?;
    let (mouse, _) = ui.child(dial, "lmb")?;
    let (icon, pos) = ui.child(lesson, "ico")?;
    let (progress, _) = ui.child(gui, "pr_bar")?;
    let out = art.dest("story")?;
    let mut layout = Layout::new();
    let mut fields = Fields::new();
    // GUI.resizeScreen places the lesson 50 px above the stage center.
    const Y: f64 = -50.;
    layout.insert(
        "imp_mouse".into(),
        mouse_rect(ui, lesson, Some((205.15, 311.2 + Y)))?,
    );
    for (key, child) in [("imp_title", "title"), ("imp_text", "txt")] {
        let (n, m) = ui.child(lesson, child)?;
        let mut f = field(ui, n, m.x, m.y)?;
        if child == "txt" {
            f.y = pos.y;
        }
        f.y += Y;
        fields.insert(key.into(), f);
    }
    save_fields(out.join("fields.csv"), &fields, 0, true)?;
    let mut panels = dialog_layers(ui)?;
    for (name, key) in [("pr", "work"), ("", "work_frame")] {
        let (n, m) = ui.child(progress, name)?;
        panels.insert(key.into(), shape_layer(ui, n, &[m])?);
    }
    let (button, offset) = ui.child(info, "but0")?;
    let (n, m) = ui.child(button, "")?;
    panels.insert("info_help".into(), shape_layer(ui, n, &[offset, m])?);
    let shapes = art.shapes(panels.values().map(|p| p.shape), 1)?;
    for (key, mut p) in panels {
        if key == "imp_frame" {
            p.top += Y;
        }
        fs::copy(png(&shapes, p.shape), png(&out, &key))?;
        layout.insert(key, p.rect());
    }

    let sprites = art.sprites([portrait, mouse, icon], 2)?;
    let orb = read(
        &frame_dir(&sprites, icon)?,
        labels(&ui.sprites[&icon])?["sphera"],
    )?;
    let [l, t, r, b] = bbox(&orb).context("empty lesson orb")?;
    imageops::crop_imm(&orb, l, t, r - l, b - t)
        .to_image()
        .save(out.join("lesson_sphera.png"))?;
    layout.insert(
        "lesson_sphera".into(),
        [0., 0., (r - l) as f64 / 2., (b - t) as f64 / 2.],
    );

    // The first full-size face establishes the local origin. A tight crop
    // may extend above it. 'lpa' is selected at runtime when wearing armor.
    let mut wanted = BTreeSet::from([String::from("lpa")]);
    for lang in ["zh", "en", "ru"] {
        #[derive(serde::Deserialize)]
        struct Speech {
            portrait: String,
        }
        let mut rows = csv::Reader::from_path(art.cx.out.join(format!("story/{lang}.csv")))?;
        for row in rows.deserialize::<Speech>() {
            let key = row?.portrait;
            if !key.is_empty() {
                wanted.insert(key);
            }
        }
    }
    let frames = frame_dir(&sprites, portrait)?;
    let names = labels(&ui.sprites[&portrait])?;
    let first = read(&frames, names.values().min().context("no faces")?)?;
    let [x, y, _, _] = bbox(&first).context("empty face")?;
    for key in wanted {
        let img = read(
            &frames,
            names
                .get(&key)
                .with_context(|| format!("unknown face {key}"))?,
        )?;
        ensure!(
            first.dimensions() == img.dimensions(),
            "inconsistent portrait frame {key}"
        );
        let [l, t, r, b] = bbox(&img).with_context(|| format!("empty portrait {key}"))?;
        let name = format!("face_{key}");
        imageops::crop_imm(&img, l, t, r - l, b - t)
            .to_image()
            .save(png(&out, &name))?;
        let (left, top) = at.apply((l as f64 - x as f64) / 2., (t as f64 - y as f64) / 2.);
        layout.insert(
            name,
            [
                left,
                top,
                (r - l) as f64 * at.sx / 2.,
                (b - t) as f64 * at.sy / 2.,
            ],
        );
    }
    layout.insert("info_mouse".into(), mouse_rect(ui, info, None)?);
    let mouse = frame_dir(&sprites, mouse)?;
    for (i, frame) in [1, 16].into_iter().enumerate() {
        let key = format!("mouse{i}");
        fs::copy(png(&mouse, frame), png(&out, &key))?;
        layout.insert(key, mouse_rect(ui, dial, Some((1144.55, 181.55)))?);
    }
    save_layout(
        out.join("layout.csv"),
        "name left top width height",
        &layout,
        0,
    )
}
