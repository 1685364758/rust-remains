"""Population points and the native prototypes they can instantiate."""
from xml.etree import ElementTree as ET

from . import stage_loot


SLIMES = ("slime", "cryoslime", "pinkslime")
MERCENARIES = tuple(f"merc{i}" for i in range(1, 6))
ALICORNS = tuple(f"alicorn{i}" for i in range(1, 4))
ENCLAVE = tuple(f"encl{i}" for i in range(1, 5))
# UnitBossEncl shares one definition but the three constructors select
# different appearances, armor and loadouts. Keep their keys distinct.
COMMANDERS = tuple(f"bossencl{i}" for i in range(1, 4))
# UnitBloat calls getXmlParam('bloat') even on the three descendants
# whose XML omits the parent and picture. They never enter the random pool.
BLOAT_KING = tuple(f"bloat{i}" for i in range(7, 11))
PLACEMENTS = {"robobrain": "robot", "roller2": "roller", "destr1": "stolp", **dict.fromkeys(SLIMES, "slime"),
              **dict.fromkeys(BLOAT_KING, "bloat"),
              "fish1": "fish", "fish2": "fish", "fish3": "fish", "bloodwing2": "bloodwing",
              "transmitter": "transm", **{f"dron{i}": "dron" for i in range(1, 4)}}


# Shared with export_creature. A rolled species outside this set has no native
# animation / behaviour yet. Do not make its roll spawn a different species.
CREATURES = ("tarakan", "rat", *(f"bloat{i}" for i in range(7)), *BLOAT_KING, "molerat",
             "scorp1", "scorp2", "ebloat", "bloodwing", "slime", "zombie0",
             "roller","roller2","msp","spritebot","robobrain","protect","protect1",
             "gutsy","gutsy1","fish1","fish2","ant1","ant2","ant3","cryoslime","pinkslime",
             "bossraider","scorp3",*(f"zombie{i}" for i in range(1,10)),
             "necros", "fish3", "bloodwing2", "transmitter", "spectre",
             *(f"raider{i}" for i in range(1, 10)),
             "eant", "vortex", "eqd", "sentinel", "bossalicorn", "scythe", *(f"slaver{i}" for i in range(1, 7)),
             *(f"zebra{i}" for i in range(1, 6)), *(f"ranger{i}" for i in range(1, 4)),
             *(f"dron{i}" for i in range(1, 4)), *MERCENARIES, *ALICORNS,
             *ENCLAVE, "hellhound1", "ttur", "dront")


SPECIES = (*CREATURES, "bossraider1", "bossultra", "bossnecr", "bossdron", *COMMANDERS,
           "thunderhead", "destr1")


def unit_id(name):
    if name == "bossraider1":
        return "bossraider"
    if name in COMMANDERS:
        return "bossencl"
    return name


def unit_layers(data, name):
    """Apply ancestors first, independent of definition order in the data."""
    name = unit_id(name)
    chain = {}
    while name:
        node = data.find(f"unit[@id='{name}']")
        if node is None or name in chain:
            raise ValueError(f"invalid unit ancestry: {list(chain)} -> {name}")
        chain[name] = node
        name = node.get("parent", "bloat" if name in BLOAT_KING else None)
    return list(reversed(chain.values()))


def combat_music(data):
    """Unit.init combines the inherited snd tags, including music priority."""
    for name in (*SPECIES, *(f"turret{i}" for i in range(6))):
        params = {k: v for unit in unit_layers(data, name)
                  for sound in unit.findall("snd") for k, v in sound.items()}
        if params.get("music"):
            yield name, params["music"], int(params.get("musicp", 1))


def dynamic(spec, obj):
    """Scripted fixtures, contacts and NPCs stay on the regular object path."""
    # A named unit or quest group designates an exact placement. Do not
    # discard its script identity or replace it with a random inhabitant.
    if spec.get("tip") == "unit" and (len(obj) or "weap" in obj.attrib or any(
            obj.get(k) for k in ("uid", "qid", "name", "hero", "ai", "on", "turn", "pole", "dis", "fraction",
                       "hpmult", "multhp", "emit"))):
        return False
    # A linked sensor has an authored action or companion, so it cannot
    # be replaced by a randomly equipped, standalone population marker.
    if spec.get("cl") == "UnitTrigger" and obj.get("allid"):
        return False
    return (spec.get("tip") == "up" or spec.get("tip") == "unit"
            and spec.get("cl") not in {"UnitNPC", "UnitPonPon", "UnitDamager", "UnitTurret", "UnitTrap", "UnitCaptive"})


def stage(data, room, name, write_table):
    enemy = room.find("options").get("entip", "")

    def points():
        for obj, spec, _, _ in stage_loot.placements(data, room):
            if (spec.get("tip") == "box" and obj.get("transm") == "1"
                    and not int(spec.get("wall", 0))):
                # Keep the box itself in props. Box.shelf depends on its
                # measured movie bounds, which the packer resolves later.
                yield (enemy, obj.attrib["code"], "transm", obj.attrib["x"], obj.attrib["y"],
                       spec.get("size", 1), "", 0, "always" if "shelf" in spec.attrib else "width", 0, "")
            if not dynamic(spec, obj):
                continue
            unknown = obj.attrib.keys() - {"code", "id", "x", "y", "tr", "dig", "allid", "turn", "left"}
            if unknown or len(obj):
                raise ValueError(f"unsupported population point {obj.attrib}")
            # Location.createUnit expands 'mines' before the per-unit roll.
            for dx in ((0, 2, 4) if obj.get("id") == "mines" else (0,)):
                code = obj.attrib["code"] + (f"/{dx}" if dx else "")
                marker = spec.attrib["cid"] if spec.get("cl") == "UnitTrigger" else obj.attrib["id"]
                yield (enemy, code, "mine" if marker == "mines" else marker,
                       int(obj.attrib["x"]) + dx, obj.attrib["y"],
                       1 if obj.get("id") == "mines" else spec.get("size", 1), obj.get("tr", ""),
                       obj.get("dig", 0), "", obj.get("turn", -1 if obj.get("left") == "1" else 0),
                       obj.get("allid", ""))

    write_table(f"{name}/population.csv", "enemy code id x y span variant dig shelf facing group", points())


def prototypes(data):
    room = ET.Element("room")
    for identity in CREATURES:
        source, = data.findall(f"unit[@id='{identity}']")
        parent = source.get("parent", source.get("cont", identity))
        parent = PLACEMENTS.get(identity, parent)
        ET.SubElement(room, "obj", id=parent, cid=identity, code=identity, x="0", y="0")
    for key, identity in (("trap", "mtrap"), ("mine", "hmine"), ("mine", "mine"),
                          ("mine", "plamine"), ("mine", "impmine"), ("mine", "zebmine"),
                          ("mine", "balemine"), ("turret", "turret0"), ("landturret", "turret1"),
                          ("cturret", "turret4"),
                          ("trlaser", "triglaser"), ("trplate", "trigplate"),
                          ("trridge", "trigridge"), ("trcans", "trigcans"),
                          ("damgren", "damgren"), ("damshot", "damshot"),
                          ("expl1", "damexpl1")):
        ET.SubElement(room, "obj", id=key, cid=identity, code=identity, x="0", y="0")
    return room


def gear(data):
    """Keep difficulty gates until the template's position and depth are known."""
    for key in CREATURES:
        unit, = data.findall(f"unit[@id='{key}']")
        if unit.get("parent") not in ("raider", "slaver", "zebra", "ranger", "merc", "encl"):
            continue
        for row in unit.findall("w"):
            if "f" in row.attrib:
                continue
            weapon, = data.findall(f"weapon[@id='{row.attrib['id']}']")
            yield key, weapon.attrib["id"], float(row.get("ch", 1)), stage_loot.sound(weapon), row.get("dif", 0)
