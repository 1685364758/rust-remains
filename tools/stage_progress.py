"""Compile Pers skill curves and PipPageStat descriptions from the same definitions."""
import re
from xml.etree import ElementTree as ET

from .audit_reference import has_alternate


def highlight_values(text, values):
    """PipPage.addVar uses the same emphasis as bracketed text in Res.txt."""
    def replace(match):
        key = "s" + match[1]
        if key not in values:
            raise ValueError(f"missing {match[0]} in {text!r}")
        return f"[{values[key]}]"

    return re.sub(r"#(\d+)", replace, text)


def abilities(data):
    yield from sorted(data.findall("skill"), key=lambda n: int(n.attrib["sort"]))
    # Invent.use can grant a perk directly from a book without opening a
    # dialogue. Recipe perk attributes, by contrast, modify the yield.
    rewards = {item.attrib["perk"] for item in data.findall("item[@perk]")
               if item.get("text") or item.get("tip") in ("book", "pot")}
    for perk in data.findall("perk"):
        if perk.get("tip") == "1" or perk.get("id") in rewards or perk.get("id") == "dead":
            yield perk


CURVES = "id target op raw rank value"


def curves(node, limit, tiers=None):
    """Both active effects and permanent progression feed Pers.setSkillParam."""
    for sk in node.findall("sk"):
        name = sk.attrib["id"]
        op = sk.get("ref", "set")
        tip = sk.get("tip")
        if tip == "res":
            name, op = "res/" + name, "resist"
        if tip == "weap":
            name = "weapon/" + name
        if tip == "m":
            op = "add"
        initial = float(sk.get("v0", 1 if op == "mult" else 0))
        raw = "dop" in sk.attrib
        end = limit if raw or tiers is None else tiers
        for rank in range(end + 1):
            value = initial
            if rank and "vd" in sk.attrib:
                value += rank * float(sk.attrib["vd"])
            elif rank:
                value = float(sk.get(f"v{rank}", sk.attrib["v1"]))
            yield node.attrib["id"], name, op, int(raw), rank, value


def stage(data, write):
    rows, requirements, rules = [], [], []
    for node in abilities(data):
        key = node.attrib["id"]
        post = node.get("post") == "1"
        limit = int(node.get("lvl", "1")) if node.tag == "perk" else (100 if post else 20)
        kind = "reward" if node.tag == "perk" and node.get("tip") == "0" else node.tag
        rows.append((key, kind, int(post), limit))
        for req in node.findall("req"):
            requirements.append((key, req.attrib["id"], req.get("lvl", 1), req.get("dlvl", 0)))
        tiers = (10 if post else 5) if node.tag == "skill" else None
        rules.extend(curves(node, limit, tiers))
    write("abilities.csv", "id kind post limit", rows)
    write("requirements.csv", "id requires first step", requirements)
    write("bonuses.csv", CURVES, rules)
    # Pers.setParameters applies the item's sk table once, regardless of
    # stack size, after the character's temporary effects.
    write("carried.csv", CURVES, (rule for item in data.findall("item[sk]")
                                  for rule in curves(item, 1)))
    parameters = [
        (p.attrib["id"], p.get("v", ""), p.get("tip", 0), p.get("show"),
         p.get("f", 0), p.get("nobeg", 0))
        for p in data.findall("param") if int(p.get("show", 0)) > 0]
    # Same parameter keys as the dose calculation and medical page.
    parameters.extend([
        ("radx", "radX", 3, 1, 1, 0),
        ("respoison", "12", 4, 1, 1, 0),
        ("resbleeding", "13", 4, 1, 1, 0),
        ("drugDuration", "himTimeMult", 2, 1, 1, 0),
        ("drugResistance", "himBadMult", 3, 1, 1, 0),
        ("drugRank", "himLevel", 0, 1, 1, 0),
    ])
    write("parameters.csv", "id target style show factor no_base", parameters)


def descriptions(data, source, entries):
    root = ET.fromstring(source)
    # Weapon.getXmlParam and Item use the same fallback for any unnamed
    # variant, including spells. Explicit localized names take precedence.
    for weapon in filter(has_alternate, data):
        key = weapon.attrib["id"]
        name, keys = entries["weapon", key]
        entries.setdefault(("weapon", f"{key}^1"), (name + " - II", keys))
    entries["gui", "armormana"] = (root.findtext("gui[@id='armormana']/n"), "")
    for key in ("noRepair", "noRepair2", "changeDif"):
        entries["info", key] = (root.findtext(f"info[@id='{key}']/n"), "")
    # Pers applies these modifiers outside the selectable abilities list.
    injuries = {p.attrib["id"]: p for p in data.findall("perk") if p.attrib["id"].startswith("trauma_")}
    for key in ("noArmor", *injuries):
        text = root.find(f"eff[@id='{key}']")
        name = text.findtext("n", "") if text is not None else ""
        if not name.strip():
            raise ValueError(f"missing attribute source label: {key}")
        entries["eff", key] = (name, "")
        if key in injuries:
            entries["info_eff", key] = (text.findtext("info", "").replace("[br]", "\n"), "")
    def ability_text(text, variables=None):
        key = text.attrib["id"]
        name = text.findtext("n")
        entries["eff", key] = (name, "")
        body = re.sub(r"\[br\]|<br\s*/?>", "\n", text.findtext("info", ""), flags=re.I)
        if variables is not None:
            body = highlight_values(body, variables.attrib)
        bindings = ",".join(text.get(f"s{i}", "") for i in range(1, 10)).rstrip(",")
        entries["info_eff", key] = (body, bindings)

    for node in abilities(data):
        key = node.attrib["id"]
        ability_text(root.find(f"eff[@id='{key}']"), node.find("textvar"))
        if node.tag == "skill" and (variant := root.find(f"eff[@id='{key}_al']")) is not None:
            ability_text(variant)
        effect_bonuses(node, entries)
    for item in root.findall("gui"):
        if item.get("id", "").startswith("dif") and item.findtext("info"):
            entries["info_gui", item.attrib["id"]] = (item.findtext("info").replace("[br]", "\n"), "")


def effect_bonuses(node, entries):
    """PipPage.effStr appends the same bonus rows to abilities and doses."""
    for effect in node.findall("eff"):
        label = entries["pip", effect.get("id", "refeff")][0]
        for attr, value in effect.attrib.items():
            if attr.startswith("n"):
                key = ("effect_bonus", node.attrib["id"] + "/" + attr[1:])
                previous = entries.get(key, ("", ""))[0]
                entries[key] = (previous + f"\n{label}: [{value}]", "")


def injury_curve(perk):
    """One source for the physiology table and the PipBuck diagnosis."""
    for key, target, _, _, rank, value in curves(perk, int(perk.attrib["lvl"])):
        if key == "trauma_mana" and rank == 2 and target in ("maxTeleMassa", "spellsDamMult"):
            value = 0.9
        yield target, rank, value


def injury_descriptions(data, entries):
    """Apply the translated diagnosis template to each non-empty injury tier."""
    for perk in data.findall("perk"):
        key = perk.attrib["id"]
        if not key.startswith("trauma_"):
            continue
        template, _ = entries.pop(("info_eff", key))
        # AllData swaps 10% for 1% in the first blood-loss textvar. Read
        # incoming damage from the curve, not the rounded display string.
        levels = {(stat, rank): value for stat, rank, value in injury_curve(perk)}
        for rank, variables in enumerate(perk.findall("textvar"), 1):
            values = dict(variables.attrib)
            if key == "trauma_mana":
                losses = [1 - levels[stat, rank] for stat in ("maxTeleMassa", "spellsDamMult")]
                if not any(losses):
                    continue
                values = {f"s{i}": f"{loss:.0%}" for i, loss in enumerate(losses, 1)}
            if ("allVulnerMult", rank) in levels:
                values["s1"] = f"{levels['allVulnerMult', rank] - 1:.0%}"
            if not values:
                continue
            body = highlight_values(template, values)
            if not body or any("#" + attr[1:] not in template for attr in values):
                raise ValueError(f"incomplete injury description: {key}/{rank}")
            entries["info_eff", f"{key}/{rank}"] = (body, "")
