"""Reference inventory invariants and regression checks for the supplied build."""
import hashlib
import io
from collections import Counter
from pathlib import Path
import unittest
from unittest.mock import Mock, patch
from xml.etree import ElementTree as ET

from tools import audit_reference as reference
from tools import audit_inventory, stage_loot, stage_quests, stage_room, stage_story


class ReferenceKeys(unittest.TestCase):
    def test_names_are_scoped_to_kind_and_material_layer(self):
        data = ET.fromstring("""
            <all>
              <item id="pinkslime"/><weapon id="pinkslime"/>
              <mat ed="1" id="A"/><mat ed="2" id="A"/>
              <back id="" n="section"/>
            </all>""")
        game = ET.fromstring("""
            <game><quest id="event"/><npc id="event"><quest id="event"/></npc></game>""")
        self.assertEqual(reference.definitions(data, game), {
            ("data", "item", "", "pinkslime"),
            ("data", "weapon", "", "pinkslime"),
            ("data", "mat", "1", "A"),
            ("data", "mat", "2", "A"),
            ("editor", "heading", "", "section"),
            ("game", "quest", "", "event"),
            ("game", "npc", "", "event"),
        })

    def test_duplicate_definitions_and_empty_keys_fail(self):
        for nodes in [
            '<item id="x"/><item id="x"/>',
            '<mat ed="2" id="A"/><mat ed="2" id="A"/>',
            '<back id="" n="not a heading" x="1"/>',
            '<unit id=""/>',
        ]:
            with self.subTest(nodes=nodes), self.assertRaises(ValueError):
                reference.definitions(ET.fromstring(f"<all>{nodes}</all>"), ET.Element("game"))

    def audit_fixture(self, room_xml, offers=""):
        data = ET.fromstring("""
            <all><obj id="box"/><back id="wall"/><weapon id="named"/></all>""")
        game = ET.fromstring(f"""
            <game>
              <land id="first" file="shared"/><land id="second" file="shared"/>
              <vendor id="a"><buy id="named^1"/>{offers}</vendor>
              <vendor id="b"><buy id="named^1"/></vendor>
            </game>""")
        files = {
            "pfeUI.swf": b"",
            "Rooms/shared.xml": f"<all>{room_xml}</all>".encode(),
            **dict.fromkeys(reference.TEXT_FILES, b"<all/>"),
        }
        with patch.object(reference, "tables", return_value=(data, game)):
            return reference.audit(files)

    def test_instances_belong_to_rooms_offers_belong_to_vendors(self):
        rows, counts = self.audit_fixture("""
            <room name="left">
              <obj id="box" code="copy"><item id="named^1"/></obj>
              <back id="wall"/><back id="wall"/>
            </room>
            <room name="right"><obj id="box" code="copy"/></room>""")
        for room in ("left", "right"):
            self.assertIn(("map", "object", f"shared/{room}", "copy"), rows)
        for vendor in ("a", "b"):
            self.assertIn(("game", "offer", vendor, "named^1"), rows)
        self.assertEqual(counts["authored loot entries"], 1)
        self.assertEqual(counts["placed backgrounds"], 2)

    def test_duplicates_in_the_same_owner_fail(self):
        for room, offers in [
            ('<room name="r"/><room name="r"/>', ""),
            ('<room name="r"><obj id="box" code="c"/><obj id="box" code="c"/></room>', ""),
            ('<room name="r"/>', '<buy id="named^1"/>'),
        ]:
            with self.subTest(room=room, offers=offers), self.assertRaises(ValueError):
                self.audit_fixture(room, offers)

    def test_unknown_variant_reports_room_and_item(self):
        with self.assertRaisesRegex(ValueError, r"shared/left.*missing\^1"):
            self.audit_fixture("""
                <room name="left"><obj id="box" code="x">
                  <item id="named^1"/><item id="missing^1"/>
                </obj></room>""")


class SourceIntegrity(unittest.TestCase):
    def test_same_size_substitution_fails_the_manifest_check(self):
        expected = hashlib.sha256(b"original").hexdigest()
        manifest = Mock()
        manifest.open.side_effect = lambda **_: io.StringIO(f"path,sha256\nDLC/pfeUI.swf,{expected}\n")
        with patch.object(reference, "MANIFEST", manifest), patch.object(Path, "read_bytes", return_value=b"modified"):
            with self.assertRaisesRegex(ValueError, r"DLC/pfeUI\.swf"):
                reference.read_checked(Path("input"), manifest)
            with self.assertRaisesRegex(ValueError, r"DLC/pfeUI\.swf"):
                reference.source("pfeUI.swf")


@unittest.skipUnless(reference.INPUT.is_dir(), "local Steam 1.04 source files not installed")
class Steam104(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = reference.read_checked(reference.INPUT, reference.MANIFEST)
        cls.data, cls.game = reference.tables(cls.files["pfeUI.swf"])
        cls.symbols, _ = audit_inventory.graphics(cls.files["pfeUI.swf"])

    def rooms(self, maps):
        return list(stage_room.selection(self.game, self.files.__getitem__, maps))

    def test_unnamed_weapon_variants_follow_the_localized_name(self):
        for lang in reference.LANGUAGES:
            names = stage_room.loot_names(self.data, self.files[f"text_{lang}.xml"])
            self.assertEqual(names["weapon", "lightning^1"][0],
                             names["weapon", "lightning"][0] + " - II")
            self.assertNotEqual(names["weapon", "spear^1"][0],
                                names["weapon", "spear"][0] + " - II")

    def props(self, room, land=None, xp=0):
        fields = stage_room.PROP_FIELDS.split()
        return [dict(zip(fields, row, strict=True))
                for row in stage_room.objects(self.data, room, xp, land)]

    def scripts(self, selected):
        active = {(land.get("file"), room.get("name")) for land, room, _ in selected}
        return stage_story.scripts(self.game, self.files, active)

    def quests(self, selected):
        return stage_quests.stage(self.game, {land for land, _, _ in selected},
                                  [room for _, room, _ in selected], lambda *_: None, set())

    def line_counts(self, ids):
        for lang in reference.LANGUAGES:
            rows = stage_story.text_rows(self.files[f"text_{lang}.xml"], lang, ids)
            yield Counter(row[0] for row in rows if row[4])

    def test_authored_items_and_container_rolls_are_independent(self):
        selected = self.rooms([
            ("rooms_begin", "room_2_1", "room_1_2"),
        ])
        pools = {code: pool for _, room, _ in selected
                 for code, pool in stage_loot.containers(self.data, room)}
        items = [(code, item, count) for _, room, _ in selected
                 for code, item, count in stage_room.loot_records(self.data, room)]
        for (_, room, _), reward in zip(selected, ("shok", "p9mm"), strict=True):
            box = room.find("obj[@cont='*']").attrib["code"]
            self.assertNotIn(box, pools)
            self.assertIn((box, reward, 1), items)
        tools, = (code for code, pool in pools.items() if pool == "instr")
        self.assertIn((tools, "mont", 1), items)
        self.assertIn((tools, "aero", 100), items)
        choices = list(stage_loot.pool_entries(self.data, selected))
        self.assertEqual({c.worth for c in choices if c.group == "weapon"}, {2, 3})
        self.assertNotIn("paint", {c.group for c in choices})  # Stage 3 and later.

    def test_interaction_traps_preserve_room_overrides(self):
        selected = self.rooms([
            ("rooms_begin", "room_1_1", "room_1_4", "room_0_2"),
            ("rooms_surf", "room_8_1"),
        ])
        traps = {}
        for land, room, name in selected:
            for prop in self.props(room, land):
                if prop["id"] in ("safe", "term3"):
                    traps[name] = (prop["trap_base"], prop["trap_fixed"],
                                   prop["trap_chance"], prop["trap_alarm_chance"])
        self.assertEqual(traps, {
            "room_1_1": (1, 1, "", 0.4),
            "room_1_4": (0, 0, "", 0),
            "room_0_2": (1, 0, "0.3", 1),
            "surf/room_8_1": (2, 0, "0.6", 0.4),
        })

    def test_garage_investigation_unlocks_the_camp_conversation(self):
        selected = self.rooms([
            ("rooms_core", "all"), ("rooms_garages", "all"), ("rooms_rbl", "all")])
        steps, ids, _, choices, _ = self.scripts(selected)
        quests = self.quests(selected)
        self.assertTrue({"storyMeet", "storyMane"}.issubset(quests))

        def inspection(land, room):
            prop, = (p for p in self.props(room, land, xp=100) if p["all_action"] == "see")
            return prop

        land, room = next((land, room) for land, room, _ in selected
                          if room.find("obj[@id='brspr']") is not None)
        wreck = inspection(land, room)
        camp = inspection(self.game.find("land[@id='random_sewer']"),
                          ET.fromstring(self.files["Rooms/rooms_prob.xml"]).find("room[@name='camp']"))
        self.assertEqual((wreck["label"], int(wreck["time"])), ("obj/brspr", 60))
        self.assertEqual(camp["label"], "map/camp")
        topic, = (c for c in choices if c[1] == "vendor_bar_mane")
        actions = [(s, act, val, n) for s, _, act, val, _, n, _ in steps]
        self.assertIn(("npc/mainframe2/storyDial3", "openland", "garages", ""), actions)
        self.assertIn((wreck["script"], "trigger", topic[2], "1"), actions)
        self.assertIn((f"npc/{topic[0]}/{topic[1]}", "openland", "random_mane", ""), actions)
        for lines in self.line_counts(ids):
            self.assertEqual([lines[key] for key in ("meetDial1", "meetDial2", topic[1])],
                             [18, 5, 32])

    def test_tower_to_canter_and_rangers_keeps_the_first_encounter_in_order(self):
        selected = self.rooms([
            (f"rooms_{key}", "all")
            for key in ("surf", "mtn", "rbl", "way", "covert", "canter", "src", "minst")
        ])
        steps, ids, actors, choices, combatants = self.scripts(selected)
        self.assertIn("steel", actors)
        profiles = stage_story.support(self.data, actors, combatants, self.symbols)
        self.assertEqual([row[0] for row in profiles], ["calam"])
        quests = self.quests(selected)
        self.assertTrue({"storyMane", "storyCanter", "patientHeal", "hydroPon", "storyHome", "collectDatast",
                         "storyRanger", "storyHelpCamp", "storyHelpCovert", "collectPowerArmor"}
                        .issubset(quests))
        ministry = [item for item in selected if item[0].get("id") == "minst"]
        terminals = [code for land, room, _ in ministry
                     for code, pool in stage_loot.containers(self.data, room, land) if pool == "info"]
        disc, = (p for p in stage_loot.pool_entries(self.data, ministry) if p.id == "datast")
        self.assertGreaterEqual(len(terminals) * disc.count, 8)

        def sequence(script):
            return [(action, value) for key, _, action, value, *_ in steps if key == script]

        trigger, = (topic[2] for topic in choices if topic[:2] == ("calam2", "dialCanter1"))
        handoff = sequence("mtn/take/amul_al")
        self.assertLess(handoff.index(("trigger", trigger)), handoff.index(("quest", "storyCanter")))
        self.assertIn(("openland", "random_canter"), sequence("npc/calam2/dialCanter1"))
        self.assertEqual(sequence("zebraWay")[1:4], [
            ("dialog", "dialZebra1"), ("trigger", "encounter_way"), ("gotoland", "covert")
        ])
        self.assertIn(("openland", "src"), sequence("canterRangers"))
        self.assertIn(("quest", "hydroPon"), sequence("npc/steel/dialCanter6"))
        boss_room, = (room for land, room, _ in selected if land.get("file") == "rooms_minst" and room.get("name") == "bossnecr1")
        rewards = list(stage_room.loot_records(self.data, boss_room))
        owner, = (code for code, key, n in rewards if key == "blackbook" and n == 1)
        self.assertIn((owner, "key_necr", 1), rewards)
        gates = {topic[:2]: topic[2] for topic in choices}
        self.assertEqual(sequence("minst/take/blackbook")[1:-1], [
            ("stage", "storyCanter"), ("stage", "storyCanter"), ("dialog", "dialMinst2"),
            ("quest", "storyHome"), ("trigger", gates["comm", "dialMinst3"])
        ])
        self.assertEqual(sequence("npc/comm/dialMinst3")[2:6], [
            ("stage", "storyHome"), ("showstage", "storyHome"),
            ("quest", "storyRanger"), ("trigger", gates["steel", "dialRanger1"])
        ])
        self.assertEqual([int(s[5]) for s in steps if s[0] == "npc/steel/dialRanger1"
                          and s[2] == "showstage"], [2, 8])
        for lines in self.line_counts(ids):
            self.assertEqual([lines[k] for k in ("maneDialAmul", "dialCanter1", "dialZebra1",
                                                 "dialCanter5", "dialCanter6", "dialMinst1",
                                                 "dialMinst2", "dialMinst3", "dialRanger1")],
                             [6, 25, 14, 23, 7, 17, 5, 26, 32])

    def test_ranger_alarm_defeat_and_campaign_handoffs(self):
        selected = self.rooms([
            ("rooms_src", "all"), ("rooms_rbl", "all"), ("rooms_covert", "all"),
            ("random_mbase", "вход", "конец.зад"),
        ])
        steps, ids, actors, choices, combatants = self.scripts(selected)
        profiles = list(stage_story.support(self.data, actors, combatants, self.symbols))
        self.assertEqual([row[1] for row in profiles if row[0] == "steel2"],
                         ["antidrak", "robomlau"])
        quests = self.quests(selected)
        self.assertIn("collectMotiv", quests)
        leader, = (p for land, room, _ in selected if land.get("id") == "random_mbase"
                   for p in self.props(room, land) if p["label"] == "cold")
        self.assertEqual((leader["alarm"], leader["dialogue"], leader["exclude_trigger"]),
                         ("rangerStory3", "rangerStoryOk", "cold_death"))
        actions = {(key, action, value) for key, _, action, value, *_ in steps}
        self.assertIn(("npc/steel/dialReadyToGo", "gotoland", "random_mbase"), actions)
        self.assertIn(("rangerStory1", "ai", "agro"), actions)
        self.assertIn(("rangerStory2", "trigger", "mbase_visited"), actions)
        self.assertIn((leader["alarm"], "dialog", "dialRanger4"), actions)
        self.assertIn((leader["dialogue"], "trigger", leader["exclude_trigger"]), actions)
        self.assertIn((leader["dialogue"], "passed", ""), actions)
        gates = {topic[:2]: topic[2] for topic in choices}
        for topic in [("steel", "dialReadyToGo"), ("vendor_armor", "vendor_armor_quest3")]:
            self.assertIn(("npc/steel/dialRanger1", "trigger", gates[topic]), actions)
        self.assertEqual(gates["steel", "dialRanger5"], leader["exclude_trigger"])
        self.assertIn(("npc/askari2/dialRanger9", "quest", "storyHelpCovert"), actions)
        self.assertIn(("npc/vendor_armor/dialRanger8", "quest", "storyHelpCamp"), actions)
        self.assertEqual({s[5] for s in steps if s[2:4] == ("stage", "storyRanger")},
                         set("12345678"))
        for lines in self.line_counts(ids):
            self.assertEqual([lines[f"dialRanger{n}"] for n in range(1, 10)],
                             [32, 5, 6, 7, 15, 7, 13, 11, 9])

    def test_battle_support_uses_the_held_variant_and_internal_rocket(self):
        _, _, actors, _, combatants = self.scripts(self.rooms([("rooms_pis", "all")]))
        profiles = {(who, key): (symbol, bullet) for who, key, _, symbol, bullet, _
                    in stage_story.support(self.data, actors, combatants, self.symbols)}
        self.assertEqual(profiles["calam6", "anti"], ("visanti_1", "visualBullet"))
        self.assertEqual(profiles["steel3", "robomlau"], ("", "visbulrocket"))

    def test_bunker_reuses_base_templates_and_requires_its_own_supplies(self):
        selected = self.rooms([
            ("src", "all"), ("rbl", "all"), ("nio", "all"), ("raiders", "all"),
            ("core", "all"), ("mtn", "all"), ("minst", "all"),
            ("random_mbase", "вход1", "конец", "конец.зад", "конец1"),
        ])
        steps, _, _, choices, _ = self.scripts(selected)
        self.assertIn(("steel", "dialRanger6", "cold_death"), [c[:3] for c in choices])
        self.assertIn(("npc/steel/dialRanger6", "openland", "bunker"),
                      [(s[0], s[2], s[3]) for s in steps])
        self.assertIn(("vendor_sr", "vendor_sr_bunker", "bunker"),
                      [(c[0], c[1], c[4]) for c in choices])
        guards = []
        for land, room, _ in selected:
            if land.get("id") != "random_mbase":
                continue
            props = self.props(room, land)
            doors = {p["group"] for p in props if p["kind"] == "door" and p["group"]}
            for actor in (p for p in props if p["kind"] == "creature" and p["script"]):
                group, = (s[5] for s in steps if s[0] == actor["script"] and s[2:4] == ("allact", "open"))
                self.assertIn(group, doors)
                guards.append(actor["id"])
        self.assertCountEqual(guards, ("bossdron", "ranger3", "sentinel"))
        lands = {land for land, _, _ in selected}
        rooms = [room for _, room, _ in selected]
        self.assertNotIn("collectBbatt", stage_quests.stage(self.game, lands, rooms, lambda *_: None, set()))
        lands.add(self.game.find("land[@id='bunker']"))
        tables = {}
        quests = stage_quests.stage(self.game, lands, rooms,
                                    lambda file, _, rows: tables.update({file: list(rows)}), set())
        self.assertTrue({"collectAlc", "collectBbatt"}.issubset(quests))
        self.assertTrue({"enclArmor", "collectTech"}.isdisjoint(quests))
        self.assertEqual(sum(int(s[7]) for s in tables["quest_stages.csv"] if s[0] == "collectAlc"), 7250)
        self.assertIn(("collectBbatt", "money", "2500", 0), tables["quest_rewards.csv"])

    def test_workshop_council_and_headquarters_form_one_quest_path(self):
        selected = self.rooms([
            ("src", "all"), ("rbl", "all"), ("covert", "all"), ("workshop", "all"), ("hql", "all"),
        ])
        steps, ids, _, topics, _ = self.scripts(selected)
        gates = {topic[:2]: topic for topic in topics}
        actions = {(key, action, value, index) for key, _, action, value, _, index, _ in steps}
        self.assertIn(("npc/vendor_armor/vendor_armor_help1", "openland", "workshop", ""), actions)
        self.assertEqual([(s[1], s[2], s[3] or s[4]) for s in steps if s[0] == "workshopIn"],
                         [(0, "off", "this"), (0, "dialog", "dialHelpCamp1"),
                          (30, "close", "elpanel1"), (0, "dialog", "dialHelpCamp2")])
        self.assertIn(("helpCampOk", "showstage", "storyHelpCamp", "3"), actions)
        self.assertEqual(gates["vendor_armor", "vendor_armor_help2"][5:7], ("storyHelpCamp", "3"))
        self.assertIn(("npc/vendor_armor/vendor_armor_help2", "trigger",
                       gates["askari2", "dialHelpCovert1"][2], "1"), actions)
        self.assertIn(("npc/askari2/dialHelpCovert1", "goto", "-1 1", ""), actions)
        self.assertIn(("sovietStory", "goto", "1 0", ""), actions)
        self.assertEqual(gates["steel", "dialHelpCovert2"][5:7], ("storyHelpCovert", "3"))
        self.assertIn(("npc/steel/dialHelpCovert2", "openland", "hql", ""), actions)
        self.assertIn(("hqlIn", "stage", "storyHelpCovert", "4"), actions)
        self.assertIn(("zebraKill", "stage", "storyHelpCovert", "5"), actions)
        props = [p for land, room, _ in selected if land.get("id") == "hql"
                 for p in self.props(room, land)]
        chief, = (p for p in props if p["label"] == "centurion")
        self.assertEqual(chief["dialogue"], "zebraKill")
        self.assertEqual(Counter(p["kind"] for p in props if p["lock_key"] == "key_zebra"),
                         {"door": 2, "container": 1})
        self.assertEqual(gates["askari2", "dialHelpCovert3"][5:7], ("storyHelpCovert", "7"))
        self.assertEqual(gates["velvet", "dialHelpCovert4"][5:7], ("storyHelpCovert", "8"))
        self.assertIn(("npc/velvet/dialHelpCovert4", "quest", "storyEncl", ""), actions)
        for lines in self.line_counts(ids):
            self.assertEqual([lines[f"dialHelpCamp{n}"] for n in range(1, 5)], [4, 3, 3, 4])
            self.assertEqual([lines[f"dialHelpCovert{n}"] for n in range(1, 5)], [2, 9, 6, 40])

    def test_residents_share_line_banks_without_overriding_quiet_traders(self):
        selected = self.rooms([("src", "all"), ("rbl", "all")])
        profiles = stage_room.voice_profiles(self.data, self.game, selected)
        people = {obj.get("npc"): profiles.get(obj.get("code"))
                  for _, room, _ in selected for obj in room.findall("obj[@npc]")}
        self.assertEqual(people["vendor_sr"], ("vendor", "quiet"))
        self.assertEqual(people["vendor_weapon"], ("vendor", "resident"))
        self.assertEqual(people["vendor_medic"], ("doctor", "resident"))
        self.assertIsNone(people["autodoc"])
        for lang in reference.LANGUAGES:
            root = ET.fromstring(self.files[f"text_{lang}.xml"])
            counts = Counter(key.rsplit("/", 1)[0] for (_, key), _ in
                             stage_room.remarks(root, profiles, set()))
            for key in ("vendor/neutral", "vendor/vse", "doctor/neutral", "child/neutral", "ponpon/neutral"):
                bank, action = key.split("/")
                source = root.findall(f"replic/rep[@id='{bank}'][@act='{action}']/r")
                self.assertEqual(counts[key], len(source))
                self.assertGreater(counts[key], 0)

    def test_room_water_level_preserves_local_pools_and_matches_art(self):
        from tools import export_room

        wet = stage_room.TILE_FIELDS.split().index("water")
        # Entirely submerged, a high pool above a flood, and local pools only.
        for land, name, count in (("surf", "room_10_3", 1200), ("nio", "room_3_1", 686),
                                  ("begin", "room_0_1", 42)):
            room = ET.fromstring(self.files[f"Rooms/rooms_{land}.xml"]).find(f"room[@name='{name}']")
            physics = {tile[:2] for tile in stage_room.decode_tiles(self.data, room) if tile[wet]}
            grid = export_room.decode(room, self.data.findall("mat"))
            water = {(x, y) for y, row in enumerate(grid) for x, cell in enumerate(row) if cell.water}
            self.assertEqual(len(water), count)
            self.assertEqual(physics, water)

    def test_cover_uses_material_layer_and_box_prototype(self):
        # O and S are walls as a base but provide cover as overlays.
        # A subsequent beam or water layer must not clear their cover.
        room = ET.fromstring("<room><a>O._O-._S*.S</a></room>")
        tiles = [dict(zip(stage_room.TILE_FIELDS.split(), row, strict=True))
                 for row in stage_room.decode_tiles(self.data, room)]
        self.assertEqual([cell["cover"] for cell in tiles], [0, 1, 1, 0])
        for key in ("niche1", "box", "table", "trash"):
            ET.SubElement(room, "obj", id=key, code=key, x="0", y="0")
        self.assertEqual([(p["body"], int(p["cover"])) for p in self.props(room)],
                         [(0, 1), (1, 2), (1, 3), (1, 0)])

    def test_steam_26511491_records(self):
        rows, counts = reference.audit(self.files)
        sizes = Counter(row[:2] for row in rows)
        # Exact source inventory for this manifest. The two test lands and the
        # editor template are not additional playable map definitions.
        self.assertEqual(sizes["game", "land"], 31)
        self.assertEqual(sizes["game", "quest"], 58)
        self.assertEqual(sizes["game", "scr"], 55)
        self.assertEqual(sizes["game", "offer"], 477)
        self.assertEqual(sizes["map", "room"], 694)
        self.assertEqual(sizes["auxiliary", "room"], 3)
        self.assertEqual(sizes["editor", "room"], 1)
        self.assertEqual(sizes["map", "object"], 22153)
        self.assertEqual(counts["authored loot entries"], 186)
        self.assertEqual(counts["placed backgrounds"], 28194)
        self.assertEqual(counts["zh top-level text entries"], 2608)
        self.assertEqual(counts["en top-level text entries"], 2605)
        for kind, total in (("item", 500), ("weapon", 213), ("mat", 67), ("back", 174)):
            self.assertEqual(sizes["data", kind], total, kind)
        for kind in ("item", "weapon"):
            self.assertIn(("data", kind, "", "pinkslime"), rows)

    def test_removing_real_diary_definition_invalidates_camp_loot(self):
        # Work on a fresh in-memory parse. No original bytes or hashes change.
        data, game = reference.tables(self.files["pfeUI.swf"])
        diary = data.find("item[@id='diary']")
        self.assertIsNotNone(diary)
        data.remove(diary)
        with patch.object(reference, "tables", return_value=(data, game)):
            with self.assertRaisesRegex(ValueError, r"rooms_prob/camp.*diary"):
                reference.audit(self.files)


if __name__ == "__main__":
    unittest.main()
