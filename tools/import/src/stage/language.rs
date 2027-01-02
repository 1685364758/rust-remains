use super::*;
pub(super) fn elite_names(root: &Node, entries: &mut Entries) -> Result<props::NamePools> {
    let mut pools = BTreeMap::new();
    let mut rows: Vec<_> = root.named("names").flat_map(|n| n.named("name")).collect();
    rows.sort_by_key(|r| r.id());
    let mut index = 0;
    for row in rows {
        let start = index;
        for n in row.named("r") {
            ensure!(!n.text.is_empty(), "empty elite name {}", row.id());
            put(entries, "unit", format!("elite_{index}"), &n.text);
            index += 1;
        }
        ensure!(
            start != index && pools.insert(row.id().to_owned(), start..index).is_none(),
            "invalid elite pool {}",
            row.id()
        );
    }
    Ok(pools)
}

const WARNINGS: &str = "coopItem coopStory coopFirst coopFloor coopTravel noReturnBase noReturnHere saveRecovery travelFailed settingsWriteFailed";
fn native() -> HashMap<Key, (&'static str, usize)> {
    let mut map = HashMap::new();
    for (kind, names) in [
        ("advice", "100 101 102 103 104 105"),
        (
            "pip",
            "flashRead flashWrite confirmOverwrite returnTitle confirmTitle frameRate zoom currency drugDuration drugResistance drugRank invupr1 invupr2 invupr3",
        ),
        (
            "info_pip",
            "returnTitle frameRate drugDuration drugResistance drugRank",
        ),
        ("title", "ok license"),
        (
            "console",
            "invalid unavailable reset no_enemy queued blocked moved help",
        ),
        ("obj", "reactor"),
        ("map", "debug_quests"),
        ("info", "zoom3 frameSync frameFree noRotate term1Control"),
        ("info", WARNINGS),
        ("controls", "conflict"),
    ] {
        map.extend(words(names).map(|id| (key(kind, id), ("", 0))));
    }
    for (kind, id, binding, count) in [
        ("info_pip", "zoom", "keyZoom,keyLook", 2),
        ("info", "takeStack", "", 2),
        ("trial_info", "tower1", "keyRun", 1),
        ("controls", "keyDash", "keyRun,keyLeft,keyRight", 3),
        ("controls", "keyHover", "keyJump", 1),
    ] {
        map.insert(key(kind, id), (binding, count));
    }
    map
}
fn required(keys: &mut Keys) {
    add(keys, "unit", "mtrap littlepip moon phoenix owl cage");
    add(keys, "weapon", "mine hmine");
    add(
        keys,
        "item",
        "bloatwing bloateye acidslime ghoulblood radslime skin_comp fishfat chitin_comp meat firegland scrap frag metal_comp battle_comp",
    );
    add(keys, "eff", "repair burning blindness contusion freezing");
    for k in ["pip", "info_pip"] {
        add(keys, k, "help_mess dial_on show_favs quake");
    }
    add(keys,"gui","return exit use trade therapy repair shutoff usekey required tame sec ready dial fixup broken comein returnm returnb see
        signal mined remine actalarm soft hard veryhard unreal disarm rearm empty help need_help restr_port restr_levit restr_des setkeyinfo
        dif0 dif1 dif2 dif3 dif4 opt1 opt2 opt3 opt4 opt5 opt6 options about usedmusic inform inputname hardopt
        butvid vidfur vidhair vidhair1 videye vidmagic version newgame contgame loadgame loading story select_slot loadwarn cancel chance
        undef0 undef1 undef2 runa reboot stun kz abr take open close press activate miss stam magia magiaover h2o h2over lock termlock
        unlock termunlock block zhopa infosats drop hold tele heavy");
    add(keys,"info","poison cut unRepLock unRepFail unRepZhopa robocellOff term1Act unLockKey petNot petNot3 petDie petRes noPetCall noPetFollow petCall petDie2 petNot2 petRecall closeProb onlySpell onlyExpl
        signalZhopa signalFail signalOff alarmOff remineZhopa remineFail remine unFixLock unFixZhopa unFixFail refill sneakBonus needCons usedCons
        noMaterials created created2 created3 created4 needSkill itsEmpty trapActivate trapDisarm
        SaveGame noSaveGame noLoadGame noAct noBase overMass itemDestr itemLose skillPoint skillPoints perkPoint noSkillPoint skill skillUp noSkill noUseCombat perk noPerk
        noClose noVisible take noDrop2 noChArmor noChArmor2 brokenArmor trauma1 trauma2 trauma3 blood1 blood2 blood3 tmana2 tmana3 tmana4 killHero
        noHeal useAntirad noMedic noSuitablePot weaponSkillLevel heal usedheal useRuna useReboot unLock unTermLock unLockFail unLockFailP unLockFailA
        unTermLockFail unTermLockFail1 unTermLockFail2 unLockZhopa unLockBlock term2Act electroOn electroOff checkPoint zoom0 zoom1 zoom2 noPoss noAmmo imprAmmo brokenWeapon
        unloadWeapon misfire weaponJammed weaponCircuit disWeapon noOutLoc takeWeapon repairWeapon takeAmmo takeMed takeBook noSats noOd noMana noSpells disSpell overMana spellCuld");
}

#[derive(serde::Deserialize)]
pub(super) struct Edit {
    pub kind: String,
    pub id: String,
    pub text: String,
}
/// Journal and dialogue text use the same source and corrections.
pub(super) struct Catalog {
    pub root: Node,
    pub edits: Vec<Edit>,
}
impl Catalog {
    pub fn load(cx: &Context, lang: &str) -> Result<Self> {
        let path = cx.root.join(format!("content/lang/{lang}.csv"));
        let mut reader = csv::Reader::from_path(path)?;
        Ok(Self {
            root: xml::read(cx.input.join(format!("text_{lang}.xml")))?,
            edits: reader.deserialize().collect::<csv::Result<_>>()?,
        })
    }
}
pub(super) fn br(text: &str) -> String {
    static BREAKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\[br\]|<br\s*/?>").unwrap());
    BREAKS.replace_all(text, "\n").into_owned()
}
pub(super) fn bindings(n: &Node, count: usize) -> String {
    (1..=count)
        .map(|i| n.attr(&format!("s{i}")))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}
pub(super) fn lines(n: &Node) -> Vec<(String, &Node, &str)> {
    let mut rows: Vec<_> = n
        .named("n")
        .flat_map(|v| v.named("r"))
        .enumerate()
        .map(|(i, v)| (format!("{}/{i}", n.id()), v, v.text.as_str()))
        .collect();
    if rows.is_empty() {
        rows.push((n.id().to_owned(), n, n.text("n")));
    }
    rows
}
fn references(value: &str) -> Vec<String> {
    static REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@\d+").unwrap());
    let mut refs: Vec<_> = REF
        .find_iter(value)
        .map(|m| m.as_str().to_owned())
        .collect();
    refs.sort();
    refs
}
fn correct(catalog: &Catalog, lang: &str, keys: &Keys, entries: &mut Entries) -> Result<()> {
    let root = &catalog.root;
    let native = native();
    let mut known: Keys = entries.keys().chain(native.keys()).cloned().collect();
    let mut variants = Keys::new();
    for n in &root.children {
        let id = key(&n.tag, n.id());
        if n.attr("m") == "1" {
            variants.insert(id.clone());
        }
        if n.tag == "txt" {
            if n.named("info").any(|i| i.attr("m") == "1") {
                variants.insert(key("quest_info", n.id()));
            }
            known.extend(lines(n).into_iter().map(|(name, _, _)| key("txt", name)));
            if n.sub("n").child("t").is_some() {
                known.insert(key("txt", format!("{}/title", n.id())));
            }
        } else {
            known.insert(id.clone());
        }
        if keys.contains(&id) {
            entries.entry(id).or_insert_with(|| {
                (
                    n.text("n").replace("[br]", "\n").replace("@@", "\n@"),
                    bindings(n, 9),
                )
            });
        }
    }
    let mut seen = Keys::new();
    for Edit { kind, id, text } in &catalog.edits {
        let k = key(kind, id);
        // Complete catalogs are applied by the packer. Only new UI strings
        // need their bindings recorded at this stage.
        if lang == "zh" && !native.contains_key(&k) {
            continue;
        }
        ensure!(
            known.contains(&k)
                && seen.insert(k.clone())
                && (!text.trim().is_empty() || k.0 == "advice" && text.is_empty()),
            "{lang}: invalid text override {k:?}"
        );
        if let Some(&(binding, count)) = native.get(&k) {
            ensure!(
                references(text) == (1..=count).map(|i| format!("@{i}")).collect::<Vec<_>>(),
                "{lang}: invalid placeholders {k:?}"
            );
            entries.insert(k, (text.clone(), binding.into()));
        } else if let Some((original, bind)) = entries.get_mut(&k) {
            let mut refs = references(original);
            if refs.is_empty() && !bind.is_empty() && k.0.starts_with("info_") {
                refs = bind
                    .split(',')
                    .enumerate()
                    .filter(|(_, s)| !s.is_empty())
                    .map(|(i, _)| format!("@{}", i + 1))
                    .collect();
            }
            ensure!(
                refs == references(text),
                "{lang}: changed placeholders {k:?}"
            );
            original.clone_from(text);
        }
    }
    for k in variants {
        if let Some((value, _)) = entries.get_mut(&k)
            && let Some((raw, filtered)) = value.split_once('|')
        {
            let original = (raw != filtered).then(|| raw.to_owned());
            *value = filtered.into();
            if let Some(raw) = original {
                put(entries, "unfiltered", format!("{}/{}", k.0, k.1), raw);
            }
        }
    }
    for k in native.keys() {
        ensure!(
            entries.contains_key(k),
            "{lang}: missing native string {k:?}"
        );
    }
    Ok(())
}
fn inventory(data: &Node, root: &Node, entries: &mut Entries) -> Result<()> {
    for n in &root.children {
        let id = n.id();
        let kind = n.tag.as_str();
        if kind == "gui"
            && id
                .strip_prefix("stand")
                .is_some_and(|s| s.len() == 1 && ("0"..="8").contains(&s))
            || kind == "info"
                && one_of(
                    id,
                    "noMoney noSell required noHeal persLevel noDrop1 noTravel",
                )
        {
            put(entries, kind, id, n.text("n"));
            continue;
        }
        if !one_of(kind, "pip weapon armor item map")
            || id.is_empty()
            || kind == "pip" && id == "zoom100"
        {
            continue;
        }
        let bind = bindings(n, 9);
        if !n.text("n").is_empty() {
            entries.insert(
                key(kind, id),
                (n.text("n").replace("[br]", "\n"), bind.clone()),
            );
        }
        if !n.text("info").is_empty() {
            entries.insert(key(&format!("info_{kind}"), id), (br(n.text("info")), bind));
        }
        if kind == "item"
            && let Some(lesson) = n.child("mess")
        {
            put(
                entries,
                "lesson_title",
                id,
                n.text("n").replace("[br]", "\n"),
            );
            entries.insert(
                key("lesson", id),
                (lesson.text.replace("[br]", "\n"), bindings(lesson, 5)),
            );
        }
    }
    for id in data
        .children
        .iter()
        .map(|n| n.attr("mess"))
        .filter(|s| !s.is_empty())
    {
        ensure!(
            entries.contains_key(&key("lesson", id))
                && entries.contains_key(&key("lesson_title", id)),
            "missing pickup lesson {id}"
        );
    }
    progress::descriptions(data, root, entries)
}
fn finish_items(data: &Node, entries: &mut Entries) -> Result<()> {
    for n in data.named("item") {
        let id = n.id();
        if let Some((body, _)) = entries.get_mut(&key("info_item", id))
            && body.contains('#')
        {
            let vars = n
                .child("textvar")
                .or_else(|| {
                    data.find("perk", n.attr("perk"))
                        .and_then(|v| v.child("textvar"))
                })
                .or_else(|| {
                    data.find("eff", n.attr("effect"))
                        .and_then(|v| v.child("textvar"))
                })
                .unwrap_or(&EMPTY);
            *body = progress::highlight(body, vars)?;
        }
        let k = key("item", id);
        if n.tip() == "e" {
            let value = entries
                .get(&key("weapon", id))
                .context("missing explosive name")?
                .clone();
            entries.insert(k, value);
        } else if !n.attr("base").is_empty() && !n.attr("mod").is_empty() {
            let base = &entries
                .get(&key("item", n.attr("base")))
                .context("missing ammo base")?
                .0;
            let modifier = &entries
                .get(&key("pip", format!("am_{}", n.attr("mod"))))
                .context("missing ammo modifier")?
                .0;
            put(entries, "item", id, format!("{base} ({modifier})"));
        } else if n.tip() == "scheme"
            && !entries.contains_key(&k)
            && let Some((title, _)) =
                entries.get(&key(n.or("cat", "item"), id.trim_start_matches("s_")))
        {
            let prefix = if n.attr("work") == "work" {
                "scheme1"
            } else {
                "recipe"
            };
            let label = &entries
                .get(&key("pip", prefix))
                .context("missing recipe label")?
                .0;
            put(entries, "item", id, format!("{label} «{title}»"));
        }
    }
    progress::diagnose(data, entries)
}
fn titles(root: &Node, languages: &Node, entries: &mut Entries) -> Result<()> {
    for (i, line) in root.named("advice").flat_map(|n| n.named("a")).enumerate() {
        put(
            entries,
            "advice",
            i,
            line.itertext().trim().replace("[br]", "\n"),
        );
    }
    for id in words("about usedmusic opt1 opt2 opt3 opt4 opt5 opt6") {
        put(
            entries,
            "info_gui",
            id,
            root.def("gui", id)?
                .sub("info")
                .itertext()
                .trim()
                .replace("[br]", "\n"),
        );
    }
    for (i, n) in root
        .def("gui", "inform")?
        .sub("info")
        .named("a")
        .enumerate()
    {
        put(entries, "link", i, n.text.trim());
        put(entries, "url", i, n.attr("href"));
    }
    for n in languages
        .named("lang")
        .filter(|n| LANGUAGES.contains(&n.id()))
    {
        put(entries, "lang", n.id(), n.text.trim());
    }
    Ok(())
}

type Profiles = IndexMap<String, (String, &'static str)>;
fn voices(w: &World<'_>, encounters: &Node) -> Result<Profiles> {
    let specs: HashMap<_, _> = w
        .data
        .named("obj")
        .filter(|n| matches!(n.attr("cl"), "UnitNPC" | "UnitPonPon"))
        .map(|n| (n.id(), n))
        .collect();
    let banks: HashMap<_, _> = w
        .data
        .named("unit")
        .filter_map(|n| n.sub("vis").get("replic").map(|bank| (n.id(), bank)))
        .collect();
    let mut profiles = Profiles::new();
    for o in w
        .rooms
        .iter()
        .map(|r| &r.room)
        .chain([encounters])
        .flat_map(|room| room.named("obj"))
    {
        let Some(&spec) = specs.get(o.id()) else {
            continue;
        };
        let (bank, mode) = if spec.attr("cl") == "UnitPonPon" {
            if spec.attr("cid").is_empty() && o.attr("tr") == "12" {
                continue;
            }
            let stab = spec.attr("cid") == "stab";
            let bank = if stab {
                if o.int("tr", 1)? >= 28 {
                    "child"
                } else {
                    "stabpon"
                }
            } else {
                banks
                    .get("ponpon")
                    .copied()
                    .context("missing bystander voice bank")?
            };
            (
                o.or("rep", bank),
                if stab && !o.has("rep") {
                    "neighbor"
                } else {
                    "bystander"
                },
            )
        } else {
            let actor = w.game.find("npc", o.attr("npc")).unwrap_or(&EMPTY);
            let bank = banks.get(spec.or("cid", "npc")).copied().unwrap_or("");
            (
                actor.or("replic", bank),
                if actor.has("silent") {
                    "quiet"
                } else {
                    "resident"
                },
            )
        };
        if !bank.is_empty() {
            let code = o.attr("code");
            let prev = profiles
                .entry(code.to_owned())
                .or_insert_with(|| (bank.into(), mode));
            ensure!(
                prev.0 == bank && prev.1 == mode,
                "ambiguous NPC line bank for {code}"
            );
        }
    }
    Ok(profiles)
}
fn remarks(root: &Node, data: &Node, profiles: &Profiles, entries: &mut Entries) {
    let residents: HashSet<_> = profiles.values().map(|(bank, _)| bank.as_str()).collect();
    let combat: HashSet<_> = data
        .named("unit")
        .flat_map(|n| n.named("vis"))
        .filter_map(|n| n.get("replic"))
        .filter(|id| !one_of(id, "vendor doctor ponpon captive"))
        .collect();
    let mut counts = HashMap::new();
    for rep in root.named("replic").flat_map(|n| n.named("rep")) {
        let speaker = rep.id();
        let act = rep.attr("act");
        if !matches!(speaker, "pip" | "captive")
            && !combat.contains(speaker)
            && !(residents.contains(speaker) && matches!(act, "neutral" | "vse" | "hi"))
        {
            continue;
        }
        let name = if speaker == "pip" {
            act.into()
        } else {
            format!("{speaker}/{act}")
        };
        let count = counts.entry(name.clone()).or_insert(0);
        for line in rep.named("r").filter(|n| !n.text.is_empty()) {
            *count += 1;
            entries.insert(
                key("remark", format!("{name}/{count:03}")),
                (line.text.clone(), flag(line.has("m")).to_string()),
            );
        }
    }
}
fn creatures(
    guide: &Keys,
    data: &Node,
    root: &Node,
    pools: &props::NamePools,
    entries: &mut Entries,
) -> Result<()> {
    put(
        entries,
        "unit",
        "thunderhead",
        root.def("map", "thunder")?.text("n"),
    );
    for id in ["ttur", "dront"] {
        put(entries, "unit", id, "");
    }
    for i in 7..10 {
        put(
            entries,
            "unit",
            format!("bloat{i}"),
            root.def("unit", "bloat10")?.text("n"),
        );
    }
    ensure!(
        elite_names(root, entries)? == *pools,
        "elite name banks differ"
    );
    let named: HashSet<_> = root.named("weapon").map(Node::id).collect();
    for (kind, id) in guide {
        if kind == "weapon" && !named.contains(id.as_str()) {
            let damage = data.def("weapon", id)?.sub("char").z("tipdam");
            put(
                entries,
                kind,
                id,
                root.def("pip", &format!("tipdam{damage}"))?.text("n"),
            );
        }
    }
    for unit in root
        .named("unit")
        .filter(|n| guide.contains(&key("unit", n.id())) && !n.text("info").is_empty())
    {
        put(
            entries,
            "info_unit",
            unit.id(),
            unit.text("info").replace("[br]", "\n").trim(),
        );
    }
    Ok(())
}
fn output(dir: &Path, lang: &str, root: &Node, entries: Entries) -> Result<()> {
    let mut styles = HashMap::new();
    for (tag, kind) in [("info", "info"), ("eff", "eff_start")] {
        for n in root.named(tag) {
            styles.insert(key(kind, n.id()), n.attr("st"));
        }
    }
    let warning = styles
        .get(&key("info", "noUseCombat"))
        .copied()
        .context("missing warning style")?;
    for id in words(WARNINGS) {
        styles.insert(key("info", id), warning);
    }
    let mut lines = vec![];
    let mut remarks = vec![];
    for (k, (text, mut binding)) in entries {
        if k.0 == "remark" {
            let (action, _) = k.1.rsplit_once('/').context("invalid remark key")?;
            remarks.push(row![action, text, binding]);
        } else {
            if k.0 == "info_eff" && k.1 == "selflevit" {
                binding = binding.replace("keyJump", "keyHover");
            }
            let style = styles.get(&k).copied().unwrap_or("");
            lines.push(vec![k.0, k.1, text, binding, style.into()]);
        }
    }
    write(
        dir,
        &format!("{lang}_remarks"),
        "action text flagged",
        remarks,
    )?;
    write(dir, lang, "kind id text binding style", lines)
}
pub(super) fn stage(
    dir: &Path,
    w: &World<'_>,
    mut keys: Keys,
    guide: &Keys,
    quests: &HashSet<String>,
    encounters: &Node,
    pools: &props::NamePools,
) -> Result<()> {
    required(&mut keys);
    keys.extend(guide.iter().cloned());
    keys.extend(w.lands.keys().map(|id| key("map", id)));
    let profiles = voices(w, encounters)?;
    write(
        dir,
        "voices",
        "code bank mode",
        profiles
            .iter()
            .map(|(code, (bank, mode))| row![code, bank, mode]),
    )?;
    let trials = w.trials()?;
    for (&lang, catalog) in &w.catalogs {
        let root = &catalog.root;
        let mut localized = keys.clone();
        localized.extend(root.named("key").map(|n| key("key", n.id())));
        let mut entries = Entries::new();
        inventory(w.data, root, &mut entries)?;
        for n in root.named("txt").filter(|n| quests.contains(n.id())) {
            put(
                &mut entries,
                "quest_info",
                n.id(),
                n.text("info").trim().replace("[br]", "\n"),
            );
        }
        for t in trials.iter().filter(|n| !n.has("imp")) {
            if let Some(map) = root.find("map", t.id()) {
                for (kind, child) in [
                    ("trial", "n"),
                    ("trial_info", "info"),
                    ("trial_help", "help"),
                ] {
                    if !map.text(child).is_empty() {
                        put(&mut entries, kind, t.id(), map.text(child));
                    }
                }
            }
        }
        titles(root, &w.language_names, &mut entries)?;
        creatures(guide, w.data, root, pools, &mut entries)?;
        remarks(root, w.data, &profiles, &mut entries);
        correct(catalog, lang, &localized, &mut entries)?;
        finish_items(w.data, &mut entries)?;
        for k in &localized {
            ensure!(entries.contains_key(k), "{lang}: missing text {k:?}");
        }
        output(dir, lang, root, entries)?;
    }
    Ok(())
}

#[test]
fn overrides_preserve_controls_and_numbered_substitutions() -> Result<()> {
    let mut catalog = Catalog {
        root: xml::parse(
            r#"<assets><txt id="tip" s1="keyRun"><n>Run with @1</n></txt><obj id="tip"><n>Switch</n></obj></assets>"#,
        )?,
        edits: vec![Edit {
            kind: "txt".into(),
            id: "tip".into(),
            text: "@1 to sprint".into(),
        }],
    };
    let keys = Keys::from([key("txt", "tip"), key("obj", "tip")]);
    let compile = |catalog: &Catalog| -> Result<Entries> {
        let mut entries = Entries::new();
        for k in native().into_keys() {
            entries.insert(k, Default::default());
        }
        correct(catalog, "en", &keys, &mut entries)?;
        Ok(entries)
    };
    let lines = compile(&catalog)?;
    assert_eq!(
        lines[&key("txt", "tip")],
        ("@1 to sprint".into(), "keyRun".into())
    );
    assert_eq!(lines[&key("obj", "tip")].0, "Switch");
    catalog.edits[0].text = "Run with @2".into();
    assert!(compile(&catalog).is_err());
    let vars = xml::parse("<textvar s1='8%' s10='15%'/>")?;
    assert_eq!(progress::highlight("#10 @1 #1", &vars)?, "[15%] @1 [8%]");
    Ok(())
}
