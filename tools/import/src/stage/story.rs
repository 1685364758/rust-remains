use super::*;
pub(super) fn inline(o: &Node) -> bool {
    if o.named("scr").any(|s| {
        matches!(s.attr("eve"), "open" | "die")
            || s.attr("act") == "allact" && s.attr("val") == "move2"
    }) {
        return false;
    }
    o.named("scr").any(|s| {
        s.attr("eve") == "touch"
            || matches!(s.attr("act"), "tell" | "open")
            || std::iter::once(s)
                .chain(&s.children)
                .any(|n| matches!(n.attr("act"), "allact" | "eff" | "remeff" | "move3"))
            || s.named("s").any(|n| {
                matches!(n.attr("act"), "open" | "refill")
                    || o.id() == "area"
                        && one_of(n.attr("act"), "dialog dial landlevel close trus music_rep")
            })
    })
}
pub(super) fn inline_name(file: &str, room: &Node, o: &Node) -> String {
    format!("{file}/{}/{}", room.attr("name"), o.attr("code"))
}
pub(super) fn interaction(o: &Node) -> &str {
    if o.attr("fun") == "generator" {
        "fixGenerator"
    } else {
        o.attr("scr")
    }
}
pub(super) fn take(land: &Node, s: &Node) -> Option<String> {
    s.named("s")
        .any(|n| {
            matches!(
                n.attr("act"),
                "dial" | "dialog" | "control off" | "control on" | "showstage" | "stage" | "xp"
            )
        })
        .then(|| format!("{}/take/{}", land.id(), s.attr("item")))
}
pub(super) fn completion(t: &Node) -> String {
    format!("trial/{}/close", t.id())
}

#[derive(Default)]
struct Scripts {
    programs: BTreeMap<String, Vec<Node>>,
    text: BTreeSet<String>,
    actors: BTreeMap<String, Node>,
    targets: HashMap<String, String>,
    checkpoints: HashSet<String>,
    combatants: BTreeSet<String>,
}

fn step(action: &str, value: &str, operand: &str) -> Node {
    let mut s = Node {
        tag: "s".into(),
        ..Default::default()
    };
    s.set("act", action);
    s.set("val", value);
    s.set("n", operand);
    s
}
fn program(s: &Node) -> Vec<Node> {
    if s.has("act") {
        vec![s.clone()]
    } else {
        s.named("s").cloned().collect()
    }
}
impl Scripts {
    fn insert(&mut self, name: String, steps: Vec<Node>) -> Result<()> {
        ensure!(
            !self.programs.contains_key(&name),
            "duplicate script {name}"
        );
        for s in &steps {
            if one_of(s.attr("act"), "dial dialog mess") {
                self.text.insert(s.attr("val").into());
            }
        }
        self.programs.insert(name, steps);
        Ok(())
    }
    fn load(w: &World<'_>) -> Result<Self> {
        let mut result = Self::default();
        let game = w.game;
        let mut active = BTreeMap::<&str, BTreeMap<&str, &Node>>::new();
        for r in &w.rooms {
            active
                .entry(r.land.attr("file"))
                .or_default()
                .insert(r.room.attr("name"), &r.room);
        }
        for (file, rooms) in active {
            for land in game.named("land").filter(|l| l.attr("file") == file) {
                for trial in land.named("prob").filter(|n| rooms.contains_key(n.id())) {
                    for scr in trial.named("scr").filter(|s| s.attr("eve") == "close") {
                        result.insert(completion(trial), program(scr))?;
                    }
                }
                for scr in land.named("scr").filter(|s| s.attr("eve") == "take") {
                    if let Some(name) = take(land, scr) {
                        result.insert(name, program(scr))?;
                    }
                }
            }
            for room in rooms.into_values() {
                result.room(game, file, room)?;
            }
        }
        for name in ["gameover", "tamePhoenix", "smokeRollup"] {
            let mut steps = program(game.def("scr", name)?);
            if name == "smokeRollup" {
                steps.insert(0, step("trigger", "rollup", "1"));
            }
            result.insert(name.into(), steps)?;
        }
        result
            .text
            .extend(words("phoenixFeed1 phoenixFeed2").map(str::to_owned));
        result.clinics(game)?;
        Ok(result)
    }
    fn room(&mut self, game: &Node, file: &str, room: &Node) -> Result<()> {
        for o in room.named("obj") {
            for name in [interaction(o), o.attr("alarm")] {
                if !name.is_empty() && !self.programs.contains_key(name) {
                    self.insert(name.into(), program(game.def("scr", name)?))?;
                }
            }
            if o.id() == "checkpoint"
                && let Some(uid) = o.get("uid")
            {
                self.checkpoints.insert(uid.into());
            }
            if let Some(actor) = o.get("npc") {
                self.actors
                    .entry(actor.into())
                    .or_insert(game.def("npc", actor)?.clone());
                if o.attr("ai") == "agro" {
                    self.combatants.insert(actor.into());
                }
                for target in [o.attr("uid"), o.attr("code")] {
                    if !target.is_empty() {
                        self.targets.insert(target.into(), actor.into());
                    }
                }
            }
            if let Some(text) = o.get("mess") {
                self.text.insert(text.into());
            }
            let alarm = o.named("scr").any(|s| s.attr("eve") == "alarm");
            for scr in o.named("scr") {
                for n in std::iter::once(scr).chain(&scr.children) {
                    if one_of(n.attr("act"), "dial dialog mess") {
                        self.text.insert(n.attr("val").into());
                    }
                }
                if alarm {
                    self.insert(
                        format!("{}/{}", o.attr("code"), scr.or("eve", "die")),
                        program(scr),
                    )?;
                }
                if !inline(o) {
                    continue;
                }
                let key = inline_name(file, room, o);
                ensure!(
                    game.find("scr", &key).is_none()
                        && matches!(scr.or("eve", "over"), "over" | "touch"),
                    "ambiguous inline dialogue {key}"
                );
                let mut steps = program(scr);
                for s in &mut steps {
                    match s.attr("act") {
                        "tell" if scr.has("act") => {
                            let target = room
                                .named("obj")
                                .find(|n| n.attr("uid") == s.attr("targ"))
                                .context("missing speaker")?;
                            let reply =
                                format!("rep/{}/{}", target.or("rep", target.id()), s.attr("val"));
                            self.text.insert(reply.clone());
                            s.set("val", reply);
                        }
                        "landlevel" => {
                            let land = game.def("land", s.attr("val"))?;
                            s.set("n", land.attr("dif"));
                        }
                        _ => {}
                    }
                }
                self.insert(key, steps)?;
            }
        }
        Ok(())
    }
    fn clinics(&mut self, game: &Node) -> Result<()> {
        let clinics: Vec<_> = self
            .actors
            .values()
            .filter(|n| matches!(n.attr("inter"), "patient" | "adoc"))
            .cloned()
            .collect();
        for unit in clinics {
            let actor = unit.id();
            if unit.attr("inter") == "patient" {
                for line in [2, 3, 5, 7, 8] {
                    let mut steps = vec![];
                    if line == 5 {
                        steps.push(step("take", unit.attr("needitem"), "-1"));
                    }
                    steps.push(step("dialog", &format!("dialPatient{line}"), ""));
                    if line == 3 {
                        steps.extend([
                            step("trigger", "patient_tr1", "1"),
                            step("stage", "patientHeal", "1"),
                            step("showstage", "patientHeal", "2"),
                            step("showstage", "patientHeal", "3"),
                        ]);
                    } else if line == 5 {
                        steps.extend([
                            step("trigger", "patient_tr2", "wait"),
                            step("stage", "patientHeal", "3"),
                            step("showstage", "patientHeal", "4"),
                        ]);
                    }
                    self.insert(format!("clinic/{actor}/{line}"), steps)?;
                }
                continue;
            }
            let repair = unit.sub("quest");
            let (id, stage) = (repair.id(), repair.attr("cid"));
            let quest = game.def("quest", id)?;
            let doctor = quest.attr("empl");
            let report = quest
                .named("q")
                .find(|n| n.get("report") == Some(doctor))
                .context("missing clinic report")?;
            self.insert(
                format!("clinic/{actor}/start"),
                vec![
                    step("quest", id, ""),
                    step("dialog", quest.attr("begdial"), ""),
                ],
            )?;
            for line in 1..=5 {
                let mut steps = vec![step("dialog", &format!("rblAutoDocR{line}"), "")];
                if line == 2 {
                    steps.push(step("trigger", &format!("{actor}_parts"), "1"));
                }
                if line == 4 {
                    steps.push(step("control off", "", ""));
                    steps.extend(
                        unit.named("rep")
                            .map(|p| step("take", p.id(), &format!("-{}", p.attr("kol")))),
                    );
                }
                if line >= 4 {
                    steps.push(step("stage", id, stage));
                }
                if line == 4 {
                    steps.push(step("control on", "", ""));
                }
                self.insert(format!("clinic/{actor}/{line}"), steps)?;
            }
            let mut dial = Node {
                tag: "dial".into(),
                ..Default::default()
            };
            dial.set("id", quest.attr("enddial"));
            dial.set("imp", "1");
            dial.set("trigger", format!("quest/{id}/{stage}"));
            dial.set("quest", id);
            dial.set("sub", report.id());
            dial.children.push(Node {
                tag: "scr".into(),
                children: vec![step("stage", id, report.id())],
                ..Default::default()
            });
            self.actors
                .get_mut(doctor)
                .context("missing clinic doctor")?
                .children
                .push(dial);
        }
        Ok(())
    }
    fn conversations(&mut self, game: &Node) -> Result<Vec<Row>> {
        let mut rows = vec![];
        let mut programs = vec![];
        for (actor, speaker) in &self.actors {
            let fallback = speaker.attr("ndial");
            if !fallback.is_empty() {
                programs.push((
                    format!("npc/{actor}/{fallback}"),
                    vec![step("dialog", fallback, "")],
                ));
            }
            for d in speaker.named("dial") {
                let name = d.id();
                ensure!(
                    d.has_only("id n pet music trigger prev land quest sub lvl barter armor imp"),
                    "unsupported dialogue rules {name}"
                );
                let mut steps = vec![];
                if !d.attr("music").is_empty() {
                    steps.push(step("music", d.attr("music"), ""));
                }
                steps.extend([
                    step("dialog", name, ""),
                    step("trigger", &format!("dial_{name}"), "1"),
                ]);
                for n in &d.children {
                    match n.tag.as_str() {
                        "reward" => steps.push(step("reward", n.id(), n.one("kol"))),
                        "scr" => steps.extend(n.named("s").cloned()),
                        _ => bail!("unsupported continuation {}", n.tag),
                    }
                }
                programs.push((format!("npc/{actor}/{name}"), steps));
                let hidden = if !d.attr("quest").is_empty() && !d.attr("sub").is_empty() {
                    game.def("quest", d.attr("quest"))?
                        .def("q", d.attr("sub"))?
                        .z("invis")
                } else {
                    "0"
                };
                let trigger = if name == "dialReadyToGo" {
                    "ranger_q3"
                } else {
                    d.attr("trigger")
                };
                let mut requires = vec![];
                if !trigger.is_empty() {
                    requires.push(if d.one("n") == "1" {
                        trigger.into()
                    } else {
                        format!("{trigger}={}", d.attr("n"))
                    });
                }
                if !d.attr("pet").is_empty() {
                    requires.push(format!("pet/{}", d.attr("pet")));
                }
                rows.push(row![
                    actor,
                    name,
                    requires.join("|"),
                    d.attr("prev"),
                    d.attr("land"),
                    d.attr("quest"),
                    d.attr("sub"),
                    d.attr("lvl"),
                    d.attr("barter"),
                    d.attr("armor"),
                    d.attr("imp"),
                    hidden
                ]);
            }
        }
        for (name, steps) in programs {
            self.insert(name, steps)?;
        }
        Ok(rows)
    }
    fn commands(&mut self, data: &Node) -> Result<Vec<Row>> {
        let perks: HashSet<_> = progress::abilities(data)?
            .into_iter()
            .filter(|n| n.tag == "perk")
            .map(Node::id)
            .collect();
        let mut rows = vec![];
        for (name, steps) in &self.programs {
            let before = rows.len();
            for s in steps {
                let frames = (s.num("t", 0.)? * 30. + 0.5) as i32;
                let mut action = s.attr("act");
                let target = s.attr("targ");
                let value = s.attr("val");
                if action == "check" && !self.checkpoints.contains(target) {
                    ensure!(
                        self.targets.contains_key(target),
                        "{name}: missing speaker or checkpoint {target}"
                    );
                    if frames == 0 {
                        continue;
                    }
                    action = "-";
                }
                if action == "ai"
                    && value == "agro"
                    && let Some(actor) = self.targets.get(target)
                {
                    self.combatants.insert(actor.clone());
                }
                if action == "perk" {
                    ensure!(perks.contains(value), "{name}: unknown perk {value}");
                }
                let operand = if action == "eff" { "opt2" } else { "n" };
                rows.push(row![
                    name,
                    frames,
                    action,
                    value,
                    target,
                    s.attr(operand),
                    s.z("opt1")
                ]);
            }
            ensure!(before < rows.len(), "empty script {name}");
        }
        Ok(rows)
    }
    fn support(&self, data: &Node, ui: &crate::swf::Movie) -> Result<Vec<Row>> {
        let mut rows = vec![];
        for actor in &self.combatants {
            let speaker = &self.actors[actor];
            for slot in ["weap", "weap2"] {
                let value = speaker.attr(slot);
                if value.is_empty() {
                    continue;
                }
                let (id, tier) = split_id(value)?;
                let w = data.def("weapon", id)?;
                let vis = variants(w, "vis", tier);
                let (symbol, fallback) = crate::weapon_model(w, tier, &ui.symbols);
                let visual = if vis.attr("vbul").is_empty() {
                    "visualBullet".into()
                } else {
                    format!("visbul{}", vis.attr("vbul"))
                };
                rows.push(row![
                    actor,
                    id,
                    tier,
                    if fallback { "" } else { &symbol },
                    visual,
                    if slot == "weap" {
                        speaker.one("dammult")
                    } else {
                        "1"
                    }
                ]);
            }
        }
        Ok(rows)
    }
}

fn normalize(value: &str) -> String {
    value
        .trim()
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
        .replace("[br]", "\n")
}
fn plain(id: &str, value: &str) -> Row {
    row![id, "", 0, 0, value, "", "", "", "", "", 0, "", ""]
}
fn tokens(value: &str) -> Vec<&str> {
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@(?:\d+|lp)").unwrap());
    let mut refs: Vec<_> = TOKENS.find_iter(value).map(|m| m.as_str()).collect();
    refs.sort();
    refs
}
fn text_rows(lang: &str, catalog: &language::Catalog, ids: &BTreeSet<String>) -> Result<Vec<Row>> {
    let root = &catalog.root;
    let edits: HashMap<_, _> = catalog
        .edits
        .iter()
        .filter(|e| lang != "zh" && e.kind == "txt")
        .map(|e| (&e.id, e.text.as_str()))
        .collect();
    let mut rows = vec![plain(
        "end_bad",
        root.def("gui", "end_bad")?.text("n").trim(),
    )];
    if ids.contains("dial_endgame") {
        for id in ["end_norm", "end_good"] {
            let mut paragraphs: Vec<_> = root
                .def("gui", id)?
                .text("n")
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if paragraphs.len() % 2 == 1 {
                rows.push(plain(id, paragraphs.remove(0)));
            }
            for pair in paragraphs.chunks(2) {
                rows.push(plain(id, &pair.join("\n\n")));
            }
        }
    }
    for id in ids {
        if let Some(reply) = id.strip_prefix("rep/") {
            let (actor, action) = reply.split_once('/').context("missing reply action")?;
            let record = root
                .named("replic")
                .flat_map(|n| n.named("rep"))
                .find(|n| n.id() == actor && n.attr("act") == action)
                .with_context(|| format!("missing reply {id}"))?;
            rows.extend(
                record
                    .named("r")
                    .filter(|n| n.attr("m") != "1")
                    .map(|n| plain(id, n.text.trim())),
            );
            continue;
        }
        let node = root.def("txt", id)?;
        for (i, (key, line, source)) in language::lines(node).into_iter().enumerate() {
            let value = edits.get(&key).copied().unwrap_or(source);
            let bindings = ["s1", "s2", "s3", "s4", "s5"].map(|k| line.attr(k));
            let refs = tokens(value);
            ensure!(
                refs == tokens(source),
                "{lang} {key}: override changed bindings"
            );
            for token in refs {
                if token == "@lp" {
                    continue;
                }
                let index = token[1..].parse::<usize>()?;
                ensure!(
                    (1..=5).contains(&index) && !bindings[index - 1].is_empty(),
                    "{lang} {key}: invalid binding {token}"
                );
            }
            let (mut text, unfiltered) = if line.has("m")
                && let Some((raw, filtered)) = value.split_once('|')
            {
                let (original, filtered) = (normalize(raw), normalize(filtered));
                let alternate = if original == filtered {
                    String::new()
                } else {
                    original
                };
                (filtered, alternate)
            } else {
                (normalize(value), String::new())
            };
            if matches!(id.as_str(), "hardDie" | "hardDie2") {
                text.push_str(" @lp");
            }
            let imp = if i == 0 { node.int("imp", 0)? } else { 0 };
            let title = if imp == 0 {
                ""
            } else {
                let fallback = node.sub("n").text("t");
                edits
                    .get(&format!("{id}/title"))
                    .copied()
                    .unwrap_or(if fallback.is_empty() {
                        text.as_str()
                    } else {
                        fallback
                    })
                    .trim()
            };
            let mut row = row![id, line.attr("p"), line.z("push"), line.z("mod"), text];
            row.extend(bindings.map(str::to_owned));
            row.extend(row![imp, title, unfiltered]);
            rows.push(row);
        }
    }
    for k in words("lmb rmb mmb scru scrd") {
        rows.push(plain(&format!("key/{k}"), root.def("key", k)?.text("n")));
    }
    Ok(rows)
}
pub(super) fn stage(
    cx: &Context,
    w: &World<'_>,
    quests: &HashSet<String>,
    en: &Node,
    ui: &crate::swf::Movie,
) -> Result<()> {
    let dir = cx.out.join("story");
    fs::create_dir_all(&dir)?;
    let mut scripts = Scripts::load(w)?;
    let choices = scripts.conversations(w.game)?;
    let steps = scripts.commands(w.data)?;
    write(
        &dir,
        "commands",
        "script frames action value target index option",
        steps,
    )?;
    write(
        &dir,
        "speakers",
        "actor fixed topic_action idle_action fallback layer",
        scripts.actors.iter().map(|(actor, n)| {
            row![
                actor,
                n.z("noturn"),
                n.or("ua1", "dial"),
                n.attr("ua2"),
                n.attr("ndial"),
                n.or("sloy", "2")
            ]
        }),
    )?;
    write(
        &dir,
        "conversations",
        "actor id trigger prev land quest sub lvl barter armor imp hidden",
        choices,
    )?;
    write(
        &dir,
        "support",
        "actor action tier symbol visual scale",
        scripts.support(w.data, ui)?,
    )?;
    const INITIAL: &str = "helpControl helpGl1 helpGl2";
    write(
        &dir,
        "initial_notes",
        "id",
        words(INITIAL).map(|id| row![id]),
    )?;
    let ids = &mut scripts.text;
    ids.extend(
        words(INITIAL)
            .chain(words("levelUp nocont nocont2 gameover hardDie hardDie2"))
            .map(str::to_owned),
    );
    ids.extend(
        w.data
            .named("item")
            .filter_map(|n| n.get("text"))
            .map(str::to_owned),
    );
    ids.extend(
        w.game
            .named("quest")
            .filter(|q| quests.contains(q.id()))
            .flat_map(|q| [q.attr("begdial"), q.attr("enddial")])
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    );
    ids.extend(
        en.named("txt")
            .map(Node::id)
            .filter(|id| {
                id.strip_prefix("tr")
                    .and_then(|s| s.as_bytes().first())
                    .is_some_and(u8::is_ascii_uppercase)
            })
            .map(str::to_owned),
    );
    for (&lang, catalog) in &w.catalogs {
        write(
            &dir,
            lang,
            "id portrait push mode text s1 s2 s3 s4 s5 importance title unfiltered",
            text_rows(lang, catalog, ids)?,
        )?;
    }
    Ok(())
}
