use super::*;
use crate::{
    model::*,
    scene::{Prop, Shelf},
};
use population::params;

pub(super) type NamePools = BTreeMap<String, std::ops::Range<u16>>;
pub(super) struct Placements<'a> {
    pub data: &'a Node,
    pub land: &'a Node,
    pub room: &'a Node,
    pub pools: &'a NamePools,
    pub object_names: &'a HashSet<&'a str>,
}

fn variant<T: serde::de::DeserializeOwned>(raw: &str) -> Result<Option<T>> {
    if raw.is_empty() {
        return Ok(None);
    }
    Ok(Some(T::deserialize(serde::de::value::StrDeserializer::<
        serde::de::value::Error,
    >::new(raw))?))
}

impl Placements<'_> {
    pub fn compile(&self, places: &[loot::Placement<'_>]) -> Result<Vec<Prop>> {
        let mut props = Vec::with_capacity(places.len());
        let mut switches = Vec::new();
        for &loot::Placement {
            obj,
            spec,
            inactive,
            ..
        } in places
        {
            if self.land.has("rnd") && population::dynamic(spec, obj) {
                continue;
            }
            if obj.id() == "mines" {
                let mine = self.data.def("obj", "mine")?;
                let marker = population::object(
                    "mine",
                    obj.attr("code"),
                    &[("x", obj.attr("x")), ("y", obj.attr("y"))],
                );
                for dx in [0, 2, 4] {
                    let mut p = self.build(&marker, mine, inactive)?;
                    if dx != 0 {
                        p.code.push_str(&format!("/{dx}"));
                        p.x += dx as f32;
                    }
                    props.push(p);
                }
                continue;
            }
            if obj.child("scr").is_some() || obj.has("pole") || obj.attr("allact") == "move3" {
                switches.push((props.len(), obj, spec));
            }
            props.push(
                self.build(obj, spec, inactive)
                    .with_context(|| format!("{} {}", obj.id(), obj.attr("code")))?,
            );
        }
        // Codes identify placements in saves. Several objects may share a group uid.
        let mut codes = HashSet::new();
        for p in &props {
            ensure!(
                p.code.is_empty() || codes.insert(&p.code),
                "duplicate object code {}",
                p.code
            );
        }
        for (i, obj, spec) in switches {
            props[i].link = links(&props, i, obj, spec, self.room)?;
        }
        Ok(props)
    }

    fn build(&self, o: &Node, s: &Node, inactive: bool) -> Result<Prop> {
        let land = self.land;
        let merged = overlay([s, o]);
        let tip = s.tip();
        let class = s.attr("cl");
        let is_box = matches!(tip, "box" | "door");
        let wall = s.int("wall", 0)? > 0;
        let path = o.sub("move");
        let main = tip == "checkpoint" && o.has("main");
        let mut inter = if merged.attr("inter").is_empty() {
            0
        } else {
            merged.int("inter", 0)?
        };
        let repair = o.attr("fun") == "generator";
        let dif = land.num("dif", 0.)?;
        let (lock, trap) = security(o, s, &merged, land, inactive)?;
        let pickup = loot::surface(land, o, s)?;
        let interact = merged.has("inter") || o.has("scr") || o.child("scr").is_some();
        let mut p = Prop {
            code: o.attr("code").into(),
            id: o.id().into(),
            uid: o.attr("uid").into(),
            kind: Kind::Fixture,
            x: o.value("x", 0.)?,
            y: o.value("y", 0.)?,
            span: o.or("w", s.one("size")).parse()?,
            height: o.or("h", s.one("size")).parse()?,
            width_px: 0.,
            height_px: 0.,
            body: tip == "box" && !wall,
            buoyancy: s.value("plav", 1.)?,
            mass: s.get("massa").map(str::parse).transpose()?,
            mass_factor: s.value("massaMult", 1.)?,
            box_layer: 1,
            box_priority: 0,
            mat: s.value("mat", 0)?,
            opened: main || o.int("open", 0)? != 0,
            interactive: false,
            enabled: o.attr("off") != "1" && o.attr("invis") != "1" && !o.has("dis"),
            sign: o.int("sign", 0)? != 0,
            down: o.int("down", 0)? != 0,
            light: is_box && o.has("light"),
            opacity: s.value("opac", 1.)?,
            permeable: false,
            cover: match s.z("lurk") {
                "0" => None,
                "1" => Some(CoverKind::Recess),
                "2" => Some(CoverKind::Edge),
                "3" => Some(CoverKind::Center),
                other => bail!("unknown cover type {other}"),
            },
            hp: s.value("hp", if s.attr("cont").is_empty() { 0. } else { 100. })?,
            threshold: s.value("thre", 0.)?,
            xp: s.value("xp", 0)?,
            montdam: s.value("montdam", 5)?,
            open_sound: s.attr("open").into(),
            close_sound: s.attr("close").into(),
            fall_sound: s.attr("fall").into(),
            die_sound: s.attr("die").into(),
            link: None,
            message: o.attr("mess").into(),
            label: s.or("nazv", o.id()).into(),
            script: if story::inline(o) {
                story::inline_name(land.attr("file"), self.room, o)
            } else {
                story::interaction(o).into()
            },
            script_on_touch: o.named("scr").any(|n| n.attr("eve") == "touch"),
            explcrack: s.has("explcrack"),
            triggered: o.attr("trig") == "1",
            condition: String::new(),
            teleporter: main || tip == "checkpoint" && o.has("tele"),
            main,
            time: merged.value("time", 0)?,
            lock,
            trap,
            nobase: o.has("nobase"),
            hack: merged.value("hack", 0)?,
            all_action: merged.attr("allact").into(),
            consumes: merged.attr("cons").into(),
            lock_key: merged.attr("key").into(),
            unlock_activates: merged.int("once", 0)? != 0,
            group: merged.attr("allid").into(),
            auto_close: merged.value("autoclose", 0.)?,
            device: None,
            hazard: None,
            terrain: None,
            reinforcement: None,
            impact_type: None,
            electro: s.value("electro", 0.)?,
            radiation: merged.value("rad", 0.)?,
            radiation_radius: merged.value("radrad", 250.)?,
            radiation_kind: merged.value("radtip", 0)?,
            dx: path.value("dx", 0.)?,
            dy: path.value("dy", 0.)?,
            travel: path.value("tmove", 0.)?,
            wait: path.value("tstay", 0.)?,
            shuttle: path.has("on"),
            gravity: merged.get("grav").map(str::parse).transpose()?,
            portal: None,
            area_group: None,
            no_rad: o.has("norad"),
            area_visual: None,
            area_emitter: None,
            area_density: 0.,
            shelf: None,
            phoenix: o.attr("ph") == "1",
            surface_pickup: (!pickup.is_empty()).then(|| pickup.to_owned()),
            species: String::new(),
            variants: Vec::new(),
            hero: 0,
            elite_names: None,
            no_drop: o.has("nodrop") || class == "UnitRanger",
            unres: o.has("unres"),
            captive_variant: 0,
            cage: 0,
            quest_id: o.attr("qid").into(),
            difficulty: dif as f32,
            faction: o.value("fraction", 0)?,
            facing: o.value("turn", 0)?,
            flying: o.int("fly", 0)? != 0,
            observ: o.value("observ", 0.)?,
            ai: o.attr("ai").into(),
            alarm: String::new(),
            dialogue: String::new(),
            exclude_trigger: None,
            turret_variant: None,
            concealment: 0,
            turret_sweep: None,
            always_visible: class == "UnitZebra" && o.has("red"),
            no_agro: o.has("noagro"),
            start_dead: false,
            command_slot: None,
            deployments: 0,
        };
        if s.has("actdam") {
            p.impact_type = Some(o.value("tipdam", -1)?);
            p.mat = 1;
        }
        let xp = if land.id().is_empty() {
            0
        } else {
            land.sub("options").value::<u32>("xp", 100)?
        };
        match tip {
            _ if class == "Mine" => {
                const MINES: [&str; 6] =
                    ["hmine", "mine", "plamine", "impmine", "zebmine", "balemine"];
                let id = if !o.attr("cid").is_empty() {
                    o.attr("cid")
                } else {
                    *MINES
                        .get((o.int("tr", 1)? - 1) as usize)
                        .context("invalid mine")?
                };
                let w = self.data.def("weapon", id)?;
                let effect = w.sub("char");
                inter = 1;
                p.kind = Kind::Mine;
                p.id = id.into();
                p.label = id.into();
                p.species = id.into();
                p.width_px = w.value("sX", 0.)?;
                p.height_px = w.value("sY", 0.)?;
                p.body = true;
                p.mass = Some(effect.or("massafix", effect.or("massa", "2.5")).parse()?);
                p.hazard = Some(Hazard {
                    damage: effect.value("damexpl", 0.)?,
                    damage_type: effect.value("tipdam", 0)?,
                    radius: effect.value::<f32>("expl", 0.)? / TILE,
                    delay: effect.value("time", 15.)?,
                    ..Default::default()
                });
                if !o.has("cid") && !o.has("tr") && dif > 0. {
                    p.variants = vec!["hmine".into(), "mine".into()];
                }
            }
            "trap" => {
                p.kind = Kind::Spikes;
                p.width_px = s.value("sX", s.value::<f32>("size", 0.)? * TILE)?;
                p.height_px = s.value("sY", s.value::<f32>("wid", 0.)? * TILE)?;
                p.hazard = Some(Hazard {
                    damage: s.attr("damage").parse()?,
                    damage_type: s.attr("tipdam").parse()?,
                    side: s.attr("att").parse()?,
                    ..Default::default()
                });
            }
            "unit" => self.unit(&mut p, o, s, &mut inter, dif)?,
            "enspawn" => {
                let opts = self.room.sub("options");
                let limit = opts.value("kolspawn", 0u16)?;
                let tile_chance = opts.value("tilespawn", 0.)?;
                ensure!(
                    (0.0..=1.0).contains(&tile_chance) && limit <= u16::from(u8::MAX),
                    "invalid reinforcement parameters"
                );
                p.kind = Kind::EnemySpawn;
                p.reinforcement = Some(Box::new(Reinforcement {
                    family: opts.or("spawn", "enl2").into(),
                    limit,
                    tile_chance,
                    enemy: opts.value("entip", 0)?,
                    biome: 0,
                    ranger_rank: 1,
                    difficulty: p.difficulty,
                }));
            }
            "spawnpoint" => p.kind = Kind::Spawn,
            "bonus" if o.id() == "xp" => {
                p.kind = Kind::Bonus;
                p.xp = xp;
            }
            "area" => {
                p.kind = Kind::Area;
                p.area_density = o.value("dens", 1.)?;
                p.area_group = variant(o.tip())?;
                p.area_visual = variant(o.attr("vis"))?;
                p.area_emitter = variant(o.attr("emit"))?;
                if let Some(raw) = o.get("port") {
                    let (x, y) = raw.split_once(':').context("invalid portal target")?;
                    p.portal = Some([x.parse()?, y.parse()?]);
                }
            }
            "checkpoint" => {
                inter = i32::from(!o.has("hide"));
                if inter == 0 {
                    p.label.clear();
                }
                p.kind = Kind::Checkpoint;
                p.xp = 3 * xp;
            }
            _ if !s.attr("door").is_empty() => {
                p.kind = Kind::Door;
                if o.has("indestruct") {
                    p.hp = 10000.;
                    p.threshold = 10000.;
                }
            }
            _ if repair => {
                p.kind = Kind::Button;
                inter = 1;
                p.time = 45;
                p.all_action = "restore_power".into();
            }
            _ if merged.has("moln") => {
                let period = merged.value("period", 60u16)?;
                let phase = o.value("phase", 0u16)?;
                let damage = merged.attr("moln").parse()?;
                ensure!(phase < period && damage > 0., "invalid periodic hazard");
                p.hazard = Some(Hazard {
                    damage,
                    damage_type: 9,
                    pulse: Some(Pulse {
                        period: period.try_into()?,
                        phase,
                    }),
                    ..Default::default()
                });
            }
            _ if !s.attr("knop").is_empty() || s.attr("allact") == "alarm" => p.kind = Kind::Button,
            _ if matches!(s.attr("allact"), "stove" | "work" | "lab") => p.kind = Kind::Station,
            _ if inter == 8 && o.has("scr") => p.kind = Kind::Terminal,
            _ if inter == 8 && merged.attr("allact") == "comein" => {
                p.kind = Kind::Passage;
                if o.attr("name") == "bossroom" {
                    p.label = "bossroom".into();
                }
            }
            _ if inter == 8 => {
                p.kind = Kind::Trial;
                p.label = o.or("prob", "bossroom").into();
            }
            _ if s.attr("allact") == "exit" => p.kind = Kind::NextStage,
            _ if s.attr("allact") == "probreturn" => {
                p.kind = Kind::Backtrack;
                p.label = "exit".into();
            }
            _ if s.attr("allact") == "map" => p.kind = Kind::Map,
            _ if matches!(inter, 2 | 12) => p.kind = Kind::Terminal,
            _ if inactive => {
                inter = 0;
                p.hp = 0.;
                p.xp = 0;
            }
            _ if !s.attr("cont").is_empty() => p.kind = Kind::Container,
            _ if p.body => p.kind = Kind::Movable,
            "box" if o.child("move").is_some() => p.kind = Kind::Platform,
            "box" if inter == 0 && wall => {}
            _ => bail!("unsupported object {} ({tip})", o.id()),
        }
        if inter == 12 {
            p.all_action = "see".into();
            let trial = o.attr("prob");
            p.label = if !trial.is_empty() {
                format!("map/{trial}")
            } else if land.find("prob", &p.id).is_some() {
                format!("map/{}", p.id)
            } else {
                format!("obj/{}", o.or("name", &p.label))
            };
        }
        if p.kind == Kind::Npc && !o.has("npc") && matches!(p.id.as_str(), "vendor" | "doctor") {
            p.all_action = if p.id == "doctor" { "doc" } else { "vr" }.into();
        }
        if p.kind == Kind::Door && !interact
            || p.kind == Kind::Fixture
                && tip == "box"
                && p.device.is_none()
                && !self.object_names.contains(p.label.as_str())
        {
            p.label.clear();
        }
        if is_box {
            if o.has("pokr") {
                p.box_priority = 3;
            } else {
                p.box_layer = s.value("sloy", u8::from(!wall))?;
                p.box_priority = 1 + u8::from(interact);
            }
            if !wall {
                p.shelf = Some(if s.has("shelf") {
                    Shelf::Always
                } else {
                    Shelf::Width
                });
            }
        }
        p.interactive = inter > 0 && !(p.kind == Kind::Npc && o.has("invis"));
        p.permeable = p.kind == Kind::Door && s.attr("phis") == "2";
        p.start_dead = p.kind == Kind::Creature && o.has("die");
        Ok(p)
    }
}

fn security(
    o: &Node,
    s: &Node,
    merged: &Node,
    land: &Node,
    inactive: bool,
) -> Result<(Lock, Option<Trap>)> {
    let mut lock = Lock {
        health: merged.value("lockhp", 10.)?,
        attempts: merged.value(
            "lockatt",
            if merged.int("locktip", 1)? == 4 {
                10
            } else {
                -100
            },
        )?,
        no_block: merged.int("noblock", 0)? != 0,
        no_bypass: merged.has("noruna"),
        chance: 1.,
        ..Default::default()
    };
    if inactive || matches!(land.attr("conf"), "10" | "11") && !o.has("nobase") {
        return Ok((lock, None));
    }
    let roll = s.has("lock") && !o.has("lock") && !o.has("set");
    let base = o.num(
        "lock",
        if s.attr("cl") == "UnitCaptive" {
            1.
        } else {
            s.num("lock", 0.)?
        },
    )?;
    lock.base = if roll {
        base as f32
    } else {
        base as i32 as f32
    };
    lock.level = lock.base as i32;
    lock.initial = lock.base as u8;
    if roll {
        lock.chance = s.value("lockch", 1.)?;
        lock.difficulty = land.value("dif", 0.)?;
        lock.boost = land.has("rnd") || land.has("autolevel");
    }
    lock.kind = o.or("locktip", s.one("locktip")).parse()?;
    if !o.has("lock") {
        lock.low = s.value("low", 0.)?;
    }
    lock.mastery = o.value("locklevel", 0)?;
    ensure!(
        (0.0..=100.0).contains(&lock.base)
            && (0.0..=1.0).contains(&lock.chance)
            && (0.0..=1.0).contains(&lock.low)
            && lock.difficulty.is_finite()
            && lock.difficulty >= 0.,
        "invalid lock parameters"
    );

    let base = o.value(
        "mine",
        if o.attr("lock") == "0" {
            0
        } else {
            s.value("mine", 0)?
        },
    )?;
    if base == 0 {
        return Ok((lock, None));
    }
    let fixed = o.has("mine") || o.has("set");
    let alarm_chance = match merged.get("minetip") {
        None if s.has("mine") && s.attr("inter") != "3" => 0.4,
        None | Some("3") => 0.,
        Some("6") => 1.,
        Some(t) => bail!("invalid trap type {t}"),
    };
    let chance = s
        .get("minech")
        .filter(|_| !fixed)
        .map(str::parse)
        .transpose()?;
    let difficulty = land.value("dif", 0f32)?;
    ensure!(
        chance.is_none_or(|x| (0.0..=1.0).contains(&x))
            && difficulty.is_finite()
            && difficulty >= 0.,
        "invalid trap parameters"
    );
    Ok((
        lock,
        Some(Trap {
            base,
            fixed,
            chance,
            difficulty,
            alarm_chance,
            ..Default::default()
        }),
    ))
}

fn links(
    props: &[Prop],
    index: usize,
    o: &Node,
    s: &Node,
    room: &Node,
) -> Result<Option<Box<SwitchLink>>> {
    let resolve = |key: &str| {
        let mut matches = props
            .iter()
            .enumerate()
            .filter(|(_, p)| p.code == key || p.uid == key);
        let (id, _) = matches
            .next()
            .with_context(|| format!("missing script target {key}"))?;
        ensure!(
            !key.is_empty() && matches.next().is_none(),
            "ambiguous target {key}"
        );
        Ok(id)
    };
    let swap: Vec<_> = o
        .named("scr")
        .flat_map(|n| n.named("s"))
        .filter(|n| n.attr("act") == "swap")
        .map(|n| resolve(n.attr("targ")))
        .collect::<Result<_>>()?;
    let mut link = (!swap.is_empty()).then_some(SwitchLink::Toggle(swap));
    if let Some(scr) = o.named("scr").find(|n| n.attr("eve") == "open") {
        if o.attr("fun") == "generator" {
            ensure!(
                scr.attr("act") == "on" && !scr.attr("targ").is_empty(),
                "invalid repair action"
            );
        } else {
            ensure!(
                props[index].kind == Kind::Button
                    && link.is_none()
                    && !scr.children.is_empty()
                    && scr.children.iter().all(|s| s.attr("act") == "open"),
                "unsupported switch"
            );
            let ids = scr
                .children
                .iter()
                .map(|s| resolve(s.attr("targ")))
                .collect::<Result<_>>()?;
            link = Some(SwitchLink::Open(ids));
        }
    }
    let barrier = o.has("pole");
    if barrier || o.attr("allact") == "move3" {
        if barrier {
            ensure!(
                link.is_none()
                    && props[index].kind == Kind::Creature
                    && s.attr("cl") == "UnitAlicorn",
                "invalid barrier owner"
            );
        }
        let group = o.attr(if barrier { "pole" } else { "allid" });
        let ids: Vec<_> = room
            .named("obj")
            .filter(|n| n.get("allid") == Some(group) && (barrier || n.child("move").is_some()))
            .map(|n| resolve(n.attr("code")))
            .collect::<Result<_>>()?;
        ensure!(!ids.is_empty(), "missing linked group {group}");
        link = Some(if barrier {
            SwitchLink::Barrier(ids)
        } else {
            SwitchLink::Call(ids)
        });
    }
    Ok(link.map(Box::new))
}

impl Placements<'_> {
    // Resolve the constructor's base record separately from the identities
    // the runtime may select when it enters this particular room.
    fn identity(&self, p: &mut Prop, o: &Node, s: &Node, d: f64) -> Result<String> {
        let id = o.id();
        let class = s.attr("cl");
        let explicit = o.has("cid");
        let biome = self.land.int("biom", 0)?;
        let (prefix, first, last) = match class {
            "UnitTrap" => return Ok("mtrap".into()),
            "UnitRobobrain" => return Ok("robobrain".into()),
            "UnitBossDron" => return Ok("bossdron".into()),
            "UnitDestr" => return Ok(format!("destr{}", o.or("tr", s.attr("cid")))),
            "UnitBossUltra" => return Ok("bossultra".into()),
            "UnitTransmitter" => return Ok("transmitter".into()),
            "UnitPonPon" => return Ok("ponpon".into()),
            "UnitDamager" | "UnitTrigger" => return Ok(s.attr("cid").into()),
            "UnitTurret" => {
                let body = match s.attr("cid") {
                    "land" => 1,
                    "wall" => 2,
                    "arm" => 3,
                    "combat" => 4,
                    "boss" => 5,
                    _ => 0,
                };
                return Ok(format!("turret{body}"));
            }
            _ if explicit => return Ok(o.attr("cid").into()),
            "UnitHellhound" => return Ok(format!("hellhound{}", o.one("tr"))),
            "UnitProtect" | "UnitGutsy" if o.int("tr", 0)? > 0 => {
                return Ok(format!("{id}{}", o.attr("tr")));
            }
            "UnitDron" => ("dron", 1, 2),
            "UnitRaider" | "UnitSlaver" | "UnitRanger" | "UnitMerc" | "UnitAlicorn"
            | "UnitZebra" | "UnitEncl" => {
                let count = match id {
                    "raider" if d >= 5. => 9,
                    "raider" if d >= 2. => 5,
                    "raider" => 2,
                    "slaver" if d >= 18. => 6,
                    "slaver" if d >= 15. => 5,
                    "slaver" => 4,
                    "ranger" | "alicorn" => 3,
                    "merc" => 5,
                    "encl" => 4,
                    "zebra" if d >= 15. => 4,
                    "zebra" => 2,
                    _ => bail!("invalid unit marker {id}"),
                };
                (id, 1, count)
            }
            _ if id == "slime" => {
                let mut variant = o.int("tr", if biome == 5 { 2 } else { 0 })?;
                if variant >= 10 {
                    variant -= 10;
                    p.ai = "slmine".into();
                }
                return Ok(SLIMES.get(variant as usize).unwrap_or(&"slime").to_string());
            }
            _ if id == "scorp" => (id, 1, if d >= 5. { 2 } else { 1 }),
            _ if id == "fish" && biome == 5 => (id, 3, 3),
            _ if id == "fish" => (id, 1, 2),
            _ if id == "ant" && biome >= 1 && d >= 6. => (id, 1, 3),
            _ if id == "ant" => (id, 1, if d >= 3. { 2 } else { 1 }),
            _ if id == "zombie" && biome == 5 => (id, 5, if d >= 20. { 9 } else { 8 }),
            _ if id == "zombie" => {
                let last = match d {
                    8.0.. if biome >= 1 => 6,
                    5.0.. => 4,
                    2.0.. => 3,
                    _ => 0,
                };
                (id, 0, last)
            }
            _ if id == "bloodwing" && o.int("tr", if biome == 5 { 2 } else { 1 })? == 2 => {
                return Ok("bloodwing2".into());
            }
            "UnitBloat" if biome == 5 => ("bloat", 4, 6),
            "UnitBloat" => {
                let last = match d {
                    10.0.. => 4,
                    4.0.. => 3,
                    2.0.. => 2,
                    _ => 0,
                };
                ("bloat", 0, last)
            }
            _ => return Ok(id.into()),
        };
        if let Some(tr) = o.get("tr") {
            return Ok(if prefix == "bloat" {
                format!("bloat{}", o.int("tr", 0)?.max(0))
            } else {
                format!("{prefix}{tr}")
            });
        }
        let variants: Vec<_> = (first..=last)
            .map(|i| format!("{prefix}{i}"))
            .filter(|n| CREATURES.contains(&n.as_str()))
            .collect();
        let first = variants.first().context("empty species selection")?.clone();
        if variants.len() > 1 {
            p.variants = variants;
        }
        Ok(first)
    }

    fn unit(&self, p: &mut Prop, o: &Node, s: &Node, inter: &mut i32, dif: f64) -> Result<()> {
        let class = s.attr("cl");
        let id = self.identity(p, o, s, dif)?;
        let unit = self.data.def("unit", &id)?;
        let shape = params(self.data, unit, "phis")?;
        let combat = params(self.data, unit, "comb")?;
        let mut hp = combat.num("hp", 0.)? * o.or("multhp", o.one("hpmult")).parse::<f64>()?;
        p.id = id;
        p.label.clone_from(&p.id);
        p.width_px = shape.attr("sX").parse()?;
        p.height_px = shape.attr("sY").parse()?;
        p.condition = o.attr("trig").into();
        p.exclude_trigger = o.get("trigger").filter(|x| !x.is_empty()).map(Into::into);
        p.xp = unit.value("xp", 0u32)? * 2;
        if one_of(
            class,
            "UnitRobobrain UnitProtect UnitGutsy UnitEqd UnitSentinel UnitTurret UnitThunderTurret UnitMsp UnitDron UnitRoller UnitDestr UnitSpriteBot UnitVortex UnitTrap UnitTrigger UnitDamager",
        ) {
            p.mat = 1;
        }
        if matches!(class, "UnitTrap" | "UnitTrain" | "UnitTurret") {
            p.mass = shape.get("massa").map(str::parse).transpose()?;
        }
        match class {
            "UnitTrap" => {
                *inter = 1;
                p.kind = Kind::Snare;
                p.body = true;
                p.threshold = combat.attr("skin").parse()?;
                p.species = o.id().into();
                p.hazard = Some(Hazard {
                    damage: combat.attr("damage").parse()?,
                    damage_type: combat.attr("tipdam").parse()?,
                    ..Default::default()
                });
            }
            "UnitCaptive" => {
                *inter = 1;
                p.kind = Kind::Captive;
                p.captive_variant = o.value("tr", 0)?;
                p.cage = o.value("sr", 0)?;
                p.open_sound = "metal_door_open".into();
            }
            "UnitNPC" => {
                *inter = 1;
                let key = if o.attr("npc").is_empty() {
                    s.attr("cid")
                } else {
                    o.attr("npc")
                };
                p.kind = Kind::Npc;
                p.id = key.into();
                p.label = if key == "vendor_random" {
                    "vendor"
                } else if o.has("npc") {
                    o.or("name", key)
                } else {
                    key
                }
                .into();
            }
            "UnitPonPon" => {
                *inter = 0;
                p.kind = Kind::Npc;
                p.id = format!("{}/{}", o.id(), o.one("tr"));
                p.label = o.or("name", o.id()).into();
            }
            "UnitTrain" => {
                *inter = 0;
                p.kind = Kind::Training;
                p.body = !o.has("fix");
                if o.attr("tr") == "1" {
                    p.id = "training_armor".into();
                    p.mat = 1;
                    p.threshold = 20.;
                } else {
                    p.threshold = combat.value("skin", 0.)?;
                }
            }
            "UnitTurret" => {
                let mount = s.attr("cid");
                p.threshold = combat.value("armor", 0.)?;
                p.turret_variant = o.get("tr").map(str::parse).transpose()?;
                p.concealment = o.value(
                    "hidden",
                    match mount {
                        "hidden" => 1,
                        "hidden2" => 2,
                        _ => 0,
                    },
                )?;
                if matches!(mount, "wall" | "boss") {
                    p.turret_sweep = variant(o.attr("vis"))?;
                }
            }
            "UnitTrigger" | "UnitDamager" => {
                *inter = 1;
                // Both constructors set sloy to zero after loading the unit.
                p.box_layer = 0;
                let settings = unit.sub("un");
                let kind = if unit.named("un").any(|u| u.tip() == "3") {
                    p.terrain = Some(TerrainEffect {
                        radius: 5.,
                        damage: 1000.,
                    });
                    p.die_sound = "expl1".into();
                    DeviceKind::Charge
                } else {
                    if let Some(snd) = unit.child("snd") {
                        p.open_sound = snd.attr("act").into();
                    }
                    if class == "UnitTrigger" {
                        match o.or("res", settings.attr("res")) {
                            "noise" => DeviceKind::Noise,
                            "damgren" => DeviceKind::Link,
                            "hturret2" => DeviceKind::Beam,
                            "damshot" => DeviceKind::Plate,
                            "" => DeviceKind::ControlBeam,
                            v => bail!("unknown trigger response {v}"),
                        }
                    } else {
                        match settings.tip() {
                            "1" => DeviceKind::Pulse,
                            "2" => DeviceKind::Burst,
                            v => bail!("unknown device {v}"),
                        }
                    }
                };
                p.faction = unit.attr("fraction").parse()?;
                let skill = settings.attr("skill");
                ensure!(!skill.is_empty(), "missing device skill");
                p.time = 30;
                p.device = Some(Box::new(Device {
                    kind,
                    faction: p.faction,
                    skill: skill.into(),
                    difficulty: p.difficulty,
                    rank: 0,
                    fired: 0,
                }));
            }
            _ => {
                p.kind = Kind::Creature;
                p.label = o.or("name", &p.id).into();
                p.alarm = o.attr("alarm").into();
                p.dialogue = o.attr("scr").into();
                p.deployments = o.value("emit", 0)?;
                match class {
                    "UnitBossRaider" if o.one("tr") == "1" && !o.has("cid") => {
                        p.id = "bossraider1".into()
                    }
                    "UnitBossEncl" => {
                        p.id = format!("bossencl{}", o.one("tr"));
                        p.command_slot = Some(o.value("tr", 1)?);
                        ensure!(
                            COMMANDERS.contains(&p.id.as_str()),
                            "unknown commander {}",
                            p.id
                        );
                    }
                    "UnitThunderHead" => {
                        p.width_px = 4110.;
                        p.height_px = 1740.;
                        p.mat = 10;
                    }
                    "UnitBossNecr" => p.area_group = Some(AreaGroup::Necromancer),
                    "UnitSlime" => {
                        p.mat = 12;
                        if p.ai == "slmine" {
                            hp *= 0.01;
                        }
                    }
                    "UnitEncl" if unit.named("un").any(|n| n.has("enclweap")) => p.no_drop = true,
                    _ => {}
                }
                if p.ai.is_empty() {
                    if class == "UnitZombie" && !self.land.id().is_empty() {
                        p.ai = match o.attr("dig") {
                            "0" => "",
                            "1" => "dig",
                            "2" => "listen",
                            "3" => "wait_up",
                            _ => "ambush",
                        }
                        .into();
                    } else if unit.named("un").any(|n| n.has("stay")) {
                        p.ai = "stay".into();
                    }
                }
                if p.alarm.is_empty() && o.named("scr").any(|n| n.attr("eve") == "alarm") {
                    p.alarm = format!("{}/alarm", p.code);
                }
                if p.dialogue.is_empty()
                    && o.named("scr").any(|n| {
                        n.or("eve", "die") == "die"
                            && n.named("s").any(|s| s.attr("act") == "dialog")
                    })
                {
                    p.dialogue = format!("{}/die", p.code);
                }
                let param = params(self.data, unit, "param")?;
                let bank = param.attr("hero");
                if !bank.is_empty() {
                    let female = format!("{bank}_f");
                    let bank = if self.pools.contains_key(&female)
                        && params(self.data, unit, "vis")?.attr("sex") == "w"
                    {
                        &female
                    } else {
                        bank
                    };
                    p.hero = o.value("hero", 0)?;
                    p.elite_names = Some(
                        self.pools
                            .get(bank)
                            .with_context(|| format!("missing elite names {bank}"))?
                            .clone(),
                    );
                }
            }
        }
        if class != "UnitTrap" {
            p.species = population::unit_id(&p.id).into();
        }
        p.hp = hp as f32;
        Ok(())
    }
}
