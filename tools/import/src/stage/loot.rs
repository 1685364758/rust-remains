use super::*;

pub const COMMANDER_GEAR: &[&str] = &["lmg", "quick", "mlau"];

/// A pool names weighted groups and direct items. Conditional counts are resolved at runtime.
pub(super) fn source(pool: &str) -> Option<(&'static str, &'static str)> {
    Some(match pool {
        "case" => ("", "money"),
        "ammo" => ("a", ""),
        "expl" | "bigexpl" => ("e compe", ""),
        "cryo" => ("", "pcryo gel"),
        "speclp" => ("", "lp_item gem1 gem2 gem3"),
        "specalc" => ("", "alc7 gem1 gem2 gem3"),
        "specweap" => ("specweap uniq", ""),
        "robocell" => ("compm", ""),
        "trash" => ("stuff", "radcookie money"),
        "food" => ("food stuff co", "radcookie herbs"),
        "fridge" => ("food", "sparklecola sars radcola herbs"),
        "cup" => (
            "compa stuff",
            "pin money kombu_comp antirad_comp antihim_comp",
        ),
        "instr" | "instr2" => ("weapon compa compw compe compm paint", "pin rep"),
        "wbattle" => ("uniq weapon a", "stealth intel_comp"),
        "wbig" => ("uniq weapon e a", "intel_comp"),
        "med" => ("med him", "pin firstaid potHP gel"),
        "med2" => ("med him", "potHP firstaid doctor surgeon gel"),
        "info" => ("compm", "disc data"),
        "table" => ("book food weapon a scheme co", "pin money dart app potm1"),
        "filecab" => ("scheme co", "pin money app"),
        "book" => ("book scheme co", "lbook gem1 gem2 gem3"),
        "bibl" => ("book scheme co", "lbook gem1 gem2 gem3 book_cm"),
        "bloat" => ("", ""),
        "chest" => ("weapon compa book a scheme", "pin bit gem1 gem2 gem3"),
        "safe" | "randomsafe" | "prizesafe" => (
            "uniq med book compp scheme",
            "sphera stealth gem1 gem2 gem3 retr runa reboot bit potMP potHP potm2 potm3",
        ),
        _ => return None,
    })
}
pub(super) fn surface<'a>(land: &Node, obj: &'a Node, spec: &Node) -> Result<&'a str> {
    if !land.has("rnd") {
        return Ok(obj.attr("sur"));
    }
    if spec.int("sur", 0)? == 0 {
        return Ok("");
    }
    Ok(match land.int("biom", 0)? {
        0 => "fan",
        2 => "lamp",
        3 => "kofe",
        _ => "",
    })
}

#[derive(Clone, Copy)]
pub(super) struct Placement<'a> {
    pub obj: &'a Node,
    pub spec: &'a Node,
    pub pool: &'a str,
    pub inactive: bool,
}
pub(super) fn placements<'a>(data: &'a Node, room: &'a Node) -> Result<Vec<Placement<'a>>> {
    let base = room.sub("options").has("base");
    room.named("obj")
        .map(|obj| {
            let spec = data.def("obj", obj.id())?;
            let pool = obj.get("cont").or_else(|| spec.get("cont"));
            Ok(Placement {
                obj,
                spec,
                pool: pool.unwrap_or(""),
                inactive: base && pool.is_some() && !obj.has("nobase"),
            })
        })
        .collect()
}
fn containers<'a>(
    places: &[Placement<'a>],
    room: &Node,
    land: &Node,
) -> Result<Vec<(&'a str, &'a str)>> {
    let mut result = vec![];
    for &Placement {
        obj,
        pool,
        inactive,
        ..
    } in places
    {
        if inactive || matches!(pool, "" | "empty" | "*") {
            continue;
        }
        ensure!(
            source(pool).is_some(),
            "unknown loot pool {pool} on {}",
            obj.id()
        );
        let pool = match pool {
            "book" if room.sub("options").attr("items") == "bibl" => "bibl",
            "safe" if obj.has("prize") => "prizesafe",
            "safe" if land.has("rnd") && land.find("prob", room.attr("name")).is_none() => {
                "randomsafe"
            }
            _ => pool,
        };
        result.push((obj.attr("code"), pool));
    }
    Ok(result)
}
pub(super) fn item<'a>(data: &'a Node, id: &str) -> Result<&'a Node> {
    ["item", "weapon", "armor"]
        .into_iter()
        .find_map(|kind| data.find(kind, id))
        .with_context(|| format!("unknown item {id}"))
}
pub(super) fn sound(node: &Node) -> &str {
    if node.tag == "weapon" {
        match node.named("snd").find_map(|s| s.get("fall")) {
            Some("falll_item") | None => "fall_item",
            Some(s) => s,
        }
    } else {
        node.or(
            "fall",
            if matches!(node.tip(), "scheme" | "book") {
                "fall_paper"
            } else {
                "fall_item"
            },
        )
    }
}
fn explicit<'a>(places: &[Placement<'a>]) -> Result<Vec<(&'a str, &'a str, i32, bool)>> {
    let mut result = vec![];
    for &Placement {
        obj,
        inactive,
        pool,
        ..
    } in places
    {
        if inactive || pool == "empty" {
            continue;
        }
        let code = obj.attr("code");
        if obj.id() == "damgren" {
            let grenade = match obj.z("tr") {
                "0" => "hgren",
                id => id,
            };
            result.extend([(code, grenade, 1, false); 3]);
        }
        for n in obj.named("item") {
            result.push((code, n.id(), n.int("kol", 1)?, n.has("imp")));
        }
    }
    Ok(result)
}
struct Gear {
    code: String,
    id: String,
    chance: f64,
    difficulty: String,
}
fn gear(
    data: &Node,
    land: Option<&Node>,
    room: &Node,
    units: Option<&HashSet<&str>>,
) -> Result<Vec<Gear>> {
    let mut out = vec![];
    if land.is_none() {
        for &name in CREATURES {
            let unit = data.def("unit", name)?;
            if !one_of(unit.attr("parent"), "raider slaver zebra ranger merc encl") {
                continue;
            }
            for w in unit.named("w").filter(|w| !w.has("f")) {
                out.push(Gear {
                    code: name.into(),
                    id: w.id().into(),
                    chance: w.num("ch", 1.)?,
                    difficulty: w.z("dif").into(),
                });
            }
        }
    }
    let mut push = |obj: &Node, id: &str, chance| {
        out.push(Gear {
            code: obj.attr("code").into(),
            id: id.into(),
            chance,
            difficulty: "0".into(),
        })
    };
    const MODELS: [&str; 5] = ["lshot", "hunt", "assr", "dartgun", "flamer"];
    for obj in room.named("obj").filter(|o| o.id() == "damshot") {
        let tr = obj.attr("tr");
        let model = tr
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| MODELS.get(i))
            .copied()
            .unwrap_or(tr);
        let choices = if matches!(tr, "" | "0") {
            &MODELS[..]
        } else {
            std::slice::from_ref(&model)
        };
        // Rolls stop on success. Give each remaining model the same chance.
        for (i, &id) in choices.iter().enumerate() {
            push(
                obj,
                if data.find("weapon", id).is_some() {
                    id
                } else {
                    "lshot"
                },
                1. / (choices.len() - i) as f64,
            );
        }
    }
    let Some(land) = land else { return Ok(out) };
    let difficulty = land.num("dif", 0.)?;
    for obj in room.named("obj") {
        let id = match obj.id() {
            "bossraider" => match obj.one("tr") {
                "1" => "carbine",
                "2" => "flamer",
                n => bail!("invalid raider equipment {n}"),
            },
            "bossencl" => *COMMANDER_GEAR
                .get((obj.int("tr", 1)? - 1) as usize)
                .context("invalid commander equipment")?,
            _ => continue,
        };
        let unique = data.def("weapon", id)?.sub("com").num("uniq", 0.)? > 0.;
        push(obj, &format!("{id}{}", if unique { "^1" } else { "" }), 1.);
    }
    for obj in room
        .named("obj")
        .filter(|o| one_of(o.id(), "raider slaver ranger zebra merc encl"))
    {
        if land.has("rnd") && units.is_some_and(|set| !set.contains(obj.attr("code"))) {
            continue;
        }
        if let Some(weapon) = obj.get("weap") {
            if !weapon.is_empty() {
                push(obj, weapon, 1.);
            }
        } else if obj.has("tr") || obj.has("cid") {
            let id = if obj.attr("cid").is_empty() {
                format!("{}{}", obj.id(), obj.attr("tr"))
            } else {
                obj.attr("cid").to_owned()
            };
            for w in data.def("unit", &id)?.named("w") {
                if w.has("f") || w.num("dif", 0.)? > difficulty {
                    continue;
                }
                let chance = w.num("ch", 1.)?;
                push(obj, w.id(), chance);
                if chance >= 1. {
                    break;
                }
            }
        }
    }
    Ok(out)
}
pub(super) fn rewards(
    dir: &Path,
    data: &Node,
    land: Option<&Node>,
    room: &Node,
    places: &[Placement<'_>],
    units: &HashSet<&str>,
    keys: &mut Keys,
) -> Result<()> {
    let mut loot = vec![];
    for (code, name, count, important) in explicit(places)? {
        let (id, tier) = split_id(name)?;
        ensure!(
            !name.contains('^') || ((1..=9).contains(&tier) && name.len() == id.len() + 2),
            "invalid loot {name} on {code}"
        );
        let n = item(data, id)?;
        keys.insert(key(&n.tag, name));
        loot.push(row![
            code,
            id,
            count,
            sound(n),
            n.tag,
            tier,
            flag(important)
        ]);
    }
    let mut equipment = vec![];
    for roll in gear(data, land, room, Some(units))? {
        let weapon = data.def("weapon", base_id(&roll.id))?;
        let mut row = row![roll.code, roll.id, real(roll.chance), sound(weapon)];
        if land.is_none() {
            row.push(roll.difficulty);
        }
        row.push(if roll.id == weapon.id() && weapon.child("com").is_some() {
            real(weapon.sub("com").num("uniq", 0.)? / 2.)
        } else {
            "0".into()
        });
        keys.insert(key("weapon", roll.id));
        equipment.push(row);
    }
    let (prefix, dif) = if let Some(land) = land {
        write(
            dir,
            "pools",
            "code pool",
            containers(places, room, land)?
                .into_iter()
                .map(|(code, pool)| row![code, pool]),
        )?;
        ("", "")
    } else {
        ("encounter_", " difficulty")
    };
    write(
        dir,
        &format!("{prefix}loot"),
        "code id count sound kind variant important",
        loot,
    )?;
    write(
        dir,
        &format!("{prefix}gear"),
        &format!("code id chance sound{dif} elite_chance"),
        equipment,
    )
}

pub(super) struct Candidate<'a> {
    node: &'a Node,
    pub id: String,
    pub weight: f64,
    pub level: f64,
    worth: i32,
}
impl<'a> Candidate<'a> {
    fn new(node: &'a Node, weight: f64, worth: i32, unique: bool) -> Result<Self> {
        let id = if unique {
            format!("{}^1", node.id())
        } else {
            node.id().into()
        };
        Ok(Self {
            node,
            id,
            weight,
            level: node.num("lvl", 0.)?,
            worth,
        })
    }
    pub fn count(&self) -> Result<i32> {
        self.node.int("kol", 1)
    }
    fn row(&self, land: &str, group: &str) -> Result<Row> {
        let n = self.node;
        Ok(row![
            land,
            group,
            n.tag,
            self.id,
            self.count()?,
            sound(n),
            real(self.weight),
            real(self.level),
            self.worth,
            n.attr("limit"),
            real(n.num("mlim", 1.)?),
            n.int("maxlim", 0)?
        ])
    }
}
pub(super) fn members<'a>(data: &'a Node, land: &Node, group: &str) -> Result<Vec<Candidate<'a>>> {
    let stage = land.int("stage", 0)?;
    let mut rows = vec![];
    match group {
        "specweap" => {
            for id in words("lsword antidrak quick mlau") {
                rows.push(Candidate::new(data.def("weapon", id)?, 1., 0, true)?);
            }
        }
        "weapon" | "uniq" => {
            for n in data.named("weapon") {
                let Some(com) = n.child("com") else { continue };
                if !(1..4).contains(&n.int("tip", 0)?) || stage != 0 && com.int("stage", 0)? > stage
                {
                    continue;
                }
                if group == "weapon" {
                    rows.push(Candidate::new(
                        n,
                        com.num("chance", 0.)?,
                        com.int("worth", 0)?,
                        false,
                    )?);
                } else if com.has("uniq") {
                    rows.push(Candidate::new(n, com.num("uniq", 0.)?, 0, true)?);
                }
            }
        }
        _ => {
            for n in data.named("item") {
                if group != "book" && stage != 0 && n.int("stage", 0)? > stage {
                    continue;
                }
                if n.tip() == group {
                    rows.push(Candidate::new(n, n.num("chance", 1.)?, 0, false)?);
                }
                if n.attr("tip2") == group {
                    rows.push(Candidate::new(
                        n,
                        n.num("chance2", n.num("chance", 0.)?)?,
                        0,
                        false,
                    )?);
                }
            }
        }
    }
    Ok(rows)
}

fn pools<'a>(
    data: &'a Node,
    land: &Node,
    rooms: impl Iterator<Item = &'a Node>,
) -> Result<Vec<(&'static str, Candidate<'a>)>> {
    let mut groups: BTreeSet<_> = words("eda a e compm compw").collect();
    let mut fixed = BTreeSet::new();
    let mut worths = HashSet::new();
    for room in rooms {
        for (_, pool) in containers(&placements(data, room)?, room, land)? {
            let (choices, items) = source(pool).context("invalid pool")?;
            groups.extend(words(choices));
            fixed.extend(words(items));
            let worth: &[i32] = match pool {
                "instr" | "instr2" => &[2],
                "table" | "chest" => &[3],
                "wbattle" => &[3, 4],
                "wbig" => &[4, 5],
                _ => &[],
            };
            worths.extend(worth.iter().copied());
        }
    }
    if land.id() == "minst" && fixed.remove("disc") {
        fixed.remove("data");
        fixed.insert("datast");
    }
    let mut result = vec![];
    for id in fixed {
        result.push(("", Candidate::new(data.def("item", id)?, 1., 0, false)?));
    }
    let difficulty = land.num("dif", 0.)?;
    for group in groups {
        let mut rows = members(data, land, group)?;
        let level = if matches!(group, "weapon" | "uniq" | "e") {
            1. + difficulty / 4.
        } else {
            difficulty / 2.
        };
        // A guaranteed row rules out an unlevelled retry. Keep the unrestricted
        // tier fallback if any requested tier may still miss.
        if !land.has("rnd") && !land.has("autolevel") && group != "book" {
            let guaranteed: HashSet<_> = rows
                .iter()
                .filter(|m| m.level <= (level - 1.).max(1.) && m.weight > 0.)
                .map(|m| m.worth)
                .collect();
            if !guaranteed.is_empty() {
                let ordinary = HashSet::from([0]);
                let wanted = if group == "weapon" {
                    &worths
                } else {
                    &ordinary
                };
                let restrict = wanted.is_subset(&guaranteed);
                rows.retain(|m| {
                    (!restrict || wanted.contains(&m.worth))
                        && (m.level <= 1. || m.level < level + 1.)
                });
            }
        }
        ensure!(
            !rows.is_empty()
                || data
                    .named("item")
                    .any(|n| n.tip() == group || n.attr("tip2") == group),
            "empty group {group} in {}",
            land.id()
        );
        let single = rows.len() == 1;
        result.extend(
            rows.into_iter()
                .filter(|m| m.weight > 0. || single)
                .map(|m| (group, m)),
        );
    }
    Ok(result)
}

struct DropRule {
    id: &'static str,
    chance: f64,
    condition: &'static str,
    max: u8,
    group: bool,
}
impl DropRule {
    fn hero(mut self) -> Self {
        self.condition = "hero";
        self
    }
    fn miss(mut self) -> Self {
        self.condition = "miss";
        self
    }
    fn three(mut self) -> Self {
        self.max = 3;
        self
    }
}
fn drop(id: &'static str, chance: f64) -> DropRule {
    DropRule {
        id,
        chance,
        condition: "always",
        max: 1,
        group: false,
    }
}
fn group(id: &'static str, chance: f64) -> DropRule {
    DropRule {
        group: true,
        ..drop(id, chance)
    }
}
fn rules(pool: &str) -> Vec<DropRule> {
    match pool {
        "rat" => vec![
            drop("ratliver", 0.35),
            drop("rattail", 0.25),
            drop("meat", 0.1),
        ],
        "molerat" => vec![
            drop("ratliver", 0.5),
            drop("molefat", 1.),
            drop("meat", 0.25),
        ],
        "scorp" => vec![
            drop("chitin_comp", 1.),
            drop("gland", 0.25),
            drop("meat", 0.1),
        ],
        "zombie" => vec![
            drop("ghoulblood", 0.35),
            drop("radslime", 0.15),
            drop("skin_comp", 0.5),
        ],
        "zombie4" => vec![drop("ghoulblood", 0.8), drop("radslime", 1.)],
        "zombie5" => vec![drop("ghoulblood", 1.), drop("metal_comp", 0.3)],
        "zombie6" => vec![
            drop("ghoulblood", 1.),
            drop("battle_comp", 0.3),
            drop("acidslime", 0.8),
        ],
        "zombie7" => vec![
            drop("ghoulblood", 0.6),
            drop("pinkslime", 0.2),
            drop("darkfrag", 0.6).hero(),
        ],
        "zombie8" => vec![
            drop("ghoulblood", 0.6),
            drop("pinkslime", 1.),
            drop("darkfrag", 0.8).hero(),
        ],
        "zombie9" => vec![
            drop("ghoulblood", 0.6),
            drop("whorn", 1.),
            drop("darkfrag", 1.).hero(),
        ],
        "necros" => vec![drop("dsoul", 0.5)],
        "slime" => vec![drop("acidslime", 0.75)],
        "fish1" => vec![drop("fishfat", 0.5)],
        "fish2" => vec![drop("fishfat", 1.)],
        "ant1" => vec![drop("chitin_comp", 0.15), drop("meat", 0.1)],
        "ant2" => vec![drop("chitin_comp", 0.3), drop("meat", 0.1)],
        "ant3" => vec![
            drop("chitin_comp", 0.2),
            drop("firegland", 1.),
            drop("meat", 0.1),
        ],
        "roller" | "spritebot" | "vortex" => vec![drop("scrap", 0.2)],
        "bloat0" => vec![drop("bloatwing", 0.2), drop("bloateye", 0.1)],
        "bloat1" => vec![
            drop("bloatwing", 0.2),
            drop("bloateye", 0.1),
            drop("acidslime", 0.2),
        ],
        "bloat2" => vec![
            drop("bloatwing", 0.2),
            drop("bloateye", 0.1),
            drop("gland", 0.1),
        ],
        "bloat3" => vec![
            drop("bloatwing", 0.3),
            drop("bloateye", 0.2),
            drop("molefat", 0.1),
        ],
        "bloat4" => vec![drop("bloatwing", 0.4), drop("bloateye", 0.3)],
        "ebloat" => vec![drop("essence", 1.)],
        "bloodwing" => vec![
            drop("wingmembrane", 0.2),
            drop("vampfang", 0.16),
            drop("meat", 0.25),
        ],
        "bloodwing2" => vec![
            drop("wingmembrane", 0.3),
            drop("vampfang", 0.2),
            drop("pinkslime", 0.4),
        ],
        "raider" => vec![group("eda", 0.25), group("a", 0.25), group("e", 0.12)],
        "ranger1" | "ranger2" | "ranger3" => vec![
            drop("frag", 1.).three(),
            drop("scrap", 0.5).three(),
            drop("power_comp", 0.7),
            group("a", 0.25),
        ],
        "encl2" | "encl3" | "encl4" => vec![
            drop("frag", 0.5).three(),
            drop("batt", 0.3),
            drop("crystal", 0.5).miss(),
            drop("power_comp", 0.7),
        ],
        "hellhound1" => vec![drop("kogt", 1.).hero()],
        "alicorn1" | "alicorn2" | "alicorn3" => vec![
            drop("mdust", 1.),
            drop("potMP", 0.1),
            drop("potm1", 0.3),
            drop("potm2", 0.2).miss(),
        ],
        "pinkslime" => vec![drop("pinkslime", 0.75)],
        "turret" => vec![
            drop("scrap", 0.5),
            drop("frag", 0.35),
            drop("batt", 0.2),
            drop("energ", 0.2).miss(),
        ],
        "turret1" => vec![
            drop("scrap", 0.5),
            drop("scrap", 0.5),
            drop("frag", 0.85),
            drop("magus_comp", 0.52),
            drop("batt", 0.4),
            drop("energ", 0.8).miss(),
        ],
        "robobrain" => vec![
            drop("scrap", 0.25),
            drop("frag", 0.15),
            group("compm", 0.5),
            drop("batt", 0.5),
            drop("metal_comp", 0.4),
            drop("impgen", 1.).hero(),
        ],
        "protect" => vec![
            drop("scrap", 0.3),
            drop("frag", 0.25),
            group("compm", 0.6),
            drop("batt", 0.9),
            drop("metal_comp", 0.4),
            drop("uscan", 1.).hero(),
        ],
        "gutsy" => vec![
            drop("scrap", 0.45),
            drop("frag", 0.5),
            group("compm", 0.7),
            drop("battle_comp", 0.85),
            drop("fuel", 0.4),
            drop("energ", 0.75).miss(),
            drop("tlaser", 1.).hero(),
        ],
        "eqd" => vec![
            drop("scrap", 0.45),
            drop("frag", 0.5),
            group("compm", 0.8),
            drop("magus_comp", 0.85),
            drop("energ", 1.),
            drop("data", 0.5),
            drop("pcrystal", 1.).hero(),
        ],
        "sentinel" => vec![
            drop("scrap", 0.85),
            drop("frag", 0.5),
            group("compm", 1.),
            drop("p5", 0.4),
            drop("crystal", 1.).miss(),
            drop("rocket", 0.85),
            group("compw", 0.5),
            drop("motiv", 1.),
        ],
        _ => vec![],
    }
}
fn drops<'a>(
    data: &'a Node,
    names: impl Iterator<Item = &'a str>,
) -> Result<(Vec<Row>, BTreeSet<&'static str>)> {
    let mut fixed: BTreeSet<_> = words("essence gem1 gem2 gem3").collect();
    let mut rows = vec![];
    for name in names {
        let Some(unit) = data.find("unit", name) else {
            continue;
        };
        let mut rolls = rules(unit.or("cont", name));
        if overlay(
            unit_layers(data, name)?
                .into_iter()
                .flat_map(|u| u.named("param")),
        )
        .attr("robot")
            != "1"
        {
            rolls.push(drop("essence", 0.75).hero());
        }
        for r in rolls {
            if !r.group {
                fixed.insert(r.id);
            }
            rows.push(row![
                name,
                r.id,
                real(r.chance),
                r.condition,
                r.max,
                r.group
            ]);
        }
    }
    Ok((rows, fixed))
}
pub fn loot_art_ids(data: &Node, selected: &[Room<'_>]) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    let mut lands = IndexMap::new();
    for Room { land, room, .. } in selected {
        lands.insert(land.id(), *land);
        names.extend(
            explicit(&placements(data, room)?)?
                .into_iter()
                .map(|(_, name, _, _)| name.to_owned()),
        );
        names.extend(
            gear(data, Some(land), room, None)?
                .into_iter()
                .map(|g| g.id),
        );
    }
    for (id, land) in lands {
        names.extend(
            pools(
                data,
                land,
                selected
                    .iter()
                    .filter(|r| r.land.id() == id)
                    .map(|r| &r.room),
            )?
            .into_iter()
            .map(|(_, c)| c.id),
        );
    }
    names.extend(gear(data, None, &EMPTY, None)?.into_iter().map(|g| g.id));
    names.extend(
        drops(data, SPECIES.iter().copied())?
            .1
            .into_iter()
            .map(str::to_owned),
    );
    names.extend(
        data.named("item")
            .filter(|n| droppable(n))
            .map(|n| n.id().to_owned()),
    );
    Ok(names)
}
pub(super) fn stage(dir: &Path, w: &World<'_>, keys: &mut Keys) -> Result<()> {
    let turrets = w
        .data
        .named("unit")
        .map(Node::id)
        .filter(|id| id.starts_with("turret"));
    let (rules, fixed) = drops(w.data, SPECIES.iter().copied().chain(turrets))?;
    write(
        dir,
        "resident_loot",
        "unit item chance condition max_stack group",
        rules,
    )?;
    write(
        dir,
        "pool_settings",
        "land difficulty biome",
        w.lands
            .values()
            .map(|l| row![l.id(), l.z("dif"), l.z("biom")]),
    )?;
    let mut rows = vec![];
    for (&id, &land) in &w.lands {
        let origin = w.variants.get(id).copied().unwrap_or(id);
        for (group, c) in pools(
            w.data,
            land,
            w.rooms
                .iter()
                .filter(|r| r.land.id() == origin)
                .map(|r| &r.room),
        )? {
            keys.insert(key(&c.node.tag, &c.id));
            rows.push(c.row(id, group)?);
        }
    }
    for id in fixed {
        let c = Candidate::new(w.data.def("item", id)?, 1., 0, false)?;
        keys.insert(key(&c.node.tag, id));
        rows.push(c.row("", "")?);
    }
    write(
        dir,
        "pool_entries",
        "land group kind id count sound weight lvl worth limit mlim maxlim",
        rows,
    )
}
