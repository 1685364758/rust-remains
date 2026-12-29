use super::*;
use crate::{art::pixels::resize, vector};
use image::imageops;
use std::{collections::BTreeSet, path::Path};

const PARTICLES:&str="red green blood gblood pblood bloodexpl1 bloodexpl2 bloodexpl3 miniexpl shmatok bloat_kap noise bum buma bumn die_spark gold_spark bubble
stun discharge burn flame plakap krupa metal poison unlock schep vsos lift laser plasma spark pole blue_spark green_spark orange_spark fake expl explw iskr_bul iskr
tele teleport telered redray gas acidexpl acidkap plaexpl slow impexpl iceexpl snow balefire fireexpl flare fire acid black pinkgas pinkplevok necronoise blind magsymbol electro
zzz pole2 magrun iskr_wall bur plav";

#[derive(Clone, Copy, Default)]
struct Layout {
    w: u32,
    h: u32,
    x: f64,
    y: f64,
    count: u32,
    scale: f64,
}

// Compose directly into the target grid. A long blast can exceed the GPU
// width limit even when its frames fit comfortably in a square texture.
fn sheet(ui: &Movie, id: u16, limit: u32) -> Result<(RgbaImage, Layout)> {
    let frames = swf::u16(&ui.sprites[&id][2..]) as u32;
    let count = frames.min(limit);
    let [l, r, t, b] = ui.bounds(id, false)?;
    let first = ui.image(id, 1)?;
    let (width, height) = first.dimensions();
    if frames == 1 {
        return Ok((
            first,
            Layout {
                w: width,
                h: height,
                x: -l * 2.,
                y: -t * 2.,
                count,
                scale: 0.5,
            },
        ));
    }
    let (w, h) = (width + 2, height + 2);
    let x = 1. - width as f64 * l / (r - l);
    let y = 1. - height as f64 * t / (b - t);
    let wide = w * count > 8192;
    let ratio: f64 = if wide && w * count * h > 8192 * 1024 {
        0.5
    } else {
        1.
    };
    let (w, h) = (
        (w as f64 * ratio).ceil() as u32,
        (h as f64 * ratio).ceil() as u32,
    );
    let cols = if wide {
        (8192 / w).min(((count * h) as f64 / w as f64).sqrt().ceil() as u32)
    } else {
        count
    };
    ensure!(
        cols > 0 && count.div_ceil(cols) * h <= 8192,
        "oversize particle {id}"
    );
    let mut sheet = RgbaImage::new(w * cols, h * count.div_ceil(cols));
    for i in 0..count {
        let other;
        let frame = if i == 0 {
            &first
        } else {
            other = ui.image(id, i as u16 + 1)?;
            &other
        };
        let ox = (i % cols * w) as i64;
        let oy = (i / cols * h) as i64;
        if ratio == 1. {
            imageops::replace(&mut sheet, frame, ox + 1, oy + 1);
        } else {
            let mut cell = RgbaImage::new(width + 2, height + 2);
            imageops::replace(&mut cell, frame, 1, 1);
            imageops::replace(&mut sheet, &resize(&cell, w, h), ox, oy);
        }
    }
    Ok((
        sheet,
        Layout {
            w,
            h,
            x: x * ratio,
            y: y * ratio,
            count,
            scale: 0.5 / ratio,
        },
    ))
}

fn particle(ui: &Movie, sheets: &mut Sheets, p: &Node) -> Result<Row> {
    let id = p.id();
    let (layout, columns) = if let Some(key) = p.get("blit") {
        let image = sheets.image(key)?;
        let (w, h) = (
            p.attr("blitx").parse::<u32>()?,
            p.attr("blity").parse::<u32>()?,
        );
        ensure!(
            image.width().is_multiple_of(w) && image.height() == h,
            "invalid effect {id}"
        );
        let count = image.width() / w;
        sheets.save(id, key, &image)?;
        (
            Layout {
                w,
                h,
                x: w as f64 / 2.,
                y: h as f64 / 2.,
                count,
                scale: 1.,
            },
            count,
        )
    } else {
        let limit = if p.int("anim", 0)? != 0 && !p.has("rliv") {
            p.attr("minliv").parse()?
        } else {
            u32::MAX
        };
        let (image, layout) =
            sheet(ui, symbol(ui, p)?, limit).with_context(|| format!("particle {id}"))?;
        image.save(sheets.dir.join(format!("{id}.png")))?;
        (layout, image.width() / layout.w)
    };
    let Layout {
        w,
        h,
        x,
        y,
        count,
        scale,
    } = layout;
    let blend = match p.attr("blend") {
        s @ ("screen" | "multiply") => s,
        _ => "normal",
    };
    let mut values = row![
        id,
        w,
        h,
        real(x),
        real(y),
        scale,
        count,
        columns,
        p.attr("maxkol") == "1",
        p.or("minliv", "20")
    ];
    values.extend(["rliv", "grav", "minv", "rv", "dy", "rot", "anim"].map(|k| p.z(k).into()));
    values.extend(row![p.has("alph") as u8, p.or("sloy", "3")]);
    values.extend(["rgrav", "rdx", "rdy", "rsc", "rx", "ry"].map(|k| p.z(k).into()));
    values.extend(row![
        blend,
        p.one("brake"),
        p.z("water"),
        p.has("ctrans"),
        p.one("blitd"),
        p.has("prealph")
    ]);
    Ok(values)
}

fn turrets(data: &Node, ui: &Movie, dir: &Path) -> Result<Vec<(String, u16)>> {
    let mut rows = Vec::new();
    let mut barrel = 0;
    for i in 0..6 {
        let name = format!("turret{i}");
        let unit = data.def("unit", &name)?;
        let root = ui.symbols[unit.sub("vis").attr("vclass")];
        let base = swf::placements(&ui.sprites[&root], false)?[0].0;
        let (arm, m) = ui.child(base, "puha")?;
        barrel = arm;
        let physics = unit.sub("phis");
        let motion = unit.sub("move");
        let mass = physics.attr("massa");
        let mut values = row![
            name,
            i,
            real(m.x),
            real(-m.y),
            unit.sub("snd").attr("die"),
            mass,
            physics.or("massafix", mass),
            motion.attr("fixed") == "1",
            motion.z("damwall"),
            motion.one("knocked")
        ];
        values.extend(
            ["armor", "marmor", "armorhp", "aqual", "damage", "tipdam"]
                .map(|k| unit.sub("comb").z(k).into()),
        );
        values.extend(
            ["fire", "cryo", "spark", "expl", "acid"].map(|k| unit.sub("vulner").one(k).into()),
        );
        rows.push(values);
    }
    write(
        dir,
        "turrets",
        "id body x y sound mass mount_mass fixed damwall knocked armor magic_armor armor_hp armor_chance damage contact fire cryo spark explosive acid",
        rows,
    )?;
    let mut movie = vector::Movie::new(ui)?;
    turret_profiles(data)
        .into_iter()
        .map(|profile| {
            let clip = movie.child_clip(barrel, profile)?;
            Ok((
                format!("turret{profile}"),
                swf::u16(&ui.sprites[&clip][2..]),
            ))
        })
        .collect()
}

struct Attack<'a> {
    species: &'a str,
    weapon: &'a Node,
    choice: Node,
    recoil: u16,
    symbol: String,
}

fn attacks<'a>(data: &'a Node, ui: &Movie, dir: &Path) -> Result<Vec<Attack<'a>>> {
    let mut items = Vec::new();
    let mut add = |species: &'a str, weapon: &'a Node, choice: Node, recoil: u16| {
        let model = weapon.id();
        let symbol = match weapon.sub("vis").attr("vbul") {
            _ if weapon.attr("punch") == "1" => String::new(),
            "" if matches!(model, "roboplagr" | "mercgr" | "drongr") => format!("vis{model}"),
            "" => "visualBullet".into(),
            vis => format!("visbul{vis}"),
        };
        items.push(Attack {
            species,
            weapon,
            choice,
            recoil,
            symbol,
        });
    };
    for &key in CREATURES
        .iter()
        .chain(&["bossultra", "bossnecr", "bossdron"])
    {
        let parent = data.def("unit", key)?.attr("parent");
        if matches!(parent, "bloat" | "ranger" | "zombie")
            || matches!(
                key,
                "ant3"
                    | "spritebot"
                    | "gutsy"
                    | "gutsy1"
                    | "protect"
                    | "protect1"
                    | "robobrain"
                    | "eqd"
                    | "sentinel"
                    | "bossultra"
                    | "bossalicorn"
                    | "bossnecr"
                    | "dron1"
                    | "dron2"
                    | "dron3"
                    | "bossdron"
                    | "ttur"
                    | "dront"
            )
            || [BLOAT_KING, SLIMES, ALICORNS, MERCENARIES, ENCLAVE]
                .iter()
                .any(|group| group.contains(&key))
        {
            for choice in choices(data, key)? {
                add(key, data.def("weapon", choice.id())?, choice, 0);
            }
        }
    }
    for unit in data
        .named("unit")
        .filter(|u| u.attr("cont") == "scorp" && CREATURES.contains(&u.id()))
    {
        let id = unit.id();
        let model = if id == "scorp1" { "scorp" } else { id };
        add(
            id,
            data.def("weapon", &format!("{model}punch"))?,
            Node::default(),
            0,
        );
    }
    for (&key, &model) in COMMANDERS.iter().zip(COMMANDER_GEAR) {
        add(key, data.def("weapon", model)?, Node::default(), 0);
    }
    for (model, frames) in turrets(data, ui, dir)? {
        add(
            "turret",
            data.def("weapon", &model)?,
            Node::default(),
            frames,
        );
    }
    Ok(items)
}

impl Attack<'_> {
    fn row(&self, data: &Node, ui: &Movie, layout: Layout) -> Result<Row> {
        let w = self.weapon;
        let model = w.id();
        let owner = self.species;
        let display = w.sub("char");
        let motion = w.sub("phis");
        let sound = w.sub("snd");
        let vis = w.sub("vis");
        let extra = w.sub("dop");
        let ammo = w.sub("ammo");
        let effect = extra.attr("effect");
        let punch = w.attr("punch") == "1";
        let flare = vis.or("flare", vis.attr("vbul"));
        let flare = if data.find("part", flare).is_some() {
            flare
        } else {
            ""
        };
        let spring = vis.int("spring", 1)?;
        let stretch = if spring == 1 {
            "speed"
        } else if spring >= 2
            && !self.symbol.is_empty()
            && ui
                .children(ui.symbols[&self.symbol])?
                .iter()
                .any(|(name, _, _)| name.as_deref() == Some("laser"))
        {
            "beam"
        } else {
            "fixed"
        };
        // Keep constructor adjustments local to the wielder. The same model can
        // also appear in the player's arsenal and retain its original stats.
        let commander = COMMANDERS.contains(&owner);
        let launcher = commander && model == "mlau";
        let mut splash = display.num("damexpl", 0.)?;
        if launcher {
            splash *= 0.6;
        }
        if model == "robomlau" && data.def("unit", owner)?.attr("parent") == "ranger" {
            splash *= 0.8;
        }
        let capacity = ammo.int("holder", 0)? / if commander { ammo.int("rashod", 1)? } else { 1 };
        let mount = if matches!(
            owner,
            "eqd" | "sentinel" | "bossultra" | "bossalicorn" | "ttur" | "dront"
        ) {
            vis.attr("vweap")
        } else {
            ""
        };
        let c = &self.choice;
        Ok(row![
            owner,
            self.symbol,
            layout.w,
            layout.h,
            layout.x,
            layout.y,
            0.5,
            display.z("damage"),
            display.z("tipdam"),
            display.attr("rapid"),
            if launcher { "12" } else { motion.attr("speed") },
            motion.or("grav2", motion.z("grav")),
            motion.z("deviation"),
            if punch {
                "m_med"
            } else {
                sound.or("shoot", sound.attr("prep"))
            },
            layout.count,
            c.one("ch"),
            c.z("dif"),
            c.has("f") as u8,
            self.recoil,
            model,
            mount,
            if launcher { "0.6" } else { motion.z("accel") },
            display.z("expl"),
            splash,
            if punch { "5" } else { display.z("time") },
            display.one("kol"),
            display.one("explkol"),
            display.z("prep"),
            motion.z("drot"),
            motion.z("drot2"),
            motion.z("navod"),
            effect,
            if effect.is_empty() {
                "0"
            } else {
                extra.one("ch")
            },
            if effect.is_empty() {
                "0"
            } else {
                extra.z("damage")
            },
            capacity,
            if launcher { "30" } else { ammo.z("reload") },
            motion.z("flame"),
            display.z("destroy"),
            display.z("prec"),
            display.z("knock"),
            display.z("pier"),
            extra.z("probiv"),
            display.one("crit"),
            display.z("critdam"),
            vis.z("tipdec"),
            flare,
            w.tip() != "4" && !vis.has("phisbul"),
            vis.has("shell"),
            punch,
            motion.has("distexpl"),
            motion.has("volna"),
            stretch,
            vis.has("bulanim")
        ])
    }
}

pub(super) fn run(data: &Node, ui: &Movie, sheets: &mut Sheets) -> Result<()> {
    let parts = parts(data, ui)?;
    let mut ids: Vec<_> = PARTICLES.split_whitespace().map(str::to_owned).collect();
    ids.extend(attachments(data)?);
    ids.extend(["moln_len".into(), "moln_fl".into()]);
    let attacks = attacks(data, ui, &sheets.dir)?;
    let shots: BTreeSet<_> = attacks
        .iter()
        .map(|a| a.symbol.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    let sprites = ids
        .iter()
        .map(|k| &parts[k])
        .filter(|p| p.has("vis"))
        .map(|p| symbol(ui, p))
        .collect::<Result<Vec<_>>>()?;
    ui.prepare(
        sprites
            .into_iter()
            .chain(shots.iter().map(|s| ui.symbols[*s])),
    )?;
    let mut layouts = BTreeMap::from([("", Layout::default())]);
    for key in shots {
        let (image, layout) =
            sheet(ui, ui.symbols[key], u32::MAX).with_context(|| format!("projectile {key}"))?;
        image.save(sheets.dir.join(format!("{key}.png")))?;
        layouts.insert(key, layout);
    }
    let rows = attacks
        .iter()
        .map(|a| a.row(data, ui, layouts[a.symbol.as_str()]))
        .collect::<Result<Vec<_>>>()?;
    write(
        &sheets.dir,
        "secretions",
        "id symbol width height ax ay scale damage kind delay speed gravity spread sound frames chance level secondary recoil model mount acceleration radius splash lifetime count pulses warmup turn tracking_turn guidance effect effect_chance effect_power capacity reload stream destroy precision knock penetration pierce crit crit_damage decal flare screen shell punch airburst wave stretch animated",
        rows,
    )?;
    let rows = ids
        .iter()
        .map(|key| particle(ui, sheets, &parts[key]))
        .collect::<Result<Vec<_>>>()?;
    write(
        &sheets.dir,
        "effects",
        "id w h ax ay scale count columns cloud minliv rliv grav minv rv dy rot anim alph sloy rgrav rdx rdy rsc rx ry blend brake water tint frame_step fade_in",
        rows,
    )?;
    for name in ["phoenix", "owl"] {
        let unit = data.def("unit", name)?;
        let vis = unit.sub("vis");
        let image = sheets.image(vis.attr("blit"))?;
        let fly = unit.def("blit", "fly")?;
        let columns = fly.int("ff", 0)? + fly.int("len", 0)?;
        let w = columns as u32 * vis.attr("sprX").parse::<u32>()?;
        let h = vis.attr("sprY").parse::<u32>()?;
        ensure!(
            w <= image.width() && h == image.height(),
            "incomplete pet animation {name}"
        );
        imageops::crop_imm(&image, 0, 0, w, h)
            .to_image()
            .save(sheets.dir.join(format!("{name}.png")))?;
    }
    Ok(())
}
