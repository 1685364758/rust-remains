"""Inventory detail provenance, including name collisions and alternate art."""
import unittest
from xml.etree import ElementTree as ET

from tools import audit_inventory as inventory
from tools.audit_inventory import Detail, detail
from tools.audit_reference import source


class DetailSources(unittest.TestCase):
    def test_label_absence_and_unresolved_model_are_distinct(self):
        item = ET.fromstring('<item id="shared" tip="stuff"/>')
        equipment = ET.fromstring('<weapon id="shared" tip="1"/>')
        self.assertEqual(detail(item, 0, {}, {}), Detail("absent"))
        self.assertEqual(detail(equipment, 0, {}, {"shared": 4}),
                         Detail("unresolved", "visshared"))
        self.assertEqual(detail(equipment, 0, {"visp10mm": 1}, {"shared": 4}),
                         Detail("model", "visp10mm", 1))
        self.assertEqual(detail(item, 0, {}, {"shared": 4}), Detail("label", "itemIco", 4))

    def test_variant_can_have_dedicated_art_or_share_the_base(self):
        node = ET.fromstring('<weapon id="sample" tip="2"><vis icomult="1.5"/></weapon>')
        symbols = {"vissample": 1, "visp10mm": 3}
        base = Detail("model", "vissample", 1, 1.5)
        self.assertEqual(detail(node, 1, symbols, {}), base)
        symbols["vissample_1"] = 2
        self.assertEqual(detail(node, 0, symbols, {}), base)
        self.assertEqual(detail(node, 1, symbols, {}), Detail("model", "vissample_1", 1, 1.5))

    def test_icon_override_takes_priority_over_model_and_label(self):
        node = ET.fromstring("""
            <weapon id="sample" tip="1">
              <vis vweap="base" vico="portrait"/><vis vweap="alt"/>
            </weapon>""")
        symbols = {"base": 1, "alt": 2, "portrait": 3}
        self.assertEqual(detail(node, 1, symbols, {"sample": 12}),
                         Detail("model", "portrait", 1))
        del symbols["portrait"]
        symbols["vissample"] = 4
        self.assertEqual(detail(node, 1, symbols, {}), Detail("model", "vissample", 1))

    def test_same_name_keeps_two_roles_but_can_share_art(self):
        data = ET.fromstring("""
            <all>
              <item id="shared" tip="e"/>
              <weapon id="shared" tip="4"><vis icomult="2"/></weapon>
            </all>""")
        rows = list(inventory.inventory(data, {"visshared": 1}, {"shared": 7}))
        self.assertCountEqual([(row[0], row[3]) for row in rows],
                              [("item", "throwable"), ("weapon", "equipment")])
        for row in rows:
            self.assertEqual(row[5:], Detail("model", "visshared", 1, 2))


@unittest.skipUnless(inventory.INPUT.is_dir(), "local Steam 1.04 source files not installed")
class SteamInventory(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        swf = source("pfeUI.swf")
        cls.data, _ = inventory.tables(swf)
        cls.symbols, sprites = inventory.graphics(swf)
        cls.icons = inventory.labels(sprites[cls.symbols["itemIco"]])
        cls.drops = inventory.labels(sprites[cls.symbols["visualItem"]])
        cls.rows = list(inventory.inventory(cls.data, cls.symbols, cls.icons))
        cls.views = {row[:3]: Detail(*row[5:]) for row in cls.rows}

    def test_all_source_keys_survive_collisions_and_variants(self):
        self.assertEqual(len(self.rows), len(self.views), "duplicate inventory key")
        keys = {kind: {n.attrib["id"] for n in self.data.findall(kind)}
                for kind in ("item", "weapon", "armor")}
        self.assertEqual(len(keys["item"] & keys["weapon"]), 32)
        for kind, expected in keys.items():
            self.assertEqual({name for tag, name, v in self.views if tag == kind and v == 0},
                             expected)
        alternates = {("weapon", n.attrib["id"], 1)
                      for n in self.data.findall("weapon") if n.find("char[2]") is not None}
        self.assertEqual(len(alternates), 71)
        self.assertEqual({key for key in self.views if key[2]}, alternates)

    def test_world_art_is_never_a_detail_label_fallback(self):
        # The two clips even assign different frame numbers to the same label.
        self.assertNotEqual(self.icons["kogit"], self.drops["kogit"])
        self.assertEqual(self.views["item", "kogit", 0],
                         Detail("label", "itemIco", self.icons["kogit"]))
        self.assertIn("money", self.drops)
        self.assertNotIn("money", self.icons)
        self.assertEqual(self.views["item", "money", 0], Detail("absent"))

    def test_explicit_visual_and_dedicated_or_shared_variants(self):
        self.assertNotIn("vistest", self.symbols)
        self.assertEqual(self.views["weapon", "test", 0], Detail("model", "visp10mm", 1))
        self.assertNotIn("viswquest1", self.symbols)
        self.assertEqual(self.views["weapon", "wquest1", 0], Detail("model", "visp308c", 1))
        self.assertEqual(self.views["weapon", "anti", 1], Detail("model", "visanti_1", 1))
        self.assertNotIn("visacidgun_1", self.symbols)
        self.assertEqual(self.views["weapon", "acidgun", 1], self.views["weapon", "acidgun", 0])


if __name__ == "__main__":
    unittest.main()
