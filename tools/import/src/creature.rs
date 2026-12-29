//! Bind the species in the gameplay tables to their clips and detachable equipment.
use crate::{
    stage::{Fields, *},
    swf::{self, Movie},
    xml::Node,
};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeMap;

pub const BURSTS: &[&str] = &[
    "bloodblast",
    "bloodblast2",
    "necrblast",
    "necrblast2",
    "necrblast3",
    "baleblast",
    "radioblast",
    "sparkleexpl",
];
const THUNDER: &[&str] = &[
    "ttweap1", "ttweap2", "ttweap3", "ttweap4", "ttweap5", "ttweap6",
];

pub fn body(name: &str, unit: &Node) -> String {
    match name {
        "bossraider" => "visualRaiderBoss2",
        "bossraider1" => "visualRaiderBoss",
        "sentinel" => "visualSentinel",
        "bossultra" => "visualUltraSentinel",
        "scythe" => "visualScythe",
        "transmitter" => "visualTransmitter",
        "spectre" => "visualSpectre",
        key if BLOAT_KING.contains(&key) => return format!("visualBloat{}", &key[5..]),
        _ => unit.child("vis").unwrap_or(unit).attr("vclass"),
    }
    .into()
}

pub fn turret_profiles(data: &Node) -> Vec<u16> {
    let mut ids: Vec<_> = data
        .named("weapon")
        .filter_map(|w| w.id().strip_prefix("turret")?.parse().ok())
        .collect();
    ids.sort_unstable();
    ids
}

fn choices(data: &Node, key: &str) -> Result<Vec<Node>> {
    let weapon = |name: &str, secondary: bool| {
        let mut w = Node::default();
        w.set("id", name);
        if secondary {
            w.set("f", 1);
        }
        w
    };
    let list = |names: &[&str]| {
        names
            .iter()
            .map(|name| weapon(name, false))
            .collect::<Vec<_>>()
    };
    let unit = data.def("unit", key)?;
    let grenades = unit.named("un").any(|n| n.has("grenader"));
    Ok(match key {
        "ttur" | "dront" => list(THUNDER),
        n if ENCLAVE.contains(&n) => grenades
            .then(|| weapon("mercgr", true))
            .into_iter()
            .collect(),
        "bossnecr" => list(&["necrbullet"]),
        "bossalicorn" => list(&["alilight2", "aliblade", "alipsy2", "alimray"]),
        "alicorn3" => vec![weapon("alilight", false), weapon("alipsy", true)],
        n if ALICORNS.contains(&n) => list(&["alilight"]),
        _ if unit.attr("parent") == "ranger" => unit
            .named("w")
            .filter(|w| {
                w.has("f")
                    || data
                        .find("weapon", w.id())
                        .is_some_and(|p| p.sub("char").has("damexpl"))
            })
            .cloned()
            .collect(),
        n if MERCENARIES.contains(&n) => unit
            .named("w")
            .filter(|w| grenades && w.has("f"))
            .cloned()
            .collect(),
        "spritebot" => list(&["robolaser"]),
        "ant3" => list(&["antfire"]),
        _ if unit.attr("parent") == "zombie" => match unit.sub("un").attr("ss") {
            "3" => list(&["zombivenom"]),
            "4" => list(&["zombiacid"]),
            "7" => list(&["zombinecro"]),
            "8" => list(&["zombipink"]),
            _ => vec![],
        },
        _ => {
            let mut names: Vec<_> = unit.named("w").cloned().collect();
            match key {
                "gutsy1" => names.push(weapon("robofire", true)),
                "bossultra" => names.push(weapon("robogatp2", true)),
                _ => {}
            }
            names
        }
    })
}

fn attachments(data: &Node) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for id in THUNDER {
        names.push(data.def("weapon", id)?.sub("vis").attr("vweap").to_owned());
    }
    names.push("visencl".into());
    names.extend(COMMANDER_GEAR.iter().map(|k| format!("vis{k}")));
    names.extend(
        [
            "visShit",
            "visShit2",
            "visalilight",
            "visShit3",
            "visbloodlight",
            "visalimray",
        ]
        .map(str::to_string),
    );
    names.extend((1..=MERCENARIES.len()).map(|i| format!("visualGrifArm{i}")));
    for id in ["eqd", "sentinel", "bossultra"] {
        for weapon in choices(data, id)? {
            if let Some(key) = data
                .def("weapon", weapon.id())?
                .sub("vis")
                .get("vweap")
                .filter(|s| !s.is_empty())
            {
                names.push(key.into())
            }
        }
    }
    Ok(names)
}

pub fn symbol(ui: &Movie, part: &Node) -> Result<u16> {
    let name = part.attr("vis");
    match name.split_once('/') {
        Some((root, sub)) => Ok(ui.child(ui.symbols[root], sub)?.0),
        None => ui
            .symbols
            .get(name)
            .copied()
            .with_context(|| format!("missing clip {name}")),
    }
}

pub fn parts(data: &Node, ui: &Movie) -> Result<BTreeMap<String, Node>> {
    let mut parts: BTreeMap<_, _> = data
        .named("part")
        .map(|p| (p.id().to_owned(), p.clone()))
        .collect();
    for id in attachments(data)? {
        let mut p = Node::default();
        p.set("id", &id);
        p.set("vis", &id);
        parts.insert(id, p);
    }
    let arc = data.def("part", "moln")?;
    for attachment in ["len", "fl"] {
        let mut p = arc.clone();
        p.set("vis", format!("{}/{attachment}", arc.attr("vis")));
        p.set("id", format!("moln_{attachment}"));
        symbol(ui, &p)?;
        parts.insert(p.id().to_owned(), p);
    }
    Ok(parts)
}

pub fn flight_states(ui: &Movie, symbol: &str) -> Result<Vec<(String, u16, [f64; 6])>> {
    let root = ui.symbols[symbol];
    let layers = swf::placements(&ui.sprites[&root], false)?;
    let &[(body, outer)] = layers.as_slice() else {
        anyhow::bail!("expected flight clip in {symbol}")
    };
    let sprite = &ui.sprites[&body];
    let labels = swf::labels(sprite)?;
    if labels.is_empty() {
        return Ok(vec![("fly".into(), body, outer.array())]);
    }
    let clips = swf::placements(sprite, false)?;
    ensure!(clips.len() == labels.len(), "flight pose count in {symbol}");
    Ok(labels
        .into_iter()
        .map(|(key, index)| {
            let (clip, inner) = clips[index as usize - 1];
            let (x, y) = outer.apply(inner.x, inner.y);
            (key, clip, [outer.sx, 0., 0., outer.sy, x, y])
        })
        .collect())
}

use crate::Context;
use image::RgbaImage;
use std::{fs, path::PathBuf};

mod units;

struct Sheets<'a> {
    dir: PathBuf,
    bank: BTreeMap<String, swf::Bitmap>,
    originals: &'a mut swf::Originals,
}

impl<'a> Sheets<'a> {
    fn load(cx: &Context, originals: &'a mut swf::Originals) -> Result<Self> {
        let mut bank = BTreeMap::new();
        for file in ["sprite", "sprite1"] {
            let movie = Movie::open(cx, file)?;
            let mut images = movie.bitmaps()?;
            for (key, id) in movie.symbols {
                if let Some(image) = images.remove(&id) {
                    bank.insert(key, image);
                }
            }
        }
        let dir = cx.out.join("art/creatures");
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            bank,
            originals,
        })
    }
    fn image(&self, name: &str) -> Result<RgbaImage> {
        self.bank
            .get(name)
            .with_context(|| format!("no sprite {name}"))?
            .decode()
    }

    // Only untouched strips retain the original JPEG. Crops and grids are PNGs.
    fn save(&mut self, name: &str, blit: &str, image: &RgbaImage) -> Result<()> {
        image.save(self.dir.join(format!("{name}.png")))?;
        self.bank[blit].retain_jpeg(format!("creatures/{name}.rgba"), image, self.originals);
        Ok(())
    }
}

mod effects;
pub fn run(cx: &Context, assets: &crate::Assets, originals: &mut swf::Originals) -> Result<()> {
    let crate::Assets { ui, data, .. } = assets;
    let mut sheets = Sheets::load(cx, originals)?;
    units::run(cx, data, ui, &mut sheets)?;
    effects::run(data, ui, &mut sheets)
}
