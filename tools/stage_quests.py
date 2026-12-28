"""Select quest definitions and localized journal entries from staged events."""
from xml.etree import ElementTree as ET

from .stage_loot import SOURCES


def conversations(game, selected, sources):
    """Follow reachable dialogue continuations, including cross-room handoffs."""
    speakers = {obj.attrib["npc"] for room in selected for obj in room.findall("obj[@npc]")}
    pending = [dial for npc in game.findall("npc") if npc.get("id") in speakers
               for dial in npc.findall("dial")]
    known = set()
    programs = list(sources)
    while programs:
        for node in programs:
            for step in node.iter():
                if step.get("act") in ("quest", "stage") or (
                        step.get("act") == "trigger" and step.get("n", "1") != "0"):
                    known.add(step.get("val"))
        programs = [dial for dial in pending
                    if all(dial.get(key) in known for key in ("trigger", "quest") if dial.get(key))
                    and (not dial.get("prev") or "dial_" + dial.get("prev") in known)]
        for dial in programs:
            pending.remove(dial)
            known.add("dial_" + dial.attrib["id"])
            yield dial


# Only ship contracts whose supplies and hand-in paths are present. The
# remaining source tasks depend on later trials, bosses or scripted drops.
CONTRACTS = {
    "collectMolefat", "collectCol2", "collectBooks", "collectFishfat",
    "collectTmed", "collectRecipes", "collectFcrystal", "collectPaintsA",
    "collectPaintsB", "collectPaintsC", "collectTools", "collectNitro", "killAnthills",
    "collectFans", "collectSpgren", "collectSmoke", "retPistol", "collectBlaster",
    "hydroPon", "testCryo",
    "killBloats", "killMadfox", "killLucerne", "collectData", "findProArmor", "collectGems", "collectScrew",
}


def supplied_collections(definitions, selected):
    """A one-of-each order needs a source for every part, including container loot."""
    items = {item.attrib["id"] for room in selected for item in room.findall("obj/item[@id]")}
    for pool in {obj.attrib["cont"] for room in selected for obj in room.findall("obj[@cont]")}:
        if pool in SOURCES:
            items.update(SOURCES[pool][1].split())
    for name, quest in definitions.items():
        requested = quest.findall("q[@collect]")
        if (requested and "empl" in quest.attrib
                and all(q.get("kol", "1") == "1" and q.get("collect") in items for q in requested)):
            yield name


def bind_trial_quests(game, selected):
    """Keep a combined discovery + acceptance tied to the group in this room.

    A copied nest script discovers the right stage, but accepts the job
    for the other nest. Game.incQuests then ignores every kill. Only repair
    an unambiguous mismatch between two group-count contracts.
    """
    groups = {obj.attrib["qid"] for room in selected for obj in room.findall("obj[@qid]")}
    targets = {q.attrib["id"]: {s.get("collect") for s in q.findall("q")} & groups
               for q in game.findall("quest[@empl]")}
    for room in selected:
        here = {o.attrib["qid"] for o in room.findall("obj[@qid]")}
        if not here:
            continue
        for script in room.findall("obj/scr"):
            starts = script.findall("s[@act='quest']")
            stages = script.findall("s[@act='stage']")
            if len(starts) != 1 or len(stages) != 1:
                continue
            old = targets.get(starts[0].get("val"))
            discovered = stages[0].attrib["val"]
            if old and old.isdisjoint(here) and here.intersection(targets.get(discovered, ())):
                starts[0].set("val", discovered)


def stage(game, lands, selected, write_table, keys):
    bind_trial_quests(game, selected)
    scripts = {obj.attrib["scr"] for room in selected for obj in room.findall("obj[@scr]")}
    # UnitPhoenix starts its own program without a placed object's @scr.
    scripts.add("tamePhoenix")
    # Item pickups are attached to the land, including transitions that
    # introduce the next main quest and unlock topics in an earlier camp.
    sources = [*lands, *selected, *(s for s in game.findall("scr") if s.get("id") in scripts)]
    sources.extend(conversations(game, selected, sources))
    commands = [cmd for source in sources for cmd in source.iter()
                if cmd.get("act") in {"quest", "stage", "showstage"}]
    wanted = {cmd.attrib["val"] for cmd in commands}
    # Game.prepare restores missing follow-up tasks from a completed parent.
    # Include the definitions even when their original speaker has left.
    definitions_by_id = {q.attrib["id"]: q for q in game.findall("quest")}
    pending = list(wanted)
    while pending:
        parent = pending.pop()
        for follow in definitions_by_id[parent].findall("next"):
            child = follow.attrib["id"]
            if child not in wanted:
                pending.append(child)
                wanted.add(child)
    repairs = {q.attrib["id"] for room in selected for obj in room.findall("obj[@npc]")
               for q in game.findall(f"npc[@id='{obj.attrib['npc']}'][@inter='adoc']/quest")}
    speakers = {obj.attrib["npc"] for room in selected for obj in room.findall("obj[@npc]")}
    contracts = CONTRACTS | repairs
    # Magic dust has no random loot chance. Its only regular supplier in
    # this campaign is the travelling zebra.
    if "vendor_zebr" in speakers:
        contracts.add("collectDust")
    # Availability at build time only. In-game offers use the vendor's
    # authored conditions, including jobs accepted before the first visit.
    regions = {area.get("id") for area in lands}
    if "random_canter" in regions:
        contracts.update(("collectCanter", "collectTalisman"))
    if "minst" in regions:
        contracts.add("collectDatast")  # Only ministry terminals contain these discs.
    if regions & {"random_mbase", "bunker"}:
        contracts.add("collectMotiv")  # Recurring patrols can supply all ten.
    supplied = set(supplied_collections(definitions_by_id, selected))
    tasks = {task.attrib["id"]: (npc.attrib["id"], task)
             for npc in game.findall("npc[@vendor]") if npc.attrib["id"] in speakers
             for task in game.findall(f"vendor[@id='{npc.attrib['vendor']}']/task")
             if task.get("id") in contracts or task.get("id") in wanted
             or (task.get("id") in supplied and (not task.get("land") or task.get("land") in regions))}
    wanted.update(tasks)
    wanted.update(repairs)
    quests = {q.attrib["id"]: q for q in game.findall("quest") if q.get("id") in wanted}
    if missing := wanted - quests.keys():
        raise ValueError(f"missing quests: {missing}")
    for cmd in commands:
        quest = cmd.attrib["val"]
        if cmd.get("act") in {"stage", "showstage"} and int(cmd.get("n") or 0) > 0:
            if cmd.get("n") not in {q.get("id") for q in quests[quest].findall("q")}:
                raise ValueError(f"unknown stage {quest}/{cmd.get('n')}")

    events = {obj.attrib["qid"] for room in selected for obj in room.findall("obj[@qid]")}
    events.add("tame_ph")  # Counts successful feedings across encounters.
    definitions, stages, rewards = [], [], []
    for name, quest in quests.items():
        attributes, children = {"id", "main", "xp", "sp", "rep"}, {"q", "reward", "next"}
        actor, task = tasks.get(name, ("", {}))
        if actor:
            if (quest.get("empl", actor) != actor or task.attrib.keys() - {"id", "land", "trigger", "skill", "skilln", "man"}
                    or bool(task.get("skill")) != bool(task.get("skilln"))
                    or quest.get("triggerset", "1") not in ("1", "wait")):
                raise ValueError(f"unsupported vendor conditions: {name}")
            attributes.update(("empl", "begdial", "enddial", "trigger", "triggerset"))
            children.update(("reward", "deposit"))
        # Quest.deposit and Quest.reward switch Unit.die's look_* listeners
        # on acceptance and off at completion. That lifetime is exactly the
        # active job, so compile the paired flags to typed count events.
        listen = {t.get("trigger") for t in quest.findall("deposit[@trigger][@set='1']")}
        clear = {t.get("trigger") for t in quest.findall("reward[@trigger][@set='0']")}
        if listen != clear or any(not key.startswith("look_") for key in listen):
            raise ValueError(f"unmatched kill tracker in {name}")
        kills = {"kill_" + key[5:] for key in listen}
        if not kills.issubset(s.get("collect") for s in quest.findall("q")):
            raise ValueError(f"unbound kill tracker in {name}")
        for item in (s for s in quest if s.tag in ("reward", "deposit")):
            if item.get("trigger") in listen and item.attrib.keys() == {"trigger", "set"}:
                continue
            if item.attrib.keys() - {"id", "kol"}:
                raise ValueError(f"unsupported reward: {name}")
            rewards.append((name, item.attrib["id"], item.get("kol", 1), int(item.tag == "deposit")))
        if quest.attrib.keys() - attributes or any(s.tag not in children for s in quest):
            raise ValueError(f"unsupported quest rules: {name}")
        unlock = quest.get("trigger", "")
        if quest.get("triggerset") == "wait":
            unlock = quest.attrib["trigger"] + "=wait"
        # The scribe receives the data on Steelhooves' orders. Only the
        # vendor offer needs the briefing; the office can be explored first.
        requires = "dial_dialCanter6" if name == "hydroPon" else task.get("trigger", "")
        definitions.append((name, int("main" in quest.attrib), quest.get("xp", 0),
                            quest.get("sp", 0), quest.get("rep", 0), actor, task.get("land", ""),
                            requires, task.get("skill", ""), task.get("skilln", 0), unlock,
                            quest.get("begdial", ""), quest.get("enddial", ""), int(task.get("man", 0)),
                            "|".join(child.attrib["id"] for child in quest.findall("next"))))
        keys.add(("txt", name))
        for stage in quest.findall("q"):
            index = stage.attrib["id"]
            allowed = {"id", "invis", "collect", "coltip", "kol", "del", "report", "pay", "give", "hidden", "nn", "us", "result"}
            if (stage.attrib.keys() - allowed or len(stage) or stage.get("coltip", "0") not in ("0", "1") or
                    any(stage.get(field, actor) != actor for field in ("give", "report")) or
                    ("pay" in stage.attrib and "give" not in stage.attrib)):
                raise ValueError(f"unsupported stage rules: {name}/{index}")
            source = ("weapon" if stage.get("coltip") == "1" else
                      "event" if stage.get("collect") in events or stage.get("collect") in kills else "item")
            stages.append((name, index, int("invis" in stage.attrib), stage.get("collect", ""),
                           stage.get("kol", 0), int("del" in stage.attrib), source,
                           stage.get("pay", 0) if "give" in stage.attrib else "",
                           int("report" in stage.attrib), int("hidden" in stage.attrib),
                           int("nn" in stage.attrib), int("us" in stage.attrib), int("result" in stage.attrib)))
            keys.add(("txt", name + index))
    keys.update(("info", key) for key in ("addTask", "addTask2", "doneStage", "doneTask", "collect",
                                          "withdraw", "reward", "reward2"))
    write_table("quests.csv", "id main xp skill_points reputation vendor land requires skill points unlock intro outro manual next",
                definitions)
    write_table("quest_stages.csv", "quest id invisible collect count consume source pay report hidden optional usable result", stages)
    write_table("quest_rewards.csv", "quest item count deposit", rewards)
    return quests.keys()


def strings(quests, source):
    for node in ET.fromstring(source).findall("txt"):
        if node.get("id") in quests:
            text = node.findtext("info", "").strip().replace("[br]", "\n")
            yield ("quest_info", node.attrib["id"]), (text, "")
