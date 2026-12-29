//! Keep authored centers and held animation frames on a shared canvas.
use super::*;

pub(super) fn export(out: &Path, ui: &Movie, movie: &Movie, props: &Props) -> Result<()> {
    let mut sizes = table(out.join("sizes.csv"), "id width height shadow_offset")?;
    for (&name, &node) in props {
        if node.attr("tip") == "checkpoint" {
            let (w, h) = checkpoint(ui, name, node, out)?;
            sizes.serialize((name, w, h, 0))?;
            continue;
        }
        let id = movie.symbols[&format!("vis{name}")];
        let [l, r, t, b] = movie.bounds(id, true)?;
        let width = node.value("scx", r - l)?;
        let height = node.value("scy", b - t)?;
        let shadow = match node.get("wall").unwrap_or("0").parse::<u16>()? {
            0 => 6,
            1 => 2,
            _ => 0,
        };
        sizes.serialize((name, width.to_string(), height.to_string(), shadow))?;
        let states = labels(&movie.sprites[&id])?;
        let closed = states.get("close").copied().unwrap_or(1);
        let mut frames = vec![("closed", closed)];
        if states.contains_key("open")
            || !node.attr("inter").is_empty()
            || !node.attr("door").is_empty()
        {
            frames.push(("open", states.get("open").copied().unwrap_or(closed)));
        }
        if let Some(&i) = states.get("die") {
            frames.push(("die", i));
        }
        if let Some(&i) = states.get("active")
            && matches!(node.attr("allact"), "alarm" | "robocell")
        {
            frames.push(("active", i));
        }
        let [left, _, top, bottom] = movie.bounds(id, false)?;
        for (key, i) in frames {
            let image = movie.image(id, i)?;
            // Box registers at its feet. FFDec pads the sliding entrance's
            // full vertical range above the original closed-state bounds.
            let cx = (-left * ZOOM).round_ties_even() as i64;
            let mut cy = ((-top - height / 2.) * ZOOM).round_ties_even() as i64;
            if states.contains_key("comein") {
                cy += (i64::from(image.height())
                    - ((bottom - top) * ZOOM).round_ties_even() as i64)
                    .max(0);
            }
            let hw = cx.max(i64::from(image.width()) - cx);
            let hh = cy.max(i64::from(image.height()) - cy);
            let (w, h) = ((2 * hw) as u32, (2 * hh) as u32);
            let mut canvas = RgbaImage::new(w, h);
            composite(&mut canvas, &image, hw - cx, hh - cy);
            canvas.save(png(out, format!("{name}-{key}")))?;
            if key == "closed"
                && let Some(&start) = states.get("comein")
            {
                let end = count(movie, id);
                let mut strip = RgbaImage::new(w * u32::from(end - start + 1), h);
                for j in start..=end {
                    let x = i64::from(j - start) * i64::from(w) + hw - cx;
                    composite(&mut strip, &movie.image(id, j)?, x, hh - cy);
                }
                strip.save(png(out, format!("{name}-enter")))?;
            }
            if shadow != 0 {
                cast_shadow(&canvas).save(png(out, format!("{name}-{key}-shadow")))?;
            }
        }
    }
    Ok(sizes.flush()?)
}

fn cast_shadow(image: &RgbaImage) -> RgbaImage {
    let sigma = 4. * ZOOM;
    let pad = 3 * sigma as u32 + 1;
    let mut coverage = GrayImage::new(image.width() + 2 * pad, image.height() + 2 * pad);
    for (x, y, p) in image.enumerate_pixels() {
        coverage.put_pixel(x + pad, y + pad, image::Luma([p[3]]));
    }
    let blurred = blur(&coverage, sigma, sigma);
    RgbaImage::from_fn(coverage.width(), coverage.height(), |x, y| {
        Rgba([
            0,
            0,
            0,
            (f64::from(blurred.get_pixel(x, y)[0]) * 0.8).round_ties_even() as u8,
        ])
    })
}

fn checkpoint(ui: &Movie, name: &str, node: &Node, out: &Path) -> Result<(u32, u32)> {
    let width = node.attr("size").parse::<u32>()? * TILE;
    let height = node.attr("wid").parse::<u32>()? * TILE;
    let root = ui.symbols["vischeckpoint"];
    if name == "checkpoint" {
        let (light, _) = ui.child(root, "fiol")?;
        let sprites = placements(&ui.sprites[&light], false)?
            .into_iter()
            .map(|v| v.0)
            .collect::<BTreeSet<_>>();
        ensure!(sprites.len() == 1, "unexpected checkpoint light");
        ui.image(*sprites.first().unwrap(), 1)?
            .save(out.join("checkpoint_return.png"))?;
    }
    let mut body = None;
    for (_, n, m) in ui.children(root)? {
        if let Some(sprite) = ui.sprites.get(&n) {
            let states = labels(sprite)?;
            if let Some(&frame) = states.get("reopen") {
                ensure!(
                    frame == 26
                        && states.get("open") == Some(&45)
                        && count(ui, n) == 45
                        && body.is_none(),
                    "unexpected checkpoint timeline"
                );
                body = Some((n, m));
            }
        }
    }
    let (n, m) = body.context("missing checkpoint timeline")?;
    let [left, _, top, _] = ui.bounds(n, true)?;
    let mut sheet = RgbaImage::new((width + 2) * 2 * 9, (height + 2) * 2 * 5);
    let (w, h) = (sheet.width() / 9, sheet.height() / 5);
    let mut origin = None;
    for i in 0..45u16 {
        let pixels = ui.image(n, i + 1)?;
        let [l, t, r, b] = bbox(&pixels).context("empty checkpoint frame")?;
        let (x, y) = *origin.get_or_insert_with(|| {
            let x = l as i64 - ((m.x + left) * ZOOM).round_ties_even() as i64 - i64::from(w / 2);
            let y = t as i64
                - ((m.y + top + height as f64 / 2.) * ZOOM).round_ties_even() as i64
                - i64::from(h / 2);
            (x, y)
        });
        ensure!(
            x < i64::from(l)
                && y < i64::from(t)
                && i64::from(r) < x + w as i64
                && i64::from(b) < y + h as i64,
            "clipped checkpoint {i}"
        );
        let tile = imageops::crop_imm(&pixels, l, t, r - l, b - t).to_image();
        imageops::replace(
            &mut sheet,
            &tile,
            i64::from(u32::from(i % 9) * w + l) - x,
            i64::from(u32::from(i / 9) * h + t) - y,
        );
    }
    sheet.save(png(out, name))?;
    Ok((width, height))
}

pub(super) fn loot(
    cx: &Context,
    out: &Path,
    ui: &Movie,
    data: &Node,
    rooms: &[Room],
) -> Result<()> {
    let mut frames = Vec::new();
    let mut sprites = BTreeSet::new();
    let mut shapes = BTreeSet::new();
    for key in stage::loot_art_ids(data, rooms)? {
        let (n, index) = loot_frame(ui, data, &key)?;
        let shape = ui.single_shape(n, index)?;
        if let Some(id) = shape {
            shapes.insert(id);
        } else {
            sprites.insert(n);
        }
        frames.push((key, n, index, shape));
    }
    let folder = art::shapes(cx, shapes, ZOOM as u32)?;
    ui.prepare(sprites)?;
    let dir = out.join("loot");
    fs::create_dir_all(&dir)?;
    for (key, n, index, shape) in frames {
        let path = png(&dir, &key);
        if let Some(id) = shape {
            fs::copy(png(&folder, id), path)?;
        } else {
            let img = ui.image(n, index)?;
            let [l, t, r, b] = bbox(&img).with_context(|| format!("empty loot {key}"))?;
            imageops::crop_imm(&img, l, t, r - l, b - t)
                .to_image()
                .save(path)?;
        }
    }
    Ok(())
}

pub(super) fn debris(out: &Path, ui: &Movie, data: &Node) -> Result<()> {
    // The first six are indexed by material. The three small contact
    // emitters follow. Verify motion parameters shared with the simulation.
    let names = [
        "metal", "kusok", "schep", "kusokB", "steklo", "kusokD", "kusoch", "schepoch", "kusochB",
    ];
    let mut parts = Vec::new();
    for (row, key) in names.into_iter().enumerate() {
        let p = particle(data, key)?;
        for (attr, expected) in [
            ("minliv", 20.),
            ("rliv", 40.),
            ("grav", 1.),
            ("minv", 2.),
            ("rv", if row < 6 { 10. } else { 6. }),
            ("dy", -5.),
            ("rot", 1.),
            ("alph", 1.),
            ("ctrans", 1.),
            ("rsc", if key == "metal" { 0.4 } else { 0. }),
        ] {
            ensure!(
                p.value(attr, 0.)? == expected,
                "unexpected {key} motion: {attr}"
            );
        }
        parts.push((p.attr("vis"), 5u16));
    }
    // Keep the two layers of each mark contiguous for the CPU patcher.
    let effects = [
        ("block_dyr", 1),
        ("block_tre", 3),
        ("punch_tre", 4),
        ("block_bur", 1),
        ("block_plav", 1),
        ("block_pla", 1),
        ("bullet_metal", 1),
        ("metal_tre", 3),
        ("bullet_dyr", 1),
        ("bullet_tre", 5),
        ("expl_tre", 5),
        ("bullet_wood", 3),
        ("fire_soft", 1),
        ("laser_tre", 1),
        ("plasma_soft", 3),
        ("plasma_dyr", 1),
        ("plasma_tre", 1),
        ("bluplasma_tre", 1),
        ("pinkplasma_tre", 1),
        ("cryo_soft", 1),
        ("plaexpl_tre", 5),
    ];
    ui.prepare(
        parts
            .iter()
            .chain(&effects)
            .map(|&(key, _)| ui.symbols[key]),
    )?;
    for (name, clips, cols, size) in [
        ("breakage", effects.as_slice(), 4, TILE * 2),
        ("debris", parts.as_slice(), 5, 48),
    ] {
        let len = clips.iter().map(|p| u32::from(p.1)).sum::<u32>();
        let mut sheet = RgbaImage::new(cols * size, len.div_ceil(cols) * size);
        let mut slot = 0;
        for &(key, len) in clips {
            let n = ui.symbols[key];
            ensure!(count(ui, n) == len, "unexpected {key} timeline");
            let [l, _, t, _] = ui.bounds(n, false)?;
            let x = ((l + size as f64 / 2.) * ZOOM).round_ties_even() as i64;
            let y = ((t + size as f64 / 2.) * ZOOM).round_ties_even() as i64;
            for frame in 1..=len {
                let image = ui.image(n, frame)?;
                let side = size * ZOOM as u32;
                ensure!(
                    x >= 0
                        && y >= 0
                        && x + image.width() as i64 <= side as i64
                        && y + image.height() as i64 <= side as i64,
                    "clipped debris {key}"
                );
                let mut tile = RgbaImage::new(side, side);
                imageops::replace(&mut tile, &image, x, y);
                imageops::replace(
                    &mut sheet,
                    &natural(&tile),
                    (slot % cols * size).into(),
                    (slot / cols * size).into(),
                );
                slot += 1;
            }
        }
        sheet.save(png(out, name))?;
    }
    Ok(())
}
