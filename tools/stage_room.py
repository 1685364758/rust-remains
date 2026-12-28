"""Compile the selected rooms' source records into build-time tables."""
import argparse
from copy import copy
import csv
from itertools import chain
import re
from typing import NamedTuple
from xml.etree import ElementTree as ET

from . import stage_consumables, stage_loot, stage_pip, stage_population, stage_progress, stage_quests
from .audit_reference import INPUT, LANGUAGES, MANIFEST, OUT, ROOT, read_checked, source as checked_source, tables
from .stage_story import inline_dialog, inline_name, interaction_script, playable_rooms, take_script_name, text_lines, trial_completion
from . import stage_bestiary, stage_waves


# Strings specify bound actions. A number counts plain formatting arguments.
WARNINGS = ("noReturnBase", "noReturnHere", "saveRecovery", "travelFailed", "settingsWriteFailed")
NATIVE_TEXT = {
    **{("advice", str(i)): "" for i in range(100, 106)},
    ("pip", "flashRead"): "", ("pip", "flashWrite"): "", ("pip", "confirmOverwrite"): "",
    ("pip", "returnTitle"): "", ("pip", "confirmTitle"): "", ("info_pip", "returnTitle"): "",
    ("pip", "zoom"): "", ("info_pip", "zoom"): "keyZoom,keyLook",
    ("info", "zoom3"): "",
    ("info", "takeStack"): 2, ("pip", "currency"): "",
    **{(kind, key): "" for kind in ("pip", "info_pip")
       for key in ("drugDuration", "drugResistance", "drugRank")},
    ("title", "ok"): "", ("title", "license"): "",
    **{("console", key): "" for key in ("invalid", "unavailable", "reset",
                                        "no_enemy", "queued", "blocked", "moved", "help")},
    ("obj", "reactor"): "",
    ("map", "debug_quests"): "",
    ("info", "noRotate"): "",
    ("trial_info", "tower1"): "keyRun",
    **{("info", key): "" for key in WARNINGS},
    ("controls", "conflict"): "",
    ("controls", "keyDash"): "keyRun,keyLeft,keyRight",
    ("controls", "keyHover"): "keyJump",
    # The inventory prompt uses the standard slots as examples.
    ("pip", "invupr1"): "",
    ("pip", "invupr2"): "",
    ("pip", "invupr3"): "",
}


def translations(source, keys, corrections, extra=(), native=None, items=None, *, complete=False):
    native = native or {}
    entries = dict(extra)
    known = set(entries).union(native)
    alternatives = set()
    for text in ET.fromstring(source):
        identity = (text.tag, text.get("id"))
        if text.get("m") == "1":
            alternatives.add(identity)
        if text.tag == "txt":
            if text.find("info[@m='1']") is not None:
                alternatives.add(("quest_info", text.get("id")))
            known.update(("txt", key) for key, _, _ in text_lines(text))
            if text.find("n/t") is not None:
                known.add(("txt", f"{text.attrib['id']}/title"))
        else:
            known.add(identity)
        if identity in keys and identity not in entries:
            bindings = [text.get(f"s{i}") for i in range(1, 10) if text.get(f"s{i}")]
            # GUI.setTopText replaces a bare @ after substituting @1, @2, ...
            value = text.findtext("n").replace("[br]", "\n").replace("@@", "\n@")
            entries[identity] = (value, ",".join(bindings))
    if corrections.is_file():
        with corrections.open(encoding="utf-8-sig", newline="") as stream:
            seen = set()
            for row in csv.DictReader(stream):
                key = (row["kind"], row["id"])
                # Complete catalogs supply final text at packing time. Only
                # new UI keys need metadata outside the imported tables.
                if complete and key not in native:
                    continue
                # A retired menu tip keeps its original source ID for translators.
                retired = key[0] == "advice" and row["text"] == ""
                if key not in known or key in seen or not (row["text"].strip() or retired):
                    raise ValueError(f"{corrections}: invalid text override {key}")
                seen.add(key)
                if key in native:
                    spec = native[key]
                    if isinstance(spec, int):
                        binding, count = "", spec
                    else:
                        binding, count = spec, len(spec.split(",")) if spec else 0
                    if sorted(re.findall(r"@\d+", row["text"])) != [f"@{i+1}" for i in range(count)]:
                        raise ValueError(f"{corrections}: invalid placeholders for {key}")
                    entries[key] = (row["text"], binding)
                elif key in entries:
                    original, binding = entries[key]
                    refs = sorted(re.findall(r"@\d+", original))
                    # A translation may have hardcoded a key even though its
                    # source lists the actions. Require the full set on repair.
                    if not refs and binding and key[0].startswith("info_"):
                        refs = [f"@{i}" for i, key_id in enumerate(binding.split(","), 1) if key_id]
                    if refs != sorted(re.findall(r"@\d+", row["text"])):
                        raise ValueError(f"{corrections}: changed placeholders for {key}")
                    entries[key] = (row["text"], binding)
    # Res.txt selects a reading only for marked strings. Leave other uses of
    # the vertical bar (console lines and grammatical choices) untouched.
    for kind, key in alternatives & entries.keys():
        value, binding = entries[kind, key]
        raw, sep, filtered = value.partition("|")
        if sep:
            entries[kind, key] = (filtered, binding)
            if raw != filtered:
                entries["unfiltered", f"{kind}/{key}"] = (raw, "")
    if items is not None:
        finish_item_text(items, entries)
        stage_progress.injury_descriptions(items, entries)
    if missing := keys - entries.keys():
        raise ValueError(f"missing text {missing}")
    if missing := native.keys() - entries.keys():
        raise ValueError(f"{corrections}: missing strings {missing}")
    return [(kind, key, *entries[kind, key]) for kind, key in sorted(entries)]


def title_strings(root):
    """Preserve authored tip order and separate link labels from their targets."""
    for i, line in enumerate(root.findall("advice/a")):
        yield ("advice", str(i)), ("".join(line.itertext()).strip().replace("[br]", "\n"), "")
    for name in ("about", "usedmusic", *(f"opt{i}" for i in range(1, 7))):
        node = root.find(f"gui[@id='{name}']/info")
        yield ("info_gui", name), ("".join(node.itertext()).strip().replace("[br]", "\n"), "")
    for i, link in enumerate(root.findall("gui[@id='inform']/info/a")):
        yield ("link", str(i)), (link.text.strip(), "")
        yield ("url", str(i)), (link.attrib["href"], "")
    for lang in ET.parse(INPUT / "lang.xml").findall("lang"):
        if lang.get("id") in LANGUAGES:
            yield ("lang", lang.attrib["id"]), (lang.text.strip(), "")


def write_table(name, header, rows):
    path = OUT / "scene" / name
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(header.split())
        writer.writerows(rows)


TILE_FIELDS = "x y solid cut shelf ladder water mat slope hp threshold opacity cover fake"


def voice_profiles(data, game, selected):
    """Unit.vis selects a line bank. NPC and individual bystander placements may override it."""
    specs = {s.get("id"): s for s in data.findall("obj") if s.get("cl") in ("UnitNPC", "UnitPonPon")}
    banks = {unit.get("id"): unit.find("vis").attrib["replic"]
             for unit in data.findall("unit") if unit.find("vis[@replic]") is not None}
    people = {n.get("id"): n.attrib for n in game.findall("npc")}
    profiles = {}
    for _, room, _ in selected:
        for obj in room.findall("obj"):
            spec = specs.get(obj.get("id"))
            if spec is None:
                continue
            if spec.get("cl") == "UnitPonPon":
                if not spec.get("cid") and obj.get("tr") == "12":
                    continue
                bank = banks["ponpon"]
                if spec.get("cid") == "stab":
                    bank = "child" if int(obj.get("tr", 1)) >= 28 else "stabpon"
                bank = obj.get("rep", bank)
                mode = "neighbor" if spec.get("cid") == "stab" and "rep" not in obj.attrib else "bystander"
            else:
                actor = people.get(obj.get("npc"), {})
                bank = actor.get("replic", banks.get(spec.get("cid", "npc")))
                mode = "quiet" if "silent" in actor else "resident"
            if bank:
                code = obj.attrib["code"]
                if profiles.setdefault(code, (bank, mode)) != (bank, mode):
                    raise ValueError(f"ambiguous NPC line bank for {code}")
    return profiles


def remarks(root, profiles, combat_banks):
    """Keep replicated lines in the language pack, including the source's mature flag."""
    residents = {bank for bank, _ in profiles.values()}
    counts = {}
    for rep in root.findall("replic/rep"):
        speaker, action = rep.attrib["id"], rep.attrib["act"]
        if speaker not in ("pip", "captive") and speaker not in combat_banks:
            if speaker not in residents or action not in ("neutral", "vse", "hi"):
                continue
        key = action if speaker == "pip" else f"{speaker}/{action}"
        for line in rep.findall("r"):
            if not line.text:
                continue
            counts[key] = counts.get(key, 0) + 1
            yield ("remark", f"{key}/{counts[key]:03d}"), (line.text, str(int("m" in line.attrib)))


def tile_rows(room):
    """Location applies wlevel after Tile.dec's individual water markers.

    Source rows count down from the top. A level of zero fills the entire
    room, including solid tiles that can later be broken open.
    """
    options = room.find("options")
    level = int(options.get("wlevel", 100)) if options is not None else 100
    return [[(token, y >= level or "*" in token[1:]) for token in (row.text or "").split(".")]
            for y, row in enumerate(room.findall("a"))]


def frame_cell(room, x, y, width, height, solid):
    """Location.buildLoc and mainFrame only harden an existing or forced edge."""
    if x not in (0, width - 1) and y not in (0, height - 1):
        return False
    if solid:
        return True
    # Land.buildRandomLand uses ramka=8 at the base's exterior approach.
    if room.get("form") == "approach":
        return x == width - 1
    # Location.ramka 3 frames only the floor of outdoor templates.
    if room.get("form") == "surface":
        return y == height - 1
    # The roof leaves the sky open above row 16. Only the eleven tiles
    # adjoining each tower are framed at the ends of a suspended walkway.
    role = room.get("form")
    if role in ("pass", "passroof") and 11 <= x < width - 11:
        return False
    return role not in ("roof", "passroof") or y >= 16


def right_wall(land, room):
    """Only the occupied floors of the right tower swap their window layer."""
    opts = room.find("options")
    return (land.get("conf") == "3" and "frame" in room.attrib
            and opts.get("tip") not in ("pass", "passroof", "roof", "back")
            and opts.get("backwall", land.find("options").get("backwall")) == "tWindows")


def open_air(land, room):
    defaults = land.find("options")
    opts = room.find("options")
    # Land.buildRandomLand sets transpFon on both tower and Enclave grids.
    # Fixed rooms can opt in independently, even with a glass wallpaper.
    return ((land.get("conf") in ("3", "6") and "frame" in room.attrib)
            or "transpfon" in opts.attrib
            or room.get("form") == "surface"
            or opts.get("backwall", defaults.get("backwall")) == "sky")


def sky_for(land, room, cutouts):
    # Indoor windows reveal the same distant scenery without opening the ceiling.
    defaults = land.find("options")
    opts = room.find("options")
    if (open_air(land, room) or int(opts.get("backform", defaults.get("backform", 0)))
            or any(obj.get("id") in cutouts for obj in room.findall("back"))):
        return opts.get("fon", defaults.get("fon", ""))
    return ""


def decode_tiles(data, room, restricted=False):
    solids = {m.attrib["id"]: m for m in data.findall("mat[@ed='1']")}
    overlays = {m.attrib["id"]: m for m in data.findall("mat") if m.get("ed") != "1"}
    # Area applies overrides to the rectangle above its bottom-left anchor.
    patches = {}
    fake = set()
    for area in room.findall("obj"):
        if not any(field in area.attrib for field in ("tileop", "tilehp", "tilethre")):
            continue
        if data.find(f"obj[@id='{area.attrib['id']}']").get("tip") != "area":
            continue
        left, bottom = int(area.attrib["x"]), int(area.attrib["y"])
        # Area sets this flag only on explicit tilehp overrides. It survives
        # later area edits, unlike the destructible cell's current health.
        concealed = "tilehp" in area.attrib and int(area.attrib["tilehp"]) <= 1
        for x in range(left, left + int(area.get("w", 2))):
            for y in range(bottom + 1 - int(area.get("h", 2)), bottom + 1):
                patches.setdefault((x, y), {}).update(area.attrib)
                if concealed:
                    fake.add((x, y))
    frame = solids.get(room.get("frame"))
    rows = tile_rows(room)
    previous = []
    for y, cells in enumerate(rows):
        current = []
        for x, (token, water) in enumerate(cells):
            base = solids[token[0]] if token[0] != "_" else None
            solid = base is not None and int(base.get("phis", 0)) != 0
            opacity = int(solid)
            mat = int(base.get("mat", 0)) if base is not None else 0
            cover = base is not None and int(base.get("lurk", 0)) != 0
            shelf = False
            stair = cut = slope = 0
            for char in token[1:]:
                if char == "*":
                    continue
                elif char in ",;:":
                    cut = ",;:".index(char) + 1
                    # Tile.setZForm clears opacity. A later inForm can restore it.
                    opacity = 0
                else:
                    layer = overlays[char]
                    opacity = int(solid)
                    # Tile.inForm retains the previous material on untyped layers.
                    mat = int(layer.get("mat", 0)) or mat
                    cover |= int(layer.get("lurk", 0)) != 0
                    shelf |= layer.get("shelf") == "1"
                    slope = int(layer.get("diagon", slope))
                    stair = int(layer.get("stair", stair))
            # Location builds a one-way ledge at the upper end of a run.
            if y and stair and not solid and stair != previous[x]:
                shelf = True
            current.append(stair)
            hp = int(base.get("hp", 0)) if solid else 0
            destructible = 0 < hp and "indestruct" not in base.attrib and (not restricted or hp <= 500)
            patch = patches.get((x, y), {})
            threshold = float(base.get("thre", 0)) if solid else 0
            if "tilehp" in patch:
                hp = int(patch["tilehp"])
                threshold = min(threshold, hp)
                destructible = True
            if "tilethre" in patch:
                threshold = float(patch["tilethre"])
                destructible = True
            if frame is not None and frame_cell(room, x, y, len(cells), len(rows), solid):
                # Carving can expose a ladder or one-way shelf under the frame.
                yield (x, y, 1, 0, int(shelf), stair, int(water), int(frame.get("mat", 0)),
                       0, 0, threshold, 1, 0, int((x, y) in fake))
                continue
            yield (x, y, int(solid), cut, int(shelf), stair, int(water), mat, slope,
                   # WKick compares material thresholds even on indestructible tiles.
                   hp if destructible else 0, threshold,
                   opacity if solid else patch.get("tileop", 0), int(cover), int((x, y) in fake))
        previous = current


PROP_FIELDS = (
    "code id kind x y span opened buoyancy uid target link message label open_sound close_sound "
    "fall_sound mass time mat height width_px height_px body box_layer box_priority interactive enabled sign down script "
    "hp threshold die_sound xp lock lock_type lock_chance lock_low lock_mastery lock_difficulty lock_boost "
    "lock_hp attempts nobase noblock noruna hack all_action consumes lock_key unlock_activates group gravity area_density auto_close variants mass_factor montdam "
    "light opacity permeable triggered condition teleporter main hazard_damage damage_type side pulse_period pulse_phase cover impact_type terrain_radius radiation radiation_radius radiation_kind "
    "facing flying observ ai alarm dialogue exclude_trigger turret_variant concealment turret_sweep dx dy travel wait "
    "trap_base trap_fixed trap_chance trap_difficulty trap_alarm_chance "
    "hero no_drop unres captive_variant cage quest_id difficulty device skill spawn kolspawn tilespawn entip "
    "effect_radius effect_delay faction portal area_group no_rad area_visual area_emitter surface_pickup script_on_touch explcrack electro shuttle always_visible no_agro start_dead command_slot shelf phoenix species names_start names_end deployments"
)


def actions(owner, event, node):
    children = [node] if "act" in node.attrib else list(node)
    for command in children:
        if command.tag == "s1":  # disabled command in the land data
            continue
        coordinate = command.get("act") == "gotoland" and command.get("n") == "1"
        yield (owner, event, command.attrib["act"], command.get("targ", ""),
               command.get("val", ""), command.get("opt1", "0") if not coordinate else 0,
               command.attrib["opt1"] if coordinate else "", command.attrib["opt2"] if coordinate else "",
               command.get("n", ""))


UNIT_XP_MULTIPLIER = 2  # World.unitXPMult, applied by Unit.getXmlParam.

# The five UnitAIRobot subclasses inherit mat=1. Other units opt in in
# their constructors, independently of mechanical status or resistances.
METAL_UNITS = {
    "UnitRobobrain", "UnitProtect", "UnitGutsy", "UnitEqd", "UnitSentinel",
    "UnitTurret", "UnitThunderTurret", "UnitMsp", "UnitDron", "UnitRoller",
    "UnitDestr", "UnitSpriteBot", "UnitVortex", "UnitTrap", "UnitTrigger", "UnitDamager",
}


def lock_params(spec, obj, land):
    # Interact: @set fixes the prototype's integer part. An explicit room
    # lock (including zero) also clears the prototype's chance of halving.
    override = "lock" in obj.attrib
    roll = "lock" in spec.attrib and not override and "set" not in obj.attrib
    base = float(obj.get("lock", 1 if spec.get("cl") == "UnitCaptive" else spec.get("lock", 0)))
    difficulty = land.get("dif", 0) if land is not None and roll else 0
    # The trial compiler disables this bonus for Location.prob interiors.
    boost = roll and land is not None and ("rnd" in land.attrib or "autolevel" in land.attrib)
    return (base if roll else int(base), obj.get("locktip", spec.get("locktip", 1)),
            spec.get("lockch", 1) if roll else 1, 0 if override else spec.get("low", 0),
            obj.get("locklevel", 0), difficulty, int(boost))


def trap_params(spec, obj, land, inactive):
    # Interact applies @lock=0 before a room's explicit @mine. A fixed
    # strength does not prevent the prototype from choosing an alarm.
    base = int(obj.get("mine", 0 if obj.get("lock") == "0" else spec.get("mine", 0)))
    if inactive or not base:
        return 0, 0, "", 0, 0
    fixed = "mine" in obj.attrib or "set" in obj.attrib
    kind = obj.get("minetip", spec.get("minetip"))
    if kind not in (None, "3", "6"):
        raise ValueError(f"unsupported interaction trap type {kind}")
    if kind is None and "mine" in spec.attrib and spec.get("inter") != "3":
        alarm = 0.4
    else:
        alarm = int(kind == "6")
    return (base, int(fixed), "" if fixed else spec.get("minech", ""),
            land.get("dif", 0) if land is not None else 0, alarm)


def unit_params(data, unit, tag):
    # A child may supply an empty phis node or only override its mass.
    parent = unit.get("parent")
    values = unit_params(data, data.find(f"unit[@id='{parent}']"), tag) if parent else {}
    for row in unit.findall(tag):
        values.update(row.attrib)
    return values


def placements(data, room, land):
    for obj, spec, _, inactive in stage_loot.placements(data, room):
        if land is not None and "rnd" in land.attrib and stage_population.dynamic(spec, obj):
            continue
        if obj.get("id") == "mines":
            # Location.createUnit expands one authored marker into three
            # independent placements before rolling the individual variants.
            mine = data.find("obj[@id='mine']")
            for dx in (0, 2, 4):
                code = obj.attrib["code"] + (f"/{dx}" if dx else "")
                yield ET.Element("obj", id="mine", code=code, x=str(int(obj.get("x")) + dx),
                                 y=obj.attrib["y"]), mine, inactive
        else:
            yield obj, spec, inactive


def elite_names(root):
    # Res.namesArr draws without replacement. Localized rows keep the
    # same numeric index, including when the player switches languages.
    pools, labels = {}, {}
    for row in sorted(root.findall("names/name"), key=lambda x: x.attrib["id"]):
        first = len(labels)
        for entry in row.findall("r"):
            if not entry.text:
                raise ValueError(f"empty elite name in {row.get('id')}")
            labels["unit", f"elite_{len(labels)}"] = (entry.text, "")
        if len(labels) == first or row.attrib["id"] in pools:
            raise ValueError(f"invalid elite name pool {row.get('id')}")
        pools[row.attrib["id"]] = (first, len(labels))
    return pools, labels


def objects(data, room, land_xp, land=None, *, pools=None, object_names=()):
    dif = float(land.get("dif", 0)) if land is not None else 0
    for obj, spec, inactive in placements(data, room, land):
        key = obj.attrib["id"]
        # Interact clears locks and mines in both home layouts. The peaceful
        # layout also disables containers when the expedition is generated.
        unsecured = inactive or (land is not None and land.get("conf") in ("10", "11")
                                  and "nobase" not in obj.attrib)
        tip = spec.get("tip")
        wall = int(spec.get("wall", 0)) > 0
        physical = tip == "box" and not wall
        inter = int(obj.get("inter", spec.get("inter")) or 0)
        hp, xp = spec.get("hp", 100 if spec.get("cont") else 0), spec.get("xp", 0)
        width_px = height_px = 0
        label = spec.get("nazv", key)
        mass, mat, threshold = spec.get("massa", ""), spec.get("mat", "0"), spec.get("thre", 0)
        # Box.bindUnit creates a VirtualUnit. Its successful contact returns
        # metal for both the material sound and the impact particles.
        impact_type = ""
        if "actdam" in spec.attrib:
            impact_type = obj.get("tipdam", -1)
            mat = 1
        damage = damage_type = side = terrain_radius = effect_radius = effect_delay = 0
        variants = ()
        pulse_period = pulse_phase = 0
        device = skill = ""
        hero = captive = cage = 0
        names = ("", "")
        repair = obj.get("fun") == "generator"
        turret_variant, concealment, turret_sweep = "", 0, ""
        slime_mine = False
        opening = spec.get("open", "")
        die_sound = spec.get("die", "")
        if spec.get("cl") == "Mine":
            kind, inter = "mine", 1
            variant = int(obj.get("tr", 1))
            key = label = obj.get("cid") or ("hmine","mine","plamine","impmine","zebmine","balemine")[variant-1]
            if "cid" not in obj.attrib and "tr" not in obj.attrib and dif > 0:
                variants = ("hmine", "mine")
            visual = data.find(f"weapon[@id='{key}']")
            width_px, height_px = visual.get("sX"), visual.get("sY")
            effect = visual.find("char")
            physical, mass = True, effect.get("massafix", effect.get("massa", 2.5))
            damage, damage_type = effect.get("damexpl"), effect.get("tipdam")
            effect_radius, effect_delay = effect.attrib["expl"], effect.get("time", 15)
        elif tip == "trap":
            kind = "spikes"
            width_px = spec.get("sX", int(spec.attrib["size"]) * 40)
            height_px = spec.get("sY", int(spec.attrib["wid"]) * 40)
            damage, damage_type, side = spec.attrib["damage"], spec.attrib["tipdam"], spec.attrib["att"]
        elif tip == "unit":
            if spec.get("cl") in METAL_UNITS:
                mat = 1
            snare = spec.get("cl") == "UnitTrap"
            kind = "snare" if snare else "creature"
            unit_id = "mtrap" if snare else obj.get("cid", key)
            if spec.get("cl") in ("UnitRaider", "UnitSlaver", "UnitRanger", "UnitMerc", "UnitAlicorn", "UnitZebra", "UnitEncl") and "cid" not in obj.attrib:
                if "tr" in obj.attrib:
                    unit_id = key + obj.attrib["tr"]
                else:
                    count = {"raider": 9 if dif >= 5 else 5 if dif >= 2 else 2,
                             "slaver": 6 if dif >= 18 else 5 if dif >= 15 else 4,
                             "ranger": 3, "merc": 5, "alicorn": 3, "encl": 4,
                             "zebra": 4 if dif >= 15 else 2}[key]
                    variants = tuple(f"{key}{i}" for i in range(1, count + 1))
                    unit_id = variants[0]
            elif spec.get("cl") == "UnitHellhound" and "cid" not in obj.attrib:
                unit_id = "hellhound" + obj.get("tr", "1")
            elif spec.get("cl") in ("UnitProtect", "UnitGutsy") and "cid" not in obj.attrib:
                if int(obj.get("tr", 0)) > 0:
                    unit_id = key + obj.attrib["tr"]
            elif spec.get("cl") == "UnitRobobrain":
                # The map marker is "robot". The constructor sets the unit
                # identity before reading its physics and encounter properties.
                unit_id = "robobrain"
            elif spec.get("cl") == "UnitBossDron":
                unit_id = "bossdron"
            elif spec.get("cl") == "UnitDestr":
                unit_id = "destr" + obj.get("tr", spec.attrib["cid"])
            elif spec.get("cl") == "UnitDron" and "cid" not in obj.attrib:
                # UnitDron defaults to the two ordinary models. The third
                # model is a weighted spawn for Location.tipEnemy == 9.
                if "tr" in obj.attrib:
                    unit_id = "dron" + obj.attrib["tr"]
                else:
                    variants = ("dron1", "dron2")
                    unit_id = variants[0]
            elif spec.get("cl") == "UnitBossUltra":
                unit_id = "bossultra"
            elif spec.get("cl") == "UnitCaptive":
                kind, inter = "captive", 1
                captive, cage = int(obj.get("tr", 0)), int(obj.get("sr", 0))
                opening = "metal_door_open"
            elif spec.get("cl") == "UnitNPC":
                kind, inter = "npc", 1
            elif spec.get("cl") == "UnitTransmitter":
                unit_id = "transmitter"
            elif spec.get("cl") == "UnitPonPon":
                kind, inter, unit_id = "npc", 0, "ponpon"
            elif spec.get("cl") == "UnitTrain":
                # UnitTrain.fix anchors only this placement. Both variants
                # use the same physical definition and localized unit name.
                kind, physical, inter = "training", "fix" not in obj.attrib, 0
            elif spec.get("cl") in ("UnitDamager", "UnitTrigger"):
                unit_id = spec.attrib["cid"]
                kind = "fixture"
            elif spec.get("cl") == "UnitTurret":
                # UnitTurret.tr selects equipment, cid selects the actual body.
                bodies = {"land": 1, "wall": 2, "arm": 3, "combat": 4, "boss": 5}
                unit_id = f"turret{bodies.get(spec.get('cid'), 0)}"
                turret_variant = obj.get("tr", "")
                concealment = obj.get("hidden", {"hidden": 1, "hidden2": 2}.get(spec.get("cid"), 0))
                if spec.get("cid") in ("wall", "boss"):
                    turret_sweep = obj.get("vis", "")
                kind = "fixture"
            elif "cid" not in obj.attrib and key in ("scorp","ant","fish","zombie","slime"):
                # Location.randomCid chooses at entry. Fixed map placements
                # retain their code, position and trigger across a reroll.
                biome = int(land.get("biom", 0)) if land is not None else 0
                if key == "slime":
                    variant = int(obj.get("tr", 2 if biome == 5 else 0))
                    slime_mine = variant >= 10
                    if slime_mine:
                        variant -= 10
                    unit_id = stage_population.SLIMES[variant] if variant in (1, 2) else "slime"
                else:
                    low, high = {"scorp": (1, 2 if dif >= 5 else 1), "fish": (3, 3) if biome == 5 else (1, 2),
                                 "ant": (1, 3 if biome >= 1 and dif >= 6 else 2 if dif >= 3 else 1),
                                 "zombie": (5, 9 if dif >= 20 else 8) if biome == 5 else (0, 6 if biome >= 1 and dif >= 8 else 4 if dif >= 5 else 3 if dif >= 2 else 0)}[key]
                    if "tr" in obj.attrib:
                        low = high = int(obj.get("tr"))
                    variants = tuple(f"{key}{i}" for i in range(low,high+1)
                                     if f"{key}{i}" in stage_population.CREATURES)
                    unit_id = variants[0]
            elif key == "bloodwing" and "cid" not in obj.attrib:
                if int(obj.get("tr", 2 if land is not None and land.get("biom") == "5" else 1)) == 2:
                    unit_id = "bloodwing2"
            elif spec.get("cl") == "UnitBloat" and "cid" not in obj.attrib:
                # UnitBloat honors a fixed form. Location.randomCid rolls once
                # per resident, including fixed story maps at higher difficulty.
                if "tr" in obj.attrib:
                    unit_id = f"bloat{max(0, int(obj.attrib['tr']))}"
                else:
                    canter = land is not None and land.get("biom") == "5"
                    low, high = (4, 6) if canter else (0, 4 if dif >= 10 else 3 if dif >= 4 else 2 if dif >= 2 else 0)
                    unit_id = f"bloat{low}"
                    if high != low:
                        variants = tuple(f"bloat{i}" for i in range(low, high + 1))
            unit = data.find(f"unit[@id='{unit_id}']")
            if unit is None:
                raise ValueError(f"unresolved unit {unit_id} on {obj.get('code')}")
            if kind == "npc":
                if spec.get("cl") == "UnitPonPon":
                    # The variant suffix selects artwork, never a translation.
                    label = obj.get("name", key)
                    key = f"{key}/{obj.get('tr', 1)}"
                else:
                    key = obj.get("npc") or spec.get("cid")
                    label = obj.get("name", key) if "npc" in obj.attrib else key
                    if key == "vendor_random":
                        label = "vendor"
            elif kind == "training":
                key = "training_armor" if obj.get("tr") == "1" else unit_id
                label = unit_id
            elif not snare:
                key = label = unit_id
            if kind == "creature":
                label = obj.get("name", label)
                if spec.get("cl") == "UnitBossRaider" and obj.get("tr", "1") == "1" and "cid" not in obj.attrib:
                    key = "bossraider1"
                if spec.get("cl") == "UnitBossEncl":
                    key = "bossencl" + obj.get("tr", "1")
                    if key not in stage_population.COMMANDERS:
                        raise ValueError(f"unknown commander placement {obj.attrib}")
            phis = unit_params(data, unit, "phis")
            width_px, height_px = phis["sX"], phis["sY"]
            if spec.get("cl") == "UnitThunderHead":
                # UnitThunderHead.run narrows the hit area inside the artwork.
                width_px, height_px = 4110, 1740
                mat = 10
            combat = unit_params(data, unit, "comb")
            # Unit applies hpmult first and the legacy multhp override last.
            hp = float(combat["hp"]) * float(obj.get("multhp", obj.get("hpmult", 1)))
            if spec.get("cl") == "UnitTurret":
                # The hinge splits the loose mass at spawn. The controller
                # uses massafix separately while the mount is still attached.
                mass = phis["massa"]
                threshold = combat.get("armor", 0)
            if kind == "training":
                mass = phis["massa"]
                if obj.get("tr") == "1":
                    mat, threshold = 1, 20
                else:
                    threshold = combat.get("skin", 0)
            if kind == "fixture" and unit.find("un[@tip='3']") is not None:
                # UnitDamager's scripted terrain event is independent of contact traps.
                terrain_radius, damage, die_sound = 5, 1000, "expl1"
                device, skill, inter = "charge", unit.find("un").attrib["skill"], 1
            if kind == "fixture" and spec.get("cl") in ("UnitTrigger", "UnitDamager") and not terrain_radius:
                settings = unit.find("un")
                if spec.get("cl") == "UnitTrigger":
                    # UnitTrigger treats an explicit empty res as a control
                    # beam. An omitted res still inherits the robot alarm.
                    response = obj.get("res", settings.attrib["res"])
                    device = {"noise": "noise", "damgren": "link", "hturret2": "beam",
                              "damshot": "plate", "": "controlbeam"}[response]
                else:
                    device = {"1": "pulse", "2": "burst"}[settings.attrib["tip"]]
                skill = settings.attrib["skill"]
                inter = 1
                if (snd := unit.find("snd")) is not None:
                    opening = snd.get("act", "")
            if snare:
                label, physical, inter = unit_id, True, 1
                mass, threshold = phis.get("massa"), combat.get("skin")
                damage, damage_type = combat.get("damage"), combat.get("tipdam")
            xp = int(unit.get("xp", 0)) * UNIT_XP_MULTIPLIER
            if spec.get("cl") == "UnitSlime":
                mat = 12
                if slime_mine:
                    hp *= 0.01
            bank = unit_params(data, unit, "param").get("hero")
            if bank and kind == "creature":
                hero = int(obj.get("hero", 0))
                if pools is not None:
                    female = unit_params(data, unit, "vis").get("sex") == "w"
                    if female and (bank + "_f") in pools:
                        bank += "_f"
                    names = pools[bank]
        elif tip == "enspawn":
            kind = "enemy_spawn"
        elif tip == "spawnpoint":
            kind = "spawn"
        elif tip == "bonus" and key == "xp":
            kind, xp = "bonus", land_xp
        elif tip in ("area", "checkpoint"):
            kind = tip
            if tip == "checkpoint":
                xp = land_xp * 3  # CheckPoint.activate, first activation only.
                # CheckPoint.hide clears the name and manual action. Its
                # contact area still records the player's arrival.
                inter = int("hide" not in obj.attrib)
                if not inter:
                    label = ""
        elif spec.get("door"):
            kind = "door"
        elif repair:
            kind, inter = "button", 1
        elif "moln" in obj.attrib or "moln" in spec.attrib:
            # Box.step pulses independently of the panel's conductive surfaces.
            kind = "fixture"
            damage, damage_type = obj.get("moln", spec.get("moln")), 9
            pulse_period = obj.get("period", spec.get("period", 60))
            pulse_phase = obj.get("phase", 0)
        elif spec.get("knop") or spec.get("allact") == "alarm":
            kind = "button"
        elif spec.get("allact") in ("stove", "work", "lab"):
            kind = "station"
        elif inter == 8 and "scr" in obj.attrib:
            kind = "terminal"
        elif inter == 8:
            kind = "passage" if obj.get("allact",spec.get("allact")) == "comein" else "trial"
            if kind == "trial":
                label = obj.get("prob", "bossroom")
            elif obj.get("name") == "bossroom":
                label = "bossroom"
        elif spec.get("allact") == "exit":
            kind = "next_stage"
        elif spec.get("allact") == "probreturn":
            kind, label = "backtrack", "exit"
        elif spec.get("allact") == "map":
            kind = "map"
        elif inter in (2, 12):
            kind = "terminal"
        elif inactive:
            # Keep the authored physics and cover even without Interact.
            kind, inter, hp, xp = "fixture", 0, 0, 0
        elif spec.get("cont"):
            kind = "container"
        elif physical:
            kind = "movable"
        elif tip == "box" and obj.find("move") is not None:
            kind = "platform"
        elif tip == "box" and not inter and wall:
            kind = "fixture"
        else:
            raise ValueError(f"unsupported object {key}, type {tip}")
        target = "|".join(s.attrib["targ"] for s in obj.findall("scr/s[@act='swap']"))
        link = "toggle" if target else ""
        opens = obj.find("scr[@eve='open']")
        if opens is not None and repair:
            # One use only. The opening action enables the return sensor,
            # separate from the timed power transition in the story program.
            if opens.get("act") != "on" or not opens.get("targ"):
                raise ValueError("invalid repair action")
            opens = None
        if opens is not None:
            if kind != "button" or target or not len(opens) or any(s.get("act") != "open" for s in opens):
                raise ValueError(f"unsupported switch action in {room.get('name')}")
            link = "open"
            target = "|".join(s.attrib["targ"] for s in opens)
        # UnitAlicorn.poleId names the doors the caster sustains. It is
        # independent of the caster's own @allid activation group.
        if "pole" in obj.attrib:
            if target or kind != "creature" or spec.get("cl") != "UnitAlicorn":
                raise ValueError(f"invalid barrier owner in {room.get('name')}")
            link = "barrier"
            target = "|".join(item.attrib["code"] for item in room.findall("obj[@allid]")
                              if item.get("allid") == obj.attrib["pole"])
            if not target:
                raise ValueError(f"missing barrier group in {room.get('name')}")
        if obj.get("allact") == "move3":
            link = "call"
            target = "|".join(item.attrib["code"] for item in room.findall("obj[@allid]")
                              if item.get("allid") == obj.attrib["allid"] and item.find("move") is not None)
            if not target:
                raise ValueError(f"platform call without a platform in {room.get('name')}")
        props = {**spec.attrib, **obj.attrib}
        if kind == "door" and "indestruct" in obj.attrib:
            # Box.init applies the same override to windows and puzzle gates.
            hp = threshold = 10000
        if repair:
            props.update(time=45, allact="restore_power")
        if inter == 12:
            props["allact"] = "see"
            # Inspecting a prop uses Box's object name. A trial marker
            # instead takes its title from the map, even with the same verb.
            trial = obj.get("prob")
            if not trial and land is not None and land.find(f"prob[@id='{key}']") is not None:
                trial = key
            label = f"map/{trial}" if trial else f"obj/{obj.get('name', label)}"
        if device:
            props["time"] = 30
        if kind == "npc" and "npc" not in obj.attrib and key in ("vendor", "doctor"):
            # NPC(null, null, id, ndif) creates a travelling shop, not a camp actor.
            props["allact"] = "doc" if key == "doctor" else "vr"
        # Box builds Interact even for inter="0" (a remote-controlled
        # platform), but a plain window has no interaction label at all.
        has_interact = "inter" in props or "scr" in obj.attrib or obj.find("scr") is not None
        if kind == "fixture" and tip == "box" and not device and label not in object_names:
            # Invisible emitters, support volumes and other unnamed scenery.
            label = ""
        if kind == "door" and not has_interact:
            label = ""
        # Box.addVisual puts the shadow on layer zero separately. The
        # prototype may bring its sprite forward while keeping it fixed.
        layer, priority = 1, 0
        if tip in ("box", "door"):
            layer = int(spec.get("sloy", int(not wall)))
            priority = 1 + int(has_interact)
            if "pokr" in obj.attrib:
                layer, priority = 1, 3
        span = obj.get("w", spec.get("size", "1"))
        motion = obj.find("move")
        path = {} if motion is None else motion.attrib
        alarm = dialogue = ""
        if kind == "creature":
            # Unit.putLoc reads named scripts after the inline handlers.
            alarm = obj.get("alarm", "")
            dialogue = obj.get("scr", "")
            if not alarm and obj.find("scr[@eve='alarm']") is not None:
                alarm = obj.attrib["code"] + "/alarm"
            if not dialogue and any(scr.get("eve", "die") == "die"
                                    and scr.find("s[@act='dialog']") is not None
                                    for scr in obj.findall("scr")):
                dialogue = obj.attrib["code"] + "/die"
        main = tip == "checkpoint" and "main" in obj.attrib
        spawn = room.find("options").attrib if kind == "enemy_spawn" else {}
        behavior = obj.get("ai", "")
        if slime_mine:
            behavior = "slmine"
        elif spec.get("cl") == "UnitZombie" and land is not None and not behavior:
            # The constructor rolls unspecified diggers once. An explicit zero
            # prevents burial, even if the floor would otherwise support it.
            behavior = {"0": "", "1": "dig", "2": "listen", "3": "wait_up"}.get(obj.get("dig"), "ambush")
        elif kind == "creature" and not behavior and unit.find("un[@stay]") is not None:
            behavior = "stay"
        yield (obj.attrib["code"], label if kind == "snare" else key, kind, obj.attrib["x"], obj.attrib["y"],
               span, "1" if main else obj.get("open", "0"), spec.get("plav", "1"), obj.get("uid", ""),
               target, link, obj.get("mess", ""), label,
               opening, spec.get("close", ""), spec.get("fall", ""), mass,
               props.get("time", "0"), mat, obj.get("h", spec.get("size", "1")), width_px, height_px,
               int(physical), layer, priority,
               int(inter > 0 and not (kind == "npc" and "invis" in obj.attrib)),
               int(obj.get("off") != "1" and obj.get("invis") != "1" and "dis" not in obj.attrib),
               obj.get("sign", 0), obj.get("down", 0),
               inline_name(land.get("file", "") if land is not None else "", room, obj) if inline_dialog(obj) else interaction_script(obj), hp, threshold, die_sound, xp,
               *((0, 0, 1, 0, 0, 0, 0) if unsecured else lock_params(spec, obj, land)), props.get("lockhp", 10),
               props.get("lockatt", 10 if int(props.get("locktip",1)) == 4 else -100), int("nobase" in obj.attrib), props.get("noblock", 0), int("noruna" in props), props.get("hack", 0),
               props.get("allact", ""), props.get("cons", ""), props.get("key",""), int(props.get("once",0)), props.get("allid",""),
               props.get("grav",""), float(obj.get("dens", 1)) if tip == "area" else 0,
               props.get("autoclose",0), "|".join(variants) if len(variants)>1 else "",
               spec.get("massaMult", 1), spec.get("montdam", 5),
               int(tip in ("box", "door") and "light" in obj.attrib), spec.get("opac", 1),
               int(kind == "door" and spec.get("phis") == "2"),
               int(obj.get("trig") == "1"), obj.get("trig", "") if tip == "unit" else "",
               int(main or (tip == "checkpoint" and "tele" in obj.attrib)), int(main), damage, damage_type, side,
               pulse_period, pulse_phase, spec.get("lurk", 0), impact_type, terrain_radius, props.get("rad", 0), props.get("radrad", 250), props.get("radtip", 0),
               obj.get("turn", 0), obj.get("fly", 0), obj.get("observ", 0),
               behavior, alarm, dialogue, obj.get("trigger", "") if tip == "unit" else "",
               turret_variant, concealment, turret_sweep,
               path.get("dx", 0), path.get("dy", 0), path.get("tmove", 0), path.get("tstay", 0),
               *trap_params(spec, obj, land, unsecured),
               hero, int("nodrop" in obj.attrib or spec.get("cl") == "UnitRanger" or
                         spec.get("cl") == "UnitEncl" and unit.find("un[@enclweap]") is not None),
               int("unres" in obj.attrib),
               captive, cage, obj.get("qid", ""), dif, device, skill,
               spawn.get("spawn", "enl2" if kind == "enemy_spawn" else ""),
               spawn.get("kolspawn", 0), spawn.get("tilespawn", 0), spawn.get("entip", 0), effect_radius, effect_delay,
               unit.attrib["fraction"] if device else obj.get("fraction", 0), obj.get("port", ""),
               obj.get("tip", "") if tip == "area" else "en" if spec.get("cl") == "UnitBossNecr" else "",
               int("norad" in obj.attrib),
               obj.get("vis", "") if tip == "area" else "", obj.get("emit", "") if tip == "area" else "",
               stage_loot.surface_pickup(land, obj, spec), int(obj.find("scr[@eve='touch']") is not None),
               int("explcrack" in spec.attrib), spec.get("electro",0),int("on" in path),
               int(spec.get("cl") == "UnitZebra" and "red" in obj.attrib),
               int("noagro" in obj.attrib), int(kind == "creature" and "die" in obj.attrib),
               obj.get("tr", "1") if spec.get("cl") == "UnitBossEncl" else "",
            ("always" if "shelf" in spec.attrib else "width")
            if tip in ("box", "door") and not int(spec.get("wall", 0)) else "",
            int(obj.get("ph") == "1"), stage_population.unit_id(key) if tip == "unit" else "", *names,
            int(obj.get("emit", 0)) if kind == "creature" else 0)


def _loot_records(data, room):
    """Explicit rewards are separate from the optional randomized pool."""
    for obj, _, pool, inactive in stage_loot.placements(data, room):
        if inactive or pool == "empty":
            continue
        if obj.get("id") == "damgren":
            # UnitDamager.setWeapon uses the same rounds for release, salvage
            # and detonation. A placement can override the default grenade.
            grenade = obj.get("tr", "0")
            if grenade == "0":
                grenade = "hgren"
            for _ in range(3):
                yield obj.attrib["code"], grenade, 1, False
        for item in obj.findall("item"):
            yield obj.attrib["code"], item.attrib["id"], int(item.get("kol", 1)), "imp" in item.attrib


def loot_records(data, room):
    for code, name, count, _ in _loot_records(data, room):
        yield code, name, count


class Loot(NamedTuple):
    code: str
    id: str
    count: int
    sound: str
    kind: str
    variant: int
    important: int

    @property
    def name(self):
        return self.id if not self.variant else f"{self.id}^{self.variant}"


def loot_table(data, room):
    """Item.itemTip resolves overlapping IDs in order, before choosing a sound."""
    definitions = {}
    for kind in ("item", "weapon", "armor"):
        for node in data.findall(kind):
            definitions.setdefault(node.attrib["id"], node)
    for code, name, count, important in _loot_records(data, room):
        key, sep, variant = name.partition("^")
        if key not in definitions or (sep and not re.fullmatch("[1-9]", variant)):
            raise ValueError(f"invalid loot ID {name!r} on {code}")
        node = definitions[key]
        yield Loot(code, key, count, stage_loot.sound(node), node.tag, int(variant or 0), int(important))


def loot_names(data, source):
    """Resolve shared names for items that can be discarded from the inventory."""
    entries = dict(stage_pip.strings(source))
    lessons = {node.attrib["mess"] for node in data if node.get("mess")}
    if missing := {(kind, key) for kind in ("lesson", "lesson_title") for key in lessons} - entries.keys():
        raise ValueError(f"missing pickup lesson text {missing}")
    stage_progress.descriptions(data, source, entries)
    stage_consumables.descriptions(data, source, entries)
    return entries


def finish_item_text(data, entries):
    """Resolve values and derived names after localization, keeping action bindings live."""
    variables = {(p.tag, p.attrib["id"]): p.find("textvar")
                 for p in data if p.tag in ("perk", "eff") and p.get("id")}
    for node in data.findall("item"):
        key = node.attrib["id"]
        detail = "info_item", key
        if detail in entries:
            body, binding = entries[detail]
            if "#" in body:
                params = node.find("textvar")
                if params is None:
                    params = variables.get(("perk", node.get("perk")))
                if params is None:
                    params = variables.get(("eff", node.get("effect")))
                values = params.attrib if params is not None else {}

                entries[detail] = (stage_progress.highlight_values(body, values), binding)
        if node.get("tip") == "e":
            entries["item", key] = entries["weapon", key]
        elif node.get("base") and node.get("mod"):
            base = entries["item", node.attrib["base"]][0]
            modifier = entries["pip", "am_" + node.attrib["mod"]][0]
            entries["item", key] = (f"{base} ({modifier})", "")
        elif node.get("tip") == "scheme" and ("item", key) not in entries:
            title = entries.get((node.get("cat", "item"), key.removeprefix("s_")))
            if title:
                prefix = "scheme1" if node.get("work") == "work" else "recipe"
                entries["item", key] = (f'{entries["pip", prefix][0]} «{title[0]}»', "")


EVENT_FIELDS = "owner event action target value down entry_x entry_y number"


def clubs(data):
    return data.findall("weapon[@tip='1']")


def swings(data):
    for node in clubs(data):
        motion = {"0": "arc", "1": "thrust", "2": "continuous"}[node.get("mtip", "0")]
        for index, _ in enumerate(node.findall("char")):
            stats, phis, audio, effect, vis = (stage_pip.variants(node, tag, index)
                                               for tag in ("char", "phis", "snd", "dop", "vis"))
            repeat = stats.get("auto", "1" if int(stats["rapid"]) <= 6 else "0") != "0"
            charge = "pow" in stats
            combo = "combo" in stats or not (repeat or charge)
            cut = effect if effect.get("effect") == "cut" else {}
            yield (node.attrib["id"], stats["rapid"], stats["damage"], stats.get("destroy", 0),
                   stats.get("knock", 0), str(repeat).lower(), phis["long"],
                   phis.get("minlong", phis["long"]), audio.get("shoot", ""), audio.get("hit", ""),
                   vis.get("tipdec", 0), vis.get("flare", ""), str(node.get("crack") == "1").lower(),
                   stats.get("tipdam", 0), str(combo).lower(), str(charge).lower(),
                   cut.get("damage", 0), cut.get("ch", 1 if cut else 0),
                   motion, stats.get("pier", 0), stats.get("crit", 1), stats.get("critdam", 0),
                   audio.get("prep", ""),
                   *stage_pip.affliction(data, effect))


def toss_items(data):
    # Enemy-only entries do not own a player inventory stack.
    stacks = {item.get("id") for item in data.findall("item") if item.get("tip") == "e"}
    return (node for node in data.findall("weapon[@tip='4']") if node.get("id") in stacks)


def toss_rows(data):
    for node in toss_items(data):
        effect, motion = node.find("char"), node.find("phis")
        sound = node.find("snd")
        mode = {"0": "contact" if motion.get("bumc") == "1" else "free",
                "1": "remote" if effect.get("radio") == "1" else "proximity",
                "2": "sticky"}[node.get("throwtip", "0")]
        yield (node.attrib["id"], node.find("vis").get("tipdec", 0),
               effect.attrib["rapid"], effect.attrib["time"],
               motion.attrib["speed"], motion.get("deviation", 0), effect.attrib["tipdam"],
               effect.attrib["expl"], effect.attrib["damexpl"], effect.attrib["destroy"],
               effect.get("knock", 0), sound.get("shoot", ""), sound.get("fall", ""),
               mode, effect.get("sens", 0), sound.get("sens", ""),
               {"1": "blast", "2": "cloud", "3": "spill"}[effect.get("expltip", "1")],
               effect.get("explkol", 1), str(node.find("vis").get("visexpl") == "sparkle").lower(),
               effect.get("crit", 1), *stage_pip.affliction(data, stage_pip.variants(node, "dop", 0)))


def sats(data):
    """Weapon.getXmlParam shares sats[0] across variants, unlike char and phis."""
    for node in chain(clubs(data), stage_pip.direct_weapons(data), toss_items(data)):
        mode = node.find("sats")
        mode = mode.attrib if mode is not None else {}
        if "no" in mode:
            continue
        stats, movement = node.findall("char"), node.findall("phis")
        for index, row in enumerate(stats):
            values = stats[0].attrib | row.attrib
            motion = movement[0].attrib | (movement[index].attrib if index < len(movement) else {})
            extra = stage_pip.variants(node, "dop", index)
            # The original multiplies prec and antiprec by one tile in pixels.
            yield (node.attrib["id"], mode.get("cons", 10), mode.get("que", 1),
                   values.get("prec", 0), values.get("antiprec", 0), motion.get("deviation", 0),
                   extra.get("vision", 1),
                   str(node.get("tip") == "1").lower(), str("noperc" in mode or node.get("tip") == "4").lower())


def combat_targets(data, species, mechanisms):
    for key in sorted(species):
        source = stage_population.unit_id(key)
        unit = data.find(f"unit[@id='{source}']")
        params = unit_params(data, unit, "param")
        if int(params.get("sats", 1)) > 0:
            traits = ("pony", "zombie", "robot", "insect", "monster", "alicorn")
            damage = ["dam" + name.capitalize() for name in traits
                      if int(params.get(name, 0)) > 0]
            # Snare, tripwire and mounted weapon targets have no AI profile.
            # Unit.getXmlParam defaults EMP to zero and other types to one.
            defense = ("",) * 4
            if key in mechanisms:
                resistance = unit_params(data, unit, "vulner")
                defense = tuple(resistance.get(k, int(k != "emp"))
                                for k in ("fire", "cryo", "spark", "emp"))
            yield key, unit_params(data, unit, "comb").get("dexter", 1), ",".join(damage), *defense


def trial_nodes(land):
    """Land.buildProb reads the whole random area's trial pool in source order.

    The base also lists <prob> entries for its separate boss challenges.
    They do not belong in the random floor draw.
    """
    return land.findall("prob") if "rnd" in land.attrib else []


def trial_goals(trial, room):
    """Probation.checkAllCon tests every member of a named group."""
    conditions = trial.findall("con")
    if not conditions:
        raise ValueError(f"unsupported trial rules in {room.get('name')}")
    if len(conditions) == 1 and conditions[0].attrib == {"tip": "wave"}:
        yield "wave"
        return
    for condition in conditions:
        unit = condition.get("tip") == "unit"
        if not unit and condition.get("tip", "box") != "box":
            raise ValueError(f"unsupported trial condition {condition.attrib}")
        keys = ("uid", "qid") if unit else ("uid",)
        matches = [o for o in room.findall("obj")
                   if any(condition.get(k) and o.get(k) == condition.get(k) for k in keys)]
        if not matches:
            raise ValueError(f"missing trial objective {condition.attrib} in {room.get('name')}")
        for obj in matches:
            yield ("unit" if unit else "box") + ":" + obj.attrib["code"]


def trial_actions(trial):
    """An empty owner identifies a room event, independent of any single prop."""
    if trial is not None:
        for script in trial.findall("scr"):
            if script.get("eve") == "close":
                # The timed completion sequence runs once, after unlocking.
                yield ("", "close", "script", "", trial_completion(trial), 0, "", "", "")
                continue
            # TrialActions validates the command, arguments and every link
            # against compiled objects. Keep nested and direct forms alike.
            yield from actions("", script.attrib["eve"], script)


def object_actions(room, units):
    """Keep the room events separate from the sequential dialogue runner."""
    for obj in room.findall("obj"):
        if inline_dialog(obj):
            continue
        owner = obj.attrib["code"]
        for script in obj.findall("scr"):
            event = script.get("eve", "die" if owner in units else "act")
            if event == "alarm" or event == "open" and obj.get("fun") != "generator":
                continue
            if owner in units and script.find("s[@act='dialog']") is not None:
                continue
            for row in actions(owner, event, script):
                if row[2] != "swap":
                    yield row


ALTERNATE_EXIT_FROM = {"0": 2, "1": 1, "2": None, "3": 1, "4": None, "5": 1, "6": 1, "7": None, "10": None, "11": None}


def selection(game, read, maps):
    """Keep each map's authored coordinates independent, including duplicate room names."""
    for index, (key, *names) in enumerate(maps):
        # A file may be shared by multiple expeditions (base and bunker).
        # Allow an explicit land identifier when the file alone is ambiguous.
        land, = game.findall(f"land[@id='{key}']") or game.findall(f"land[@file='{key}']")
        filename = land.attrib["file"]
        world = playable_rooms(read(f"Rooms/{filename}.xml"))
        if names == ["all"]:
            names = [node.attrib["name"] for node in world.findall("room")]
        subrooms = []
        for name in names:
            room, = world.findall(f"room[@name='{name}']")
            if "rnd" not in land.attrib:
                # Location.createObj registers the actual door's destination.
                subrooms.extend(o.attrib["prob"] for o in room.findall("obj[@prob]") if o.get("prob"))
            # Procedural rooms get a frame before sockets are cut. The shared
            # exit and trial instances keep their authored boundary.
            if "rnd" in land.attrib:
                room.set("frame", land.find("options").get("border","A"))
                role = room.find("options").get("tip")
                if land.get("conf") == "3" and role in ("roof", "pass", "passroof"):
                    room.set("form", role)
                elif land.get("conf") == "5" and role in ("beg0", "surf"):
                    room.set("form", "surface")
                elif land.get("conf") == "4" and role == "beg0":
                    room.set("form", "approach")
            path = name if index == 0 else f"{land.attrib['id']}/{name}"
            yield land, room, path
        # Land.buildProb loads exits and trial interiors from the shared library.
        # The authored priority trial has a fixed door on the sewer route.
        if names and "rnd" in land.attrib and land.get("exit"):
            subrooms.append(land.attrib["exit"])
            if ALTERNATE_EXIT_FROM[land.get("conf", "0")] is not None:
                subrooms.append(land.attrib["exit"] + "1")
            subrooms.extend(p.attrib["id"] for p in trial_nodes(land))
        if subrooms:
            library = playable_rooms(read("Rooms/rooms_prob.xml"))
            for name in dict.fromkeys(subrooms):
                room, = library.findall(f"room[@name='{name}']")
                if "rnd" not in land.attrib:
                    room.set("fixed_trial", name)
                start = room.find("obj[@id='player']")
                if start is not None:
                    ET.SubElement(room, "obj", id="doorout", x=start.attrib["x"],
                                  y=start.attrib["y"], code="return", uid="begin")
                yield land, room, f"{land.attrib['id']}/{name}"


def flood_levels(land, room):
    # Land.buildRandomLand supplies a water line for the lower grid rows.
    if room.get("frame"):
        if land.get("conf") == "2":
            return (17, 0)
        if (land.get("conf") == "5" and room.get("form") != "surface"
                and room.find("options").get("tip") != "back"):
            return (21,)
    return ()


def art_variants(land, room):
    if right_wall(land, room):
        yield "right"
    if land.get("conf") == "10":
        yield "home"
    yield from map(str, flood_levels(land, room))


def stage_bullet_shields(data):
    write_table("bullet_shields.csv", "id chance",
                ((obj.attrib["id"], obj.attrib["shield"]) for obj in data.findall("obj[@shield]")))


def stage_weapons(data, game):
    write_table("swings.csv", "id rapid damage destroy knock repeat length inset sound hit_sound decal flare crack kind "
                "combo charge bleed bleed_chance motion penetration crit crit_damage prepare "
                "status chance seconds power", swings(data))
    write_table("toss.csv", "id decal rapid ticks speed deviation kind radius damage force knock sound fall "
                "motion sensor warning area pulses sparkle crit status chance seconds power",
                toss_rows(data))
    write_table("ranged.csv", stage_pip.RANGED, stage_pip.ranged(data, game))


def compile_room(files, region, names, other=()):
    data, game = tables(files["pfeUI.swf"])
    pools, _ = elite_names(ET.fromstring(files["text_en.xml"]))
    stage_progress.stage(data, write_table)
    guide = stage_bestiary.stage(data, unit_params, write_table)
    write_table("pip.csv", stage_pip.HEADER, stage_pip.entries(data))
    write_table("quick.csv", "id", ((it.attrib["id"],) for it in stage_pip.quick_items(data)))
    recipe_keys = stage_pip.stage_recipes(data, write_table)
    consumable_keys = stage_consumables.stage(data, write_table)
    write_table("armor.csv", stage_pip.ARMOR, stage_pip.armor(data))
    stage_bullet_shields(data)
    write_table("physiology.csv", stage_pip.PHYSIOLOGY, stage_pip.physiology(data))
    stage_weapons(data, game)
    write_table("spells.csv", stage_pip.SPELLS, stage_pip.spells(data))
    write_table("sats.csv", "id cost shots precision anti_precision deviation vision melee hide_chance", sats(data))
    selected = list(selection(game, files.__getitem__, [(region, *names), *other]))
    cutouts = {b.get("id") for b in data.findall("back[@er]")}
    stage_pip.stage_vendors(data, game, write_table, selected)
    lands = {land.attrib["id"]: land for land, _, _ in selected}
    # LandAct can route several missions through one set of room definitions.
    # Stage their own settings, without a second pass over the rooms or art.
    variants = {}
    for name, base in list(lands.items()):
        if "rnd" not in base.attrib:
            continue
        for option in game.findall(f"land[@file='{base.attrib['file']}'][@rnd]"):
            key = option.attrib["id"]
            if key not in lands:
                lands[key] = option
                variants[key] = name
    home = selected[0][0]
    write_table("expeditions.csv", "region width height start_x start_y exit alternate_exit_from difficulty conf biome horseshoe_xp source color music", (
        (region_id, land.attrib["mx"], land.attrib["my"], land.get("locx",0), land.get("locy",0),
         land.get("exit", ""), ALTERNATE_EXIT_FROM[land.get("conf", "0")], land.get("dif",0),
         land.attrib["conf"], land.attrib["biom"], land.find("options").get("xp", 100),
         variants.get(region_id), "yellow" if land.get("conf") == "10" else land.find("options").get("color", ""),
         land.find("options").get("music", "") if region_id in variants else "")
        for region_id,land in lands.items() if "rnd" in land.attrib))
    keys_route = {("gui","return"), ("gui","exit")}

    track = home.find("options").get("music", "")
    write_table("music.csv", "track", [(track,)])
    scripts = {obj.attrib["scr"] for _, room, _ in selected for obj in room.findall("obj[@scr]")}
    songs = {room.find("options").get("music", land.find("options").get("music", ""))
             for land, room, _ in selected}
    # A resident can request a temporary score only after acquiring the
    # player. Never replace the room's ambient track during compilation.
    combat = list(stage_population.combat_music(data))
    write_table("combat_music.csv", "id track priority", combat)
    write_table("fixed_music.csv", "region", ((key,) for key, land in lands.items()
                                               if "postmusic" in land.find("options").attrib))
    songs.update(track for _, track, _ in combat)
    songs.update(step.attrib["val"] for program in game.findall("scr") if program.get("id") in scripts
                 for step in program.findall("s[@act='music']"))
    speakers = {o.attrib["npc"] for _, room, _ in selected for o in room.findall("obj[@npc]")}
    songs.update(d.attrib["music"] for npc in game.findall("npc") if npc.get("id") in speakers
                 for d in npc.findall("dial[@music]"))
    songs.update(step.attrib["val"] for npc in game.findall("npc") if npc.get("id") in speakers
                 for step in npc.findall("dial/scr/s[@act='music']"))
    songs.update(step.attrib["val"] for _, room, _ in selected
                 for step in room.findall("obj/scr/s[@act='music']"))
    songs.add("mainmenu")
    tracks = sorted(songs - {""})
    for song in tracks:
        checked_source(f"Music/{song}.mp3")
    # encode_music reads these originals and pack_media stores the Opus output.
    write_table("tracks.csv", "track", ((key,) for key in tracks))
    unit = data.find("unit[@id='littlepip']")
    shape, move = unit.find("phis"), unit.find("move")
    for land_id, land in lands.items():
        events = []
        for scr in land.findall("scr[@eve='take']"):
            item = scr.attrib["item"]
            if script := take_script_name(land_id, scr):
                events.append((item, "take", "script", "", script, 0, "", "", ""))
            else:
                events.extend(actions(item, "take", scr))
        write_table(f"{land_id}/take.csv", EVENT_FIELDS, events)
    species = (*stage_population.SPECIES, *(n.get("id") for n in data.findall("unit")
                                            if n.get("id", "").startswith("turret")))
    drops = list(stage_loot.drop_rules(data, species))
    write_table("resident_loot.csv", "unit item chance condition max_stack group",
                ((*row[:-1], str(row[-1]).lower()) for row in drops))
    candidates = list(stage_loot.pool_entries(data, selected))
    for key, origin in variants.items():
        # The shared templates have the same pools but different level filters.
        shared = [(lands[key], room, name) for spec, room, name in selected if spec.get("id") == origin]
        candidates.extend(stage_loot.pool_entries(data, shared))
    candidates.extend(stage_loot.resident_items(data, drops))
    write_table("pool_entries.csv", " ".join(stage_loot.Candidate._fields), candidates)
    write_table("pool_settings.csv", "land difficulty biome", (
        (key, land.get("dif", 0), land.get("biom", 0)) for key, land in lands.items()))
    keys = {(row.kind, row.id) for row in candidates}
    object_names = {node.get("id") for node in ET.fromstring(files["text_en.xml"]).findall("obj") if node.findtext("n")}
    # Room generation and post-entry encounters use the same source prototypes.
    species = set(stage_population.CREATURES)
    mechanisms = set()
    encounters = stage_population.prototypes(data)
    has_residents = any(l.get("conf") == "10" for l in lands.values())
    if has_residents:
        keys.add(("unit", "stabpon"))
        for frame in range(1, 34):
            ET.SubElement(encounters, "obj", id="stabpon", code=f"stabpon/{frame}",
                          tr=str(frame), x="0", y="0")
    for marker in ("xp", "tcloud1", "pcloud1", "checkpoint", "player"):
        ET.SubElement(encounters, "obj", id=marker, code=marker, x="0", y="0")
    # Location.createCheck selects one of five security profiles. The
    # common checkpoint sprite animates vis.lock independently.
    for definition in data.findall("obj[@tip='checkpoint']"):
        marker = definition.attrib["id"]
        if marker != "checkpoint":
            ET.SubElement(encounters, "obj", id=marker, code=marker, x="0", y="0")
    # Land.buildProb resolves the trial by global ID. Fixed doors may
    # reference a wave challenge defined by another land.
    trial_defs = {t.attrib["id"]: t for t in game.findall("land/prob")}
    trials = [node for land in lands.values() for node in trial_nodes(land)]
    trials.extend(trial_defs[r.attrib["fixed_trial"]] for _, r, _ in selected
                  if "fixed_trial" in r.attrib)
    if trials:
        for door in ("doorprob", "doorboss"):
            ET.SubElement(encounters, "obj", id=door, code=door, x="0", y="0", time="20")
    # UnitBossAlicorn.emit creates these units directly. They have a full
    # unit entry but no editor placement, so add a marker to this pass only.
    encounter_data = copy(data)
    ET.SubElement(encounter_data, "obj", id="scythe", cl="UnitScythe", tip="unit")
    # UnitThunderHead constructs both kinds of children without editor objects.
    ET.SubElement(encounter_data, "obj", id="ttur", cl="UnitThunderTurret", tip="unit")
    ET.SubElement(encounter_data, "obj", id="dront", cl="UnitDron", tip="unit")
    write_table("encounters.csv", PROP_FIELDS, objects(encounter_data, encounters, 0, pools=pools))
    write_table("encounter_loot.csv", " ".join(Loot._fields), loot_table(encounter_data, encounters))
    keys.update((("info", "poison"), ("info", "cut")))
    # UnitRaider.setHero rolls only after the ordinary weapon was chosen.
    # Keep that conditional chance independent of the weapon table order.
    elite_rolls = {w.attrib["id"]: float(w.find("com").get("uniq", 0)) / 2
                   for w in data.findall("weapon") if w.find("com") is not None}

    def write_gear(path, columns, rows):
        write_table(path, columns + " elite_chance",
                    ((*row, elite_rolls.get(row[1], 0)) for row in rows))
        keys.update(("weapon", row[1]) for row in rows)

    gear_rows = list(stage_population.gear(data))
    gear_rows.extend((*row, 0) for row in stage_loot.damshot_gear(data, encounters))
    write_gear("encounter_gear.csv", "code id chance sound difficulty", gear_rows)
    keys.update((("unit", "mtrap"), ("weapon", "mine"), ("weapon", "hmine")))
    keys.update(("item", key) for key in
                ("bloatwing", "bloateye", "acidslime", "ghoulblood", "radslime", "skin_comp"))
    rooms = []
    fixtures = {"turret0", "turret1", "mine", "hmine", "plamine"}
    for obj in encounters.findall("obj"):
        if obj.get("id") == "mine":
            fixtures.add(obj.attrib["cid"])
            keys.add(("weapon", obj.attrib["cid"]))
        if obj.get("id") in ("trlaser", "trplate", "trcans", "trridge", "damgren", "damshot"):
            keys.add(("unit", obj.get("cid", obj.attrib["id"])))
    keys.update(keys_route)
    keys.update(("gui", key) for key in ("use","trade","therapy","repair","shutoff"))
    keys.update(("info", key) for key in ("unRepLock","unRepFail","unRepZhopa","robocellOff","term1Act"))
    keys.update((("info","unLockKey"),("gui","usekey"),("gui","required")))
    keys.update(("item", key) for key in
                ("fishfat","chitin_comp","meat","firegland","scrap","frag","metal_comp","battle_comp"))
    quests = stage_quests.stage(game, lands.values(), [room for _, room, _ in selected], write_table, keys)
    folders = set()
    for land, room, key in selected:
        # Windows trims trailing dots and spaces. Keep the exact logical
        # room key for the atlas, artwork and saved expeditions.
        name = key.rstrip(" .")
        if not name or name.endswith("/") or name.casefold() in folders:
            raise ValueError(f"invalid or duplicate scene folder for {key!r}")
        folders.add(name.casefold())
        variants = tuple(art_variants(land, room))
        for node in room.findall("obj/scr/s[@act='landlevel']"):
            keys.add(("map", node.attrib["val"]))
            keys.update(("pip", key) for key in ("recLevel", "isperslvl", "wrLevel"))
        for obj in room.findall("obj[@npc]"):
            npc = game.find(f"npc[@id='{obj.attrib['npc']}']")
            if npc is not None:
                obj.set("allact", npc.get("inter", ""))
                if npc.get("name") and not obj.get("name"):
                    obj.set("name", npc.attrib["name"])
        defaults = land.find("options").attrib
        x, y, z = room.get("x"), room.get("y"), int(room.get("z", 0))
        fixed_trial = room.get("fixed_trial")
        trial = None
        if "rnd" in land.attrib:
            stage_population.stage(data, room, name, write_table)
        if "rnd" in land.attrib or fixed_trial:
            options = room.find("options")
            role = options.get("tip", "")
            goals = prizes = ""
            active = 0
            # Room.lvl is an AS int. Some passes put "uniq" in @level,
            # which coerces to zero without setting the independent stock flag.
            level = options.get("level") or "0"
            level = int(level) if level.isdecimal() else 0
            trial = trial_defs[fixed_trial] if fixed_trial else land.find(f"prob[@id='{room.get('name')}']")
            if trial is not None:
                role = "priority" if "imp" in trial.attrib else "trial"
                goals = "|".join(trial_goals(trial, room))
                if goals == "wave":
                    stage_waves.stage(trial, room, name, write_table)
                prizes = "|".join(o.attrib["code"] for o in room.findall("obj[@prize]"))
                level = trial.get("level", 0)
                active = int("prize" in trial.attrib)
            stock = 1 if role == "uniq" or "uniq" in options.attrib else 2
            combat = int(trial is not None and trial.get("tip") == "2")
            sealed = int(trial is not None and "close" in trial.attrib)
            # Room.nornd applies to the ordinary pool only. Explicit roles
            # remain addressable by Land.buildRandomLand.
            random = (trial is None and "nornd" not in options.attrib and role not in
                      ("beg0", "back", "roof", "pass", "passroof", "roofpass", "vert", "surf"))
            write_table(f"{name}/template.csv", "role level stock back sockets goals prizes prize_active right_wall combat sealed random", [
                (role, level, stock, options.get("back",""), room.findtext("doors"), goals, prizes, active, int("right" in variants), combat, sealed, int(random))])
        start = not z and (x, y) == (land.get("locx"), land.get("locy"))
        opts = room.find("options").attrib
        shaft = "bezdna" in opts or (land.get("conf") == "3" and opts.get("tip") in ("pass", "passroof"))
        color = opts.get("color", "" if "rnd" in land.attrib else defaults.get("color", ""))
        rooms.append((x, y, z, room.attrib["name"], int(start), color,
                      opts.get("music", defaults.get("music", "")), int(shaft),
                      land.attrib["id"], land.attrib["file"], sky_for(land, room, cutouts), int(open_air(land, room)),
                      opts.get("colorfon", "") if color else "",
                      key, "|".join(variants), name, int("autolevel" in land.attrib)))
        restricted = "desoff" in defaults or "desoff" in opts
        write_table(f"{name}/scene.csv", "region room columns rows width height speed accel maxdy sky zoom tremor artillery train base levit_off port_off des_off pet_off map_off clear fade range water radiation water_radiation water_damage water_kind",
                    [(land.attrib["id"], key, len(room.find("a").text.split(".")), len(room.findall("a")),
                      shape.get("sX"), shape.get("sY"), move.get("speed"), move.get("accel"),
                      opts.get("maxdy", 20), int("sky" in opts), opts.get("zoom", 1), opts.get("trus", 0),
                      defaults.get("art", ""), int("train" in opts), int("base" in opts),
                      int("levitoff" in opts), int("portoff" in opts), int(restricted), int("petoff" in opts),
                      int(trial is not None or "nomap" in opts), int("noblack" in opts), int("retdark" in opts),
                      opts.get("vis", defaults.get("vis", 1)),
                      opts.get("wopac", defaults.get("wopac", 0)),
                      opts.get("rad", defaults.get("rad", 0)), opts.get("wrad", defaults.get("wrad", 1)),
                      opts.get("wdam", defaults.get("wdam", 0)), opts.get("wtipdam", defaults.get("wtipdam", 7)))])
        write_table(f"{name}/tiles.csv", TILE_FIELDS, decode_tiles(data, room, restricted))
        # Land.newLoc copies LandAct.xp (100 unless overridden) to loc.unXp.
        props = list(objects(data, room, int(defaults.get("xp", 100)), land, pools=pools, object_names=object_names))
        write_table(f"{name}/props.csv", PROP_FIELDS, props)
        units = {prop[0] for prop in props if prop[2] == "creature"}
        write_table(f"{name}/events.csv", EVENT_FIELDS, chain(
            object_actions(room, units), trial_actions(trial)))
        loot = list(loot_table(data, room))
        write_table(f"{name}/loot.csv", " ".join(Loot._fields), loot)
        gear = list(stage_loot.gear(data, land, room, units))
        write_gear(f"{name}/gear.csv", "code id chance sound", gear)
        write_table(f"{name}/pools.csv", "code pool", stage_loot.containers(data, room, land))
        for record in props:
            prop = dict(zip(PROP_FIELDS.split(), record, strict=True))
            if prop["kind"] in ("fixture", "training") and prop["width_px"] and (not prop["device"] or prop["terrain_radius"]):
                fixtures.add(prop["id"])
                if prop["id"].startswith("turret"):
                    species.add(prop["id"])
            # Bullet accuracy and SATS share dexterity data. SATS eligibility
            # still excludes these mechanisms at target selection.
            if prop["device"] or prop["kind"] == "snare":
                mechanisms.add(prop["id"])
                species.add(prop["id"])
            if prop["kind"] in ("creature", "snare"):
                species.add(prop["id"])
                keys.add(("unit", prop["label"]))
            if prop["kind"] == "training":
                species.add(prop["label"])
                keys.add(("unit", prop["label"]))
            elif prop["kind"] == "mine":
                keys.add(("weapon", prop["id"]))
                fixtures.add(prop["id"])
            elif prop["kind"] in ("snare", "captive", "npc") or prop["device"]:
                keys.add(("unit", prop["label"]))
            elif prop["kind"] == "trial":
                keys.add(("map", prop["label"]))
            elif prop["all_action"] == "see":
                section, title = prop["label"].split("/", 1)
                keys.add((section, title))
            elif prop["label"] and (prop["interactive"] or prop["body"] or prop["label"] in object_names):
                keys.add(("obj", prop["label"]))
        keys.update((row.kind, row.name) for row in loot)
        print(region, name, len(props), "objects", len(loot), "loot records")
    write_table("fixtures.csv", "id", ((key,) for key in sorted(fixtures)))
    write_table("region.csv", "x y z name start color music shaft region file sky outdoor sky_tint art_path art_variants folder autolevel", rooms)
    write_table("sats_targets.csv", "id dexter traits fire cryo spark emp",
                combat_targets(data, species, mechanisms))
    keys.add(("unit", "littlepip"))
    keys.update(("unit", key) for key in ("moon", "phoenix", "owl"))
    keys.add(("gui", "tame"))
    keys.update(("info", key) for key in ("petNot", "petNot3", "petDie", "petRes"))
    keys.update(("info", key) for key in ("noPetCall", "noPetFollow", "petCall", "petDie2", "petNot2", "petRecall"))
    keys.add(("info", "closeProb"))
    keys.update((("gui", "sec"), ("gui", "ready"), ("info", "onlySpell"), ("info", "onlyExpl")))
    keys.update(("gui", key) for key in ("dial", "fixup", "broken", "comein", "returnm", "returnb", "see"))
    keys.update(("gui", key) for key in ("signal", "mined", "remine", "actalarm",
                                        "soft", "hard", "veryhard", "unreal"))
    keys.update(("info", key) for key in ("signalZhopa", "signalFail", "signalOff", "alarmOff",
                                         "remineZhopa", "remineFail", "remine"))
    keys.update(("info", key) for key in ("unFixLock", "unFixZhopa", "unFixFail", "refill", "sneakBonus", "needCons", "usedCons"))
    keys.update(recipe_keys)
    keys.update(consumable_keys)
    keys.update(("info", key) for key in ("noMaterials", "created", "created2", "created3", "created4"))
    keys.update((("gui", "disarm"), ("gui", "rearm"), ("gui", "empty"),
                 ("info", "needSkill"), ("info", "itsEmpty"), ("eff", "repair"),
                 ("eff", "burning"), ("eff", "blindness"), ("eff", "contusion"), ("eff", "freezing")))
    keys.update(("unit", stage_population.unit_id(name)) for name in species)
    keys.update((("unit", "cage"), ("info", "trapActivate"), ("info", "trapDisarm")))
    # Pip-Buck labels come from stage_pip.strings. Save previews also use
    # map names, difficulty names and the original game-wide messages.
    keys.update((kind, key) for key in ("help_mess", "dial_on", "show_favs", "quake")
                for kind in ("pip", "info_pip"))
    keys.update(("map", key) for key in lands)
    keys.update(("gui", key) for key in ("help", "need_help", "restr_port", "restr_levit", "restr_des"))
    keys.add(("gui", "setkeyinfo"))
    keys.update(("gui", key) for key in ("dif0", "dif1", "dif2", "dif3", "dif4",
                "opt1", "opt2", "opt3", "opt4", "opt5", "opt6",
                "options", "about", "usedmusic", "inform", "inputname", "hardopt",
                "butvid", "vidfur", "vidhair", "vidhair1", "videye", "vidmagic", "version", "newgame", "contgame", "loadgame", "loading", "story",
                "select_slot", "loadwarn", "cancel", "chance", "undef0", "undef1", "undef2", "runa", "reboot", "stun", "kz", "abr",
                "take", "open", "close", "press", "use", "activate"))
    keys.update(("info", key) for key in ("SaveGame", "noSaveGame", "noLoadGame", "noAct", "noBase", "overMass", "itemDestr", "itemLose"))
    keys.update(("info", key) for key in ("skillPoint", "skillPoints", "perkPoint", "noSkillPoint",
                                          "skill", "skillUp", "noSkill", "noUseCombat", "perk", "noPerk"))
    keys.update(("gui", key) for key in ("miss", "stam", "magia", "magiaover", "h2o", "h2over", "lock", "termlock",
                                        "unlock", "termunlock", "block", "zhopa", "infosats", "drop", "hold", "tele", "heavy"))
    keys.update(("info", key) for key in ("noClose", "noVisible", "take", "noDrop2",
                "noChArmor", "noChArmor2", "brokenArmor", "trauma1", "trauma2", "trauma3",
                "blood1", "blood2", "blood3", "tmana2", "tmana3", "tmana4", "killHero",
                "noHeal", "useAntirad", "noMedic", "noSuitablePot", "weaponSkillLevel", "heal", "usedheal",
                "useRuna", "useReboot", "unLock", "unTermLock", "unLockFail", "unLockFailP", "unLockFailA",
                "unTermLockFail", "unTermLockFail1", "unTermLockFail2", "unLockZhopa", "unLockBlock",
                "term1Act", "term2Act", "electroOn", "electroOff", "checkPoint", "zoom0", "zoom1", "zoom2", "noPoss", "noAmmo", "imprAmmo", "brokenWeapon",
                "unloadWeapon", "misfire", "weaponJammed", "weaponCircuit", "disWeapon", "noOutLoc",
                "takeWeapon", "repairWeapon", "takeAmmo", "takeMed", "takeBook", "noSats", "noOd", "noMana",
                "noSpells", "disSpell", "overMana", "spellCuld"))
    # Priority rooms use the map title directly, without a trial briefing.
    briefings = sorted({node.attrib["id"] for node in trials if "imp" not in node.attrib})
    profiles = voice_profiles(data, game, selected)
    combat_banks = {n.attrib["replic"] for n in data.findall("unit/vis[@replic]")}
    combat_banks.difference_update({"vendor", "doctor", "ponpon", "captive"})
    if has_residents:
        profiles.update(voice_profiles(data, game, [(None, encounters, None)]))
    write_table("voices.csv", "code bank mode", ((key, *profile) for key, profile in profiles.items()))
    for lang in LANGUAGES:
        corrections = ROOT / "content" / "lang" / f"{lang}.csv"
        source = files[f"text_{lang}.xml"]
        root = ET.fromstring(source)
        # Keep the source's key labels together. The client decides which
        # actions can be edited and in what order they appear.
        labels = {("key", node.attrib["id"]) for node in root.findall("key")}
        trial_text = (
            ((kind, trial), (value, ""))
            for trial in briefings
            for kind, child in (("trial", "n"), ("trial_info", "info"), ("trial_help", "help"))
            if (value := root.findtext(f"map[@id='{trial}']/{child}")))
        # The ship uses the map name. UnitThunderTurret and UnitDron
        # explicitly suppress their own names during this fight.
        unit_text = {("unit", "thunderhead"): (root.findtext("map[@id='thunder']/n"), ""),
                   ("unit", "ttur"): ("", ""), ("unit", "dront"): ("", "")}
        # UnitBloat uses the king's localized name throughout all three
        # splits. Descendants do not get their own discovery records.
        for stage in range(7, 10):
            unit_text["unit", f"bloat{stage}"] = (root.findtext("unit[@id='bloat10']/n"), "")
        index, names = elite_names(root)
        if pools != index:
            raise ValueError(f"elite name banks differ for {lang}")
        unit_text.update(names)
        unit_text.update(stage_bestiary.descriptions(root, data, guide))
        rows = translations(source, keys | labels | guide, corrections,
                            chain(loot_names(data, source).items(), stage_quests.strings(quests, source),
                                  trial_text, title_strings(root), unit_text.items(), remarks(root, profiles, combat_banks)),
                            native=NATIVE_TEXT, items=data, complete=lang == "zh")
        # Res.repText chooses first, then applies the mature-language filter.
        write_table(f"{lang}_remarks.csv", "action text flagged",
                    ((key.rsplit("/", 1)[0], line, flagged)
                     for kind, key, line, flagged in rows if kind == "remark"))
        # The original jump key also controlled levitation. Preserve that
        # fallback in the input layer, without changing ordinary jump hints.
        rows = [(kind, key, text, binding.replace("keyJump", "keyHover")
                 if (kind, key) == ("info_eff", "selflevit") else binding)
                for kind, key, text, binding in rows if kind != "remark"]
        # Res.txt('f') and Res.txt('e', id, 2) both use the language's @st.
        styles = {(kind, n.get("id")): n.get("st", "")
                  for tag, kind in (("info", "info"), ("eff", "eff_start"))
                  for n in root.findall(tag)}
        for reason in WARNINGS:
            styles["info", reason] = styles["info", "noUseCombat"]
        write_table(f"{lang}.csv", "kind id text binding style",
                    ((*row, styles.get(row[:2], "")) for row in rows))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("region")
    parser.add_argument("name", nargs="+")
    parser.add_argument("--land", nargs="+", action="append", default=[])
    args = parser.parse_args()
    compile_room(read_checked(INPUT, MANIFEST), args.region, args.name, args.land)
