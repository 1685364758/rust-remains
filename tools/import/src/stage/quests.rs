use super::*;

const CONTRACTS:&str="collectMolefat collectCol2 collectBooks collectFishfat collectTmed collectRecipes collectFcrystal collectPaintsA
 collectPaintsB collectPaintsC collectTools collectNitro killAnthills collectFans collectSpgren collectSmoke retPistol collectBlaster
 hydroPon testCryo killBloats killMadfox killLucerne collectData findProArmor collectGems collectScrew";

// Some copied nest scripts discover the local stage but accept a job for
// another group. Repair only an unambiguous group-count mismatch.
pub(super) fn bind_trials(game: &Node, rooms: &mut [Room<'_>]) {
    let groups: HashSet<String> = rooms
        .iter()
        .flat_map(|r| r.room.named("obj"))
        .filter_map(|o| o.get("qid").map(str::to_owned))
        .collect();
    let targets: HashMap<_, HashSet<_>> = game
        .named("quest")
        .filter(|q| q.has("empl"))
        .map(|q| {
            (
                q.id(),
                q.named("q")
                    .map(|s| s.attr("collect"))
                    .filter(|id| groups.contains(*id))
                    .collect(),
            )
        })
        .collect();
    for r in rooms {
        let here: HashSet<String> = r
            .room
            .named("obj")
            .filter_map(|o| o.get("qid").map(str::to_owned))
            .collect();
        if here.is_empty() {
            continue;
        }
        for script in r
            .room
            .children
            .iter_mut()
            .filter(|o| o.tag == "obj")
            .flat_map(|o| &mut o.children)
            .filter(|n| n.tag == "scr")
        {
            let actions = |act: &str| {
                script
                    .named("s")
                    .filter(|s| s.attr("act") == act)
                    .map(|s| s.attr("val").to_owned())
                    .collect::<Vec<_>>()
            };
            let starts = actions("quest");
            let stages = actions("stage");
            if let ([old], [new]) = (starts.as_slice(), stages.as_slice())
                && targets
                    .get(old.as_str())
                    .is_some_and(|g| !g.is_empty() && g.iter().all(|id| !here.contains(*id)))
                && targets
                    .get(new.as_str())
                    .is_some_and(|g| g.iter().any(|id| here.contains(*id)))
                && let Some(start) = script
                    .children
                    .iter_mut()
                    .find(|s| s.tag == "s" && s.attr("act") == "quest")
            {
                start.set("val", new);
            }
        }
    }
}
fn discover<'a>(n: &'a Node, known: &mut HashSet<String>, commands: &mut Vec<&'a Node>) {
    let act = n.attr("act");
    if matches!(act, "quest" | "stage") || act == "trigger" && n.one("n") != "0" {
        known.insert(n.attr("val").into());
    }
    if matches!(act, "quest" | "stage" | "showstage") {
        commands.push(n);
    }
    for c in &n.children {
        discover(c, known, commands);
    }
}
fn reachable<'a>(w: &'a World<'_>, actors: &[&'a Node]) -> Vec<&'a Node> {
    let mut scripts: HashSet<_> = w
        .rooms
        .iter()
        .flat_map(|r| r.room.named("obj"))
        .filter_map(|o| o.get("scr"))
        .collect();
    scripts.insert("tamePhoenix");
    let mut known = HashSet::new();
    let mut commands = vec![];
    for source in w
        .lands
        .values()
        .copied()
        .chain(w.rooms.iter().map(|r| &r.room))
        .chain(w.game.named("scr").filter(|s| scripts.contains(s.id())))
    {
        discover(source, &mut known, &mut commands);
    }
    let mut pending: Vec<_> = actors.iter().flat_map(|n| n.named("dial")).collect();
    loop {
        let (ready, rest): (Vec<_>, Vec<_>) = pending.into_iter().partition(|d| {
            ["trigger", "quest"]
                .iter()
                .all(|k| d.attr(k).is_empty() || known.contains(d.attr(k)))
                && (d.attr("prev").is_empty()
                    || known.contains(&format!("dial_{}", d.attr("prev"))))
        });
        if ready.is_empty() {
            break;
        }
        pending = rest;
        for dial in ready {
            known.insert(format!("dial_{}", dial.id()));
            discover(dial, &mut known, &mut commands);
        }
    }
    commands
}
fn supported<'a>(w: &'a World<'_>, actors: &[&Node]) -> HashSet<&'a str> {
    let mut contracts: HashSet<_> = words(CONTRACTS).collect();
    if actors.iter().any(|n| n.id() == "vendor_zebr") {
        contracts.insert("collectDust");
    }
    if w.lands.contains_key("random_canter") {
        contracts.extend(["collectCanter", "collectTalisman"]);
    }
    if w.lands.contains_key("minst") {
        contracts.insert("collectDatast");
    }
    if w.lands.contains_key("random_mbase") || w.lands.contains_key("bunker") {
        contracts.insert("collectMotiv");
    }
    contracts
}
fn trackers(q: &Node) -> Result<HashSet<String>> {
    let triggers = |tag: &'static str, value: &str| {
        q.named(tag)
            .filter(|n| n.attr("set") == value)
            .filter_map(|n| n.get("trigger"))
            .collect::<HashSet<_>>()
    };
    let listen = triggers("deposit", "1");
    ensure!(
        listen == triggers("reward", "0"),
        "unpaired kill tracker {}",
        q.id()
    );
    let mut kills = HashSet::new();
    for id in listen {
        let tracker = format!(
            "kill_{}",
            id.strip_prefix("look_").context("invalid tracker")?
        );
        ensure!(
            q.named("q").any(|s| s.attr("collect") == tracker),
            "unbound kill tracker {}",
            q.id()
        );
        kills.insert(tracker);
    }
    Ok(kills)
}
pub(super) fn stage(dir: &Path, w: &World<'_>, keys: &mut Keys) -> Result<HashSet<String>> {
    let mut speakers = HashSet::new();
    let mut items = HashSet::new();
    let mut events = HashSet::from(["tame_ph"]);
    for o in w.rooms.iter().flat_map(|r| r.room.named("obj")) {
        speakers.extend(o.get("npc"));
        events.extend(o.get("qid"));
        items.extend(o.named("item").map(Node::id));
        if let Some((_, fixed)) = loot::source(o.attr("cont")) {
            items.extend(words(fixed));
        }
    }
    let actors: Vec<_> = w
        .game
        .named("npc")
        .filter(|n| speakers.contains(n.id()))
        .collect();
    let commands = reachable(w, &actors);
    let mut wanted: HashSet<_> = commands.iter().map(|s| s.attr("val")).collect();
    let mut pending: Vec<_> = wanted.iter().copied().collect();
    while let Some(id) = pending.pop() {
        for child in w.game.def("quest", id)?.named("next") {
            if wanted.insert(child.id()) {
                pending.push(child.id());
            }
        }
    }
    for n in commands {
        if matches!(n.attr("act"), "stage" | "showstage")
            && !n.attr("n").is_empty()
            && n.int("n", 0)? > 0
        {
            w.game.def("quest", n.attr("val"))?.def("q", n.attr("n"))?;
        }
    }
    let contracts = supported(w, &actors);
    wanted.extend(
        actors
            .iter()
            .filter(|n| n.attr("inter") == "adoc")
            .flat_map(|n| n.named("quest"))
            .map(Node::id),
    );
    let mut tasks = HashMap::new();
    for actor in actors {
        let Some(v) = w.game.find("vendor", actor.attr("vendor")) else {
            continue;
        };
        for task in v.named("task") {
            let id = task.id();
            let supplied = w.game.find("quest", id).is_some_and(|q| {
                q.has("empl")
                    && q.named("q").any(|s| s.has("collect"))
                    && q.named("q")
                        .filter(|s| s.has("collect"))
                        .all(|s| s.one("kol") == "1" && items.contains(s.attr("collect")))
            });
            if wanted.contains(id)
                || contracts.contains(id)
                || supplied
                    && (task.attr("land").is_empty() || w.lands.contains_key(task.attr("land")))
            {
                tasks.insert(id, (actor.id(), task));
            }
        }
    }
    wanted.extend(tasks.keys().copied());
    let mut definitions = vec![];
    let mut stages = vec![];
    let mut rewards = vec![];
    for q in w.game.named("quest").filter(|q| wanted.contains(q.id())) {
        let id = q.id();
        let (actor, task) = tasks.get(id).copied().unwrap_or(("", &EMPTY));
        let vendor = !actor.is_empty();
        if vendor {
            ensure!(
                q.or("empl", actor) == actor
                    && task.has_only("id land trigger skill skilln man")
                    && task.attr("skill").is_empty() == task.attr("skilln").is_empty()
                    && matches!(q.one("triggerset"), "1" | "wait"),
                "unsupported vendor conditions {id}"
            );
        }
        ensure!(
            q.has_only(if vendor {
                "id main xp sp rep empl begdial enddial trigger triggerset"
            } else {
                "id main xp sp rep"
            }) && q
                .children
                .iter()
                .all(|c| one_of(&c.tag, "q reward next") || vendor && c.tag == "deposit"),
            "unsupported quest rules {id}"
        );
        let kills = trackers(q)?;
        for reward in q
            .children
            .iter()
            .filter(|c| matches!(c.tag.as_str(), "deposit" | "reward"))
        {
            if let Some(t) = reward.attr("trigger").strip_prefix("look_")
                && kills.contains(&format!("kill_{t}"))
                && reward.has_only("trigger set")
            {
                continue;
            }
            ensure!(
                reward.has_only("id kol") && reward.has("id"),
                "unsupported reward {id}"
            );
            rewards.push(row![
                id,
                reward.id(),
                reward.one("kol"),
                flag(reward.tag == "deposit")
            ]);
        }
        let mut unlock = q.attr("trigger").to_owned();
        if q.attr("triggerset") == "wait" {
            unlock.push_str("=wait");
        }
        let requires = if id == "hydroPon" {
            "dial_dialCanter6"
        } else {
            task.attr("trigger")
        };
        definitions.push(row![
            id,
            flag(q.has("main")),
            q.z("xp"),
            q.z("sp"),
            q.z("rep"),
            actor,
            task.attr("land"),
            requires,
            task.attr("skill"),
            task.z("skilln"),
            unlock,
            q.attr("begdial"),
            q.attr("enddial"),
            task.int("man", 0)?,
            q.named("next").map(Node::id).collect::<Vec<_>>().join("|")
        ]);
        keys.insert(key("txt", id));
        for s in q.named("q") {
            ensure!(
                s.has_only("id invis collect coltip kol del report pay give hidden nn us result")
                    && s.children.is_empty()
                    && matches!(s.z("coltip"), "0" | "1")
                    && s.or("give", actor) == actor
                    && s.or("report", actor) == actor
                    && (!s.has("pay") || s.has("give")),
                "unsupported stage {id}/{}",
                s.id()
            );
            let collect = s.attr("collect");
            let source = if s.attr("coltip") == "1" {
                "weapon"
            } else if events.contains(collect) || kills.contains(collect) {
                "event"
            } else {
                "item"
            };
            stages.push(row![
                id,
                s.id(),
                flag(s.has("invis")),
                collect,
                s.z("kol"),
                flag(s.has("del")),
                source,
                if s.has("give") { s.z("pay") } else { "" },
                flag(s.has("report")),
                flag(s.has("hidden")),
                flag(s.has("nn")),
                flag(s.has("us")),
                flag(s.has("result"))
            ]);
            keys.insert(key("txt", format!("{id}{}", s.id())));
        }
    }
    ensure!(
        wanted.len() == definitions.len(),
        "missing quest definitions"
    );
    add(
        keys,
        "info",
        "addTask addTask2 doneStage doneTask collect withdraw reward reward2",
    );
    write(
        dir,
        "quests",
        "id main xp skill_points reputation vendor land requires skill points unlock intro outro manual next",
        definitions,
    )?;
    write(
        dir,
        "quest_stages",
        "quest id invisible collect count consume source pay report hidden optional usable result",
        stages,
    )?;
    write(dir, "quest_rewards", "quest item count deposit", rewards)?;
    Ok(wanted.into_iter().map(str::to_owned).collect())
}
