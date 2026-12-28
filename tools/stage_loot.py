"""Compile LootGen's shared, weighted choices for the selected lands."""
from typing import NamedTuple


# Each pool references only the groups and direct rewards it can request.
# Roll counts, conditional branches and perks are evaluated on opening.
COMMANDER_GEAR = ("lmg", "quick", "mlau")
DAMSHOT_GEAR = {"1": "lshot", "2": "hunt", "3": "assr", "4": "dartgun", "5": "flamer"}
INSTRUMENTS = ("weapon compa compw compe compm paint", "pin rep")
BOOKS = ("book scheme co", "lbook gem1 gem2 gem3")
SAFES = ("uniq med book compp scheme",
         "sphera stealth gem1 gem2 gem3 retr runa reboot bit potMP potHP potm2 potm3")
SOURCES = {
    "case": ("", "money"),
    "ammo": ("a", ""),
    "expl": ("e compe", ""),
    "bigexpl": ("e compe", ""),
    "cryo": ("", "pcryo gel"),
    "speclp": ("", "lp_item gem1 gem2 gem3"),
    "specalc": ("", "alc7 gem1 gem2 gem3"),
    "specweap": ("specweap uniq", ""),
    "robocell": ("compm", ""),
    "trash": ("stuff", "radcookie money"),
    "food": ("food stuff co", "radcookie herbs"),
    "fridge": ("food", "sparklecola sars radcola herbs"),
    "cup": ("compa stuff", "pin money kombu_comp antirad_comp antihim_comp"),
    "instr": INSTRUMENTS,
    "instr2": INSTRUMENTS,
    "wbattle": ("uniq weapon a", "stealth intel_comp"),
    "wbig": ("uniq weapon e a", "intel_comp"),
    "med": ("med him", "pin firstaid potHP gel"),
    "med2": ("med him", "potHP firstaid doctor surgeon gel"),
    "info": ("compm", "disc data"),
    "table": ("book food weapon a scheme co", "pin money dart app potm1"),
    "filecab": ("scheme co", "pin money app"),
    "book": BOOKS,
    "bibl": (BOOKS[0], BOOKS[1] + " book_cm"),
    "bloat": ("", ""),
    "chest": ("weapon compa book a scheme", "pin bit gem1 gem2 gem3"),
    "safe": SAFES,
    "randomsafe": SAFES,
    "prizesafe": SAFES,
}
WEAPON_WORTH = {"instr": (2,), "instr2": (2,), "table": (3,), "chest": (3,),
                "wbattle": (3, 4), "wbig": (4, 5)}


def surface_pickup(land, obj, spec):
    """Location.createSur uses the prototype in expeditions and the placement elsewhere."""
    if land is None or "rnd" not in land.attrib:
        return obj.get("sur", "")
    if not int(spec.get("sur", 0)):
        return ""
    return {0: "fan", 2: "lamp", 3: "kofe"}.get(int(land.get("biom", 0)), "")


def placements(data, room):
    # Interact clears a base container before activation, including its
    # lock and any explicit loot. Only a placement can opt out with @nobase.
    base = room.find("options[@base]") is not None
    prototypes = {node.attrib["id"]: node for node in data.findall("obj")}
    for obj in room.findall("obj"):
        spec = prototypes[obj.attrib["id"]]
        pool = obj.get("cont", spec.get("cont"))
        inactive = base and pool is not None and "nobase" not in obj.attrib
        yield obj, spec, pool, inactive


def containers(data, room, land=None):
    for obj, _, pool, inactive in placements(data, room):
        # "*" overrides the prototype pool but preserves explicit item children.
        if inactive or not pool or pool in ("empty", "*"):
            continue
        if pool not in SOURCES:
            raise ValueError(f"unsupported loot pool {pool!r} on {obj.attrib['id']}")
        if pool == "book" and room.find("options[@items='bibl']") is not None:
            pool = "bibl"
        if pool == "safe":
            if "prize" in obj.attrib:
                pool = "prizesafe"
            elif (land is not None and "rnd" in land.attrib and
                  land.find(f"prob[@id='{room.get('name')}']") is None):
                pool = "randomsafe"
        yield obj.attrib["code"], pool


class Candidate(NamedTuple):
    land: str
    group: str
    kind: str
    id: str
    count: int
    sound: str
    weight: float
    lvl: float
    worth: int
    limit: str
    mlim: float
    maxlim: int


def sound(node):
    if node.tag == "weapon":
        sample = next((s.attrib["fall"] for s in node.findall("snd[@fall]")), "fall_item")
        # Three source records refer to a misspelling absent from sound.swf.
        return "fall_item" if sample == "falll_item" else sample
    paper = node.get("tip") in ("scheme", "book")
    return node.get("fall", "fall_paper" if paper else "fall_item")


def damshot_gear(data, room):
    """UnitDamager.setWeapon accepts a numbered profile or a weapon ID."""
    for obj in room.findall("obj[@id='damshot']"):
        tr = obj.get("tr") or "0"
        models = DAMSHOT_GEAR.values() if tr == "0" else (DAMSHOT_GEAR.get(tr, tr),)
        for index, key in enumerate(models):
            weapon = data.find(f"weapon[@id='{key}']")
            if weapon is None:
                weapon = data.find("weapon[@id='lshot']")
            # ActorSpec.choose_gear stops on success. Each remaining model
            # must be equally likely, with the final roll guaranteed.
            yield obj.attrib["code"], weapon.attrib["id"], 1. / (len(models) - index), sound(weapon)


def gear(data, land, room, fixed=None):
    """Keep the ordered, first-passing equipment rolls for each placement."""
    yield from damshot_gear(data, room)
    difficulty = float(land.get("dif", 0))
    for obj in room.findall("obj"):
        # UnitBossRaider and UnitBossEncl equip a fixed model and apply
        # variant 1 whenever the weapon defines a nonzero unique chance.
        if obj.get("id") == "bossraider":
            key = {"1": "carbine", "2": "flamer"}[obj.get("tr", "1")]
        elif obj.get("id") == "bossencl":
            key = COMMANDER_GEAR[int(obj.get("tr", "1")) - 1]
        else:
            continue
        weapon, = data.findall(f"weapon[@id='{key}']")
        if float(weapon.find("com").get("uniq", 0)) > 0:
            key += "^1"
        yield obj.attrib["code"], key, 1., sound(weapon)
    for obj in room.findall("obj"):
        if obj.get("id") not in ("raider", "slaver", "ranger", "zebra", "merc", "encl") or (
                "rnd" in land.attrib and fixed is not None and obj.attrib["code"] not in fixed):
            # The selected encounter prototype owns these choices.
            continue
        code = obj.attrib["code"]
        if "weap" in obj.attrib:
            choices = [(obj.attrib["weap"], 1.)] if obj.attrib["weap"] else []
        elif "tr" not in obj.attrib and "cid" not in obj.attrib:
            continue
        else:
            identity = obj.get("cid") or obj.attrib["id"] + obj.attrib["tr"]
            unit, = data.findall(f"unit[@id='{identity}']")
            choices = [(w.attrib["id"], float(w.get("ch", 1))) for w in unit.findall("w")
                       if "f" not in w.attrib and float(w.get("dif", 0)) <= difficulty]
        for key, chance in choices:
            # Explicit variants share the base weapon's drop sound but retain
            # their suffix in the inventory and on the resident.
            base = key.partition("^")[0]
            weapon, = data.findall(f"weapon[@id='{base}']")
            yield code, key, chance, sound(weapon)
            if chance >= 1:
                break


def candidate(land, group, node, weight=1., worth=0):
    return Candidate(land.attrib["id"] if land is not None else "", group, node.tag, node.attrib["id"],
                     int(node.get("kol", 1)), sound(node), weight, float(node.get("lvl", 0)),
                     worth, node.get("limit", ""), float(node.get("mlim", 1)),
                     int(node.get("maxlim", 0)))


def group_members(land, group, data):
    stage = int(land.get("stage", 0))
    if group == "specweap":
        # LootGen gives a missing unique model first, independent of its
        # normal (zero) random weight. Only a full collection uses L_UNIQ.
        for key in ("lsword", "antidrak", "quick", "mlau"):
            node, = data.findall(f"weapon[@id='{key}']")
            yield candidate(land, group, node)._replace(id=key + "^1")
    elif group in ("weapon", "uniq"):
        for node in data.findall("weapon"):
            com = node.find("com")
            if not 0 < int(node.get("tip", 0)) < 4 or com is None:
                continue
            if stage and int(com.get("stage", 0)) > stage:
                continue
            if group == "uniq":
                if "uniq" in com.attrib:
                    row = candidate(land, group, node, float(com.attrib["uniq"]))
                    yield row._replace(id=row.id + "^1")
            else:
                yield candidate(land, group, node, float(com.get("chance", 0)), int(com.get("worth", 0)))
    else:
        for node in data.findall("item"):
            if group != "book" and stage and int(node.get("stage", 0)) > stage:
                continue
            if node.get("tip") == group:
                yield candidate(land, group, node, float(node.get("chance", 1)))
            if node.get("tip2") == group:
                yield candidate(land, group, node, float(node.get("chance2", node.get("chance", 0))))


def pool_entries(data, selected):
    """Resolve immutable filters offline. Keep weights for independent runtime rolls."""
    for land in dict.fromkeys(land for land, _, _ in selected):
        pools = {pool for source, room, _ in selected if source is land
                 for _, pool in containers(data, room, land)}
        fixed = {key for pool in pools for key in SOURCES[pool][1].split()}
        if "info" in pools and land.attrib["id"] == "minst":
            fixed.difference_update(("disc", "data"))
            fixed.add("datast")
        for key in sorted(fixed):
            node, = data.findall(f"item[@id='{key}']")
            yield candidate(land, "", node)
        groups = {key for pool in pools for key in SOURCES[pool][0].split()}
        # Each area may also receive summoned units and reinforcements.
        groups.update(("eda", "a", "e", "compm", "compw"))
        for group in sorted(groups):
            members = list(group_members(land, group, data))
            diff = float(land.get("dif", 0))
            level = 1 + diff / 4 if group in ("weapon", "uniq", "e") else diff / 2
            # LootGen.getRandom ignores level for books. The jitter is in [-1, 1).
            # If no entry is always eligible the runtime needs the full fallback list.
            worths = ({w for p in pools for w in WEAPON_WORTH.get(p, ())}
                      if group == "weapon" else {0})
            guaranteed = {m.worth for m in members if m.lvl <= max(1, level - 1) and m.weight > 0}
            # Autolevel lands roll against the entry level, not @dif.
            if not ("rnd" in land.attrib or "autolevel" in land.attrib) and group != "book" and guaranteed:
                # A missing tier retries with any worth, still at a rolled
                # level. A guaranteed lower-level entry rules out the final
                # unlevelled retry, even when some requested tiers are absent.
                if worths <= guaranteed:
                    members = [m for m in members if m.worth in worths]
                members = [m for m in members if m.lvl <= 1 or m.lvl < level + 1]
            if not members:
                # getRandom's fallback also respects gameStage. A known group
                # may be unavailable until a later stage (e.g. paint).
                if any(group in (item.get("tip"), item.get("tip2")) for item in data.findall("item")):
                    continue
                raise ValueError(f"empty loot group {group} in {land.attrib['id']}")
            for member in members:
                if member.weight > 0 or len(members) == 1:
                    yield member


COMMON_DROPS = {
    "rat": {"ratliver": 0.35, "rattail": 0.25, "meat": 0.10},
    "molerat": {"ratliver": 0.50, "molefat": 1.0, "meat": 0.25},
    "scorp": {"chitin_comp": 1.0, "gland": 0.25, "meat": 0.10},
    "zombie": {"ghoulblood": 0.35, "radslime": 0.15, "skin_comp": 0.50},
    "zombie4": {"ghoulblood": 0.8, "radslime": 1.0},
    "zombie5": {"ghoulblood": 1.0, "metal_comp": 0.3},
    "zombie6": {"ghoulblood": 1.0, "battle_comp": 0.3, "acidslime": 0.8},
    "zombie7": {"ghoulblood": 0.6, "pinkslime": 0.2},
    "zombie8": {"ghoulblood": 0.6, "pinkslime": 1.0},
    "zombie9": {"ghoulblood": 0.6, "whorn": 1.0},
    "necros": {"dsoul": 0.5},
    "slime": {"acidslime": 0.75},
    "fish1": {"fishfat": 0.5}, "fish2": {"fishfat": 1.0},
    "ant1": {"chitin_comp": 0.15, "meat": 0.1},
    "ant2": {"chitin_comp": 0.30, "meat": 0.1},
    "ant3": {"chitin_comp": 0.20, "firegland": 1., "meat": 0.1},
    "roller": {"scrap": 0.2}, "spritebot": {"scrap": 0.2},
    "bloat0": {"bloatwing": 0.20, "bloateye": 0.10},
    "bloat1": {"bloatwing": 0.20, "bloateye": 0.10, "acidslime": 0.20},
    "bloat2": {"bloatwing": 0.20, "bloateye": 0.10, "gland": 0.10},
    "bloat3": {"bloatwing": 0.30, "bloateye": 0.20, "molefat": 0.10},
    "bloat4": {"bloatwing": 0.40, "bloateye": 0.30},
    "ebloat": {"essence": 1.0},
    "bloodwing": {"wingmembrane": 0.20, "vampfang": 0.16, "meat": 0.25},
    "bloodwing2": {"wingmembrane": 0.30, "vampfang": 0.20, "pinkslime": 0.4},
}


class Drop(NamedTuple):
    """A row in LootGen.lootDrop. A failed choice can unlock the following row."""
    name: str
    chance: float = 1.
    when: str = "always"
    max_stack: int = 1
    group: bool = False


def drop_rules(data, species):
    # Unit takes the effective unit's own @cont, falling back to its ID.
    # Group draws are level-dependent and stay in the area's LootPools.
    def group(name, chance=1.):
        return Drop(name, chance, group=True)

    raider = (group("eda", .25), group("a", .25), group("e", .12))
    ranger = (Drop("frag", max_stack=3), Drop("scrap", .5, max_stack=3),
              Drop("power_comp", .7), group("a", .25))
    enclave = (Drop("frag", .5, max_stack=3), Drop("batt", .3),
               Drop("crystal", .5, "miss"), Drop("power_comp", .7))
    alicorn = (Drop("mdust"), Drop("potMP", .1), Drop("potm1", .3),
               Drop("potm2", .2, "miss"))
    pools = {
        "raider": raider,
        **dict.fromkeys(("ranger1", "ranger2", "ranger3"), ranger),
        **dict.fromkeys(("encl2", "encl3", "encl4"), enclave),
        "hellhound1": (Drop("kogt", when="hero"),),
        **dict.fromkeys(("alicorn1", "alicorn2", "alicorn3"), alicorn),
        "pinkslime": (Drop("pinkslime", .75),),
        "turret": (Drop("scrap", .5), Drop("frag", .35),
                   Drop("batt", .2), Drop("energ", .2, "miss")),
        "turret1": (Drop("scrap", .5), Drop("scrap", .5), Drop("frag", .85),
                    Drop("magus_comp", .52), Drop("batt", .4), Drop("energ", .8, "miss")),
        "robobrain": (Drop("scrap", .25), Drop("frag", .15), group("compm", .5),
                      Drop("batt", .5), Drop("metal_comp", .4), Drop("impgen", 1., "hero")),
        "protect": (Drop("scrap", .3), Drop("frag", .25), group("compm", .6),
                    Drop("batt", .9), Drop("metal_comp", .4), Drop("uscan", 1., "hero")),
        "gutsy": (Drop("scrap", .45), Drop("frag", .5), group("compm", .7),
                  Drop("battle_comp", .85), Drop("fuel", .4), Drop("energ", .75, "miss"),
                  Drop("tlaser", 1., "hero")),
        "eqd": (Drop("scrap", .45), Drop("frag", .5), group("compm", .8),
                Drop("magus_comp", .85), Drop("energ"), Drop("data", .5),
                Drop("pcrystal", 1., "hero")),
        "sentinel": (Drop("scrap", .85), Drop("frag", .5), group("compm"),
                     Drop("p5", .4), Drop("crystal", 1., "miss"), Drop("rocket", .85),
                     group("compw", .5), Drop("motiv")),
        "vortex": (Drop("scrap", .2),),
    }
    dark_fragments = {"zombie7": .6, "zombie8": .8, "zombie9": 1.}
    from .stage_population import unit_layers
    for name in species:
        node = data.find(f"unit[@id='{name}']")
        if node is None:
            continue
        key = node.get("cont", name)
        if key in pools:
            rows = pools[key]
        else:
            rows = (Drop(item, chance) for item, chance in COMMON_DROPS.get(key, {}).items())
        for row in rows:
            yield name, *row
        if key in dark_fragments:
            yield name, *Drop("darkfrag", dark_fragments[key], "hero")

        # Unit.dropLoot awards a separate essence to non-robot heroes.
        params = {k: v for u in unit_layers(data, name) for p in u.findall("param") for k, v in p.items()}
        if params.get("robot") != "1":
            yield name, *Drop("essence", .75, "hero")


def resident_items(data, drops):
    fixed = {name for _, name, _, _, _, group in drops if not group}
    fixed.update(("essence", "gem1", "gem2", "gem3"))
    for name in sorted(fixed):
        item, = data.findall(f"item[@id='{name}']")
        yield candidate(None, "", item)
