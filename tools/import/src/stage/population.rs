use super::*;

pub const SLIMES: &[&str] = &["slime", "cryoslime", "pinkslime"];
pub const MERCENARIES: &[&str] = &["merc1", "merc2", "merc3", "merc4", "merc5"];
pub const ALICORNS: &[&str] = &["alicorn1", "alicorn2", "alicorn3"];
pub const ENCLAVE: &[&str] = &["encl1", "encl2", "encl3", "encl4"];
pub const COMMANDERS: &[&str] = &["bossencl1", "bossencl2", "bossencl3"];
pub const BLOAT_KING: &[&str] = &["bloat7", "bloat8", "bloat9", "bloat10"];

// Only species with animation and behaviour may enter the encounter pool.
// Fixed bosses still contribute drop rules, music and unit animations.
macro_rules! species {
    ([$($roll:literal),*],[$($fixed:literal),*])=>{
        pub const CREATURES:&[&str]=&[$($roll),*];
        pub const SPECIES:&[&str]=&[$($roll,)* $($fixed),*];
    }
}
species!(
    [
        "tarakan",
        "rat",
        "bloat0",
        "bloat1",
        "bloat2",
        "bloat3",
        "bloat4",
        "bloat5",
        "bloat6",
        "bloat7",
        "bloat8",
        "bloat9",
        "bloat10",
        "molerat",
        "scorp1",
        "scorp2",
        "ebloat",
        "bloodwing",
        "slime",
        "zombie0",
        "roller",
        "roller2",
        "msp",
        "spritebot",
        "robobrain",
        "protect",
        "protect1",
        "gutsy",
        "gutsy1",
        "fish1",
        "fish2",
        "ant1",
        "ant2",
        "ant3",
        "cryoslime",
        "pinkslime",
        "bossraider",
        "scorp3",
        "zombie1",
        "zombie2",
        "zombie3",
        "zombie4",
        "zombie5",
        "zombie6",
        "zombie7",
        "zombie8",
        "zombie9",
        "necros",
        "fish3",
        "bloodwing2",
        "transmitter",
        "spectre",
        "raider1",
        "raider2",
        "raider3",
        "raider4",
        "raider5",
        "raider6",
        "raider7",
        "raider8",
        "raider9",
        "eant",
        "vortex",
        "eqd",
        "sentinel",
        "bossalicorn",
        "scythe",
        "slaver1",
        "slaver2",
        "slaver3",
        "slaver4",
        "slaver5",
        "slaver6",
        "zebra1",
        "zebra2",
        "zebra3",
        "zebra4",
        "zebra5",
        "ranger1",
        "ranger2",
        "ranger3",
        "dron1",
        "dron2",
        "dron3",
        "merc1",
        "merc2",
        "merc3",
        "merc4",
        "merc5",
        "alicorn1",
        "alicorn2",
        "alicorn3",
        "encl1",
        "encl2",
        "encl3",
        "encl4",
        "hellhound1",
        "ttur",
        "dront"
    ],
    [
        "bossraider1",
        "bossultra",
        "bossnecr",
        "bossdron",
        "bossencl1",
        "bossencl2",
        "bossencl3",
        "thunderhead",
        "destr1"
    ]
);

pub fn placement(name: &str) -> Option<&'static str> {
    Some(match name {
        "robobrain" => "robot",
        "roller2" => "roller",
        "destr1" => "stolp",
        "fish1" | "fish2" | "fish3" => "fish",
        "bloodwing2" => "bloodwing",
        "transmitter" => "transm",
        "dron1" | "dron2" | "dron3" => "dron",
        n if SLIMES.contains(&n) => "slime",
        n if BLOAT_KING.contains(&n) => "bloat",
        _ => return None,
    })
}
pub(super) fn unit_id(name: &str) -> &str {
    match name {
        "bossraider1" => "bossraider",
        n if COMMANDERS.contains(&n) => "bossencl",
        n => n,
    }
}
fn ancestors<'a>(data: &'a Node, name: &str, constructor: bool) -> Result<Vec<&'a Node>> {
    let mut chain = vec![];
    let mut name = name;
    while !name.is_empty() {
        ensure!(
            !chain.iter().any(|n: &&Node| n.id() == name),
            "cyclic unit ancestry at {name}"
        );
        let n = data.def("unit", name)?;
        chain.push(n);
        name = n.or(
            "parent",
            if constructor && BLOAT_KING.contains(&name) {
                "bloat"
            } else {
                ""
            },
        );
    }
    chain.reverse();
    Ok(chain)
}
pub fn unit_layers<'a>(data: &'a Node, name: &str) -> Result<Vec<&'a Node>> {
    ancestors(data, unit_id(name), true)
}
pub(super) fn params(data: &Node, unit: &Node, section: &str) -> Result<Node> {
    Ok(overlay(
        ancestors(data, unit.id(), false)?
            .into_iter()
            .flat_map(|n| n.named(section)),
    ))
}
pub(super) fn music(data: &Node) -> Result<Vec<Row>> {
    let mut rows = vec![];
    for name in SPECIES
        .iter()
        .copied()
        .chain(words("turret0 turret1 turret2 turret3 turret4 turret5"))
    {
        let snd = overlay(
            unit_layers(data, name)?
                .into_iter()
                .flat_map(|u| u.named("snd")),
        );
        if !snd.attr("music").is_empty() {
            rows.push(row![name, snd.attr("music"), snd.int("musicp", 1)?]);
        }
    }
    Ok(rows)
}
pub(super) fn dynamic(spec: &Node, obj: &Node) -> bool {
    if spec.tip() == "unit"
        && (!obj.children.is_empty()
            || obj.has("weap")
            || words("uid qid name hero ai on turn pole dis fraction hpmult multhp emit")
                .any(|k| !obj.attr(k).is_empty()))
    {
        return false;
    }
    let class = spec.attr("cl");
    if class == "UnitTrigger" && !obj.attr("allid").is_empty() {
        return false;
    }
    spec.tip() == "up"
        || spec.tip() == "unit"
            && !one_of(
                class,
                "UnitNPC UnitPonPon UnitDamager UnitTurret UnitTrap UnitCaptive",
            )
}
pub(super) fn object(id: &str, code: &str, fields: &[(&str, &str)]) -> Node {
    let mut n = Node {
        tag: "obj".into(),
        ..Default::default()
    };
    for (k, v) in [("id", id), ("code", code), ("x", "0"), ("y", "0")]
        .into_iter()
        .chain(fields.iter().copied())
    {
        n.set(k, v)
    }
    n
}
pub(super) fn points(dir: &Path, room: &Node, places: &[loot::Placement<'_>]) -> Result<()> {
    let enemy = room.sub("options").attr("entip");
    let mut rows = vec![];
    for &loot::Placement { obj, spec, .. } in places {
        let code = obj.attr("code");
        if spec.tip() == "box" && obj.attr("transm") == "1" && spec.int("wall", 0)? == 0 {
            rows.push(row![
                enemy,
                code,
                "transm",
                obj.attr("x"),
                obj.attr("y"),
                spec.one("size"),
                "",
                0,
                if spec.has("shelf") { "always" } else { "width" },
                0,
                ""
            ]);
        }
        if !dynamic(spec, obj) {
            continue;
        }
        ensure!(
            obj.has_only("code id x y tr dig allid turn left") && obj.children.is_empty(),
            "unsupported population point {:?}",
            obj.attrs
        );
        let marker = if spec.attr("cl") == "UnitTrigger" {
            spec.attr("cid")
        } else {
            obj.id()
        };
        let mines = obj.id() == "mines";
        for dx in if mines { &[0, 2, 4][..] } else { &[0][..] } {
            let code = if *dx == 0 {
                code.to_owned()
            } else {
                format!("{code}/{dx}")
            };
            rows.push(row![
                enemy,
                code,
                if marker == "mines" { "mine" } else { marker },
                obj.int("x", 0)? + dx,
                obj.attr("y"),
                if mines { "1" } else { spec.one("size") },
                obj.attr("tr"),
                obj.z("dig"),
                "",
                obj.or("turn", if obj.attr("left") == "1" { "-1" } else { "0" }),
                obj.attr("allid")
            ]);
        }
    }
    write(
        dir,
        "population",
        "enemy code id x y span variant dig shelf facing group",
        rows,
    )
}
pub(super) fn encounters(data: &Node, residents: bool, trials: bool) -> Result<Node> {
    let mut room = Node::default();
    let items = &mut room.children;
    for &id in CREATURES {
        let source = data.def("unit", id)?;
        let parent = placement(id).unwrap_or_else(|| source.or("parent", source.or("cont", id)));
        items.push(object(parent, id, &[("cid", id)]));
    }
    for (marker, ids) in [
        ("trap", "mtrap"),
        ("mine", "hmine mine plamine impmine zebmine balemine"),
        ("turret", "turret0"),
        ("landturret", "turret1"),
        ("cturret", "turret4"),
        ("trlaser", "triglaser"),
        ("trplate", "trigplate"),
        ("trridge", "trigridge"),
        ("trcans", "trigcans"),
        ("damgren", "damgren"),
        ("damshot", "damshot"),
        ("expl1", "damexpl1"),
    ] {
        items.extend(words(ids).map(|id| object(marker, id, &[("cid", id)])));
    }
    if residents {
        for frame in 1..=33 {
            items.push(object(
                "stabpon",
                &format!("stabpon/{frame}"),
                &[("tr", &frame.to_string())],
            ));
        }
    }
    for id in words("xp tcloud1 pcloud1 checkpoint player").chain(
        data.named("obj")
            .filter(|n| n.tip() == "checkpoint" && n.id() != "checkpoint")
            .map(Node::id),
    ) {
        items.push(object(id, id, &[]));
    }
    if trials {
        for door in ["doorprob", "doorboss"] {
            items.push(object(door, door, &[("time", "20")]));
        }
    }
    Ok(room)
}
