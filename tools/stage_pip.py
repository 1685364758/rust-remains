"""PipPageInv data compiled alongside the room. Portrait and floor art stay separate."""
import re
from xml.etree import ElementTree as ET

from .stage_progress import injury_curve


def droppable(item):
    return (float(item.get("m", 0)) > 0 and item.get("invis") != "1"
            and item.get("tip") not in ("book", "sphera"))


def weapon_loops(data):
    """Weapon.getXmlParam uses t1/t2 in milliseconds, shared by the sample name."""
    loops = {}
    for snd in data.findall("weapon/snd[@prep]"):
        key = snd.attrib["prep"]
        t1, t2 = int(snd.get("t1", 0)), int(snd.get("t2", 0))
        # A t2 alone marks the release of a one-shot charge (BFG).
        if not t1 and not t2:
            continue
        if t1 < 0 or t2 < t1 + 500 or loops.setdefault(key, (t1, t2)) != (t1, t2):
            raise ValueError(f"invalid or conflicting sustain markers for {key}")
    for key, (t1, t2) in sorted(loops.items()):
        yield key, t1, t2


def stage_vendors(data, game, write_table, selected=()):
    """Emit the tables shared by the PipBuck and the compiled equipment catalog."""
    write_table("weapon_loops.csv", "id t1 t2", weapon_loops(data))
    _vendor_tables(data, game, write_table, selected)


def _vendor_tables(data, game, write_table, selected):
    """Resolve Item.itemTip in source order. Equipment @n describes condition."""
    write_table("clinic_parts.csv", "actor id count",
                ((npc.attrib["id"], part.attrib["id"], part.attrib["kol"])
                 for npc in game.findall("npc[@inter='adoc']") for part in npc.findall("rep")))
    from .stage_loot import group_members

    def offer(vendor, key, count, rules, group="", weight=1., min_difficulty=0.):
        name, _, suffix = key.partition("^")
        variant = int(suffix or 0)
        node = next(node for kind in ("item", "weapon", "armor")
                    for node in data.findall(f"{kind}[@id='{name}']"))
        prices = node.findall("com[@price]")
        price = float(prices[0].get("price") if prices else node.get("price", 0))
        if variant:
            price = float(prices[1].get("price")) if len(prices) > 1 else price * 3
        stack = node.tag == "item"
        refill = stack and "noref" not in rules and node.get("tip") not in ("scheme", "impl")
        used = (not stack and count == 1 and group != "uniq"
                and not (node.tag == "armor" and node.get("tip") == "3"))
        return (vendor, node.tag, name, variant, count if stack else 1, price * float(rules.get("pmult", 1)),
                int(rules.get("lvl", 0)), int(rules.get("barter", 0)), rules.get("trigger", ""),
                str(used).lower(), str(refill).lower(), str("nocheap" in rules).lower(),
                group, weight, min_difficulty, str("hardinv" in rules).lower())

    def random_offers(name, land, doctor=False):
        groups = "med him" if doctor else "weapon uniq scheme med him e compa compw compe compm a"
        for group in groups.split():
            members = list(group_members(land, group, data))
            # getRandom returns a lone eligible row directly, even at zero
            # weight. Only a unique lowest-level row can enter this branch.
            lowest = min((row.lvl for row in members), default=None)
            first = [row for row in members if row.lvl == lowest]
            for row in members:
                if row.weight > 0 or len(first) == 1 and row is first[0]:
                    # Vendor.setRndBuys filters equipment at 1 + difficulty/4.
                    minimum = max(0., (row.lvl - 1) * 4) if group == "weapon" else row.lvl
                    yield offer(name, row.id, row.count, {}, group, row.weight, minimum)

    def rows():
        for npc in game.findall("npc[@vendor]"):
            key = npc.attrib["vendor"]
            name = npc.attrib["id"]
            if key == "random":
                yield from random_offers(name, game.find("land[@id='rbl']"))
            else:
                for row in game.findall(f"vendor[@id='{key}']/buy"):
                    yield offer(name, row.attrib["id"], float(row.attrib["n"]), row.attrib)
        # Placements without @npc create a private Vendor, with the current
        # land's stage filters. Only the offer table is shared by the region.
        local = {(land, obj.get("id")) for land, room, _ in selected for obj in room.findall("obj")
                 if "npc" not in obj.attrib and obj.get("id") in ("vendor", "doctor")}
        for land, role in sorted(local, key=lambda k: (k[0].attrib["id"], k[1])):
            yield from random_offers(f"{land.attrib['id']}/{role}", land, role == "doctor")

    write_table("vendors.csv", "vendor kind id variant count price level barter trigger used refill "
                "fixed group weight min_difficulty limited_weight", rows())
    write_table("destinations.csv", "id base revisit recommended floors finale", (
        (land.attrib["id"], str(land.get("tip") == "base").lower(),
         str(land.attrib["id"] not in ("begin", "way")).lower(), land.get("dif", 0),
         str(bool(land.get("exit"))).lower(), land.get("fin"))
        for land in game.findall("land") if land.get("tip") != "prob"))


def direct_weapons(data):
    """WMagic shares the flight pipeline, but has no magazine or held sprite."""
    return (node for node in data.findall("weapon")
            if node.get("tip") in ("2", "3") or node.get("tip") == "5" and "spell" not in node.attrib)


SPELLS = "id hp magic mana cooldown distance radius dam line tele attack sustain sound"


def spells(data):
    """Auxiliary casts use the learned item, not the equipment placeholder."""
    for item in data.findall("item[@tip='spell']"):
        yield (item.attrib["id"], item.get("hp", 300), item.get("magic", 0),
               item.get("mana", 0), item.get("culd", 0), item.get("dist", 0),
               item.get("rad", 0), item.get("dam", 0),
               *(str(key in item.attrib).lower() for key in ("line", "tele", "atk", "prod")),
               item.get("snd", ""))


def variants(node, tag, tier):
    """Weapon.getXmlParam overlays individual XML sections on their base rows."""
    rows = node.findall(tag)
    if not rows:
        return {}
    return rows[0].attrib | (rows[tier].attrib if tier < len(rows) else {})


def affliction(data, extra):
    """Share the effect's authored clock across every attack motion."""
    effect = extra.get("effect")
    if not effect or effect == "cut":
        return "", 0, 0, 0
    status = {"igni": "burning", "blind": "blindness", "ice": "freezing",
              "poison": "poison", "acid": "chemburn"}[effect]
    chance = extra.get("ch", 1)
    if status == "poison":
        return status, chance, 0, extra["damage"]
    rule, = data.findall(f"eff[@id='{status}']")
    if status == "blindness":
        power = rule.find("sk[@id='precMultCont']").attrib["v1"]
    elif status == "freezing":
        power = rule.find("sk[@id='tormoz']").attrib["v1"]
    else:
        power = extra.get("damage", rule.attrib["val"])
    return status, chance, rule.attrib["t"], power


def ranged(data, game):
    # UnitNPC can carry an internal action without a corresponding item.
    # Keep the same motion, timing and impact table for both uses.
    extra = {npc.get(slot, "").partition("^")[0] for npc in game.findall("npc")
             for slot in ("weap", "weap2")}
    internal = (node for node in data.findall("weapon[@tip='0']") if node.get("id") in extra)
    for node in (*direct_weapons(data), *internal):
        for tier, _ in enumerate(node.findall("char")):
            stats, motion, vis, audio, extra = (
                variants(node, tag, tier) for tag in ("char", "phis", "vis", "snd", "dop"))
            status, chance, seconds, power = affliction(data, extra)
            cost = variants(node, "ammo", tier)
            cast = vis.get("vweap", "vis" + node.attrib["id"]) if node.get("tip") == "5" else ""
            pierce = float(extra.get("probiv", 0.))
            repeat = stats.get("auto", "1" if int(stats["rapid"]) <= 6 else "0") != "0"
            count = int(stats.get("kol", 1))
            if not 1 <= count <= 255 or not 0 <= pierce <= 1:
                raise ValueError(f"invalid projectile profile for {node.attrib['id']}")
            yield (node.attrib["id"], stats["rapid"], stats["damage"], stats.get("destroy", 0),
                   stats.get("knock", 0), str(repeat).lower(), motion.get("speed", 100),
                   stats.get("prec", 0), stats.get("antiprec", 0),
                   motion.get("deviation", 0), motion.get("recoil", 0), audio.get("shoot", audio.get("prep", "")),
                   audio.get("noise", 0), vis.get("shine", 500), stats.get("tipdam", 0),
                   vis.get("tipdec", 0), motion.get("drot", 0),
                   stats.get("crit", 1), stats.get("critdam", 0),
                   status, chance, seconds, power, count, pierce, motion.get("flame", 0),
                   stats.get("dkol", 0), stats.get("prep", 0), motion.get("drot2", 0),
                   motion.get("grav", 0), motion.get("accel", 0), stats.get("expl", 0),
                   stats.get("damexpl", 0), audio.get("prep", ""), stats.get("pier", 0),
                   str(vis.get("spring") == "3").lower(), cast, cost.get("magic", 0),
                   cost.get("mana", 0), str("volna" in motion).lower(),
                   str(bool(vis.get("visexpl"))).lower())


RANGED = ("id rapid damage destroy knock repeat speed precision anti_precision deviation recoil sound noise shine kind decal "
          "turn crit crit_damage status chance seconds power count pierce stream burst warmup turn_active gravity "
          "acceleration radius splash prepare penetration spectrum cast magic mana wave custom_blast")


ARMOR = ("id level und norep clo hide fly h2o tre melee guns magic crit ability "
         "qual armor marmor dexter sneak radx bullet expl phis blade fang fire laser "
         "plasma spark crio venom acid necro mana activation drain regen "
         "component repair_parts upgrade_parts")


PHYSIOLOGY = "rule level value"


def stage_recipes(data, write_table):
    """Resolve each plan once, preserving the category even for shared IDs."""
    recipes, ingredients = [], []
    labels = {("pip", key) for key in ("main7", "work1", "iv6", "emptycreate",
                                       "work2", "work3", "emptyupgrade", "emptyrep", "repairto",
                                       "inforepair", "needskill", "crekol", "recipe")}
    labels.update({("info", "upArmor"), ("item", "frag")})
    labels.update(("item", component) for node in data.findall("armor")
                  if (component := armor_component(node)))
    for node in data.findall("item[@tip='scheme']"):
        plan, skill = node.attrib["id"], node.attrib["skill"]
        product = plan.removeprefix("s_")
        if product == plan or not product:
            raise ValueError(f"unknown schematic format {plan}")
        # PipPage.infoItem shows the product even when a same-named stack
        # exists. Keep the crafted stack separate from this display identity.
        kind = node.get("cat", "item")
        display, = data.findall(f"{kind}[@id='{product}']")
        output = "item" if kind == "weapon" and display.get("tip") == "4" else kind
        result, = data.findall(f"{output}[@id='{product}']")
        single = output != "item" or result.get("tip") == "impl" or int(result.get("one", 0)) > 0
        bonus = node.get("perk", "")
        if bonus and bonus != "potmaster":
            raise ValueError(f"unsupported yield rule {bonus} on {plan}")
        recipes.append((plan, node.attrib["work"], kind, product, output, str(single).lower(),
                        int(node.get("kol", 1)), skill, int(node.attrib["lvl"]), bonus))
        labels.update((("item", plan), (kind, product), (f"info_{kind}", product), ("eff", skill)))
        for material in node.findall("craft"):
            key = material.attrib["id"]
            ingredients.append((plan, key, int(material.attrib["kol"])))
            labels.add(("item", key))
    write_table("recipes.csv", "plan station kind product output single count skill rank double_yield", recipes)
    write_table("ingredients.csv", "plan item count", ingredients)
    return labels


def physiology(data):
    """Pers.setSkillParam at zero medicine points and each trauma level."""
    heal, = data.findall("skill[@id='medic']/sk[@id='healMult']")
    yield "medic.healMult", 0, heal.attrib["v0"]
    for perk in data.findall("perk"):
        name = perk.attrib["id"]
        if not name.startswith("trauma_"):
            continue
        for target, level, value in injury_curve(perk):
            yield f"{name}.{target}", level, value


def armor_component(node):
    if not int(node.get("lvl", 0)) and ("norep" in node.attrib or "und" in node.attrib):
        return ""
    return node.get("comp", node.attrib["id"] + "_comp")


def armor(data):
    """Armor reads fixed properties on construction and a single upd for each level."""
    for node in data.findall("armor"):
        key = node.attrib["id"]
        levels = node.findall("upd")
        if len(levels) != int(node.get("lvl", 0)) + 1:
            raise ValueError(f"incomplete armor levels for {key}")
        fixed = (str("und" in node.attrib).lower(), str("norep" in node.attrib).lower(),
                 node.get("clo", 0), node.get("hide", 0), str("fly" in node.attrib).lower(),
                 node.get("h2o", 1), node.get("tre", 0), node.get("melee", 1),
                 node.get("guns", 1), node.get("magic", 1), node.get("crit", 0), node.get("abil", ""))
        # Armor.getXmlParam recognizes necro only. The unused dark attribute
        # on an accessory does not grant an additional resistance.
        for level, row in enumerate(levels):
            yield (key, level, *fixed, row.get("qual", 0), row.get("armor", 0),
                   row.get("marmor", 0), row.get("dexter", 0), row.get("sneak", 0),
                   row.get("radx", 0), row.get("bul", 0), row.get("expl", 0),
                   row.get("phis", 0), row.get("blade", 0), row.get("fang", 0),
                   row.get("fire", 0), row.get("laser", 0), row.get("plasma", 0),
                   row.get("spark", 0), row.get("cryo", 0), row.get("venom", 0),
                   row.get("acid", 0), row.get("necro", 0), row.get("mana", 0),
                   row.get("act", 0), row.get("used", 0), row.get("res", 0),
                   armor_component(node), node.get("kolcomp", 1), row.attrib["kol"] if level else 0)


def magazine(node):
    """Weapon.getXmlParam applies the base attributes before variant overrides."""
    if node.tag != "weapon" or not node.findtext("a"):
        return 0, 0, 0, 0, "", 0, 0, 0
    base, *variants = node.findall("ammo")
    if len(variants) > 1:
        raise ValueError(f"unsupported magazine variants for {node.attrib['id']}")
    alternate = base.attrib | (variants[0].attrib if variants else {})
    sounds = [s.get("reload") for s in node.findall("snd") if s.get("reload")]
    if alternate.get("recharg") != base.get("recharg") or len(set(sounds)) > 1:
        raise ValueError(f"unsupported magazine override for {node.attrib['id']}")
    return (base.get("holder"), base.get("rashod", 1), base.get("reload", 0),
            base.get("recharg", 0), next(iter(sounds), ""), alternate.get("holder"),
            alternate.get("rashod", 1), alternate.get("reload", 0))


def prices(node):
    """Weapon uses the matching com row and falls back to the base price.

    Item.getPrice's triple price for buying a variant is not a repair rate.
    """
    if node.tag != "weapon":
        return node.get("price", 0), 0
    rows = node.findall("com")
    base = rows[0].get("price", 0) if rows else 0
    alternate = rows[1].get("price", base) if len(rows) > 1 else base
    return base, alternate


def condition(node):
    rows = node.findall("char") if node.tag == "weapon" else []
    base = rows[0].attrib if rows else {}
    hp = node.get("hp", 100) if node.tag == "armor" else base.get("maxhp", 100)
    variant = rows[1].get("maxhp", hp) if len(rows) > 1 else hp
    item = node.attrib if node.tag == "item" else {}
    circuit = base.get("tipdam") in {"5", "6", "8", "9"}
    # Invent.repWeapon accepts only weapons with tip 1..3.
    repair_eff = 0
    if node.tag == "weapon" and 1 <= int(node.get("tip", 0)) <= 3:
        com = node.find("com")
        repair_eff = com.get("rep", 1) if com is not None else 1
    return hp, variant, item.get("det", 0), item.get("kol", 0), str(circuit).lower(), repair_eff


def pickup_color(node):
    """Invent.take selects a GUI.r index. Item.fc overrides even a special category."""
    if "fc" in node.attrib and int(node.attrib["fc"]) >= 0:
        return int(node.attrib["fc"])
    tip = node.get("tip") if node.tag == "item" else node.tag
    if tip in ("weapon", "spell"):
        return 5
    if tip in ("armor", "e", "a"):
        return 3
    if tip == "scheme":
        return 7
    if tip == "med":
        return 1
    if tip == "book":
        return 4
    if tip in ("instr", "art", "impl", "key", "spec") or node.find("sk") is not None:
        return 6
    if tip == "valuables":
        return 2
    if tip in ("him", "pot"):
        return 1
    if tip == "equip":
        return 8
    return 0


def quick_items(data):
    return [item for item in data.findall("item") if int(item.get("us", 0)) >= 2]


def refresh_quick(node):
    """Invent.take refreshes the slot for medicine, books and ordinary stack loot."""
    if node.tag != "item":
        return False
    tip = node.get("tip")
    if tip in ("med", "book"):
        return True
    return (tip not in ("scheme", "a", "e", "spell", "instr", "art", "impl")
            and node.find("sk") is None)


def vault_tab(node):
    """Item.invCat and the narrower list of stack types in PipPageVault."""
    tip = node.get("tip")
    if node.tag != "item" or "invis" in node.attrib or tip in (
            "money", "paint", "spell", "spec", "key", "instr", "impl", "art", "scheme"):
        return 0
    category = 2 if tip in ("a", "e") else 3
    if int(node.get("us", 0)) > 0 and tip not in ("food", "eda", "book"):
        category = 1
    category = int(node.get("invcat", category))
    if category not in (1, 2, 3):
        raise ValueError(f"unexpected storage category {category} for {node.get('id')}")
    return category


def stand_slots(data):
    """The display order follows the source lists, independent of locale and sorting."""
    slots = {}
    by_level = {}
    counts = {}
    for node in data:
        tip = int(node.get("tip", 0)) if node.tag in ("weapon", "armor") else 0
        if node.tag == "weapon" and tip > 0 and not int(node.get("nostand", 0)):
            skill = min(int(node.get("skill", 0)), 6)
            if not skill:
                continue
            page = (1, 2, 4, 5, 3, 6).index(skill) + 1
            if tip != 5:
                column = int(node.get("lvl", 0))
                if not 0 <= column < 6:
                    raise ValueError(f"invalid display level for {node.get('id')}")
                slot = by_level.get((page, column), column)
                by_level[page, column] = slot + 6
                slots[node] = page, slot
                continue
        elif node.tag == "armor" and (tip <= 1 or tip == 3):
            page = 8 if tip == 3 else 7
        else:
            continue
        slot = counts.get(page, 0)
        slots[node] = page, slot
        counts[page] = slot + 1
    for index, key in enumerate(("stat_aj", "stat_tw", "stat_fl", "stat_rr", "stat_rd", "stat_pp")):
        slots[data.find(f"item[@id='{key}']")] = 9, index
    return slots


def inventory_mass(node):
    """Item and Weapon use the physical component before a root override."""
    if node.tag != "weapon":
        return node.get("m", 0)
    if node.get("tip") in ("0", "4"):
        return 0
    physics = node.find("phis")
    return node.get("m", 1 if physics is None else physics.get("m", 1))


def entries(data):
    stand = stand_slots(data)
    for kind in ("item", "armor", "weapon"):
        for node in data.findall(kind):
            key = node.attrib["id"]
            tip = node.get("tip", "")
            level = int(node.get("sort", 0))
            skill = 0
            ammo = ""
            if kind == "weapon":
                tab = 1
                skill = int(node.get("skill", 0))
                tip = f"w{6 if skill == 7 else skill}"
                ammo = node.findtext("a", "")
                level = int(node.get("lvl", 0))
            elif kind == "armor":
                tab = 2
                tip = "armor3" if tip == "3" else "armor1"
            else:
                tab = 5 if tip in ("a", "e") else 3 if int(node.get("us", 0)) > 0 else 4
                if node.get("invis") == "1":
                    tab = 0
            icon = "drink" if tip == "food" and node.get("ftip") == "1" else tip
            # A base that refers to the item itself still gets the standard
            # subtitle. Keep that distinction before defaulting base to key.
            ammo_fields = node.attrib if tip in ("a", "e") else {}
            if "mod" in ammo_fields and not ammo_fields.get("base"):
                raise ValueError(f"ammo modifier without a base item on {key}")
            burn = ammo_fields.get("fire", "")
            burn_seconds = data.find("eff[@id='burning']").attrib["t"] if burn else 0
            yield (kind, key, tab, tip, icon, skill, node.get("perk",""), level,
                   int(node.get("perslvl", 0)) if kind == "weapon" else 0, ammo, node.get("base", key),
                   *prices(node), inventory_mass(node),
                   *(float(variants(node, "phis", tier).get("massa", 0)) / 50 if kind == "weapon" else 0
                     for tier in (0, 1)),
                   int(node.attrib["paint"], 0) if "paint" in node.attrib else "",
                   "purify" if "hpurif" in node.attrib else node.get("heal", ""), node.get("minmed", 0),
                   node.get("hhp", 0), node.get("hhplong", 0), node.get("hcut", 0),
                   node.get("horgan", 0), node.get("horgans", 0), node.get("hblood", 0), node.get("hmana", 0),
                   node.get("hrad", 0), node.get("uses", ""),
                   node.get("fall", "fall_item") if kind == "item" and droppable(node) else "",
                   *magazine(node), *condition(node), pickup_color(node), str(refresh_quick(node)).lower(), node.get("mess", ""),
                   *(node.get(k, 1) if tip == "a" else 1 for k in ("damage", "knock", "armor")),
                   ammo_fields.get("mod", 0) if ammo_fields.get("base") else "",
                   ammo_fields.get("pier", ""), ammo_fields.get("prec", ""),
                   ammo_fields.get("probiv", ""), ammo_fields.get("tipdam", ""),
                   burn, burn_seconds, node.get("sell", 0),
                   node.get("hpoison", 0), node.get("maxperk", 0), node.get("chdif", ""),
                   vault_tab(node), str(int(node.get("keep", 0)) > 0).lower(),
                   *stand.get(node, (0, 0)), node.get("text", ""))


HEADER = ("kind id tab category icon skill perk rank required_level ammo base price variant_price mass weapon_mass variant_mass paint heal min_medicine "
          "hp gradual cut organ organs blood mana radiation sound fall capacity cost reload_ticks charge_ticks "
          "reload_sound variant_capacity variant_cost variant_reload_ticks "
          "max_hp variant_max_hp det pickup_count circuit repair_eff pickup_color refresh_quick lesson "
          "ammo_damage ammo_knock ammo_armor ammo_modifier ammo_pier ammo_prec "
          "ammo_through ammo_kind ammo_burn ammo_burn_seconds sell poison perk_limit difficulty_card "
          "vault_tab keep stand_page stand_slot reading")


def strings(source):
    for node in ET.fromstring(source):
        if node.tag == "gui" and re.fullmatch(r"stand[0-8]", node.get("id", "")):
            yield ("gui", node.attrib["id"]), (node.findtext("n"), "")
            continue
        if node.tag == "info" and node.get("id") in {
            "noMoney", "noSell", "required", "noHeal", "persLevel", "noDrop1", "noTravel",
        }:
            yield ("info", node.attrib["id"]), (node.findtext("n"), "")
            continue
        if node.tag not in {"pip", "weapon", "armor", "item", "map"} or not node.get("id"):
            continue
        key = node.attrib["id"]
        if node.tag == "pip" and key == "zoom100":
            continue  # The four-way selector owns its label and key hints.
        binding = ",".join(node.get(f"s{i}") for i in range(1, 10) if node.get(f"s{i}"))
        if name := node.findtext("n"):
            yield (node.tag, key), (name.replace("[br]", "\n"), binding)
        if info := node.findtext("info"):
            info = re.sub(r"\[br\]|<br\s*/?>", "\n", info, flags=re.I)
            yield ("info_" + node.tag, key), (info, binding)
        # Invent.take looks up the item text by @mess, even for a weapon.
        if node.tag == "item" and (lesson := node.find("mess")) is not None:
            bindings = [lesson.get(f"s{i}") for i in range(1, 6) if lesson.get(f"s{i}")]
            yield ("lesson_title", key), (node.findtext("n").replace("[br]", "\n"), "")
            yield ("lesson", key), (lesson.text.replace("[br]", "\n"), ",".join(bindings))
