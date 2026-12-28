"""Compile staged scripts, NPC conversations and localized text from 1.04."""
import csv
import re
from copy import copy
from xml.etree import ElementTree as ET

from .audit_inventory import graphics, weapon_model
from .audit_reference import INPUT, LANGUAGES, MANIFEST, OUT, ROOT, read_checked, tables
from .stage_pip import variants
from .stage_progress import abilities


STAGE = OUT / "story"
MEMORIALS = ("hardDie", "hardDie2")


def playable_rooms(raw):
    """Scene placement and inline scripts must use the same set of objects."""
    rooms = ET.fromstring(raw)
    for room in rooms.findall("room"):
        # Door clocks use source frames, scripted effects use seconds.
        if room.get("name") == "sentinels":
            # No help text for this interaction.
            for terminal in room.findall("obj[@id='termh']"):
                room.remove(terminal)
        elif room.get("name") == "zaput":
            seconds = 60
            room.find("obj[@uid='zaputA1']").set("autoclose", str(30 * seconds))
            room.find(".//s[@act='eff'][@val='disorient']").set("opt2", str(seconds))
        elif room.get("name") == "room_2_4":
            flight = room.find("obj[@id='knop1']/scr/s[@act='eff'][@val='potion_fly']")
            if flight is not None:
                flight.set("opt2", "120")
    return rooms


def write(name, fields, rows):
    with (STAGE / name).open("w", encoding="utf-8", newline="") as stream:
        out = csv.writer(stream)
        out.writerow(fields.split())
        out.writerows(rows)


def commands(name, program, targets, checkpoints):
    for step in ([program] if "act" in program.attrib else program.findall("s")):
        # Script.analiz rounds seconds to the closest 30 Hz frame.
        frames = int(float(step.get("t", 0)) * 30 + 0.5)
        action = step.attrib["act"]
        if action == "check" and step.attrib["targ"] not in checkpoints:
            # NPC.check refreshes dialogue status. Here the badge and action
            # resolve against current flags on every query, including pickups.
            # CheckPoint.command("check") instead activates a physical beacon.
            if step.attrib["targ"] not in targets:
                raise ValueError(f"{name}: missing speaker or checkpoint {step.attrib['targ']}")
            if not frames:
                continue
            action = "-"
        # Script.eff passes opt2 as a duration in seconds. The n argument
        # belongs to other commands, so keep a single typed operand column.
        operand = step.get("opt2", "") if action == "eff" else step.get("n", "")
        yield (name, frames, action, step.get("val", ""), step.get("targ", ""),
               operand, step.get("opt1", "0"))


def take_script_name(land_id, scr):
    """Immediate pickup effects stay in the scene, dialogue runs as one script."""
    if any(s.get("act") in {"dial", "dialog", "control off", "control on",
                            "showstage", "stage", "xp"} for s in scr.findall("s")):
        return f"{land_id}/take/{scr.attrib['item']}"
    return None


def inline_name(file, room, obj):
    # Variants of an exit may retain the exact same placement codes but
    # start different dialogues. Object identity is local to its room.
    return f"{file}/{room.attrib['name']}/{obj.attrib['code']}"


def interaction_script(obj):
    """Box.initFun invokes a named program after the repair succeeds."""
    if obj.get("fun") == "generator":
        return "fixGenerator"
    return obj.get("scr", "")


def trial_completion(trial):
    return f"trial/{trial.attrib['id']}/close"


def inline_dialog(obj):
    """The scene passes these whole programs to the sequential script runner."""
    if (obj.find("scr[@eve='open']") is not None or obj.find("scr[@eve='die']") is not None
            or obj.find("scr[@act='allact'][@val='move2']") is not None):
        # Door groups driven by a switch or a death, and room-local platform
        # calls, are synchronous scene events with their own activation edge.
        return False
    return (obj.find("scr[@eve='touch']") is not None
            or any(s.get("act") in {"allact", "eff", "remeff", "move3"}
                   for scr in obj.findall("scr") for s in scr.iter())
            or (obj.get("id") == "area" and any(
        obj.find(f"scr/s[@act='{action}']") is not None for action in
        ("dialog", "dial", "landlevel", "close", "trus", "music_rep")))
            or obj.find("scr[@act='tell']") is not None
            or obj.find("scr[@act='open']") is not None
            or obj.find("scr/s[@act='open']") is not None
            or obj.find("scr/s[@act='refill']") is not None)


def support(data, speakers, combatants, symbols):
    """UnitNPC.control only provides combat support in the agro AI mode."""
    for actor in sorted(combatants):
        speaker = speakers[actor]
        for slot in ("weap", "weap2"):
            if not (action := speaker.get(slot)):
                continue
            key, _, suffix = action.partition("^")
            tier = int(suffix or 0)
            source, = data.findall(f"weapon[@id='{key}']")
            vis = variants(source, "vis", tier)
            # Use the held model's actual marker. An internal launcher has
            # no model and borrows a projectile, never the fallback pistol.
            symbol, fallback = weapon_model(source, tier, symbols)
            visual = "visbul" + vis.get("vbul") if vis.get("vbul") else "visualBullet"
            scale = speaker.get("dammult", 1) if slot == "weap" else 1
            yield actor, key, tier, "" if fallback else symbol, visual, scale


def conversations(game, speakers, selected, ids):
    """Preserve declaration order within each priority, including optional chatter."""
    fields = ("trigger", "prev", "land", "quest", "sub", "lvl", "barter", "armor", "imp")
    for actor, speaker in sorted(speakers.items()):
        # NPC.activate opens @ndial whenever the actor has no new topic.
        # This fallback does not consume a topic or repeat quest rewards.
        if fallback := speaker.get("ndial"):
            ids.add(fallback)
            selected[f"npc/{actor}/{fallback}"] = ET.Element("scr", act="dialog", val=fallback)
        for dial in speaker.findall("dial"):
            name = dial.attrib["id"]
            key = f"npc/{actor}/{name}"
            if key in selected or dial.attrib.keys() - {"id", "n", "pet", "music", *fields}:
                raise ValueError(f"unsupported or duplicate dialogue {key}: {dial.attrib}")
            ids.add(name)
            # The script, not the transcript, owns completion. Suppressing
            # dialogue or closing it early must still grant the continuation.
            program = ET.Element("scr")
            if song := dial.get("music"):
                ET.SubElement(program, "s", act="music", val=song)
            ET.SubElement(program, "s", act="dialog", val=name)
            ET.SubElement(program, "s", act="trigger", val=f"dial_{name}", n="1")
            for child in dial:
                if child.tag == "reward":
                    # NPC.check passes rewards to Invent.take with the same
                    # acquisition mode as a completed quest, even for keys.
                    ET.SubElement(program, "s", act="reward", val=child.attrib["id"],
                                  n=child.get("kol", "1"))
                elif child.tag == "scr":
                    for step in child.findall("s"):
                        if step.get("act") in {"dial", "dialog", "mess"}:
                            ids.add(step.attrib["val"])
                        program.append(step)
                else:
                    raise ValueError(f"unsupported dialogue continuation {key}: {child.tag}")
            selected[key] = program
            hidden = "0"
            if (quest := dial.get("quest")) and (stage := dial.get("sub")):
                item, = game.findall(f"quest[@id='{quest}']/q[@id='{stage}']")
                hidden = item.get("invis", "0")
            # NPC.check compares the exact trigger value. Keep the same
            # encoding as non-boolean flags stored by StoryCommand::Trigger.
            requires = []
            # Both preparing armor and leaving for the base follow Steelhooves'
            # briefing. Keep Oak's ranger_q4 output for Flash save exports.
            trigger = "ranger_q3" if name == "dialReadyToGo" else dial.get("trigger")
            if trigger:
                n = dial.get("n", "1")
                requires.append(trigger if n == "1" else f"{trigger}={n}")
            if pet := dial.get("pet"):
                requires.append(f"pet/{pet}")
            yield actor, name, "|".join(requires), *(dial.get(field, "") for field in fields[1:]), hidden


def clinics(game, actors, selected, ids):
    """The clinic uses ordinary quest stages, dialogue continuations and item grants."""
    for actor, unit in actors.items():
        if unit.get("inter") == "patient":
            # NPC.patient selects the response at interaction time. Follow-up
            # stages and the wait until the next refill are normal commands.
            for line in (2, 3, 5, 7, 8):
                text = f"dialPatient{line}"
                ids.add(text)
                program = ET.Element("scr")
                if line == 5:
                    ET.SubElement(program, "s", act="take", val=unit.attrib["needitem"], n="-1")
                ET.SubElement(program, "s", act="dialog", val=text)
                if line == 3:
                    ET.SubElement(program, "s", act="trigger", val="patient_tr1", n="1")
                    ET.SubElement(program, "s", act="stage", val="patientHeal", n="1")
                    ET.SubElement(program, "s", act="showstage", val="patientHeal", n="2")
                    ET.SubElement(program, "s", act="showstage", val="patientHeal", n="3")
                if line == 5:
                    ET.SubElement(program, "s", act="trigger", val="patient_tr2", n="wait")
                    ET.SubElement(program, "s", act="stage", val="patientHeal", n="3")
                    ET.SubElement(program, "s", act="showstage", val="patientHeal", n="4")
                selected[f"clinic/{actor}/{line}"] = program
            continue
        if unit.get("inter") != "adoc":
            continue
        repair, = unit.findall("quest")
        key, stage = repair.attrib["id"], repair.attrib["cid"]
        quest, = game.findall(f"quest[@id='{key}']")
        doctor = quest.attrib["empl"]
        report, = quest.findall(f"q[@report='{doctor}']")
        start = ET.Element("scr")
        ET.SubElement(start, "s", act="quest", val=key)
        ET.SubElement(start, "s", act="dialog", val=quest.attrib["begdial"])
        ids.add(quest.attrib["begdial"])
        selected[f"clinic/{actor}/start"] = start
        for n in range(1, 6):
            line = f"rblAutoDocR{n}"
            program = ET.Element("scr")
            ids.add(line)
            ET.SubElement(program, "s", act="dialog", val=line)
            if n == 2:
                ET.SubElement(program, "s", act="trigger", val=f"{actor}_parts", n="1")
            if n == 4:
                ET.SubElement(program, "s", act="control off")
                for part in unit.findall("rep"):
                    ET.SubElement(program, "s", act="take", val=part.attrib["id"], n="-" + part.attrib["kol"])
            if n in (4, 5):
                ET.SubElement(program, "s", act="stage", val=key, n=stage)
            if n == 4:
                ET.SubElement(program, "s", act="control on")
            selected[f"clinic/{actor}/{n}"] = program
        dialogue = ET.Element("dial", id=quest.attrib["enddial"], imp="1",
                              trigger=f"quest/{key}/{stage}", quest=key, sub=report.attrib["id"])
        program = ET.SubElement(dialogue, "scr")
        # The report can also be submitted in the trade menu. Both routes
        # settle the same quest, including its reward and completion flag.
        ET.SubElement(program, "s", act="stage", val=key, n=report.attrib["id"])
        actors[doctor] = copy(actors[doctor])
        actors[doctor].append(dialogue)


def scripts(game, files, active):
    """Keep region text complete, but only compile executable scripts for staged rooms."""
    programs = {s.attrib["id"]: s for s in game.findall("scr[@id]")}
    speakers = {n.attrib["id"]: n for n in game.findall("npc")}
    selected, ids, actors, targets = {}, set(), {}, {}
    checkpoints = set()
    combatants = set()
    for file in sorted({name for name, _ in active}):
        rooms = playable_rooms(files[f"Rooms/{file}.xml"])
        for land in game.findall(f"land[@file='{file}']"):
            for trial in land.findall("prob"):
                if (file, trial.get("id")) not in active:
                    continue
                for scr in trial.findall("scr[@eve='close']"):
                    key = trial_completion(trial)
                    if key in selected:
                        raise ValueError(f"duplicate trial completion {key}")
                    selected[key] = scr
                    ids.update(s.attrib["val"] for s in scr.iter()
                               if s.get("act") in {"mess", "dialog", "dial"})
            for scr in land.findall("scr[@eve='take']"):
                if key := take_script_name(land.attrib["id"], scr):
                    selected[key] = scr
                    ids.update(s.attrib["val"] for s in scr.findall("s")
                               if s.get("act") in {"mess", "dialog", "dial"})
        # Land.buildProb owns its exits, but their room XML is shared between
        # regions. Only load the instances actually staged in this land.
        missing = {name for source, name in active if file == source} - {
            room.attrib["name"] for room in rooms.findall("room")}
        if missing:
            library = playable_rooms(files["Rooms/rooms_prob.xml"])
            for name in sorted(missing):
                instance, = library.findall(f"room[@name='{name}']")
                rooms.append(instance)
        ids.update(node.attrib["val"] for node in rooms.iter()
                   if node.get("act") in {"mess", "dialog", "dial"})
        ids.update(obj.attrib["mess"] for obj in rooms.findall("room/obj[@mess]"))
        for room in rooms.findall("room"):
            included = (file, room.attrib["name"]) in active
            for obj in room.findall("obj"):
                # Unit.putLoc resolves named alarm and defeat scripts independently.
                for name in (interaction_script(obj), obj.get("alarm")):
                    if not name:
                        continue
                    program = programs[name]
                    ids.update(s.attrib["val"] for s in program.findall("s")
                               if s.get("act") in {"mess", "dialog", "dial"})
                    if included:
                        selected[name] = program
            if not included:
                continue
            checkpoints.update(obj.attrib["uid"] for obj in room.findall("obj[@id='checkpoint'][@uid]"))
            for obj in room.findall("obj[@npc]"):
                actor = obj.attrib["npc"]
                actors[actor] = speakers[actor]
                if obj.get("ai") == "agro":
                    combatants.add(actor)
                for key in ("uid", "code"):
                    if target := obj.get(key):
                        targets[target] = actor
            # The unit's script without an explicit event runs on death.
            # Keep alarm timing independent of the subsequent death dialogue.
            for obj in room.findall("obj"):
                if obj.find("scr[@eve='alarm']") is None:
                    continue
                for program in obj.findall("scr"):
                    event = program.get("eve", "die")
                    key = f"{obj.attrib['code']}/{event}"
                    if key in selected:
                        raise ValueError(f"duplicate unit script {key}")
                    selected[key] = program
            # Inline programs run all their actions in order. The single-act
            # terminal form is already dispatched directly by the scene.
            for obj in room.findall("obj"):
                if not inline_dialog(obj):
                    continue
                for program in obj.findall("scr"):
                    if program.get("act") == "tell":
                        uid, line = program.attrib["targ"], program.attrib["val"]
                        target, = room.findall(f"obj[@uid='{uid}']")
                        voice = target.get("rep", target.attrib["id"])
                        reply = f"rep/{voice}/{line}"
                        ids.add(reply)
                        program = ET.Element("scr", act="tell", targ=uid, val=reply)
                    for step in program.findall("s[@act='landlevel']"):
                        land, = game.findall(f"land[@id='{step.attrib['val']}']")
                        step.set("n", land.attrib["dif"])
                    key = inline_name(file, room, obj)
                    if key in selected or key in programs or program.get("eve", "over") not in {"over", "touch"}:
                        raise ValueError(f"ambiguous inline dialogue on {key}")
                    selected[key] = program
    # World.ggDieStep starts this outside any room's event list.
    selected["gameover"] = programs["gameover"]
    # UnitPhoenix supplies the script owner and reports the first four feeds.
    tame = programs["tamePhoenix"]
    selected["tamePhoenix"] = tame
    ids.update(s.attrib["val"] for s in tame.findall("s[@act='dialog']"))
    ids.update(("phoenixFeed1", "phoenixFeed2"))
    # Invent.useRollup starts a global program from the item, without
    # requiring a room actor. It also sets this flag before dialogue.
    smoke = copy(programs["smokeRollup"])
    smoke.insert(0, ET.Element("s", act="trigger", val="rollup", n="1"))
    selected["smokeRollup"] = smoke
    ids.update(s.attrib["val"] for s in smoke.findall("s[@act='dial']"))
    clinics(game, actors, selected, ids)
    choices = list(conversations(game, actors, selected, ids))
    steps = [row for name in sorted(selected)
             for row in commands(name, selected[name], targets, checkpoints)]
    if missing := selected.keys() - {row[0] for row in steps}:
        raise ValueError(f"empty tutorial programs: {missing}")
    # The equipment of a stationary speaker still belongs to the pose.
    # Only a scripted AI change makes it part of the support simulation.
    combatants.update(targets[target] for _, _, action, value, target, *_ in steps
                      if action == "ai" and value == "agro" and target in targets)
    return steps, ids, actors, choices, combatants


def text_lines(node):
    """Use the same zero-based line index as the script's dial command."""
    name = node.attrib["id"]
    lines = node.findall("n/r")
    if not lines:
        yield name, node, node.findtext("n")
    for index, line in enumerate(lines):
        yield f"{name}/{index}", line, line.text


def ending_pages(body):
    # The ending has an introduction followed by pairs of paragraphs. Keep
    # the closing sentence on its preceding page. Bevy
    # wraps the actual font and substituted player name at display time.
    paragraphs = [line.strip() for line in body.splitlines() if line.strip()]
    first = len(paragraphs) % 2
    if first:
        yield paragraphs[0]
    for index in range(first, len(paragraphs), 2):
        yield "\n\n".join(paragraphs[index:index + 2])


def line_text(text):
    # Ignore indentation from XML, preserving authored breaks.
    return "\n".join(s.strip() for s in text.strip().splitlines()).replace("[br]", "\n")


def text_rows(raw, lang, ids):
    records = ET.fromstring(raw)
    edits = {}
    if lang != "zh":
        with (ROOT / "content" / "lang" / f"{lang}.csv").open(encoding="utf-8-sig", newline="") as stream:
            edits = {r["id"]: r["text"] for r in csv.DictReader(stream) if r["kind"] == "txt"}
    # The defeat scene has its own live text field and waits for a single click.
    yield "end_bad", "", "0", "0", records.findtext("gui[@id='end_bad']/n").strip(), *[""] * 5, 0, "", ""
    if "dial_endgame" in ids:
        # World.endgame uses GUI text, outside the ordinary dialogue bank.
        # Split the authored paragraphs into readable pages.
        for key in ("end_norm", "end_good"):
            body = records.findtext(f"gui[@id='{key}']/n")
            for page in ending_pages(body):
                yield key, "", "0", "0", page, *[""] * 5, 0, "", ""
    for name in sorted(ids):
        if name.startswith("rep/"):
            _, actor, act = name.split("/")
            record, = records.findall(f".//rep[@id='{actor}'][@act='{act}']")
            for line in record.findall("r"):
                if line.get("m") != "1":
                    yield (name, "", "0", "0", line.text.strip(), *[""] * 5, 0, "", "")
            continue
        node, = (t for t in records.findall("txt") if t.get("id") == name)
        for index, (key, line, original) in enumerate(text_lines(node)):
            text = edits.get(key, original)
            binds = [line.get(f"s{i}", "") for i in range(1, 6)]
            for digit in re.findall(r"@(\d+)", text):
                if not 1 <= int(digit) <= len(binds) or not binds[int(digit) - 1]:
                    raise ValueError(f"{lang} {key}: invalid binding @{digit}")
            tokens = r"@(?:\d+|lp)"
            if sorted(re.findall(tokens, text)) != sorted(re.findall(tokens, original)):
                raise ValueError(f"{lang} {key}: override changed its bindings")
            # GUI.dialText and Res.messText choose the reading when displayed,
            # including transcripts collected before the option was changed.
            unfiltered = ""
            if "m" in line.attrib and "|" in text:
                unfiltered, text = map(line_text, text.split("|", 1))
                if unfiltered == text:
                    unfiltered = ""
            else:
                text = line_text(text)
            if name in MEMORIALS:
                # GUI.messText appends persName as plain text, with one leading space.
                text += " @lp"
            # PipPageInfo lists only @imp notes, using the first line if no title is present.
            importance = int(node.get("imp", 0)) if index == 0 else 0
            title = edits.get(f"{name}/title", node.findtext("n/t") or text).strip() if importance else ""
            yield (name, line.get("p", ""), line.get("push", "0"), line.get("mod", "0"),
                   text, *binds, importance, title, unfiltered)
    for key in ("lmb", "rmb", "mmb", "scru", "scrd"):
        yield (f"key/{key}", "", "0", "0", records.findtext(f"key[@id='{key}']/n"), *[""] * 5, 0, "", "")


def main():
    files = read_checked(INPUT, MANIFEST)
    data, game = tables(files["pfeUI.swf"])
    STAGE.mkdir(parents=True, exist_ok=True)
    with (OUT / "scene/region.csv").open(encoding="utf-8", newline="") as stream:
        active = {(row["file"], row["name"]) for row in csv.DictReader(stream)}
    steps, ids, actors, choices, combatants = scripts(game, files, active)
    with (OUT / "scene/quests.csv").open(encoding="utf-8", newline="") as stream:
        ids.update(row[field] for row in csv.DictReader(stream)
                   for field in ("intro", "outro") if row[field])
    # Game.init adds the same reference notes on a new game and on load.
    initial = ("helpControl", "helpGl1", "helpGl2")
    ids.update(initial)
    # Invent.useItem can reopen these transcripts independently of
    # the pickup conversation, including after a save and load.
    ids.update(item.attrib["text"] for item in data.findall("item[@text]"))
    write("initial_notes.csv", "id", ((key,) for key in initial))
    perks = {p.attrib["id"] for p in abilities(data) if p.tag == "perk"}
    for script, _, action, value, *_ in steps:
        if action == "perk" and value not in perks:
            raise ValueError(f"{script}: unknown perk {value}")
    write("commands.csv", "script frames action value target index option", steps)
    write("speakers.csv", "actor fixed topic_action idle_action fallback layer", (
        (key, npc.get("noturn", "0"), npc.get("ua1", "dial"),
         npc.get("ua2", ""), npc.get("ndial", ""), npc.get("sloy", "2")) for key, npc in sorted(actors.items())))
    write("conversations.csv", "actor id trigger prev land quest sub lvl barter armor imp hidden", choices)
    symbols, _ = graphics(files["pfeUI.swf"])
    write("support.csv", "actor action tier symbol visual scale", support(data, actors, combatants, symbols))
    ids.update(("levelUp", "nocont", "nocont2", "gameover"))  # Area hints also announce emergency returns.
    ids.update(MEMORIALS)
    # Some messages are emitted from item pickup callbacks rather than area objects.
    ids.update(n.attrib["id"] for n in ET.fromstring(files["text_en.xml"]).findall("txt")
               if re.match(r"^tr[A-Z]", n.attrib["id"]))
    for lang in LANGUAGES:
        rows = list(text_rows(files[f"text_{lang}.xml"], lang, ids))
        write(f"{lang}.csv", "id portrait push mode text s1 s2 s3 s4 s5 importance title unfiltered", rows)
        print(f"{lang}: {len(rows)} tutorial text records, {len(steps)} script instructions")


if __name__ == "__main__":
    main()
