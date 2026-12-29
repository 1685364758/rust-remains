use super::*;
use crate::{
    grid,
    model::Kind,
    scene::{Prop, Scene},
};
use props::{NamePools, Placements};

const EVENTS: &str = "owner event action target value down entry_x entry_y number";

fn actions(owner: &str, event: &str, s: &Node) -> Vec<Row> {
    let commands = if s.has("act") {
        std::slice::from_ref(s)
    } else {
        &s.children[..]
    };
    commands
        .iter()
        .filter(|n| n.tag != "s1")
        .map(|n| {
            let at = n.attr("act") == "gotoland" && n.attr("n") == "1";
            row![
                owner,
                event,
                n.attr("act"),
                n.attr("targ"),
                n.attr("val"),
                if at { "0" } else { n.z("opt1") },
                if at { n.attr("opt1") } else { "" },
                if at { n.attr("opt2") } else { "" },
                n.attr("n")
            ]
        })
        .collect()
}
fn events(room: &Node, trial: Option<&Node>, units: &HashSet<&str>) -> Vec<Row> {
    let mut rows = vec![];
    for o in room.named("obj").filter(|o| !story::inline(o)) {
        let code = o.attr("code");
        let unit = units.contains(code);
        for scr in o.named("scr") {
            let event = scr.or("eve", if unit { "die" } else { "act" });
            if event == "alarm"
                || event == "open" && o.attr("fun") != "generator"
                || unit && scr.named("s").any(|n| n.attr("act") == "dialog")
            {
                continue;
            }
            rows.extend(
                actions(code, event, scr)
                    .into_iter()
                    .filter(|r| r[2] != "swap"),
            );
        }
    }
    if let Some(t) = trial {
        for s in t.named("scr") {
            if s.attr("eve") == "close" {
                rows.push(row![
                    "",
                    "close",
                    "script",
                    "",
                    story::completion(t),
                    0,
                    "",
                    "",
                    ""
                ]);
            } else {
                rows.extend(actions("", s.attr("eve"), s));
            }
        }
    }
    rows
}
fn waves(dir: &Path, t: &Node, room: &Node) -> Result<()> {
    ensure!(
        t.child("wave").is_some() && room.find("obj", "enspawn").is_some(),
        "missing wave or spawn point"
    );
    let mut rows = vec![];
    for (i, wave) in t.named("wave").enumerate() {
        ensure!(
            !wave.children.is_empty() && wave.has_only("t"),
            "invalid wave {i}"
        );
        for unit in &wave.children {
            ensure!(
                unit.tag == "obj" && unit.children.is_empty() && unit.has_only("id tr hero"),
                "unsupported wave unit {:?}",
                unit.attrs
            );
            let name = format!("{}{}", unit.id(), unit.attr("tr"));
            let id = match name.as_str() {
                "landturret" => "turret1",
                "robot" => "robobrain",
                "hellhound" => "hellhound1",
                s => s,
            };
            rows.push(row![i, wave.attr("t"), id, unit.z("hero")]);
        }
    }
    write(dir, "waves", "wave seconds id hero", rows)
}
fn template(dir: &Path, room: &Node, trial: Option<&Node>, right: bool) -> Result<()> {
    let opts = room.sub("options");
    let mut role = opts.tip();
    let mut level = opts.attr("level").parse::<u32>().unwrap_or(0).to_string();
    let mut goals = vec![];
    let mut prizes = vec![];
    if let Some(t) = trial {
        role = if t.has("imp") { "priority" } else { "trial" };
        level = t.z("level").into();
        ensure!(t.child("con").is_some(), "missing trial rules");
        for c in t.named("con") {
            if c.tip() == "wave" && c.attrs.len() == 1 && t.named("con").count() == 1 {
                goals.push("wave".into());
                waves(dir, t, room)?;
                continue;
            }
            let kind = c.or("tip", "box");
            ensure!(
                matches!(kind, "box" | "unit"),
                "unsupported condition {kind}"
            );
            let before = goals.len();
            for o in room.named("obj") {
                let matches =
                    |field: &str| !c.attr(field).is_empty() && o.attr(field) == c.attr(field);
                if matches("uid") || kind == "unit" && matches("qid") {
                    goals.push(format!("{kind}:{}", o.attr("code")));
                }
            }
            ensure!(goals.len() != before, "missing objective {:?}", c.attrs);
        }
        prizes.extend(
            room.named("obj")
                .filter(|o| o.has("prize"))
                .map(|o| o.attr("code")),
        );
    }
    let stock = if role == "uniq" || opts.has("uniq") {
        1
    } else {
        2
    };
    let random = trial.is_none()
        && !opts.has("nornd")
        && !one_of(role, "beg0 back roof pass passroof roofpass vert surf");
    write(
        dir,
        "template",
        "role level stock back sockets goals prizes prize_active right_wall combat sealed random",
        [row![
            role,
            level,
            stock,
            opts.attr("back"),
            room.text("doors"),
            goals.join("|"),
            prizes.join("|"),
            flag(trial.is_some_and(|t| t.has("prize"))),
            flag(right),
            flag(trial.is_some_and(|t| t.tip() == "2")),
            flag(trial.is_some_and(|t| t.has("close"))),
            flag(random)
        ]],
    )
}
fn regions(dir: &Path, w: &World<'_>) -> Result<()> {
    let mut expeditions = vec![];
    for (&id, &land) in &w.lands {
        let opts = land.sub("options");
        if land.has("rnd") {
            let origin = w.variants.get(id).copied().unwrap_or("");
            expeditions.push(row![
                id,
                land.attr("mx"),
                land.attr("my"),
                land.z("locx"),
                land.z("locy"),
                land.attr("exit"),
                terrain::alternate(land)?,
                land.z("dif"),
                land.attr("conf"),
                land.attr("biom"),
                opts.or("xp", "100"),
                origin,
                if land.attr("conf") == "10" {
                    "yellow"
                } else {
                    opts.attr("color")
                },
                if origin.is_empty() {
                    ""
                } else {
                    opts.attr("music")
                }
            ]);
        }
        let mut events = vec![];
        for s in land.named("scr").filter(|s| s.attr("eve") == "take") {
            let item = s.attr("item");
            if let Some(name) = story::take(land, s) {
                events.push(row![item, "take", "script", "", name, 0, "", "", ""]);
            } else {
                events.extend(actions(item, "take", s));
            }
        }
        let path = dir.join(id);
        fs::create_dir_all(&path)?;
        write(&path, "take", EVENTS, events)?;
    }
    write(
        dir,
        "expeditions",
        "region width height start_x start_y exit alternate_exit_from difficulty conf biome horseshoe_xp source color music",
        expeditions,
    )
}
fn music(cx: &Context, dir: &Path, w: &World<'_>) -> Result<()> {
    let home = w.rooms.first().context("no rooms")?.land;
    write(
        dir,
        "music",
        "track",
        [row![home.sub("options").attr("music")]],
    )?;
    write(
        dir,
        "fixed_music",
        "region",
        w.lands
            .values()
            .filter(|l| l.sub("options").has("postmusic"))
            .map(|l| row![l.id()]),
    )?;
    let combat = population::music(w.data)?;
    let mut songs: BTreeSet<_> = combat.iter().map(|r| r[1].as_str()).collect();
    let mut scripts = HashSet::new();
    let mut speakers = HashSet::new();
    let tracks = |s: &Node| s.attr("act") == "music";
    for r in &w.rooms {
        songs.insert(
            r.room
                .sub("options")
                .or("music", r.land.sub("options").attr("music")),
        );
        for o in r.room.named("obj") {
            if let Some(id) = o.get("scr") {
                scripts.insert(id);
            }
            if let Some(id) = o.get("npc") {
                speakers.insert(id);
            }
            songs.extend(
                o.named("scr")
                    .flat_map(|s| s.named("s"))
                    .filter(|s| tracks(s))
                    .map(|s| s.attr("val")),
            );
        }
    }
    for dial in w
        .game
        .named("npc")
        .filter(|n| speakers.contains(n.id()))
        .flat_map(|n| n.named("dial"))
    {
        songs.insert(dial.attr("music"));
        songs.extend(
            dial.named("scr")
                .flat_map(|s| s.named("s"))
                .filter(|s| tracks(s))
                .map(|s| s.attr("val")),
        );
    }
    songs.extend(
        w.game
            .named("scr")
            .filter(|s| scripts.contains(s.id()))
            .flat_map(|s| s.named("s"))
            .filter(|s| tracks(s))
            .map(|s| s.attr("val")),
    );
    songs.insert("mainmenu");
    songs.remove("");
    for song in &songs {
        ensure!(
            cx.input.join(format!("Music/{song}.mp3")).is_file(),
            "missing track {song}"
        );
    }
    write(dir, "tracks", "track", songs.into_iter().map(|s| row![s]))?;
    write(dir, "combat_music", "id track priority", combat)
}
struct References {
    fixtures: BTreeSet<String>,
    species: BTreeSet<String>,
    mechanisms: HashSet<String>,
    residents: Residents,
}
impl References {
    fn collect(&mut self, p: &Prop, keys: &mut Keys, names: &HashSet<&str>) -> Result<()> {
        if p.kind == Kind::Npc {
            self.residents.insert((p.id.clone(), p.flying));
        }
        let device = p.device.is_some();
        if matches!(p.kind, Kind::Fixture | Kind::Training)
            && p.width_px != 0.
            && (!device || p.terrain.is_some())
        {
            self.fixtures.insert(p.id.clone());
            if p.id.starts_with("turret") {
                self.species.insert(p.id.clone());
            }
        }
        if device || p.kind == Kind::Snare {
            self.mechanisms.insert(p.id.clone());
            self.species.insert(p.id.clone());
        }
        if p.kind == Kind::Creature {
            self.species.insert(p.id.clone());
            keys.insert(key("unit", &p.label));
        }
        match p.kind {
            Kind::Training => {
                self.species.insert(p.label.clone());
                keys.insert(key("unit", &p.label));
            }
            Kind::Mine => {
                keys.insert(key("weapon", &p.id));
                self.fixtures.insert(p.id.clone());
            }
            Kind::Snare | Kind::Captive | Kind::Npc => {
                keys.insert(key("unit", &p.label));
            }
            _ if device => {
                keys.insert(key("unit", &p.label));
            }
            Kind::Trial => {
                keys.insert(key("map", &p.label));
            }
            _ if p.all_action == "see" => {
                let (kind, id) = p.label.split_once('/').context("missing inspect label")?;
                keys.insert(key(kind, id));
            }
            _ if !p.label.is_empty()
                && (p.interactive || p.body || names.contains(p.label.as_str())) =>
            {
                keys.insert(key("obj", &p.label));
            }
            _ => {}
        }
        Ok(())
    }
}
struct Compiler<'a> {
    forms: grid::Forms<'a>,
    world: &'a World<'a>,
    refs: References,
    names: HashSet<&'a str>,
    pools: &'a NamePools,
    cutouts: HashSet<&'a str>,
    trials: HashMap<&'a str, &'a Node>,
}
impl Compiler<'_> {
    fn build(&mut self, dir: &Path, r: &Room<'_>, folder: &str, keys: &mut Keys) -> Result<Row> {
        let land = r.land;
        let room = &r.room;
        for step in room
            .named("obj")
            .flat_map(|o| o.named("scr"))
            .flat_map(|s| s.named("s"))
            .filter(|n| n.attr("act") == "landlevel")
        {
            keys.insert(key("map", step.attr("val")));
            add(keys, "pip", "recLevel isperslvl wrLevel");
        }
        let data = self.world.data;
        let places = loot::placements(data, room)?;
        let random = land.has("rnd");
        let variants = art_variants(land, room);
        let name = room.attr("name");
        let trial = if let Some(id) = room.get("fixed_trial") {
            Some(*self.trials.get(id).context("missing fixed trial")?)
        } else if random {
            land.find("prob", name)
        } else {
            None
        };
        if random {
            population::points(dir, room, &places)?;
        }
        if random || trial.is_some() {
            template(dir, room, trial, variants.contains(&"right"))?;
        }
        let defaults = land.sub("options");
        let opts = room.sub("options");
        let z = room.int("z", 0)?;
        let start =
            z == 0 && room.get("x") == land.get("locx") && room.get("y") == land.get("locy");
        let shaft = opts.has("bezdna")
            || land.attr("conf") == "3" && matches!(opts.tip(), "pass" | "passroof");
        let color = opts.or("color", if random { "" } else { defaults.attr("color") });
        let restricted = defaults.has("desoff") || opts.has("desoff");
        let unit = data.def("unit", "littlepip")?;
        let (shape, movement) = (unit.sub("phis"), unit.sub("move"));
        let props = Placements {
            data,
            land,
            room,
            pools: self.pools,
            object_names: &self.names,
        }
        .compile(&places)?;
        let units = props
            .iter()
            .filter(|p| p.kind == Kind::Creature)
            .map(|p| p.code.as_str())
            .collect();
        write(dir, "events", EVENTS, events(room, trial, &units))?;
        loot::rewards(dir, data, Some(land), room, &places, &units, keys)?;
        for p in &props {
            self.refs.collect(p, keys, &self.names)?;
        }
        let field = |key, default| opts.or(key, defaults.or(key, default));
        let scene = Scene {
            region: land.id().into(),
            room: r.key.clone(),
            columns: grid::WIDTH as i32,
            rows: grid::HEIGHT as i32,
            tiles: self.forms.tiles(data, room, restricted)?,
            props,
            width: shape.attr("sX").parse()?,
            height: shape.attr("sY").parse()?,
            speed: movement.attr("speed").parse()?,
            accel: movement.attr("accel").parse()?,
            maxdy: opts.value("maxdy", 20.)?,
            sky: opts.has("sky"),
            zoom: opts.value("zoom", 1)?,
            tremor: opts.value("trus", 0)?,
            artillery: defaults
                .get("art")
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            train: opts.has("train"),
            base: opts.has("base"),
            levit_off: opts.has("levitoff"),
            port_off: opts.has("portoff"),
            des_off: restricted,
            pet_off: opts.has("petoff"),
            map_off: trial.is_some() || opts.has("nomap"),
            clear: opts.has("noblack"),
            fade: opts.has("retdark"),
            range: field("vis", "1").parse()?,
            water: field("wopac", "0").parse()?,
            radiation: field("rad", "0").parse()?,
            water_radiation: field("wrad", "1").parse()?,
            water_damage: field("wdam", "0").parse()?,
            water_kind: field("wtipdam", "7").parse()?,
        };
        fs::write(dir.join("scene.pc"), postcard::to_allocvec(&scene)?)?;
        Ok(row![
            room.attr("x"),
            room.attr("y"),
            z,
            name,
            flag(start),
            color,
            opts.or("music", defaults.attr("music")),
            flag(shaft),
            land.id(),
            land.attr("file"),
            sky_for(land, room, &self.cutouts)?,
            flag(open_air(land, room)),
            if color.is_empty() {
                ""
            } else {
                opts.attr("colorfon")
            },
            r.key,
            variants.join("|"),
            folder,
            flag(land.has("autolevel"))
        ])
    }
}
pub(super) fn stage(
    cx: &Context,
    dir: &Path,
    w: &World<'_>,
    pools: &NamePools,
    en: &Node,
    keys: &mut Keys,
) -> Result<(Node, Residents)> {
    regions(dir, w)?;
    music(cx, dir, w)?;
    let trials = w.trials()?;
    let residents = w.lands.values().any(|l| l.attr("conf") == "10");
    let room = population::encounters(w.data, residents, !trials.is_empty())?;
    let mut refs = References {
        fixtures: words("turret0 turret1 mine hmine plamine")
            .map(str::to_owned)
            .collect(),
        species: CREATURES.iter().map(|s| s.to_string()).collect(),
        mechanisms: HashSet::new(),
        residents: Residents::new(),
    };
    if residents {
        keys.insert(key("unit", "stabpon"));
    }
    for obj in room.named("obj") {
        let id = obj.or("cid", obj.id());
        if obj.id() == "mine" {
            refs.fixtures.insert(id.into());
            keys.insert(key("weapon", id));
        }
        if one_of(obj.id(), "trlaser trplate trcans trridge damgren damshot") {
            keys.insert(key("unit", id));
        }
    }
    // These summoned children have no editor placements.
    let mut defs = w.data.clone();
    for (id, class) in [
        ("scythe", "UnitScythe"),
        ("ttur", "UnitThunderTurret"),
        ("dront", "UnitDron"),
    ] {
        defs.children.push(population::object(
            id,
            id,
            &[("cl", class), ("tip", "unit")],
        ));
    }
    let places = loot::placements(&defs, &room)?;
    let props = Placements {
        data: &defs,
        land: &EMPTY,
        room: &room,
        pools,
        object_names: &HashSet::new(),
    }
    .compile(&places)?;
    for p in &props {
        if p.kind == Kind::Npc {
            refs.residents.insert((p.id.clone(), false));
        }
    }
    fs::write(dir.join("encounters.pc"), postcard::to_allocvec(&props)?)?;
    loot::rewards(dir, &defs, None, &room, &places, &HashSet::new(), keys)?;
    let mut compiler = Compiler {
        forms: grid::Forms::new(w.data),
        world: w,
        refs,
        pools,
        names: en
            .named("obj")
            .filter(|n| !n.text("n").is_empty())
            .map(Node::id)
            .collect(),
        cutouts: w
            .data
            .named("back")
            .filter(|n| n.has("er"))
            .map(Node::id)
            .collect(),
        trials: trials.into_iter().map(|t| (t.id(), t)).collect(),
    };
    let mut folders = HashSet::new();
    let mut region = vec![];
    for r in &w.rooms {
        // Windows strips trailing spaces and dots from the physical folder.
        // Logical keys are preserved for the art atlas and save data.
        let name = r.key.trim_end_matches([' ', '.']);
        ensure!(
            name.split('/')
                .all(|s| !matches!(s, "" | "." | "..") && !s.contains(['\\', ':']))
                && folders.insert(name.to_lowercase()),
            "invalid or duplicate room path {}",
            r.key
        );
        let path = dir.join(name);
        fs::create_dir_all(&path)?;
        region.push(
            compiler
                .build(&path, r, name, keys)
                .with_context(|| r.key.clone())?,
        );
    }
    let refs = compiler.refs;
    write(
        dir,
        "fixtures",
        "id",
        refs.fixtures.into_iter().map(|id| row![id]),
    )?;
    write(
        dir,
        "region",
        "x y z name start color music shaft region file sky outdoor sky_tint art_path art_variants folder autolevel",
        region,
    )?;
    weapons::targets(dir, w.data, &refs.species, &refs.mechanisms)?;
    keys.extend(
        refs.species
            .iter()
            .map(|s| key("unit", population::unit_id(s))),
    );
    Ok((room, refs.residents))
}
