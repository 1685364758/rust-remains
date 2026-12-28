//! External save interchange. All gameplay restoration stays in Session.
use super::*;
use crate::room::{DeviceKind, Object};
use std::{fs::File, path::Path};
pub(crate) mod amf;
use amf::Value as V;
#[path = "flash/quests.rs"]
mod tasks;

pub(super) fn matches(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("sav"))
}
impl Session<'_, '_> {
    pub(super) fn read_save(
        &self,
        storage: &Storage,
        path: &Path,
        slot: Option<usize>,
    ) -> Result<Save, String> {
        if !matches(path) {
            return storage
                .read(path, slot, self.resources())
                .map_err(|e| e.to_string());
        }
        let bytes = File::open(path)
            .and_then(file::read_bytes)
            .map_err(|e| e.to_string())?;
        let save = import(&bytes, &self.catalog, &self.data, &self.atlas)?;
        storage
            .check_binding(path, slot, save, self.resources())
            .map_err(|e| e.to_string())
    }
}
pub(super) fn export(
    path: &Path,
    save: &Save,
    c: &Catalog,
    d: &PipData,
    atlas: &Atlas,
) -> Result<(), String> {
    let bytes = encode(save, c, d, atlas)?;
    crate::profile::replace(path, &[&bytes]).map_err(|e| e.to_string())
}
const COLORS: [&str; 5] = ["cFur", "cHair", "cHair1", "cEye", "cMagic"];

// Interact.setAct retains the result in saveLock/saveMine even after it
// clears the runtime difficulty. 102 denotes a jammed lock, not a level.
const RELEASED: i32 = 101;
const JAMMED: i32 = 102;

fn import_object(
    obj: &mut Object,
    original: &Object,
    encounters: &BTreeMap<String, Object>,
    record: &V,
) -> Result<(), &'static str> {
    let fields = record.fields()?;
    if obj.kind == Kind::Area {
        // Area.save persists the switch, never the current occupant.
        if let Some(enabled) = fields.get("enabled") {
            obj.enabled = enabled.yes();
        }
        return Ok(());
    }
    if obj.kind == Kind::Bonus {
        obj.opened = record.get("sost").num() == 2.;
        return Ok(());
    }
    let variant = match record.get("tr") {
        V::Number(n) => Some(*n as u8),
        v => v.text().parse().ok(),
    };
    let weapon = if obj
        .device
        .as_ref()
        .is_some_and(|d| d.kind == DeviceKind::Pulse)
    {
        // UnitDamager stores the gun in tr, as a one-based slot or item ID.
        match variant {
            Some(slot @ 1..=5) => {
                Some(["lshot", "hunt", "assr", "dartgun", "flamer"][usize::from(slot - 1)])
            }
            _ => Some(record.get("tr").text()),
        }
    } else {
        fields.get("weap").map(V::text)
    };
    obj.import_actor(encounters, variant, weapon);
    let dead = record.get("dead").yes();
    if dead && obj.hp > 0. {
        obj.hp = 0.;
    }
    if obj.is_turret() {
        if record.get("off").yes() {
            obj.power_down_turret();
        }
        if record.get("reprog").yes() {
            obj.actor.as_mut().unwrap().ai = "ally".into();
        }
    }
    if let Some(device) = &obj.device {
        if dead {
            // A spent trigger must not run its death action again on entry.
            obj.enabled = false;
            obj.interactive = false;
        } else if device.kind.is_trigger() && matches!(record.get("status").num(), 1. | 2.) {
            obj.interactive = false;
            obj.opened = record.get("status").num() == 1.;
            obj.revealed = true;
        }
    }
    if let Some(sign) = fields.get("sign") {
        obj.sign = sign.yes();
    }
    if let Some(lock) = fields.get("lock") {
        let level = lock.num() as i32;
        // Flash can retain a jammed terminal after its alarm was cleared.
        // The saved lock takes precedence over a fresh random alarm roll.
        if matches!(obj.kind, Kind::Terminal | Kind::Checkpoint)
            && (level == JAMMED || (1..100).contains(&level) && !record.get("mine").yes())
        {
            obj.trap = None;
            obj.lock.level = i32::from(obj.lock.initial);
        }
        match level {
            0 | RELEASED => obj.lock.level = 0,
            JAMMED => obj.lock.level = 100,
            1..=99 => {
                let mastery = record.get("lockLevel").num() as u8;
                obj.lock.import_roll(&original.lock, level, mastery);
            }
            _ => {}
        }
    }
    // Placed mines store their own lifetime in dead. A zero saveMine
    // is also the default on an untouched standalone mine.
    if obj.kind != Kind::Mine {
        if let Some(trap) = &mut obj.trap
            && let Some(mine) = fields.get("mine")
        {
            match mine.num() as i32 {
                0 => *trap = original.trap.unwrap_or_default(),
                RELEASED => trap.level = 0,
                level @ 1..=99 => trap.import_rank(level as u8),
                _ => {}
            }
            if record.get("expl").yes() {
                trap.level = 0;
            }
        }
        obj.select_terminal_security();
    }
    let looted = record.get("loot").yes();
    match obj.kind {
        _ if matches!(obj.kind, Kind::Door | Kind::Button) || obj.is_loot_container() => {
            if let Some(open) = fields.get("open") {
                obj.opened = open.yes();
            }
            // Looted boxes have a separate visual open state in Flash.
            if obj.is_loot_container() && looted {
                obj.opened = true;
            }
            if obj.opened && (obj.alarm_panel() || obj.restores_power()) {
                obj.interactive = false;
            }
        }
        Kind::Terminal if looted => obj.interactive = false,
        Kind::Snare if dead => crate::play::hazards::retire(obj, obj.center.into()),
        Kind::Snare if record.get("rearm").yes() => {
            obj.rearmed = true;
            obj.revealed = true;
        }
        Kind::Captive => obj.opened = record.get("statusCapt").yes(),
        Kind::Checkpoint if record.get("act").yes() => {
            obj.lock.level = 0;
            obj.opened = true;
            obj.triggered = record.get("used").yes();
            obj.trap = None;
        }
        _ => {}
    }
    if looted {
        obj.take_loot();
    }
    Ok(())
}

pub(super) fn import(
    bytes: &[u8],
    c: &Catalog,
    d: &PipData,
    atlas: &Atlas,
) -> Result<Save, String> {
    let root = amf::decode(bytes)?;
    let game = root.get("game");
    let p = root.get("pers");
    let app = root.get("app");
    let inv = root.get("invent");
    if root.get("est").num() != 1.
        || p.get("dead").yes()
        || !matches!(root.get("ver").text(), "1.0.4" | "1.0.2")
    {
        return Err("unsupported Flash save or ended campaign".into());
    }
    let mut campaign = Campaign {
        name: p.get("persName").text().to_owned(),
        difficulty: game.get("dif").num() as u8,
        ..default()
    };
    campaign.rules.limited_weight = root.get("hardInv").yes();
    campaign.rules.slow_learning = p.get("levelSkAdd").num() == 3.;
    campaign.rules.fast_xp = p.get("xpDelta").num() == 3000.;
    campaign.rules.random_growth = p.get("rndpump").yes();
    campaign.rules.hardcore = p.get("hardcore").yes().then(|| root.get("n").num() as u8);
    if app.fields().is_ok() {
        campaign.appearance.colors = COLORS.map(|k| app.get(k).num() as u32);
        campaign.appearance.hair = app.get("fHair").num() as u8;
        campaign.appearance.eyes = app.get("fEye").num() as u8;
        campaign.appearance.streak = app.get("visHair1").yes();
    }
    if !campaign.valid() || campaign.name.len() > 256 {
        return Err("invalid Flash campaign".into());
    }
    let mut progress = Progress {
        rules: campaign.rules,
        skill_points: p.get("skillPoint").num() as u32,
        perk_points: p.get("perkPoint").num() as u32,
        ..default()
    };
    let level = p.get("level").num() as u32;
    if !progress.set_level(level) {
        return Err("invalid Flash level".into());
    }
    let xp = p.get("xp").num() as u64;
    if xp >= progress.xp && xp - progress.xp < progress.remaining() {
        progress.xp = xp
    }
    for (key, tree, perk) in [
        ("skills", &mut progress.skills, false),
        ("perks", &mut progress.perks, true),
    ] {
        for (id, v) in p.get(key).fields()? {
            if let Some(a) = d.progression.find(id)
                && a.perk == perk
                && v.yes()
            {
                tree.insert(id.clone(), (v.num() as u16).min(a.limit));
            }
        }
    }
    let fraction = |k| match p.get(k) {
        V::Number(n) => *n as f32,
        _ => 1.,
    };
    let mut memory = Memory::default();
    let mut growth = Growth::default();
    memory.vendors.import_flash(game.get("vendors"), d);
    memory.objectives.reputation = p.get("rep").num() as i32;
    let mut flags = tasks::read(game, d, &mut memory.objectives, &mut growth.defeats)?;
    if p.get("alicorn").yes() {
        flags.insert("alicorn".into());
    }
    let character = Character {
        progress,
        organs: ["headHP", "torsHP", "legsHP"].map(fraction),
        blood: fraction("bloodHP"),
        magic: fraction("manaHP"),
        medical: !flags.contains("nomed"),
    };
    if !character.valid(d) {
        return Err("invalid Flash character".into());
    }
    growth.pets.selected = match p.get("pet").text() {
        "phoenix" => Some(Follower::Phoenix),
        "owl" => Some(Follower::Owl),
        _ => None,
    };
    growth.pets.owl = fraction("owlhp").clamp(0., 1.);
    if let Ok(effects) = p.get("addictions").fields() {
        for (k, v) in effects {
            if k.starts_with("post_") && d.timed_effects.contains_key(k) {
                growth.addictions.insert(k.clone(), v.num() as u16);
            }
        }
    }
    let inventory = InventorySave::import_flash(inv, c, d, &mut memory.vault, &mut growth.armor)?;
    let previous = inv.get("prevArmor").text();
    campaign.armor = c
        .find(crate::catalog::Kind::Armor, previous, 0)
        .filter(|&id| c.get(id).role == crate::catalog::Role::Outfit)
        .map(|_| previous.to_owned());
    let mut ordered = BTreeMap::new();
    for (i, v) in game.get("notes").fields()? {
        if !v.text().is_empty() {
            ordered.insert(
                i.parse::<u32>().map_err(|_| "invalid note index")?,
                v.text().to_owned(),
            );
        }
    }
    memory.notes = ordered.into_values().collect();
    let lands = game.get("lands").fields()?;
    for (id, land) in lands {
        if !atlas.includes(id) {
            continue;
        }
        if land.get("access").yes() {
            flags.insert(format!("openland_{id}"));
        }
        if land.get("passed").yes() {
            flags.insert(format!("passed_{id}"));
        }
        if land.get("visited").yes() {
            flags.insert(format!("{id}_visited"));
            let stage = land.get("st").num() as u8;
            if atlas.random_floor(id) {
                // LandAct.st survives a load. The return trip generates the map.
                memory.routes.stages.insert(id.clone(), stage);
            } else if let Some(book) = atlas.1.get(id) {
                memory
                    .routes
                    .runs
                    .insert(id.clone(), book.start(level, stage));
            }
        }
    }
    let source = game.get("land").text();
    if d.destinations
        .iter()
        .any(|land| land.id == source && !land.base)
        && atlas.includes(source)
    {
        memory.routes.expedition = Some(source.to_owned());
    }
    let current = if atlas.1.contains_key(source) {
        Journey::HOME
    } else {
        source
    };
    if !atlas.0.contains_key(current) {
        return Err(format!("unknown Flash location {source}"));
    }
    if current == Journey::HOME || flags.contains("rbl_visited") {
        memory.routes.base = Some(Journey::HOME.into());
    }
    let objects = game.get("objs").fields()?;
    let loot_level = travel::loot_level(level, &flags);
    for id in atlas.0.keys() {
        let active = id == current;
        let info = game.get("lands").get(id);
        if !active && !info.get("visited").yes() {
            continue;
        }
        let baseline = || {
            let mut region = atlas
                .region(id, &default(), None)?
                .for_campaign(campaign.difficulty);
            region.scale_land(crate::progression::land_difficulty(level));
            Ok::<_, String>(region)
        };
        let base = baseline()?;
        let (mut journey, mut room) = Journey::enter_with_triggers(baseline()?, None, &flags)?;
        journey.loot_level = loot_level;
        let mut pending = Vec::new();
        let mut checkpoint = None;
        let mut priority = 0;
        for (&key, r) in journey
            .region
            .rooms
            .iter_mut()
            .chain(std::iter::once((&journey.at, &mut room)))
            .filter(|(_, r)| r.trial.is_none())
        {
            for (obj, original) in r.objects.iter_mut().zip(&base.rooms[&key].objects) {
                if obj.code.is_empty() {
                    continue;
                }
                if let Some(record @ V::Record(..)) = objects.get(&obj.code) {
                    import_object(obj, original, &base.encounters, record)?;
                    // Interact.loot(true) replays only explicit @imp rewards
                    // awaiting pickup, even if their owner is already dead.
                    if record.get("loot").num() == 2. {
                        let mut rng = fastrand::Rng::new();
                        for spec in &original.contents {
                            if matches!(spec.origin, crate::room::LootOrigin::Important(_)) {
                                pending.push((
                                    key,
                                    Drop::spill(spec.clone(), obj.center.into(), &mut rng),
                                ));
                            }
                        }
                    }
                    if obj.kind == Kind::Checkpoint && obj.opened {
                        // Location.createObj also checks prevCPCode. A main
                        // terminal starts powered, so act=2 alone does not
                        // mean the player has registered its return point.
                        let rank = if active && p.get("cp").text() == obj.code {
                            4
                        } else if info.get("cp").text() == obj.code {
                            3
                        } else if p.get("cp").text() == obj.code
                            || p.get("prevcp").text() == obj.code
                        {
                            2
                        } else {
                            u8::from(!obj.main && record.get("act").num() == 2.)
                        };
                        if rank > priority {
                            priority = rank;
                            checkpoint = Some((r.name.clone(), obj.code.clone()));
                        }
                    }
                }
            }
        }
        let mut world = JourneySave::from_flash(&base, journey, room, pending)?;
        world.checkpoint = checkpoint;
        if active {
            world.triggers = flags.clone()
        } else {
            world.clear_campaign_flags()
        }
        world.clone().restore(base, c, d)?;
        memory.visited.insert(id.clone(), world);
    }
    let world = memory
        .visited
        .remove(current)
        .ok_or("missing active region")?;
    Ok(Save {
        timestamp: root.get("date").num() as u64,
        played: game.get("t_save").num() as u64,
        hud: true,
        character,
        inventory,
        world,
        memory,
        campaign,
        growth,
    })
}
pub(super) fn encode(
    save: &Save,
    c: &Catalog,
    d: &PipData,
    atlas: &Atlas,
) -> Result<Vec<u8>, String> {
    let mut root = V::object();
    let mut p = V::object();
    let mut game = V::object();
    let mut app = V::object();
    let campaign = &save.campaign;
    let ch = &save.character;
    let progress = &ch.progress;
    let rules = campaign.rules;
    if rules.hardcore.is_some() || campaign.dead {
        return Err("single-life export disabled".into());
    }
    root.put("est", 1);
    root.put("ver", "1.0.4");
    root.put("date", save.timestamp);
    root.put("n", 0);
    root.put("hardInv", rules.limited_weight);
    p.put("dead", false);
    p.put(
        "pet",
        match save.growth.pets.selected {
            Some(Follower::Phoenix) => "phoenix",
            Some(Follower::Owl) => "owl",
            None => "",
        },
    );
    p.put("owlhp", save.growth.pets.owl);
    p.put("hardcore", false);
    p.put("persName", &campaign.name);
    p.put("level", progress.level);
    p.put("xp", progress.xp);
    p.put("xpVer", 1);
    p.put("xpDelta", if rules.fast_xp { 3000 } else { 5000 });
    p.put("levelSkAdd", if rules.slow_learning { 3 } else { 5 });
    p.put("rndpump", rules.random_growth);
    p.put("skillPoint", progress.skill_points);
    p.put("perkPoint", progress.perk_points);
    p.put("perkPointExtra", progress.rank("knowl"));
    p.put("rep", save.memory.objectives.reputation);
    p.put("alicorn", save.world.triggers.contains("alicorn"));
    for (key, hp) in ["headHP", "torsHP", "legsHP"].into_iter().zip(ch.organs) {
        p.put(key, hp)
    }
    p.put("bloodHP", ch.blood);
    p.put("manaHP", ch.magic);
    for (key, tree) in [("skills", &progress.skills), ("perks", &progress.perks)] {
        let mut v = V::array();
        for (id, n) in tree {
            v.put(id, *n)
        }
        p.put(key, v);
    }
    let mut effects = V::array();
    for (k, n) in &save.growth.addictions {
        effects.put(k, *n)
    }
    p.put("addictions", effects);
    let look = campaign.appearance;
    for (key, color) in COLORS.into_iter().zip(look.colors) {
        app.put(key, color)
    }
    app.put("visHair1", look.streak);
    app.put("fHair", look.hair);
    app.put("fEye", look.eyes);
    let mut notes = V::array();
    for (i, id) in save.memory.notes.iter().enumerate() {
        notes.put(&i.to_string(), id)
    }
    game.put("notes", notes);
    game.put("vendors", save.memory.vendors.export_flash(d));
    game.put("dif", campaign.difficulty);
    game.put("t_save", save.played);
    tasks::write(save, d, &mut game);
    let mut lands = V::array();
    let mut objects = V::array();
    let routes = &save.memory.routes;
    let current = if atlas.includes(&save.world.region)
        && save.world.region != crate::play::debug::QUEST_HALL
    {
        save.world.region.as_str()
    } else {
        Journey::HOME
    };
    // Game.init redirects every generated land to camp, including story
    // layouts without a next floor. Preserve the mission in both directions.
    let source = if current == Journey::HOME {
        routes
            .expedition
            .as_deref()
            .filter(|id| atlas.1.contains_key(*id))
            .unwrap_or(current)
    } else {
        current
    };
    game.put("land", source);
    for id in atlas.0.keys().chain(atlas.1.keys()) {
        let mut land = V::object();
        let flags = &save.world.triggers;
        let snapshot = if id == &save.world.region {
            Some(&save.world)
        } else {
            save.memory.visited.get(id)
        };
        let stage = if atlas.random_floor(id) {
            routes.stages.get(id).copied()
        } else {
            routes.runs.get(id).map(|run| run.unlocked_stage())
        };
        let visited = snapshot.is_some()
            || stage.is_some()
            || flags.contains(&format!("{id}_visited"))
            || id == current;
        land.put("visited", visited);
        land.put(
            "access",
            visited || flags.contains(&format!("openland_{id}")),
        );
        land.put("passed", flags.contains(&format!("passed_{id}")));
        land.put("st", stage.unwrap_or(0));
        if let Some(world) = snapshot
            && atlas.0.contains_key(id)
        {
            let base = atlas
                .region(id, &default(), None)?
                .for_campaign(campaign.difficulty);
            let pending = world.unclaimed_rewards();
            let (journey, room) = world.clone().flash_objects(base, d)?;
            // Land.saveObjs traverses locs only. The lobby doors live there,
            // while challenge enemies and prizes belong to separate interiors.
            for r in journey
                .region
                .rooms
                .values()
                .chain(std::iter::once(&room))
                .filter(|r| r.trial.is_none())
            {
                for o in &r.objects {
                    if o.code.is_empty() || o.code.contains('/') {
                        continue;
                    }
                    let mut item = V::object();
                    if o.kind == Kind::Area {
                        item.put("enabled", o.enabled);
                    }
                    if o.kind == Kind::Checkpoint {
                        if !o.opened {
                            continue;
                        }
                        let active = journey.checkpoint.is_some_and(|(at, _)| at == journey.at)
                            && r.name == room.name
                            && world.checkpoint.as_ref().map(|(_, key)| key.as_str())
                                == Some(o.code.as_str());
                        item.put("act", if active { 2 } else { 1 });
                        item.put("used", o.triggered);
                        if active {
                            land.put("cp", &o.code);
                            if id == current {
                                p.put("cp", &o.code);
                                p.put("prevcp", &o.code)
                            }
                        }
                    }
                    // UnitDamager.disarm retires an intact mount, including
                    // after its final shot. Unit.save records that as dead.
                    if o.hp <= 0. && (o.has_health() || o.kind == Kind::Mine && o.broken)
                        || o.is_trap_weapon() && !o.enabled
                    {
                        item.put("dead", true);
                    }
                    if o.kind == Kind::Captive {
                        item.put("statusCapt", u8::from(o.opened));
                    }
                    if o.kind == Kind::Bonus {
                        item.put("sost", if o.opened { 2 } else { 1 });
                    }
                    if o.kind == Kind::Snare && o.rearmed {
                        item.put("rearm", true);
                    }
                    if let Some(actor) = &o.actor {
                        if let Some(mount) = actor.mount {
                            item.put("off", mount.powered_down);
                            item.put("reprog", o.reprogrammed());
                            if let Some(tr) = mount.variant {
                                item.put("tr", tr);
                            }
                        } else if let Some(person) = &actor.captive {
                            item.put("tr", person.variant);
                            item.put("sr", person.cage);
                        } else if !actor.variants.is_empty()
                            && let Some(tr) = Object::flash_species_variant(&o.id)
                        {
                            item.put("tr", tr);
                        }
                        if let Some(id) = actor.gear_code() {
                            item.put(if o.is_trap_weapon() { "tr" } else { "weap" }, &id);
                        }
                    }
                    if o.device.as_ref().is_some_and(|d| d.kind.is_trigger()) {
                        item.put(
                            "status",
                            if o.interactive {
                                0
                            } else if o.opened {
                                1
                            } else {
                                2
                            },
                        );
                    }
                    // Both doors and switches can start open in the map.
                    // A missing field means "keep the authored state".
                    if matches!(o.kind, Kind::Door | Kind::Button) || o.opened {
                        item.put("open", u8::from(o.opened));
                    }
                    // Interact.save has no script "off" bit. A spent paid
                    // script can use loot=1, which disables without unlocking.
                    // Ordinary controllers can be switched back on.
                    let spent = match o.kind {
                        _ if o.is_loot_container() => o.opened,
                        Kind::Terminal => {
                            let paid_script = !o.consumes.is_empty() && !o.script.is_empty();
                            o.opened || paid_script && !o.interactive
                        }
                        _ => false,
                    };
                    if pending.contains(o.code.as_str()) {
                        item.put("loot", 2);
                    } else if spent && !o.has_loot() {
                        item.put("loot", 1);
                    }
                    if o.lock.kind != 0 || o.lock.initial != 0 || !o.lock_key.is_empty() {
                        let lock = match o.lock.level {
                            0 if o.lock.initial > 0 => RELEASED,
                            100 if o.lock.initial < 100 => JAMMED,
                            level => level,
                        };
                        item.put("lock", lock);
                        item.put("lockLevel", o.lock.mastery);
                        item.put("dif", o.challenge());
                    }
                    if let Some(trap) = &o.trap {
                        item.put(
                            "mine",
                            if trap.level == 0 && trap.initial > 0 {
                                RELEASED
                            } else {
                                i32::from(trap.level)
                            },
                        );
                    }
                    if o.sign || o.interactive || o.opened {
                        item.put("sign", u8::from(o.sign));
                    }
                    if !item.fields()?.is_empty() {
                        objects.put(&o.code, item);
                    }
                }
            }
        }
        lands.put(id, land);
    }
    game.put("lands", lands);
    game.put("objs", objects);
    root.put("game", game);
    root.put("pers", p);
    root.put("app", app);
    root.put(
        "invent",
        save.inventory.export_flash(
            c,
            d,
            &save.memory.vault,
            &save.growth.armor,
            campaign.armor.as_deref(),
        )?,
    );
    Ok(root.encode())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "set FLASH_SAVE_DIR to a directory containing external saves"]
    fn external_flash_saves_restore() {
        let dir = std::env::var_os("FLASH_SAVE_DIR").unwrap();
        let (_, c, d, atlas) = debug::staged_data();
        let mut count = 0;
        for file in std::fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            if !matches(&path) {
                continue;
            }
            eprintln!("{}", path.display());
            let bytes = std::fs::read(&path).unwrap();
            let root = amf::decode(&bytes).unwrap();
            let save = import(&bytes, &c, &d, &atlas).unwrap();
            let saved = postcard::to_allocvec(&save).unwrap();
            let vendors = save.memory.vendors.export_flash(&d);
            for (vendor, items) in vendors.fields().unwrap() {
                let originals = root
                    .get("game")
                    .get("vendors")
                    .get(vendor)
                    .fields()
                    .unwrap();
                for lot in items.fields().unwrap().values() {
                    let source = originals
                        .values()
                        .find(|v| {
                            v.get("id").text() == lot.get("id").text()
                                && v.get("variant").num() == lot.get("variant").num()
                        })
                        .unwrap();
                    assert_eq!(source.get("kol").num(), lot.get("kol").num());
                    assert_eq!(
                        source.get("sost").num() as f32,
                        lot.get("sost").num() as f32
                    );
                }
            }
            let records = root.get("game").get("objs");
            for world in save
                .memory
                .visited
                .values()
                .chain(std::iter::once(&save.world))
            {
                let region = atlas
                    .region(&world.region, &save.memory.routes.runs, None)
                    .unwrap()
                    .for_campaign(save.campaign.difficulty);
                let (restored, current, _, _) = world.clone().restore(region, &c, &d).unwrap();
                for obj in restored
                    .region
                    .rooms
                    .values()
                    .chain(std::iter::once(&current))
                    .filter(|r| r.trial.is_none())
                    .flat_map(|r| &r.objects)
                {
                    let record = records.get(&obj.code);
                    let Ok(fields) = record.fields() else {
                        continue;
                    };
                    match obj.kind {
                        Kind::Area if fields.contains_key("enabled") => {
                            assert_eq!(
                                obj.enabled,
                                record.get("enabled").yes(),
                                "{} {}",
                                world.region,
                                obj.script
                            );
                        }
                        Kind::Captive if record.get("statusCapt").yes() => {
                            assert!(obj.opened && !obj.interactive, "{}", obj.code);
                        }
                        Kind::Door if record.get("dead").yes() && world.region == "raiders" => {
                            assert!(obj.hp > 0. && !obj.broken, "{}", obj.code);
                            if obj.interactive {
                                assert!(obj.opened && obj.lock.level == 0, "{}", obj.code);
                            }
                        }
                        Kind::Mine if record.get("dead").yes() => {
                            assert!(
                                obj.broken && !obj.enabled && !obj.interactive,
                                "{}",
                                obj.code
                            );
                        }
                        Kind::Terminal if record.get("lock").num() as i32 == JAMMED => {
                            assert_eq!(obj.lock.level, 100, "{}", obj.code);
                            assert!(obj.active_trap().is_none());
                        }
                        Kind::Container if record.get("loot").yes() => {
                            assert!(
                                obj.opened && !obj.interactive && !obj.has_loot(),
                                "{}",
                                obj.code
                            );
                            assert!(obj.active_trap().is_none() && obj.lock.level == 0);
                        }
                        Kind::Fixture if obj.is_turret() => {
                            assert!(
                                !record.get("off").yes() || obj.turret_sleeping(),
                                "{}",
                                obj.code
                            );
                            assert!(
                                !record.get("reprog").yes() || obj.reprogrammed(),
                                "{}",
                                obj.code
                            );
                        }
                        Kind::Fixture if obj.device.is_some() && fields.contains_key("status") => {
                            if record.get("dead").yes() {
                                assert!(!obj.enabled && !obj.interactive, "{}", obj.code);
                            } else if record.get("status").num() == 2. {
                                assert!(
                                    obj.revealed && !obj.interactive && !obj.opened,
                                    "{}",
                                    obj.code
                                );
                            }
                        }
                        Kind::Checkpoint if record.get("act").yes() => {
                            assert!(
                                obj.opened && obj.lock.level == 0 && obj.active_trap().is_none()
                            );
                            assert_eq!(obj.triggered, record.get("used").yes());
                        }
                        _ => {}
                    }
                    if matches!(
                        obj.kind,
                        Kind::Door | Kind::Passage | Kind::Captive | Kind::Station
                    ) && record.get("lock").num() as i32 == RELEASED
                    {
                        assert_eq!(obj.lock.level, 0, "{} {}", world.region, obj.code);
                    }
                }
            }
            // Check imported bindings before the finale suit can override the active spell.
            let mut bag = save.inventory.restore(&c, &d).unwrap();
            for (name, amount) in root.get("invent").get("items").fields().unwrap() {
                if amount.num() > 0.
                    && let Some(id) = c.find(crate::catalog::Kind::Item, name, 0)
                    && c.get(id).role == crate::catalog::Role::Stack
                {
                    assert_eq!(bag.quantity(id), amount.num() as u32, "{name}");
                }
            }
            assert!(!bag.is_switching());
            if !bag.alicorn() {
                let accessories = bag
                    .gear()
                    .map(|(id, _)| id)
                    .filter(|&id| c.get(id).role == crate::catalog::Role::Accessory)
                    .collect::<Vec<_>>();
                for id in accessories {
                    let before = bag.accessory();
                    assert!(bag.toggle_armor(&c, id));
                    assert_eq!(bag.accessory() == Some(id), before != Some(id));
                }
            }
            for (key, id) in [("cWeaponId", bag.selected()), ("cSpellId", bag.spell())] {
                let expected = root.get("invent").get(key).text();
                let value = id.map_or("", |v| c.get(v).name.as_ref());
                assert_eq!(expected, value, "{key}");
            }
            let journey = SaveData {
                atlas: &atlas,
                catalog: &c,
                data: &d,
            }
            .prepare(postcard::from_bytes(&saved).unwrap())
            .unwrap()
            .journey;
            for (id, quest) in root.get("game").get("quests").fields().unwrap() {
                if quest.get("state").num() != 1. {
                    continue;
                }
                let flags = &journey.triggers;
                assert!(flags.contains(id));
                assert!(!flags.contains(&format!("quest/{id}/done")));
                for (stage, part) in quest.get("subs").fields().unwrap() {
                    assert_eq!(
                        flags.contains(&format!("quest/{id}/{stage}")),
                        part.get("state").num() == 2.,
                        "{id}/{stage}"
                    );
                }
            }
            let raw = root.get("game").get("triggers");
            for (key, count) in &journey.book_drops {
                assert_eq!(*count, raw.get(key).num() as u32, "quota {key}");
            }
            for (name, value) in raw.fields().unwrap() {
                if name.starts_with("prob_") && !matches!(value, V::Null) {
                    assert!(
                        journey.triggers.contains(name),
                        "{name} lost its completion"
                    );
                }
            }
            for (id, land) in root.get("game").get("lands").fields().unwrap() {
                if atlas.includes(id) && land.get("visited").yes() {
                    assert!(journey.visited_land(id), "{id} lost its visit");
                    if atlas.random_floor(id) {
                        assert_eq!(journey.unlocked_stage(id), Some(land.get("st").num() as u8));
                        assert!(!journey.runs.contains_key(id));
                    }
                }
            }
            count += 1;
        }
        assert!(count > 0);
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn bartender_unlock_reaches_the_other_floor_before_save() {
        use bevy::ecs::system::RunSystemOnce;
        let (game, catalog, data, atlas) = debug::staged_data();
        let lang = Pack::language(crate::content::TEST_ROOT, "zh").unwrap();
        let resources = SaveData {
            atlas: &atlas,
            catalog: &catalog,
            data: &data,
        };
        let mut save = debug::fixture(game, resources, false).unwrap();
        let camp = || atlas.region(Journey::HOME, &default(), None).unwrap();
        let base = camp();
        let entry = base.start;
        let (bar, npc) = base
            .rooms
            .iter()
            .find_map(|(&at, room)| {
                room.objects
                    .iter()
                    .position(|o| o.id == "vendor_bar")
                    .map(|i| (at, i))
            })
            .unwrap();
        let lock = |room: &Room| {
            room.objects
                .iter()
                .find(|o| o.uid == "doorRBL1")
                .unwrap()
                .lock
                .level
        };
        let (mut journey, mut room) = Journey::enter(camp(), None).unwrap();
        let refill = room
            .objects
            .iter()
            .position(|o| o.kind == Kind::Terminal && !o.consumes.is_empty() && o.interactive)
            .unwrap();
        room.objects[refill].interactive = false;
        let mut drops = journey.take_floor();
        journey.arrive_at(bar, &mut room, &mut drops).unwrap();
        assert_ne!(entry, bar);
        assert!(lock(&journey.region.rooms[&entry]) > 0);
        let mut app = App::new();
        events::init_switch_world(app.world_mut(), game, room, Vec2::ZERO);
        crate::story::load(&mut app, game, &lang).unwrap();
        app.add_systems(FixedUpdate, events::commands.after(StoryStep));
        let world = app.world_mut();
        world.insert_resource(journey);
        world.init_resource::<Time<Real>>();
        world.init_resource::<Messages<Cue>>();
        world.init_resource::<Messages<ItemTaken>>();
        world.init_resource::<vision::Vision>();
        world.resource_mut::<crate::options::GameOptions>().dialogue = false;
        world
            .resource_mut::<Time<Fixed>>()
            .advance_by(Duration::from_secs_f64(1. / 30.));
        world.write_message(events::Trigger::Use(npc));
        world.run_system_once(events::resolve).unwrap();
        for _ in 0..8 {
            world.run_schedule(FixedUpdate);
        }
        let journey = world.resource::<Journey>();
        assert!(journey.triggers.contains("dial_vendor_bar_hi"));
        assert_eq!(lock(&journey.region.rooms[&entry]), 0);
        save.world = JourneySave::snapshot_on_entry(
            &base,
            journey,
            world.resource::<Room>(),
            world.resource::<vision::Vision>(),
        )
        .unwrap();
        let (revisited, hall, sight, ..) = save
            .world
            .clone()
            .resume_visit(camp(), &catalog, &data)
            .unwrap();
        assert_eq!(lock(&hall), 0);
        save.world = JourneySave::snapshot_on_entry(&base, &revisited, &hall, &sight).unwrap();
        let bytes = postcard::to_allocvec(&save.world).unwrap();
        let restored: JourneySave = postcard::from_bytes(&bytes).unwrap();
        let check_hall = |room: &Room| {
            assert_eq!(lock(room), 0);
            let panel = &room.objects[refill];
            assert!(panel.enabled && !panel.interactive && !panel.opened);
        };
        let (_, room, ..) = restored.restore(base, &catalog, &data).unwrap();
        check_hall(&room);
        let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
        let imported = import(&bytes, &catalog, &data, &atlas).unwrap();
        let state = resources.prepare(imported).unwrap();
        check_hall(&state.room);
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn flash_keeps_tutorial_injury_protection_before_reaching_camp() {
        let (mut save, catalog, data, atlas) = debug::staged_fixture();
        let tutorial = || atlas.region("begin", &default(), None).unwrap();
        let (journey, room) = Journey::enter(tutorial(), None).unwrap();
        save.world =
            JourneySave::snapshot_on_entry(&tutorial(), &journey, &room, &default()).unwrap();
        save.character.medical = false;
        let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
        let restored = import(&bytes, &catalog, &data, &atlas).unwrap();
        assert!(!restored.character.medical);
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn flash_keeps_a_registered_return_away_from_the_village_entrance() {
        let (mut save, catalog, data, atlas) = debug::staged_fixture();
        let village = || atlas.region("covert", &default(), None).unwrap();
        let (mut journey, entry) = Journey::enter(village(), None).unwrap();
        let (at, feet) = journey
            .region
            .rooms
            .iter()
            .find_map(|(&at, room)| {
                let terminal = room
                    .objects
                    .iter()
                    .find(|o| o.main && o.visible_checkpoint())?;
                Some((at, terminal.checkpoint_feet()))
            })
            .unwrap();
        journey.checkpoint = Some((at, feet));
        journey.triggers.insert("firstroom".into());
        save.world =
            JourneySave::snapshot_on_entry(&village(), &journey, &entry, &default()).unwrap();
        let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
        let imported = import(&bytes, &catalog, &data, &atlas).unwrap();
        let (loaded, ..) = imported.world.restore(village(), &catalog, &data).unwrap();
        assert_eq!(loaded.at, at);
        assert_eq!(loaded.checkpoint, journey.checkpoint);
        assert_eq!(
            loaded.loot_level,
            crate::progression::land_difficulty(save.character.progress.level)
        );
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn flash_restores_only_unclaimed_important_loot() {
        let (mut save, catalog, data, atlas) = debug::staged_fixture();
        let ministry = || atlas.region("minst", &default(), None).unwrap();
        let (journey, entry) = Journey::enter(ministry(), None).unwrap();
        save.world =
            JourneySave::snapshot_on_entry(&ministry(), &journey, &entry, &default()).unwrap();
        let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
        let mut root = amf::decode(&bytes).unwrap();
        let mut game = root.get("game").clone();
        let mut objects = game.get("objs").clone();
        // The dead boss dropped a normal key and an uncollected important book.
        // The important weapon in the same room was already picked up.
        let at = [4, 1, 1];
        let props = &journey.region.rooms[&at].objects;
        let boss = props.iter().find(|o| o.id == "bossnecr").unwrap();
        let case = props.iter().find(|o| o.id == "weapcase").unwrap();
        let mut dead = V::object();
        dead.put("dead", true);
        dead.put("loot", 2);
        objects.put(&boss.code, dead);
        let mut claimed = V::object();
        claimed.put("loot", 1);
        claimed.put("lock", RELEASED);
        objects.put(&case.code, claimed);
        game.put("objs", objects);
        root.put("game", game);
        let imported = import(&root.encode(), &catalog, &data, &atlas).unwrap();
        let exported = encode(&imported, &catalog, &data, &atlas).unwrap();
        let imported = import(&exported, &catalog, &data, &atlas).unwrap();
        let (mut loaded, mut room, _, mut floor) =
            imported.world.restore(ministry(), &catalog, &data).unwrap();
        loaded.arrive_at(at, &mut room, &mut floor).unwrap();
        assert!(matches!(&floor[..], [book] if book.id == "blackbook" && book.count == 1));
        let dead = room.objects.iter().find(|o| o.code == boss.code).unwrap();
        assert_eq!(dead.hp, 0.);
        assert!(!dead.has_loot());
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn flash_groups_partial_rewards_by_source_and_ignores_discarded_copies() {
        let (mut save, catalog, data, atlas) = debug::staged_fixture();
        let mut rng = fastrand::Rng::with_seed(5);
        for (land, at, id, group) in [
            ("begin", [0, 1, 0], "col1", vec!["col1", "telebul"]),
            ("workshop", [2, 2, 1], "hcrystal", vec!["hcrystal"]),
        ] {
            let region = || atlas.region(land, &default(), None).unwrap();
            let base = region();
            for status in [2., 1.] {
                let (mut journey, entry) = Journey::enter(region(), None).unwrap();
                let source = journey
                    .region
                    .rooms
                    .get_mut(&at)
                    .unwrap()
                    .objects
                    .iter_mut()
                    .find(|o| o.contents.iter().any(|i| i.id == id))
                    .unwrap();
                let code = source.code.clone();
                let center = source.center.into();
                source.opened = true;
                source.interactive = false;
                source.clear_security();
                let (items, _) = source.take_loot();
                let mut spec = items.into_iter().find(|i| i.id == id).unwrap();
                if status == 1. {
                    spec.origin = crate::room::LootOrigin::Ordinary;
                }
                let item = Drop::spill(spec, center, &mut rng);
                let world =
                    JourneySave::from_flash(&base, journey, entry, vec![(at, item)]).unwrap();
                save.world = postcard::from_bytes(&postcard::to_allocvec(&world).unwrap()).unwrap();
                let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
                let root = amf::decode(&bytes).unwrap();
                assert_eq!(
                    root.get("game").get("objs").get(&code).get("loot").num(),
                    status
                );
                let imported = import(&bytes, &catalog, &data, &atlas).unwrap();
                let (mut journey, mut room, _, mut floor) =
                    imported.world.restore(region(), &catalog, &data).unwrap();
                journey.arrive_at(at, &mut room, &mut floor).unwrap();
                let owner = room.objects.iter().find(|o| o.code == code).unwrap();
                assert!(owner.opened && !owner.interactive && !owner.has_loot());
                let names: Vec<_> = floor.iter().map(|d| d.id.as_str()).collect();
                assert_eq!(names, if status == 2. { group.as_slice() } else { &[] });
            }
        }
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn flash_keeps_disarmed_weapon_traps_out_of_play() {
        let (mut save, catalog, data, atlas) = debug::staged_fixture();
        let hq = || atlas.region("hql", &default(), None).unwrap();
        let (mut journey, entry) = Journey::enter(hq(), None).unwrap();
        let at = [3, 0, 0];
        let objects = &mut journey.region.rooms.get_mut(&at).unwrap().objects;
        let [gun, rack, plate] = ["damshot", "damgren", "trigplate"]
            .map(|id| objects.iter().position(|o| o.id == id).unwrap());
        for i in [gun, rack] {
            assert!(objects[i].hp > 0.);
            objects[i].enabled = false;
            objects[i].interactive = false;
            objects[i].take_loot();
        }
        objects[plate].interactive = false;
        save.world = JourneySave::snapshot_on_entry(&hq(), &journey, &entry, &default()).unwrap();
        let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
        let imported = import(&bytes, &catalog, &data, &atlas).unwrap();
        let (loaded, ..) = imported.world.restore(hq(), &catalog, &data).unwrap();
        let objects = &loaded.region.rooms[&at].objects;
        for i in [gun, rack] {
            assert!(!objects[i].enabled && !objects[i].interactive && objects[i].hp == 0.);
        }
        assert!(objects[plate].enabled && !objects[plate].interactive && objects[plate].hp > 0.);
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn workshop_preserves_a_closed_switch_and_an_unlocked_passage() {
        let (mut save, catalog, data, atlas) = debug::staged_fixture();
        let workshop = || atlas.region("workshop", &default(), None).unwrap();
        let (mut journey, mut room) = Journey::enter(workshop(), None).unwrap();
        assert_eq!(room.electro_damage(), 0.);
        let panel = room
            .objects
            .iter_mut()
            .find(|o| o.uid == "elpanel1")
            .unwrap();
        assert!(panel.opened);
        panel.opened = false;
        let door = journey
            .region
            .rooms
            .get_mut(&[1, 2, 0])
            .unwrap()
            .objects
            .iter_mut()
            .find(|o| o.uid == "door1b")
            .unwrap();
        assert!(door.lock.level > 0);
        door.remote_unlock(None, &mut World::new().commands());
        save.world =
            JourneySave::snapshot_on_entry(&workshop(), &journey, &room, &default()).unwrap();
        let check = |world: JourneySave| {
            let (restored, room, ..) = world.restore(workshop(), &catalog, &data).unwrap();
            assert_eq!(room.electro_damage(), 100.);
            assert!(
                restored.region.rooms[&[1, 2, 0]]
                    .objects
                    .iter()
                    .any(|o| o.uid == "door1b" && o.lock.level == 0)
            );
        };
        check(save.world.clone());
        let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
        check(import(&bytes, &catalog, &data, &atlas).unwrap().world);
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn story_flags_cannot_change_saved_locks() {
        let (mut save, catalog, data, atlas) = debug::staged_fixture();
        let resources = SaveData {
            atlas: &atlas,
            catalog: &catalog,
            data: &data,
        };
        let level = |save: &Save| {
            let copy = postcard::from_bytes(&postcard::to_allocvec(save).unwrap()).unwrap();
            let state = resources.prepare(copy).unwrap();
            state
                .room
                .objects
                .iter()
                .find(|o| o.uid == "doorRBL1")
                .unwrap()
                .lock
                .level
        };
        let original = level(&save);
        assert!(original > 0);
        save.world.triggers.insert("dial_vendor_bar_hi".into());
        assert_eq!(level(&save), original);
        let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
        assert_eq!(
            level(&import(&bytes, &catalog, &data, &atlas).unwrap()),
            original
        );
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn flash_keeps_camp_challenge_locks_and_claims_without_the_interior() {
        let (mut save, catalog, data, atlas) = debug::staged_fixture();
        let camp = atlas.region(Journey::HOME, &default(), None).unwrap();
        let (&arena, inner) = camp
            .rooms
            .iter()
            .find(|(_, r)| r.trial.as_ref().is_some_and(|t| t.id == "bossraider1"))
            .unwrap();
        let lobby = camp.trial_origins[&arena];
        let door = camp.rooms[&lobby]
            .objects
            .iter()
            .position(|o| o.kind == Kind::Trial && o.label == "bossraider1")
            .unwrap();
        let key = &camp.rooms[&lobby].objects[door].code;
        let boss = inner.trial.as_ref().unwrap().goals[0];
        let prize = inner
            .objects
            .iter()
            .position(|o| o.prize && o.kind == Kind::Container)
            .unwrap();
        save.world.triggers.insert("prob_bossraider1".into());
        let bytes = encode(&save, &catalog, &data, &atlas).unwrap();
        let mut root = amf::decode(&bytes).unwrap();
        let mut game = root.get("game").clone();
        let mut objects = game.get("objs").clone();
        assert!(matches!(objects.get(&inner.objects[prize].code), V::Null));
        // An unlocked lobby door is persistent. Ignore any object record
        // that happens to match an enemy in the newly built challenge.
        let mut unlocked = objects.get(key).clone();
        assert!(unlocked.get("lock").yes());
        unlocked.put("lock", RELEASED);
        objects.put(key, unlocked);
        let mut dead = V::object();
        dead.put("dead", true);
        objects.put(&inner.objects[boss].code, dead);
        game.put("objs", objects);
        root.put("game", game);
        let imported = import(&root.encode(), &catalog, &data, &atlas).unwrap();
        let state = SaveData {
            atlas: &atlas,
            catalog: &catalog,
            data: &data,
        }
        .prepare(imported)
        .unwrap();
        let rooms = &state.journey.region.rooms;
        assert_eq!(rooms[&lobby].objects[door].lock.level, 0);
        assert!(rooms[&arena].objects[boss].hp > 0.);
        assert!(!rooms[&arena].objects[prize].has_loot());
        assert!(state.journey.triggers.contains("prob_bossraider1"));
    }

    #[test]
    #[ignore = "requires compiled gameplay.rrpack"]
    fn flash_campaign_roundtrip() {
        let (game, c, d, atlas) = debug::staged_data();
        let resources = SaveData {
            atlas: &atlas,
            catalog: &c,
            data: &d,
        };
        for ending in [false, true] {
            let mut original = debug::fixture(game, resources, ending).unwrap();
            original.campaign.armor = Some("chitin".into());
            original.character.progress.perks.insert("dead".into(), 300);
            original.memory.notes = vec!["helpControl".into(), "helpGl1".into()];
            original.world.triggers.insert("book=3".into());
            original.world.triggers.insert("lp_item".into());
            original.growth.defeats =
                BTreeMap::from([("phoenix".into(), 0), ("raider1".into(), 12)]);
            if !ending {
                original.memory.routes.stages =
                    BTreeMap::from([("random_plant".into(), 2), ("random_sewer".into(), 0)]);
                original.memory.routes.expedition = Some("random_plant".into());
                original.world.triggers.insert("prob_scorpions".into());
                for q in &d.quests {
                    for s in q.stages.iter().filter(|s| s.tracks_count() && s.count > 1) {
                        original.world.triggers.insert(q.id.clone());
                        original
                            .memory
                            .objectives
                            .counts
                            .insert(s.completion(), s.count - 1);
                    }
                }
            }
            original.growth.pets = Companions {
                selected: Some(Follower::Owl),
                owl: 0.75,
            };
            let bytes = encode(&original, &c, &d, &atlas).unwrap();
            assert!(import(&bytes[..bytes.len() - 1], &c, &d, &atlas).is_err());
            let restored = import(&bytes, &c, &d, &atlas).unwrap();
            assert_eq!(restored.character.progress.perk("dead"), 300);
            assert!(matches!(restored.growth.pets.selected, Some(Follower::Owl)));
            assert_eq!(restored.growth.pets.owl, 0.75);
            assert_eq!(restored.world.region, Journey::HOME);
            assert_eq!(restored.memory.routes.stages, original.memory.routes.stages);
            if ending {
                assert!(restored.memory.routes.runs.contains_key("stable_pi_atk"));
                let camp = encode(&restored, &c, &d, &atlas).unwrap();
                let root = amf::decode(&camp).unwrap();
                assert_eq!(root.get("game").get("land").text(), "stable_pi_atk");
            } else {
                assert_eq!(
                    restored.memory.routes.expedition.as_deref(),
                    Some("random_plant")
                );
                for id in original.memory.routes.stages.keys() {
                    assert!(!restored.memory.routes.runs.contains_key(id));
                    assert!(!restored.memory.visited.contains_key(id));
                }
            }
            assert_eq!(
                restored.character.progress.level,
                original.character.progress.level
            );
            assert_eq!(restored.memory.notes, original.memory.notes);
            assert_eq!(restored.growth.defeats, original.growth.defeats);
            assert!(
                !restored
                    .world
                    .triggers
                    .iter()
                    .any(|k| k.starts_with("frag_"))
            );
            assert_eq!(
                restored.memory.objectives.counts,
                original.memory.objectives.counts
            );
            assert_eq!(
                restored.memory.objectives.reputation,
                original.memory.objectives.reputation
            );
            for k in &original.world.triggers {
                assert!(restored.world.triggers.contains(k), "lost {k}");
            }
            assert!(!restored.campaign.rules.debug);
            assert_eq!(restored.campaign.armor, original.campaign.armor);
            let loaded = resources.prepare(restored).unwrap().journey;
            assert_eq!(loaded.book_drops["book"], 3);
            assert_eq!(loaded.book_drops["lp_item"], 1);
            if ending {
                assert_eq!(travel::encounter("stable_pi", &loaded), "stable_pi_atk");
            }
        }
    }
}
