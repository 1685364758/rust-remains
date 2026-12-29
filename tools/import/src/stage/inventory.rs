use super::*;

pub fn droppable(item: &Node) -> bool {
    item.attr("m").parse::<f64>().is_ok_and(|m| m > 0.)
        && item.attr("invis") != "1"
        && !matches!(item.tip(), "book" | "sphera")
}
pub fn quick_items(data: &Node) -> impl Iterator<Item = &Node> {
    data.named("item")
        .filter(|n| n.attr("us").parse::<i32>().is_ok_and(|i| i >= 2))
}

fn recipes(dir: &Path, data: &Node, keys: &mut Keys) -> Result<()> {
    let mut plans = vec![];
    let mut parts = vec![];
    add(
        keys,
        "pip",
        "main7 work1 iv6 emptycreate work2 work3 emptyupgrade emptyrep repairto inforepair needskill crekol recipe",
    );
    add(keys, "info", "upArmor");
    add(keys, "item", "frag");
    for n in data.named("item").filter(|n| n.tip() == "scheme") {
        let plan = n.id();
        let product = plan
            .strip_prefix("s_")
            .filter(|v| !v.is_empty())
            .with_context(|| format!("invalid schematic {plan}"))?;
        let skill = n.attr("skill");
        let kind = n.or("cat", "item");
        let display = data.def(kind, product)?;
        let output = if kind == "weapon" && display.tip() == "4" {
            "item"
        } else {
            kind
        };
        let item = data.def(output, product)?;
        let single = output != "item" || item.tip() == "impl" || item.int("one", 0)? > 0;
        ensure!(
            matches!(n.attr("perk"), "" | "potmaster"),
            "unsupported yield bonus {plan}"
        );
        plans.push(row![
            plan,
            n.attr("work"),
            kind,
            product,
            output,
            single,
            n.int("kol", 1)?,
            skill,
            n.int("lvl", 0)?,
            n.attr("perk")
        ]);
        keys.extend([
            key("item", plan),
            key(kind, product),
            key(&format!("info_{kind}"), product),
            key("eff", skill),
        ]);
        for material in n.named("craft") {
            parts.push(row![plan, material.id(), material.int("kol", 0)?]);
            keys.insert(key("item", material.id()));
        }
    }
    write(
        dir,
        "recipes",
        "plan station kind product output single count skill rank double_yield",
        plans,
    )?;
    write(dir, "ingredients", "plan item count", parts)
}
fn armor(dir: &Path, data: &Node, keys: &mut Keys) -> Result<()> {
    let mut rows = vec![];
    for n in data.named("armor") {
        let level = n.int("lvl", 0)?;
        ensure!(
            n.named("upd").count() as i32 == level + 1,
            "incomplete armor levels {}",
            n.id()
        );
        let part = if level == 0 && (n.has("norep") || n.has("und")) {
            String::new()
        } else {
            n.or("comp", &format!("{}_comp", n.id())).to_owned()
        };
        if !part.is_empty() {
            keys.insert(key("item", &part));
        }
        for (i, update) in n.named("upd").enumerate() {
            let mut row = row![
                n.id(),
                i,
                n.has("und"),
                n.has("norep"),
                n.z("clo"),
                n.z("hide"),
                n.has("fly"),
                n.one("h2o"),
                n.z("tre"),
                n.one("melee"),
                n.one("guns"),
                n.one("magic"),
                n.z("crit"),
                n.attr("abil")
            ];
            row.extend(words("qual armor marmor dexter sneak radx bul expl phis blade fang fire laser plasma spark cryo venom acid necro mana act used res").map(|k|update.z(k).to_owned()));
            row.extend(row![
                part,
                n.one("kolcomp"),
                if i == 0 { "0" } else { update.attr("kol") }
            ]);
            rows.push(row);
        }
    }
    write(
        dir,
        "armor",
        "id level und norep clo hide fly h2o tre melee guns magic crit ability qual armor marmor dexter sneak radx bullet expl phis blade fang fire laser plasma spark crio venom acid necro mana activation drain regen component repair_parts upgrade_parts",
        rows,
    )
}
fn magazine(n: &Node) -> Result<Row> {
    if n.tag != "weapon" || n.text("a").is_empty() {
        return Ok(row![0, 0, 0, 0, "", 0, 0, 0]);
    }
    let base = n.child("ammo").context("missing magazine")?;
    let alt = variants(n, "ammo", 1);
    let sounds: HashSet<_> = n
        .named("snd")
        .map(|s| s.attr("reload"))
        .filter(|s| !s.is_empty())
        .collect();
    ensure!(
        n.named("ammo").count() <= 2
            && alt.get("recharg") == base.get("recharg")
            && sounds.len() <= 1,
        "unsupported magazine override {}",
        n.id()
    );
    Ok(row![
        base.attr("holder"),
        base.one("rashod"),
        base.z("reload"),
        base.z("recharg"),
        sounds.into_iter().next().unwrap_or(""),
        alt.attr("holder"),
        alt.one("rashod"),
        alt.z("reload")
    ])
}
fn pickup_color(n: &Node) -> Result<i32> {
    let explicit = n.int("fc", -1)?;
    if explicit >= 0 {
        return Ok(explicit);
    }
    Ok(match if n.tag == "item" { n.tip() } else { &n.tag } {
        "weapon" | "spell" => 5,
        "armor" | "e" | "a" => 3,
        "scheme" => 7,
        "med" => 1,
        "book" => 4,
        "instr" | "art" | "impl" | "key" | "spec" => 6,
        _ if n.child("sk").is_some() => 6,
        "valuables" => 2,
        "him" | "pot" => 1,
        "equip" => 8,
        _ => 0,
    })
}
fn vault(n: &Node) -> Result<i32> {
    if n.tag != "item"
        || n.has("invis")
        || one_of(n.tip(), "money paint spell spec key instr impl art scheme")
    {
        return Ok(0);
    }
    let default = if n.int("us", 0)? > 0 && !one_of(n.tip(), "food eda book") {
        1
    } else if matches!(n.tip(), "a" | "e") {
        2
    } else {
        3
    };
    let page = n.int("invcat", default)?;
    ensure!((1..=3).contains(&page), "invalid vault category {}", n.id());
    Ok(page)
}
#[derive(Default)]
struct Display {
    next: HashMap<(usize, i32), i32>,
}
impl Display {
    fn slot(&mut self, n: &Node) -> Result<(usize, i32)> {
        let page = match n.tag.as_str() {
            "weapon" if n.int("tip", 0)? > 0 && n.int("nostand", 0)? == 0 => {
                let skill = n.int("skill", 0)?.min(6);
                if skill == 0 {
                    return Ok((0, 0));
                }
                let page = 1 + [1, 2, 4, 5, 3, 6]
                    .iter()
                    .position(|&i| i == skill)
                    .context("invalid weapon skill")?;
                if n.tip() != "5" {
                    let column = n.int("lvl", 0)?;
                    ensure!((0..6).contains(&column), "invalid display level {}", n.id());
                    let slot = self.next.entry((page, column)).or_insert(column);
                    *slot += 6;
                    return Ok((page, *slot - 6));
                }
                page
            }
            "armor" if n.int("tip", 0)? <= 1 => 7,
            "armor" if n.tip() == "3" => 8,
            "item" => {
                return Ok(words("stat_aj stat_tw stat_fl stat_rr stat_rd stat_pp")
                    .position(|s| s == n.id())
                    .map_or((0, 0), |i| (9, i as i32)));
            }
            _ => return Ok((0, 0)),
        };
        let slot = self.next.entry((page, -1)).or_default();
        *slot += 1;
        Ok((page, *slot - 1))
    }
}
fn entry(n: &Node, display: &mut Display, burning: &str) -> Result<Row> {
    let weapon = n.tag == "weapon";
    let item = n.tag == "item";
    let skill = if weapon { n.int("skill", 0)? } else { 0 };
    let (tab, tip) = if weapon {
        (1, format!("w{}", if skill == 7 { 6 } else { skill }))
    } else if !item {
        (2, if n.tip() == "3" { "armor3" } else { "armor1" }.into())
    } else {
        (
            if n.attr("invis") == "1" {
                0
            } else if matches!(n.tip(), "a" | "e") {
                5
            } else if n.int("us", 0)? > 0 {
                3
            } else {
                4
            },
            n.tip().to_owned(),
        )
    };
    let icon = if tip == "food" && n.attr("ftip") == "1" {
        "drink"
    } else {
        &tip
    };
    let ammo = if matches!(tip.as_str(), "a" | "e") {
        n
    } else {
        &EMPTY
    };
    ensure!(
        !ammo.has("mod") || !ammo.attr("base").is_empty(),
        "ammo modifier without base {}",
        n.id()
    );
    let price = if weapon {
        n.sub("com").z("price")
    } else {
        n.z("price")
    };
    let alt_price = if weapon {
        n.named("com")
            .nth(1)
            .map_or(price, |c| c.or("price", price))
    } else {
        "0"
    };
    let mass = if !weapon {
        n.z("m")
    } else if matches!(n.tip(), "0" | "4") {
        "0"
    } else {
        n.or("m", n.sub("phis").one("m"))
    };
    let mut row = row![
        n.tag,
        n.id(),
        tab,
        tip,
        icon,
        skill,
        n.attr("perk"),
        n.int(if weapon { "lvl" } else { "sort" }, 0)?,
        if weapon { n.int("perslvl", 0)? } else { 0 },
        if weapon { n.text("a") } else { "" },
        n.or("base", n.id()),
        price,
        alt_price,
        mass
    ];
    for i in 0..2 {
        row.push(if weapon {
            real(variants(n, "phis", i).num("massa", 0.)? / 50.)
        } else {
            "0".into()
        });
    }
    let paint = if let Some(v) = n.get("paint") {
        if let Some(hex) = v.strip_prefix("0x") {
            i64::from_str_radix(hex, 16)?.to_string()
        } else {
            v.parse::<i64>()?.to_string()
        }
    } else {
        String::new()
    };
    row.extend(row![
        paint,
        if n.has("hpurif") {
            "purify"
        } else {
            n.attr("heal")
        }
    ]);
    row.extend(
        words("minmed hhp hhplong hcut horgan horgans hblood hmana hrad").map(|k| n.z(k).into()),
    );
    row.extend(row![
        n.attr("uses"),
        if item && droppable(n) {
            n.or("fall", "fall_item")
        } else {
            ""
        }
    ]);
    row.extend(magazine(n)?);
    let base = if weapon { n.sub("char") } else { &EMPTY };
    let hp = if n.tag == "armor" {
        n.or("hp", "100")
    } else {
        base.or("maxhp", "100")
    };
    let alt = if weapon {
        n.named("char").nth(1).map_or(hp, |r| r.or("maxhp", hp))
    } else {
        hp
    };
    let repair = if weapon && matches!(n.tip(), "1" | "2" | "3") {
        n.sub("com").one("rep")
    } else {
        "0"
    };
    let refresh = item
        && (matches!(n.tip(), "med" | "book")
            || !one_of(n.tip(), "scheme a e spell instr art impl") && n.child("sk").is_none());
    row.extend(row![
        hp,
        alt,
        if item { n.z("det") } else { "0" },
        if item { n.z("kol") } else { "0" },
        matches!(base.attr("tipdam"), "5" | "6" | "8" | "9"),
        repair,
        pickup_color(n)?,
        refresh,
        n.attr("mess")
    ]);
    row.extend(
        words("damage knock armor").map(|k| if tip == "a" { n.one(k) } else { "1" }.to_owned()),
    );
    let (page, slot) = display.slot(n)?;
    row.extend(row![
        if ammo.attr("base").is_empty() {
            ""
        } else {
            ammo.z("mod")
        },
        ammo.attr("pier"),
        ammo.attr("prec"),
        ammo.attr("probiv"),
        ammo.attr("tipdam"),
        ammo.attr("fire"),
        if ammo.attr("fire").is_empty() {
            "0"
        } else {
            burning
        },
        n.z("sell"),
        n.z("hpoison"),
        n.z("maxperk"),
        n.attr("chdif"),
        vault(n)?,
        n.int("keep", 0)? > 0,
        page,
        slot,
        n.attr("text")
    ]);
    Ok(row)
}

struct Store<'a> {
    data: &'a Node,
    offers: Vec<Row>,
}
impl Store<'_> {
    fn offer(
        &mut self,
        vendor: &str,
        name: &str,
        rules: &Node,
        random: Option<(&str, &loot::Candidate<'_>)>,
    ) -> Result<()> {
        let (id, variant) = split_id(name)?;
        let n = loot::item(self.data, id)?;
        let mut prices = n.named("com").filter_map(|c| c.get("price"));
        let mut price = prices.next().unwrap_or(n.z("price")).parse::<f64>()?;
        if variant != 0 {
            price = prices
                .next()
                .map(str::parse)
                .transpose()?
                .unwrap_or(price * 3.);
        }
        let (group, count, weight, min) = if let Some((group, c)) = random {
            let min = if group == "weapon" {
                ((c.level - 1.) * 4.).max(0.)
            } else {
                c.level
            };
            (group, c.count()?.to_string(), c.weight, min)
        } else {
            ("", real(rules.num("n", 0.)?), 1., 0.)
        };
        let stack = n.tag == "item";
        let used = !stack
            && count.parse::<f64>()? == 1.
            && group != "uniq"
            && !(n.tag == "armor" && n.tip() == "3");
        let refill = stack && !rules.has("noref") && !matches!(n.tip(), "scheme" | "impl");
        self.offers.push(row![
            vendor,
            n.tag,
            id,
            variant,
            if stack { &count } else { "1" },
            real(price * rules.num("pmult", 1.)?),
            rules.int("lvl", 0)?,
            rules.int("barter", 0)?,
            rules.attr("trigger"),
            used,
            refill,
            rules.has("nocheap"),
            group,
            real(weight),
            real(min),
            rules.has("hardinv")
        ]);
        Ok(())
    }
    fn random(&mut self, name: &str, land: &Node, doctor: bool) -> Result<()> {
        for group in words(if doctor {
            "med him"
        } else {
            "weapon uniq scheme med him e compa compw compe compm a"
        }) {
            let members = loot::members(self.data, land, group)?;
            let first = members
                .iter()
                .map(|m| m.level)
                .fold(f64::INFINITY, f64::min);
            let single = members.iter().filter(|m| m.level == first).count() == 1;
            for m in &members {
                if m.weight > 0. || single && m.level == first {
                    self.offer(name, &m.id, &EMPTY, Some((group, m)))?;
                }
            }
        }
        Ok(())
    }
}
fn vendors(dir: &Path, w: &World<'_>) -> Result<()> {
    let mut store = Store {
        data: w.data,
        offers: vec![],
    };
    for npc in w.game.named("npc").filter(|n| n.has("vendor")) {
        let vendor = npc.attr("vendor");
        if vendor == "random" {
            store.random(npc.id(), w.game.def("land", "rbl")?, false)?;
        } else {
            for rule in w.game.def("vendor", vendor)?.named("buy") {
                store.offer(npc.id(), rule.id(), rule, None)?;
            }
        }
    }
    let local: BTreeSet<_> = w
        .rooms
        .iter()
        .flat_map(|r| {
            r.room
                .named("obj")
                .filter(|o| !o.has("npc") && matches!(o.id(), "vendor" | "doctor"))
                .map(|o| (r.land.id(), o.id()))
        })
        .collect();
    for (id, role) in local {
        store.random(&format!("{id}/{role}"), w.lands[id], role == "doctor")?;
    }
    write(
        dir,
        "vendors",
        "vendor kind id variant count price level barter trigger used refill fixed group weight min_difficulty limited_weight",
        store.offers,
    )?;
    write(
        dir,
        "clinic_parts",
        "actor id count",
        w.game
            .named("npc")
            .filter(|n| n.attr("inter") == "adoc")
            .flat_map(|n| n.named("rep").map(|r| row![n.id(), r.id(), r.attr("kol")])),
    )?;
    write(
        dir,
        "destinations",
        "id base revisit recommended floors finale",
        w.game.named("land").filter(|l| l.tip() != "prob").map(|n| {
            row![
                n.id(),
                n.tip() == "base",
                !matches!(n.id(), "begin" | "way"),
                n.z("dif"),
                !n.attr("exit").is_empty(),
                n.attr("fin")
            ]
        }),
    )
}

pub(super) fn stage(dir: &Path, w: &World<'_>, keys: &mut Keys) -> Result<()> {
    let data = w.data;
    recipes(dir, data, keys)?;
    armor(dir, data, keys)?;
    vendors(dir, w)?;
    write(dir, "quick", "id", quick_items(data).map(|n| row![n.id()]))?;
    let burning = data.def("eff", "burning")?.attr("t");
    let mut display = Display::default();
    let mut rows = vec![];
    for n in words("item armor weapon").flat_map(|tag| data.named(tag)) {
        rows.push(
            entry(n, &mut display, burning).with_context(|| format!("inventory {}", n.id()))?,
        );
    }
    write(dir,"pip","kind id tab category icon skill perk rank required_level ammo base price variant_price mass weapon_mass variant_mass paint heal min_medicine
        hp gradual cut organ organs blood mana radiation sound fall capacity cost reload_ticks charge_ticks reload_sound variant_capacity variant_cost variant_reload_ticks
        max_hp variant_max_hp det pickup_count circuit repair_eff pickup_color refresh_quick lesson ammo_damage ammo_knock ammo_armor ammo_modifier ammo_pier ammo_prec
        ammo_through ammo_kind ammo_burn ammo_burn_seconds sell poison perk_limit difficulty_card vault_tab keep stand_page stand_slot reading",rows)
}

// The inventory details panel resolves a model or icon independently of the
// floor sprite. Keep absent, hidden and internal previews distinct.
pub(super) fn audit(dir: &Path, data: &Node, ui: &crate::swf::Movie) -> Result<()> {
    let icons = ui
        .symbols
        .get("itemIco")
        .and_then(|id| ui.sprites.get(id))
        .context("missing inventory icon timeline")?;
    let labels = crate::swf::labels(icons)?;
    let mut rows = vec![];
    for n in &data.children {
        let id = n.id();
        let mut source = n;
        let role = match (n.tag.as_str(), n.tip()) {
            ("item", "e") => {
                source = data.def("weapon", id)?;
                ensure!(source.tip() == "4", "invalid throwable {id}");
                "throwable"
            }
            ("item", "spell") => {
                ensure!(
                    data.def("weapon", id)?.attr("spell") == "1",
                    "invalid spell {id}"
                );
                "spell_item"
            }
            ("item", _) => "stack",
            ("armor", "3") => "accessory",
            ("armor", _) => "outfit",
            ("weapon", "0") => "internal",
            ("weapon", _) if n.attr("spell") == "1" => "spell",
            ("weapon", _) => "equipment",
            _ => continue,
        };
        for tier in 0..=usize::from(has_alternate(n)) {
            let mut symbol = String::new();
            let mut frame = 0;
            let mut scale = "1".to_owned();
            let preview = match (source.tag.as_str(), source.tip()) {
                ("item", tip) if id.starts_with("s_") || tip == "a" => "hidden",
                ("armor", tip) if tip != "3" => "outfit",
                ("weapon", "0") => "internal",
                ("weapon", tip) if tip != "5" => {
                    let vis = source.sub("vis");
                    symbol = match vis.get("vico") {
                        Some(icon) if ui.symbols.contains_key(icon) => icon.into(),
                        Some(_) => format!("vis{id}"),
                        None => crate::weapon_model(source, tier, &ui.symbols).0,
                    };
                    if ui.symbols.contains_key(&symbol) {
                        frame = 1;
                        scale = real(vis.num("icomult", 1.)?);
                        "model"
                    } else {
                        "unresolved"
                    }
                }
                _ => {
                    if let Some(&index) = labels.get(id) {
                        symbol = "itemIco".into();
                        frame = index;
                        "label"
                    } else {
                        "absent"
                    }
                }
            };
            rows.push(row![
                n.tag,
                id,
                tier,
                role,
                n.z("alicorn"),
                preview,
                symbol,
                frame,
                scale
            ]);
        }
    }
    rows.sort();
    write(
        dir,
        "inventory",
        "kind id variant role alicorn preview symbol frame scale",
        rows,
    )
}
