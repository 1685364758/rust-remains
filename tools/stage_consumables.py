"""Compile usable items and their localized effects."""
import re
from xml.etree import ElementTree as ET

from . import stage_progress


def usable(data):
    for item in data.findall("item[@tip='food']"):
        if int(item.get("us", 0)) > 0:
            yield item
    yield from data.findall("item[@tip='sphera']")
    yield from data.findall("item[@tip='him']")
    yield from data.findall("item[@heal='detoxin']")
    for tip in ("pot", "med"):
        yield from data.findall(f"item[@tip='{tip}'][@effect]")

    # Invent.useItem directly activates a named effect for a consumable
    # device. Exclude permanent equipment, tools and bypass items.
    timers = {e.attrib["id"] for e in data.findall("eff[@tip='2'][@t]")}
    for item in data.findall("item[@tip='equip'][@us='2']"):
        if item.attrib["id"] in timers:
            yield item


def effect_id(item):
    if item.get("tip") == "equip":
        return item.attrib["id"]
    # Invent.usePotion supplies a duration override for alcohol.
    return "drunk" if "alc" in item.attrib else item.get("effect", "")


def effects(data):
    ids = {effect_id(item) for item in usable(data)} - {""}
    # Contact and ranged effects share the same timers and resistance curves.
    ids.update(("alicorn", "pinkcloud", "burning", "freezing", "chemburn", "namok", "bloodinv", "inhibitor",
                "disorient", "horror", "vote", "curse", "blindness", "contusion",
                "stupor", "weak", "relat", "fetter", "sacrifice", "antil",
                "stealth_armor", "post_chance", "reanim"))
    ids.update(e.get("postbad") for e in data.findall("eff[@postbad]") if e.get("id") in ids)
    for key in sorted(ids):
        effect, = data.findall(f"eff[@id='{key}']")
        yield effect


def stage(data, write):
    items, timers, curves = [], [], []
    rules = list(effects(data))
    seconds = {e.attrib["id"]: float(e.get("t", 0)) for e in rules}
    # himLevel selects the dose. Pers.ad1/ad2/ad3 select withdrawal severity.
    # Neither depends on the time left in the slot.
    doses = {item.attrib["effect"] for item in data.findall("item[@tip='him']")}
    withdrawals = {item.attrib["ad"] for item in data.findall("item[@ad]")}
    for effect in rules:
        key = effect.attrib["id"]
        levels = [effect.get(f"lvl{i}", "") for i in range(1, 4)]
        after = effect.get("postbad", "")
        ranks = 3 if key in withdrawals else 2 if key in doses else 1 + sum(bool(n) for n in levels)
        cancels = "|".join(node.attrib["id"] for node in effect.findall("del")
                           if node.attrib["id"] in seconds)
        timers.append((key, int(effect.get("tip") == "3"), int("add" in effect.attrib),
                       int(effect.get("tip") == "4" or key == "curse"), *levels, seconds[key],
                       effect.get("val", ""), after, cancels, ranks, int(effect.get("him") in ("1", "2"))))
        curves.extend(stage_progress.curves(effect, ranks))
    for item in usable(data):
        key = effect_id(item)
        if "ad" in item.attrib and data.find(f"eff[@id='{key}']").get("postbad") != item.get("ad"):
            raise ValueError(f"addiction and withdrawal disagree for {key}")
        duration = 10 * float(item.attrib["alc"]) if "alc" in item.attrib else seconds.get(key, 0)
        kind = {"equip": "device", "sphera": "memory",
                "food": "drink" if item.get("ftip") == "1" else "food"}.get(item.get("tip"), "medicine")
        items.append((item.attrib["id"], kind, key, duration, item.get("pet", ""), item.get("hpet", 0),
                      str(int(item.get("inf", 0)) > 0).lower(), item.get("rad", 0),
                      item.get("admin", 0), item.get("admax", 0), item.get("detox", 0)))
    write("consumables.csv", "item kind effect seconds pet pet_heal reusable contamination ad_min ad_max detox", items)
    write("timed_effects.csv", "effect meal stacks purifiable level2 level3 level4 seconds value after cancels ranks detoxifiable", timers)
    write("effect_curves.csv", stage_progress.CURVES, curves)
    return {("info", key) for key in ("usedfood", "usedfood2", "alicornNot", "addiction1", "addiction2", "addiction3",
                                       "noUseCombat", "noMedic", "endFoodEffect", "endEffect", "usedSpell", "inUse")}


def descriptions(data, source, entries):
    root = ET.fromstring(source)
    food, = root.findall("eff[@id='food']")
    entries["eff", "food"] = (food.find("n").text, "")
    entries["info_eff", "food"] = (food.find("info").text, "")
    # Addiction has its own localized name and explanation but uses the
    # same rank-dependent values as the temporary withdrawal.
    descriptions_by_id = {effect.attrib["id"]: effect for effect in effects(data)}
    for key in sorted({effect_id(item) for item in usable(data)} - {""}):
        stage_progress.effect_bonuses(descriptions_by_id[key], entries)
    for item in data.findall("item[@ad]"):
        after = item.attrib["ad"]
        descriptions_by_id[after + "_ad"] = descriptions_by_id[after]
    for key, effect in descriptions_by_id.items():
        text, = root.findall(f"eff[@id='{key}']")
        if message := text.findtext("mess"):
            entries["eff_start", key] = (message, "")
        if name := text.findtext("n"):
            entries["eff", key] = (name, "")
        # The story armor supplies passive curves and has only a name.
        # No consumable can start a visible countdown for it.
        if key == "alicorn":
            continue
        body = re.sub(r"\[br\]|<br\s*/?>", "\n", text.findtext("info", ""), flags=re.I)
        binding = ",".join(text.get(f"s{i}") for i in range(1, 10) if text.get(f"s{i}"))
        rows = effect.findall("textvar")
        if key == "drunk":
            # The source stores the strongest dose first, followed by
            # levels 1 through 3. Match descriptions to the actual curves.
            rows = rows[1:] + rows[:1]
        for rank, row in enumerate(rows or [None], 1):
            value = body
            if row is not None:
                value = stage_progress.highlight_values(body, row.attrib)
            if not value or re.search(r"#\d+", value):
                raise ValueError(f"unresolved effect description: {key}")
            if rank == 1:
                entries["info_eff", key] = (value, binding)
            if len(rows) > 1:
                entries["info_eff", f"{key}/{rank}"] = (value, binding)
