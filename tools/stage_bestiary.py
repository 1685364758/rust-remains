"""Compile the field guide from the ordered unit list, independent of AI rigs."""

from math import floor


# The guide displays only authored resistances, in this order.
RESISTANCES = (("emp", 8), ("bul", 0), ("blade", 1), ("phis", 2), ("expl", 4),
               ("laser", 5), ("plasma", 6), ("fire", 3), ("cryo", 11),
               ("spark", 9), ("venom", 7), ("acid", 10))
KINDS = {"1": "Section", "2": "Group", "3": "Species"}


def facts(unit, combat, vis, weapons):
    # PipPageInfo.infoUnit checks for the node on the entry, then inherits
    # missing individual attributes. Equipment and resistances are local.
    if unit.find("comb") is None:
        return
    for stat in ("hp", "skin"):
        if stat in combat:
            yield stat, combat[stat], ""
    if "aqual" in combat:
        for stat in ("armor", "marmor"):
            if stat in combat:
                yield stat, combat[stat], floor(float(combat["aqual"]) * 100 + .5)
    show = int(vis.get("visdam", 0))
    if show & 1 and "damage" in combat:
        yield "melee", combat["damage"], combat.get("tipdam", 2)
    if show & 2 and "sdamage" in vis:
        yield "ranged", vis["sdamage"], vis.get("stipdam", 0)
    for w in unit.findall("w"):
        if int(w.get("no", 0)) > 0:
            continue
        key = w.attrib["id"]
        stats = weapons[key].find("char")
        damage = sum(max(0, float(stats.get(k, 0))) for k in ("damage", "damexpl"))
        yield "weapon", damage, key
    if "dexter" in combat:
        yield "dodge", floor((float(combat["dexter"]) - 1) * 100 + .5), ""
    if "observ" in combat:
        yield "observation", combat["observ"], ""
    if "skill" in combat:
        yield "accuracy", floor(float(combat["skill"]) * 100 + .5), ""
    armor = unit.find("vulner")
    if armor is not None:
        for stat, kind in RESISTANCES:
            if stat in armor.attrib:
                yield "resistance", floor((1 - float(armor.get(stat))) * 100 + .5), kind


def stage(data, params, write):
    weapons = {w.attrib["id"]: w for w in data.findall("weapon")}
    entries, detail = [], []
    for unit in data.findall("unit[@cat]"):
        name = unit.attrib["id"]
        kind = KINDS[unit.attrib["cat"]]
        vis = params(data, unit, "vis")
        entries.append((name, kind, vis.get("dkill", 5)))
        # PipPageInfo.infoUnit: family totals never reveal template stats.
        if kind != "Species":
            continue
        for stat in facts(unit, params(data, unit, "comb"), vis, weapons):
            detail.append((name, *stat))
    write("bestiary.csv", "id kind step", entries)
    write("bestiary_facts.csv", "id stat value detail", detail)
    keys = {("unit", name) for name, _, _ in entries}
    keys.update(("pip", "tipdam" + str(extra)) for _, stat, _, extra in detail
                if stat in ("melee", "ranged", "resistance"))
    keys.update(("weapon", weapon) for _, stat, _, weapon in detail if stat == "weapon")
    return keys


def descriptions(root, data, keys):
    # Built-in attacks without an inventory name use the localized damage type.
    named = {w.get("id") for w in root.findall("weapon")}
    for kind, name in sorted(keys):
        if kind == "weapon" and name not in named:
            damage = data.find(f"weapon[@id='{name}']/char").get("tipdam", "0")
            yield (kind, name), (root.findtext(f"pip[@id='tipdam{damage}']/n"), "")
    for entry in root.findall("unit"):
        name = entry.attrib["id"]
        if ("unit", name) in keys and (info := entry.findtext("info")):
            yield ("info_unit", name), (info.replace("[br]", "\n").strip(), "")
