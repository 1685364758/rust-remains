use super::*;
use crate::pip_data::{BestiaryKind, Collection};
use std::collections::BTreeSet;

pub(super) fn read(
    game: &V,
    data: &PipData,
    progress: &mut quests::QuestProgress,
    defeats: &mut BTreeMap<String, u32>,
) -> Result<BTreeSet<String>, String> {
    let mut flags = BTreeSet::new();
    for (k, v) in game.get("triggers").fields()? {
        // Dialogue and quest scripts also store text ("1", "5", "wait").
        // A bare flag may itself be the serialized key=value pair.
        let (key, value) = match k.split_once('=') {
            Some(pair) if v.num() == 1. => pair,
            Some(_) => return Err(format!("invalid trigger {k}")),
            None => (k.as_str(), v.text()),
        };
        if key.is_empty()
            || key.starts_with("quest/")
            || value.contains('=')
            || k.len() + v.text().len() > 256
        {
            return Err(format!("invalid trigger {k}"));
        }
        if key.starts_with("prob_") && !matches!(v, V::Null) {
            flags.insert(key.to_owned());
            continue;
        }
        // Unit.incStat stores a counter. UnitPhoenix also records first
        // contact as an explicit zero, distinct from an absent species.
        if let Some(id) = key.strip_prefix("frag_")
            && data
                .bestiary
                .iter()
                .any(|entry| entry.id == id && matches!(entry.kind, BestiaryKind::Species))
        {
            let count = match v {
                V::Null => continue,
                _ if !value.is_empty() => value.parse().ok(),
                V::Number(n) if n.fract() == 0. && (0.0..=f64::from(u32::MAX)).contains(n) => {
                    Some(*n as u32)
                }
                _ => None,
            };
            defeats.insert(
                id.to_owned(),
                count.ok_or_else(|| format!("invalid counter {k}"))?,
            );
            continue;
        }
        let n = if value.is_empty() {
            v.num() as i32
        } else if let Ok(n) = value.parse::<i32>() {
            n
        } else {
            flags.insert(format!("{key}={value}"));
            continue;
        };
        if n == 1 {
            flags.insert(key.to_owned());
        } else if n != 0 {
            flags.insert(format!("{key}={n}"));
        }
    }
    for (id, q) in game.get("quests").fields()? {
        // An explicit zero can own discoveries before acceptance. Empty
        // slots in a sparse array carry no quest or visibility information.
        let state = match q.get("state") {
            V::Null => continue,
            V::Number(state) => *state,
            _ => return Err(format!("invalid quest state {id}")),
        };
        let subs = q.get("subs").fields();
        if state == 0. && subs.as_ref().map_or(true, |s| s.is_empty()) {
            continue;
        }
        let quest = data
            .quests
            .iter()
            .find(|x| x.id == *id)
            .ok_or_else(|| format!("unmapped Flash quest {id}"))?;
        if !matches!(state, 0.0 | 1.0 | 2.0) || q.get("id").text() != id {
            return Err(format!("invalid quest {id}"));
        }
        if state != 0. {
            flags.insert(id.clone());
        }
        if state == 2. {
            flags.insert(quest.completion());
        }
        for (index, sub) in subs? {
            if matches!(sub, V::Null) {
                continue;
            }
            let s = quest
                .stages
                .iter()
                .find(|s| s.id.to_string() == *index)
                .ok_or_else(|| format!("unmapped quest stage {id}/{index}"))?;
            let key = s.completion();
            if sub.get("state").num() == 2. {
                flags.insert(key.clone());
            }
            if s.invisible && matches!(sub.get("invis"), V::Bool(false) | V::Number(0.)) {
                flags.insert(format!("{key}/visible"));
            }
            if s.tracks_count() {
                let field = if s.pay.is_some() { "gived" } else { "est" };
                let n = (sub.get(field).num() as u32).min(s.count);
                if n > 0 {
                    progress.counts.insert(key, n);
                }
            }
        }
    }
    let npcs = game.get("npcs");
    if npcs.get("calam").get("rep").num() == 1. {
        flags.insert("npc/calam".into());
    }
    // NPC.rep records the diagnosis before the quest stage is complete.
    // The waiting patient has already consumed a dose of vaccine.
    let doctor = npcs.get("autodoc").get("rep").num();
    if doctor >= 1. {
        flags.insert("autodoc_parts".into());
    }
    if doctor >= 2. {
        flags.insert("quest/repairAutoDoc/1".into());
    }
    let patient = npcs.get("patient").get("rep").num();
    if patient >= 1. {
        flags.insert("patient_tr1".into());
    }
    if patient >= 2. && !flags.contains("patient_tr2") {
        flags.insert("patient_tr2=wait".into());
    }
    progress.validate(data)?;
    Ok(flags)
}

pub(super) fn write(save: &Save, data: &PipData, game: &mut V) {
    let flags = &save.world.triggers;
    let mut npcs = V::array();
    for (id, started, done) in [
        ("calam", flags.contains("npc/calam"), false),
        (
            "autodoc",
            flags.contains("autodoc_parts"),
            flags.contains("quest/repairAutoDoc/1"),
        ),
        (
            "patient",
            flags.contains("patient_tr1"),
            flags.contains("patient_tr2") || flags.contains("patient_tr2=wait"),
        ),
    ] {
        let mut npc = V::object();
        npc.put("rep", if done { 2 } else { i32::from(started) });
        npcs.put(id, npc);
    }
    game.put("npcs", npcs);
    let mut triggers = V::array();
    for flag in flags {
        if flag == "npc/calam"
            || flag.starts_with("quest/")
            || data.quests.iter().any(|q| q.id == *flag)
        {
            continue;
        }
        if let Some((key, value)) = flag.split_once('=') {
            triggers.put(
                key,
                value
                    .parse::<i32>()
                    .map(V::from)
                    .unwrap_or_else(|_| V::from(value)),
            );
        } else {
            triggers.put(flag, 1);
        }
    }
    for (id, count) in &save.growth.defeats {
        triggers.put(&format!("frag_{id}"), *count);
    }
    // Game.init protects the player's organs until the first camp visit.
    // Native saves carry that state on the character, not a script.
    triggers.put("nomed", i32::from(!save.character.medical));
    let mut all = V::array();
    for q in &data.quests {
        let active = flags.contains(&q.id);
        if !active
            && !q.stages.iter().any(|s| {
                let key = s.completion();
                flags.contains(&key)
                    || s.invisible && flags.contains(&format!("{key}/visible"))
                    || save.memory.objectives.counts.contains_key(&key)
            })
        {
            continue;
        }
        let state = if flags.contains(&q.completion()) {
            2
        } else {
            u8::from(active)
        };
        let mut parent = record(&q.id, state, false, 0, 0);
        let mut subs = V::array();
        for s in &q.stages {
            let key = s.completion();
            let done = flags.contains(&key);
            let count = save
                .memory
                .objectives
                .counts
                .get(&key)
                .copied()
                .unwrap_or(0);
            let paid = if s.pay.is_some() { count } else { 0 };
            let est = if matches!(s.collect, Some(Collection::Event(_))) {
                count
            } else if done {
                s.count
            } else {
                paid
            };
            let hidden = s.invisible && !done && !flags.contains(&format!("{key}/visible"));
            let id = s.id.to_string();
            subs.put(
                &id,
                record(&id, if done { 2 } else { 1 }, hidden, est, paid),
            );
        }
        parent.put("subs", subs);
        all.put(&q.id, parent);
    }
    game.put("quests", all);
    game.put("triggers", triggers);
}

fn record(id: &str, state: u8, hidden: bool, est: u32, paid: u32) -> V {
    let mut v = V::object();
    v.put("id", id);
    v.put("state", state);
    v.put("invis", hidden);
    v.put("est", est);
    v.put("gived", paid);
    v
}

#[test]
fn flash_bestiary_keeps_discovered_zero_separate_from_missing_species() {
    let mut data = PipData::default();
    data.bestiary
        .extend(
            ["phoenix", "raider1", "raider2"].map(|id| crate::pip_data::BestiaryEntry {
                id: id.into(),
                kind: BestiaryKind::Species,
                icon: None,
                step: 5,
                facts: vec![],
            }),
        );
    let mut game = V::object();
    let mut triggers = V::array();
    triggers.put("frag_phoenix", 0);
    triggers.put("frag_raider1", 9);
    triggers.put("frag_raider2", V::Null);
    triggers.put("unrelated", 1);
    game.put("triggers", triggers);
    game.put("quests", V::array());
    let mut defeats = BTreeMap::new();
    let flags = read(&game, &data, &mut default(), &mut defeats).unwrap();
    assert_eq!(flags, BTreeSet::from(["unrelated".into()]));
    assert_eq!(
        defeats,
        BTreeMap::from([("phoenix".into(), 0), ("raider1".into(), 9)])
    );
}

#[test]
fn flash_empty_slots_do_not_start_quests_or_reveal_the_surface_ally() {
    let mut game = V::object();
    let mut all = V::array();
    all.put("0", V::Null);
    all.put("1", V::object());
    all.put("unused", record("unused", 0, false, 0, 0));
    game.put("quests", all);
    game.put("triggers", V::array());
    let flags = read(&game, &PipData::default(), &mut default(), &mut default()).unwrap();
    assert!(flags.is_empty());
}

#[test]
#[ignore = "requires compiled gameplay.rrpack"]
fn flash_discovery_precedes_acceptance_and_preserves_npc_progress() {
    let mut save = debug::campaign();
    let data = debug::resources().data;
    // The server can be discovered before the merchant ever offers the job.
    let id = "collectData";
    let discovery = "quest/collectData/1";
    let completion = "quest/collectData/done";
    save.world.triggers = BTreeSet::from([discovery.into(), "npc/calam".into()]);
    for state in 0..=2 {
        if state == 1 {
            save.world.triggers.insert(id.into());
        } else if state == 2 {
            save.world.triggers.insert(completion.into());
        }
        let mut game = V::object();
        write(&save, data, &mut game);
        let game = amf::decode(&game.encode()).unwrap();
        assert_eq!(game.get("npcs").get("calam").get("rep").num(), 1.);
        assert!(matches!(game.get("triggers").get("npc/calam"), V::Null));
        let quests = game.get("quests");
        assert_eq!(quests.fields().unwrap().len(), 1);
        assert_eq!(quests.get(id).get("state").num(), f64::from(state));
        let flags = read(&game, data, &mut default(), &mut default()).unwrap();
        assert_eq!(flags, save.world.triggers);
    }
}
