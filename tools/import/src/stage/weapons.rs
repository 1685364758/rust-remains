use super::*;

pub fn direct_weapons(data: &Node) -> impl Iterator<Item = &Node> {
    data.named("weapon")
        .filter(|n| matches!(n.tip(), "2" | "3") || n.tip() == "5" && !n.has("spell"))
}
pub fn variants(node: &Node, tag: &str, tier: usize) -> Node {
    overlay(
        node.named(tag)
            .enumerate()
            .filter(|(i, _)| *i == 0 || *i == tier)
            .map(|(_, n)| n),
    )
}
fn status(data: &Node, e: &Node) -> Result<Row> {
    let name = match e.attr("effect") {
        "" | "cut" => return Ok(row!["", 0, 0, 0]),
        "poison" => return Ok(row!["poison", e.one("ch"), 0, e.attr("damage")]),
        "igni" => "burning",
        "blind" => "blindness",
        "ice" => "freezing",
        "acid" => "chemburn",
        v => bail!("unknown weapon effect {v}"),
    };
    let rule = data.def("eff", name)?;
    let power = match name {
        "blindness" => rule.def("sk", "precMultCont")?.attr("v1"),
        "freezing" => rule.def("sk", "tormoz")?.attr("v1"),
        _ => e.or("damage", rule.attr("val")),
    };
    Ok(row![name, e.one("ch"), rule.attr("t"), power])
}
pub(super) fn stage(dir: &Path, data: &Node, game: &Node) -> Result<()> {
    let mut loops = BTreeMap::new();
    for snd in data
        .named("weapon")
        .flat_map(|w| w.named("snd"))
        .filter(|s| s.has("prep"))
    {
        let (id, t1, t2) = (snd.attr("prep"), snd.int("t1", 0)?, snd.int("t2", 0)?);
        if (t1, t2) == (0, 0) {
            continue;
        }
        ensure!(
            t1 >= 0 && t2 >= t1 + 500 && *loops.entry(id).or_insert((t1, t2)) == (t1, t2),
            "invalid sustain markers {id}"
        );
    }
    write(
        dir,
        "weapon_loops",
        "id t1 t2",
        loops.into_iter().map(|(id, (a, b))| row![id, a, b]),
    )?;
    write(
        dir,
        "spells",
        "id hp magic mana cooldown distance radius dam line tele attack sustain sound",
        data.named("item").filter(|n| n.tip() == "spell").map(|n| {
            row![
                n.id(),
                n.or("hp", "300"),
                n.z("magic"),
                n.z("mana"),
                n.z("culd"),
                n.z("dist"),
                n.z("rad"),
                n.z("dam"),
                n.has("line"),
                n.has("tele"),
                n.has("atk"),
                n.has("prod"),
                n.attr("snd")
            ]
        }),
    )?;
    write(
        dir,
        "bullet_shields",
        "id chance",
        data.named("obj")
            .filter(|n| n.has("shield"))
            .map(|n| row![n.id(), n.attr("shield")]),
    )?;
    let mut swings = vec![];
    let mut toss = vec![];
    let mut ranged = vec![];
    let mut sats = vec![];
    let npc: HashSet<_> = game
        .named("npc")
        .flat_map(|n| ["weap", "weap2"].map(|k| base_id(n.attr(k))))
        .collect();
    let clubs = data.named("weapon").filter(|n| n.tip() == "1");
    let thrown = data
        .named("weapon")
        .filter(|n| n.tip() == "4" && data.find("item", n.id()).is_some_and(|i| i.tip() == "e"));
    let internal = data
        .named("weapon")
        .filter(|n| n.tip() == "0" && npc.contains(n.id()));
    for w in clubs
        .chain(direct_weapons(data))
        .chain(thrown)
        .chain(internal)
    {
        let id = w.id();
        let mode = w.sub("sats");
        for tier in 0..w.named("char").count() {
            let [a, m, v, s, e] =
                ["char", "phis", "vis", "snd", "dop"].map(|t| variants(w, t, tier));
            let club = w.tip() == "1";
            if w.tip() != "0" && !mode.has("no") {
                sats.push(row![
                    id,
                    mode.or("cons", "10"),
                    mode.one("que"),
                    a.z("prec"),
                    a.z("antiprec"),
                    m.z("deviation"),
                    e.one("vision"),
                    club,
                    mode.has("noperc") || w.tip() == "4"
                ]);
            }
            if w.tip() == "4" {
                if tier != 0 {
                    continue;
                }
                let motion = match w.z("throwtip") {
                    "0" => {
                        if m.attr("bumc") == "1" {
                            "contact"
                        } else {
                            "free"
                        }
                    }
                    "1" => {
                        if a.attr("radio") == "1" {
                            "remote"
                        } else {
                            "proximity"
                        }
                    }
                    "2" => "sticky",
                    v => bail!("unknown throw type {v}"),
                };
                let area = match a.one("expltip") {
                    "1" => "blast",
                    "2" => "cloud",
                    "3" => "spill",
                    v => bail!("unknown explosion {v}"),
                };
                let mut r = row![
                    id,
                    v.z("tipdec"),
                    a.attr("rapid"),
                    a.attr("time"),
                    m.attr("speed"),
                    m.z("deviation"),
                    a.attr("tipdam"),
                    a.attr("expl"),
                    a.attr("damexpl"),
                    a.attr("destroy"),
                    a.z("knock"),
                    s.attr("shoot"),
                    s.attr("fall"),
                    motion,
                    a.z("sens"),
                    s.attr("sens"),
                    area,
                    a.one("explkol"),
                    v.attr("visexpl") == "sparkle",
                    a.one("crit")
                ];
                r.extend(status(data, &e)?);
                toss.push(r);
                continue;
            }
            let repeat = a.or("auto", if a.int("rapid", 0)? <= 6 { "1" } else { "0" }) != "0";
            let mut r = row![
                id,
                a.attr("rapid"),
                a.attr("damage"),
                a.z("destroy"),
                a.z("knock"),
                repeat
            ];
            if club {
                let motion = match w.z("mtip") {
                    "0" => "arc",
                    "1" => "thrust",
                    "2" => "continuous",
                    v => bail!("unknown swing type {v}"),
                };
                let cut = e.attr("effect") == "cut";
                let charge = a.has("pow");
                r.extend(row![
                    m.attr("long"),
                    m.or("minlong", m.attr("long")),
                    s.attr("shoot"),
                    s.attr("hit"),
                    v.z("tipdec"),
                    v.attr("flare"),
                    w.attr("crack") == "1",
                    a.z("tipdam"),
                    a.has("combo") || !(repeat || charge),
                    charge,
                    if cut { e.z("damage") } else { "0" },
                    if cut { e.one("ch") } else { "0" },
                    motion,
                    a.z("pier"),
                    a.one("crit"),
                    a.z("critdam"),
                    s.attr("prep")
                ]);
                r.extend(status(data, &e)?);
                swings.push(r);
            } else {
                let cost = variants(w, "ammo", tier);
                let cast = if w.tip() == "5" {
                    v.or("vweap", &format!("vis{id}")).to_owned()
                } else {
                    String::new()
                };
                let count = a.int("kol", 1)?;
                let pierce = e.num("probiv", 0.)?;
                ensure!(
                    (1..=255).contains(&count) && (0.0..=1.0).contains(&pierce),
                    "invalid projectile {id}"
                );
                r.extend(row![
                    m.or("speed", "100"),
                    a.z("prec"),
                    a.z("antiprec"),
                    m.z("deviation"),
                    m.z("recoil"),
                    s.or("shoot", s.attr("prep")),
                    s.z("noise"),
                    v.or("shine", "500"),
                    a.z("tipdam"),
                    v.z("tipdec"),
                    m.z("drot"),
                    a.one("crit"),
                    a.z("critdam")
                ]);
                r.extend(status(data, &e)?);
                r.extend(row![
                    count,
                    real(pierce),
                    m.z("flame"),
                    a.z("dkol"),
                    a.z("prep"),
                    m.z("drot2"),
                    m.z("grav"),
                    m.z("accel"),
                    a.z("expl"),
                    a.z("damexpl"),
                    s.attr("prep"),
                    a.z("pier"),
                    v.attr("spring") == "3",
                    cast,
                    cost.z("magic"),
                    cost.z("mana"),
                    m.has("volna"),
                    !v.attr("visexpl").is_empty()
                ]);
                ranged.push(r);
            }
        }
    }
    write(
        dir,
        "swings",
        "id rapid damage destroy knock repeat length inset sound hit_sound decal flare crack kind combo charge bleed bleed_chance motion penetration crit crit_damage prepare status chance seconds power",
        swings,
    )?;
    write(
        dir,
        "toss",
        "id decal rapid ticks speed deviation kind radius damage force knock sound fall motion sensor warning area pulses sparkle crit status chance seconds power",
        toss,
    )?;
    write(
        dir,
        "ranged",
        "id rapid damage destroy knock repeat speed precision anti_precision deviation recoil sound noise shine kind decal turn crit crit_damage status chance seconds power count pierce stream burst warmup turn_active gravity acceleration radius splash prepare penetration spectrum cast magic mana wave custom_blast",
        ranged,
    )?;
    write(
        dir,
        "sats",
        "id cost shots precision anti_precision deviation vision melee hide_chance",
        sats,
    )
}
pub(super) fn targets(
    dir: &Path,
    data: &Node,
    species: &BTreeSet<String>,
    mechanisms: &HashSet<String>,
) -> Result<()> {
    let mut rows = vec![];
    for id in species {
        let unit = data.def("unit", population::unit_id(id))?;
        let params = population::params(data, unit, "param")?;
        if params.int("sats", 1)? <= 0 {
            continue;
        }
        let mut traits = vec![];
        for name in words("Pony Zombie Robot Insect Monster Alicorn") {
            if params.int(&name.to_lowercase(), 0)? > 0 {
                traits.push(format!("dam{name}"));
            }
        }
        let mut row = row![
            id,
            population::params(data, unit, "comb")?.one("dexter"),
            traits.join(",")
        ];
        if mechanisms.contains(id) {
            let defense = population::params(data, unit, "vulner")?;
            row.extend(row![
                defense.one("fire"),
                defense.one("cryo"),
                defense.one("spark"),
                defense.z("emp")
            ]);
        } else {
            row.extend(row!["", "", "", ""]);
        }
        rows.push(row);
    }
    write(
        dir,
        "sats_targets",
        "id dexter traits fire cryo spark emp",
        rows,
    )
}
