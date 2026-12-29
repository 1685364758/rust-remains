use super::*;

const CURVES: &str = "id target op raw rank value";
pub(super) fn abilities(data: &Node) -> Result<Vec<&Node>> {
    let mut skills = vec![];
    for n in data.named("skill") {
        skills.push((n.int("sort", 0)?, n));
    }
    skills.sort_by_key(|v| v.0);
    let rewards: HashSet<_> = data
        .named("item")
        .filter(|n| !n.attr("text").is_empty() || matches!(n.tip(), "book" | "pot"))
        .filter_map(|n| n.get("perk"))
        .collect();
    Ok(skills
        .into_iter()
        .map(|(_, n)| n)
        .chain(
            data.named("perk")
                .filter(|n| n.tip() == "1" || rewards.contains(n.id()) || n.id() == "dead"),
        )
        .collect())
}
struct Bonus {
    stat: String,
    op: String,
    raw: bool,
    rank: i32,
    value: f64,
}
impl Bonus {
    fn row(&self, id: &str) -> Row {
        row![
            id,
            self.stat,
            self.op,
            flag(self.raw),
            self.rank,
            real(self.value)
        ]
    }
}
fn curves(n: &Node, limit: i32, tiers: i32) -> Result<Vec<Bonus>> {
    let mut rows = vec![];
    for sk in n.named("sk") {
        let mut op = sk.or("ref", "set");
        let stat = match sk.tip() {
            "res" => {
                op = "resist";
                format!("res/{}", sk.id())
            }
            "weap" => format!("weapon/{}", sk.id()),
            "m" => {
                op = "add";
                sk.id().into()
            }
            _ => sk.id().into(),
        };
        let base = sk.num("v0", if op == "mult" { 1. } else { 0. })?;
        let raw = sk.has("dop");
        for rank in 0..=if raw { limit } else { tiers } {
            let value = if rank == 0 {
                base
            } else if sk.has("vd") {
                base + f64::from(rank) * sk.num("vd", 0.)?
            } else {
                sk.or(&format!("v{rank}"), sk.attr("v1")).parse()?
            };
            rows.push(Bonus {
                stat: stat.clone(),
                op: op.into(),
                raw,
                rank,
                value,
            });
        }
    }
    Ok(rows)
}
fn injuries(data: &Node) -> impl Iterator<Item = &Node> {
    data.named("perk").filter(|n| n.id().starts_with("trauma_"))
}
fn injury_curve(n: &Node) -> Result<Vec<Bonus>> {
    let levels = n.int("lvl", 0)?;
    let mut rows = curves(n, levels, levels)?;
    if n.id() == "trauma_mana" {
        for b in &mut rows {
            if b.rank == 2 && matches!(b.stat.as_str(), "maxTeleMassa" | "spellsDamMult") {
                b.value = 0.9;
            }
        }
    }
    Ok(rows)
}
pub(super) fn stage(dir: &Path, data: &Node, keys: &mut Keys) -> Result<Keys> {
    let mut skills = vec![];
    let mut req = vec![];
    let mut bonuses = vec![];
    for n in abilities(data)? {
        let post = n.attr("post") == "1";
        let (limit, tiers) = if n.tag == "perk" {
            let lvl = n.int("lvl", 1)?;
            (lvl, lvl)
        } else if post {
            (100, 10)
        } else {
            (20, 5)
        };
        skills.push(row![
            n.id(),
            if n.tag == "perk" && n.tip() == "0" {
                "reward"
            } else {
                n.tag.as_str()
            },
            flag(post),
            limit
        ]);
        req.extend(
            n.named("req")
                .map(|r| row![n.id(), r.id(), r.one("lvl"), r.z("dlvl")]),
        );
        bonuses.extend(curves(n, limit, tiers)?.iter().map(|b| b.row(n.id())));
    }
    write(dir, "abilities", "id kind post limit", skills)?;
    write(dir, "requirements", "id requires first step", req)?;
    write(dir, "bonuses", CURVES, bonuses)?;
    let mut carried = vec![];
    for item in data.named("item") {
        carried.extend(curves(item, 1, 1)?.iter().map(|b| b.row(item.id())));
    }
    write(dir, "carried", CURVES, carried)?;
    let mut params = vec![];
    for p in data.named("param") {
        if p.int("show", 0)? > 0 {
            params.push(row![
                p.id(),
                p.attr("v"),
                p.z("tip"),
                p.attr("show"),
                p.z("f"),
                p.z("nobeg")
            ]);
        }
    }
    for (id, target, style) in [
        ("radx", "radX", 3),
        ("respoison", "12", 4),
        ("resbleeding", "13", 4),
        ("drugDuration", "himTimeMult", 2),
        ("drugResistance", "himBadMult", 3),
        ("drugRank", "himLevel", 0),
    ] {
        params.push(row![id, target, style, 1, 1, 0]);
    }
    write(
        dir,
        "parameters",
        "id target style show factor no_base",
        params,
    )?;
    let mut physiology = vec![row![
        "medic.healMult",
        0,
        data.def("skill", "medic")?
            .def("sk", "healMult")?
            .attr("v0")
    ]];
    for n in injuries(data) {
        for b in injury_curve(n)? {
            physiology.push(row![
                format!("{}.{}", n.id(), b.stat),
                b.rank,
                real(b.value)
            ]);
        }
    }
    write(dir, "physiology", "rule level value", physiology)?;
    consumables(dir, data, keys)?;
    guide(dir, data)
}
fn usable(data: &Node) -> Result<Vec<&Node>> {
    let mut rows = vec![];
    for item in data.named("item") {
        let group = match item.tip() {
            "food" if item.int("us", 0)? > 0 => 0,
            "sphera" => 1,
            "him" => 2,
            _ if item.attr("heal") == "detoxin" => 3,
            "pot" if item.has("effect") => 4,
            "med" if item.has("effect") => 5,
            "equip"
                if item.attr("us") == "2"
                    && data
                        .find("eff", item.id())
                        .is_some_and(|e| e.tip() == "2" && e.has("t")) =>
            {
                6
            }
            _ => continue,
        };
        rows.push((group, item));
    }
    rows.sort_by_key(|v| v.0);
    Ok(rows.into_iter().map(|v| v.1).collect())
}
fn effect_id(item: &Node) -> &str {
    if item.tip() == "equip" {
        item.id()
    } else if item.has("alc") {
        "drunk"
    } else {
        item.attr("effect")
    }
}
fn effects<'a>(data: &'a Node, items: &[&'a Node]) -> Result<BTreeMap<&'a str, &'a Node>> {
    let mut ids: BTreeSet<_> = items
        .iter()
        .map(|n| effect_id(n))
        .filter(|id| !id.is_empty())
        .collect();
    ids.extend(words("alicorn pinkcloud burning freezing chemburn namok bloodinv inhibitor disorient horror vote curse blindness contusion stupor weak relat fetter sacrifice antil stealth_armor post_chance reanim"));
    for e in data.named("eff") {
        if ids.contains(e.id()) {
            ids.extend(e.get("postbad"));
        }
    }
    ids.into_iter()
        .map(|id| Ok((id, data.def("eff", id)?)))
        .collect()
}
fn consumables(dir: &Path, data: &Node, keys: &mut Keys) -> Result<()> {
    let items = usable(data)?;
    let rules = effects(data, &items)?;
    let doses: HashSet<_> = data
        .named("item")
        .filter(|n| n.tip() == "him")
        .map(|n| n.attr("effect"))
        .collect();
    let withdrawal: HashSet<_> = data.named("item").filter_map(|n| n.get("ad")).collect();
    let mut timers = vec![];
    let mut bonuses = vec![];
    let mut rows = vec![];
    for (&id, &e) in &rules {
        let levels = [e.attr("lvl1"), e.attr("lvl2"), e.attr("lvl3")];
        let ranks = if withdrawal.contains(id) {
            3
        } else if doses.contains(id) {
            2
        } else {
            1 + levels.iter().filter(|s| !s.is_empty()).count() as i32
        };
        let cancel = e
            .named("del")
            .map(Node::id)
            .filter(|id| rules.contains_key(id))
            .collect::<Vec<_>>()
            .join("|");
        timers.push(row![
            id,
            flag(e.tip() == "3"),
            flag(e.has("add")),
            flag(e.tip() == "4" || id == "curse"),
            levels[0],
            levels[1],
            levels[2],
            real(e.num("t", 0.)?),
            e.attr("val"),
            e.attr("postbad"),
            cancel,
            ranks,
            flag(matches!(e.attr("him"), "1" | "2"))
        ]);
        bonuses.extend(curves(e, ranks, ranks)?.iter().map(|b| b.row(id)));
    }
    for item in items {
        let id = effect_id(item);
        let rule = rules.get(id);
        ensure!(
            !item.has("ad") || rule.is_some_and(|e| e.get("postbad") == item.get("ad")),
            "inconsistent withdrawal {id}"
        );
        let duration = if item.has("alc") {
            real(10. * item.num("alc", 0.)?)
        } else if let Some(e) = rule {
            real(e.num("t", 0.)?)
        } else {
            "0".into()
        };
        let kind = match item.tip() {
            "equip" => "device",
            "sphera" => "memory",
            "food" if item.attr("ftip") == "1" => "drink",
            "food" => "food",
            _ => "medicine",
        };
        rows.push(row![
            item.id(),
            kind,
            id,
            duration,
            item.attr("pet"),
            item.z("hpet"),
            item.int("inf", 0)? > 0,
            item.z("rad"),
            item.z("admin"),
            item.z("admax"),
            item.z("detox")
        ]);
    }
    add(
        keys,
        "info",
        "usedfood usedfood2 alicornNot addiction1 addiction2 addiction3 noUseCombat noMedic endFoodEffect endEffect usedSpell inUse",
    );
    write(
        dir,
        "consumables",
        "item kind effect seconds pet pet_heal reusable contamination ad_min ad_max detox",
        rows,
    )?;
    write(
        dir,
        "timed_effects",
        "effect meal stacks purifiable level2 level3 level4 seconds value after cancels ranks detoxifiable",
        timers,
    )?;
    write(dir, "effect_curves", CURVES, bonuses)
}
fn percent(x: f64) -> i32 {
    (x * 100. + 0.5).floor() as i32
}
fn guide(dir: &Path, data: &Node) -> Result<Keys> {
    let mut keys = Keys::new();
    let mut guide = vec![];
    let mut facts = vec![];
    for u in data.named("unit").filter(|n| n.has("cat")) {
        let id = u.id();
        let kind = match u.attr("cat") {
            "1" => "Section",
            "2" => "Group",
            "3" => "Species",
            v => bail!("invalid guide category {v}"),
        };
        let vis = population::params(data, u, "vis")?;
        guide.push(row![id, kind, vis.or("dkill", "5")]);
        keys.insert(key("unit", id));
        if kind != "Species" || u.child("comb").is_none() {
            continue;
        }
        let c = population::params(data, u, "comb")?;
        for stat in ["hp", "skin"] {
            if c.has(stat) {
                facts.push(row![id, stat, c.attr(stat), ""]);
            }
        }
        if c.has("aqual") {
            for stat in ["armor", "marmor"] {
                if c.has(stat) {
                    facts.push(row![id, stat, c.attr(stat), percent(c.num("aqual", 0.)?)]);
                }
            }
        }
        let show = vis.int("visdam", 0)?;
        if show & 1 != 0 && c.has("damage") {
            facts.push(row![id, "melee", c.attr("damage"), c.or("tipdam", "2")]);
        }
        if show & 2 != 0 && vis.has("sdamage") {
            facts.push(row![id, "ranged", vis.attr("sdamage"), vis.z("stipdam")]);
        }
        for w in u.named("w") {
            if w.int("no", 0)? > 0 {
                continue;
            }
            let stats = data.def("weapon", w.id())?.sub("char");
            let damage = stats.num("damage", 0.)?.max(0.) + stats.num("damexpl", 0.)?.max(0.);
            facts.push(row![
                id,
                "weapon",
                if damage == 0. {
                    "0".into()
                } else {
                    real(damage)
                },
                w.id()
            ]);
        }
        if c.has("dexter") {
            facts.push(row![id, "dodge", percent(c.num("dexter", 0.)? - 1.), ""]);
        }
        if c.has("observ") {
            facts.push(row![id, "observation", c.attr("observ"), ""]);
        }
        if c.has("skill") {
            facts.push(row![id, "accuracy", percent(c.num("skill", 0.)?), ""]);
        }
        let armor = u.sub("vulner");
        for (s, k) in [
            ("emp", 8),
            ("bul", 0),
            ("blade", 1),
            ("phis", 2),
            ("expl", 4),
            ("laser", 5),
            ("plasma", 6),
            ("fire", 3),
            ("cryo", 11),
            ("spark", 9),
            ("venom", 7),
            ("acid", 10),
        ] {
            if armor.has(s) {
                facts.push(row![id, "resistance", percent(1. - armor.num(s, 0.)?), k]);
            }
        }
    }
    for r in &facts {
        match r[1].as_str() {
            "melee" | "ranged" | "resistance" => {
                keys.insert(key("pip", format!("tipdam{}", r[3])));
            }
            "weapon" => {
                keys.insert(key("weapon", &r[3]));
            }
            _ => {}
        }
    }
    write(dir, "bestiary", "id kind step", guide)?;
    write(dir, "bestiary_facts", "id stat value detail", facts)?;
    Ok(keys)
}

static VARIABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#(\d+)").unwrap());
pub(super) fn highlight(text: &str, variables: &Node) -> Result<String> {
    let mut body = String::new();
    let mut start = 0;
    for caps in VARIABLE.captures_iter(text) {
        let found = caps.get(0).unwrap();
        let value = variables
            .get(&format!("s{}", &caps[1]))
            .with_context(|| format!("missing {} in {text}", found.as_str()))?;
        body.push_str(&text[start..found.start()]);
        body.push_str(&format!("[{value}]"));
        start = found.end();
    }
    body.push_str(&text[start..]);
    Ok(body)
}
fn bonus_text(n: &Node, entries: &mut Entries) -> Result<()> {
    for eff in n.named("eff") {
        let label = entries
            .get(&key("pip", eff.or("id", "refeff")))
            .context("missing effect label")?
            .0
            .clone();
        for (attr, value) in &eff.attrs {
            if let Some(suffix) = attr.strip_prefix('n') {
                entries
                    .entry(key("effect_bonus", format!("{}/{suffix}", n.id())))
                    .or_default()
                    .0
                    .push_str(&format!("\n{label}: [{value}]"));
            }
        }
    }
    Ok(())
}
fn ability_text(entries: &mut Entries, n: &Node, vars: Option<&Node>) -> Result<()> {
    put(entries, "eff", n.id(), n.text("n"));
    let mut body = language::br(n.text("info"));
    if let Some(vars) = vars {
        body = highlight(&body, vars)?;
    }
    let binds = (1..=9)
        .map(|i| n.attr(&format!("s{i}")))
        .collect::<Vec<_>>()
        .join(",");
    entries.insert(
        key("info_eff", n.id()),
        (body, binds.trim_end_matches(',').into()),
    );
    Ok(())
}
pub(super) fn descriptions(data: &Node, lang: &Node, entries: &mut Entries) -> Result<()> {
    for w in data.named("weapon").filter(|w| has_alternate(w)) {
        let (name, bindings) = entries
            .get(&key("weapon", w.id()))
            .with_context(|| format!("missing weapon {}", w.id()))?
            .clone();
        entries
            .entry(key("weapon", format!("{}^1", w.id())))
            .or_insert((format!("{name} - II"), bindings));
    }
    put(
        entries,
        "gui",
        "armormana",
        lang.def("gui", "armormana")?.text("n"),
    );
    for id in words("noRepair noRepair2 changeDif") {
        put(entries, "info", id, lang.def("info", id)?.text("n"));
    }
    for id in std::iter::once("noArmor").chain(injuries(data).map(Node::id)) {
        let n = lang.def("eff", id)?;
        ensure!(
            !n.text("n").trim().is_empty(),
            "missing attribute label {id}"
        );
        put(entries, "eff", id, n.text("n"));
        if id != "noArmor" {
            put(
                entries,
                "info_eff",
                id,
                n.text("info").replace("[br]", "\n"),
            );
        }
    }
    for n in abilities(data)? {
        ability_text(entries, lang.def("eff", n.id())?, n.child("textvar"))?;
        if n.tag == "skill"
            && let Some(alt) = lang.find("eff", &format!("{}_al", n.id()))
        {
            ability_text(entries, alt, None)?;
        }
        bonus_text(n, entries)?;
    }
    for n in lang
        .named("gui")
        .filter(|n| n.id().starts_with("dif") && !n.text("info").is_empty())
    {
        put(
            entries,
            "info_gui",
            n.id(),
            n.text("info").replace("[br]", "\n"),
        );
    }
    let food = lang.def("eff", "food")?;
    put(entries, "eff", "food", food.text("n"));
    put(entries, "info_eff", "food", food.text("info"));
    let items = usable(data)?;
    let rules = effects(data, &items)?;
    for id in items
        .iter()
        .map(|n| effect_id(n))
        .filter(|id| !id.is_empty())
        .collect::<BTreeSet<_>>()
    {
        bonus_text(rules[id], entries)?;
    }
    let mut descriptions: BTreeMap<_, _> =
        rules.iter().map(|(id, &n)| (id.to_string(), n)).collect();
    for id in data.named("item").filter_map(|n| n.get("ad")) {
        descriptions.insert(
            format!("{id}_ad"),
            rules
                .get(id)
                .copied()
                .context("missing withdrawal effect")?,
        );
    }
    for (id, e) in descriptions {
        let text = lang.def("eff", &id)?;
        for (kind, tag) in [("eff_start", "mess"), ("eff", "n")] {
            if !text.text(tag).is_empty() {
                put(entries, kind, &id, text.text(tag));
            }
        }
        if id == "alicorn" {
            continue;
        }
        let body = language::br(text.text("info"));
        let binding = language::bindings(text, 9);
        let mut rows: Vec<_> = e.named("textvar").collect();
        // Alcohol stores the strongest dose before the first three levels.
        if id == "drunk" && !rows.is_empty() {
            rows.rotate_left(1);
        }
        for i in 0..rows.len().max(1) {
            let value = if let Some(vars) = rows.get(i) {
                highlight(&body, vars)?
            } else {
                body.clone()
            };
            ensure!(
                !value.is_empty() && !VARIABLE.is_match(&value),
                "unresolved effect description {id}"
            );
            if i == 0 {
                entries.insert(key("info_eff", &id), (value.clone(), binding.clone()));
            }
            if rows.len() > 1 {
                entries.insert(
                    key("info_eff", format!("{id}/{}", i + 1)),
                    (value, binding.clone()),
                );
            }
        }
    }
    Ok(())
}
pub(super) fn diagnose(data: &Node, entries: &mut Entries) -> Result<()> {
    for n in injuries(data) {
        let id = n.id();
        let (template, _) = entries
            .remove(&key("info_eff", id))
            .context("missing injury description")?;
        let levels = injury_curve(n)?;
        for (i, vars) in n.named("textvar").enumerate() {
            let rank = i + 1;
            let level = |stat: &str| {
                levels
                    .iter()
                    .find(|b| b.stat == stat && b.rank as usize == rank)
                    .map(|b| b.value)
            };
            let mut values = vars.clone();
            if id == "trauma_mana" {
                let losses = [
                    1. - level("maxTeleMassa").context("missing telekinesis rank")?,
                    1. - level("spellsDamMult").context("missing spell rank")?,
                ];
                if losses == [0., 0.] {
                    continue;
                }
                values.attrs.clear();
                for (i, loss) in losses.into_iter().enumerate() {
                    values.set(&format!("s{}", i + 1), format!("{:.0}%", loss * 100.));
                }
            }
            if let Some(v) = level("allVulnerMult") {
                values.set("s1", format!("{:.0}%", (v - 1.) * 100.));
            }
            if values.attrs.is_empty() {
                continue;
            }
            let body = highlight(&template, &values)?;
            ensure!(
                !body.is_empty()
                    && values
                        .attrs
                        .keys()
                        .all(|k| template.contains(&format!("#{}", &k[1..]))),
                "incomplete injury description {id}/{rank}"
            );
            put(entries, "info_eff", format!("{id}/{rank}"), body);
        }
    }
    Ok(())
}
