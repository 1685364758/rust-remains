import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from tools.stage_room import translations


class TranslationTest(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "overrides.csv"
        self.source = b'<assets><txt id="tip" s1="keyRun"><n>Run with @1</n></txt><obj id="tip"><n>Switch</n></obj></assets>'
        self.keys = {("txt", "tip"), ("obj", "tip")}

    def compile_with(self, rows):
        self.path.write_text("kind,id,text\n" + rows, encoding="utf-8")
        return translations(self.source, self.keys, self.path)

    def test_localized_override_preserves_binding_and_namespace(self):
        self.assertEqual(self.compile_with("txt,tip,按住 @1 奔跑。"), [
            ("obj", "tip", "Switch", ""),
            ("txt", "tip", "按住 @1 奔跑。", "keyRun"),
        ])
        self.assertEqual(translations(self.source, {("obj", "tip")}, self.path),
                         [("obj", "tip", "Switch", "")])

    def test_retiring_a_menu_tip_keeps_its_neighbors_source_ids(self):
        extra = {("advice", str(i)): (str(i), "") for i in range(3)}
        self.path.write_text("kind,id,text\nadvice,1,", encoding="utf-8")
        self.assertEqual(translations(self.source, set(), self.path, extra),
                         [("advice", "0", "0", ""), ("advice", "1", "", ""),
                          ("advice", "2", "2", "")])
        with self.assertRaises(ValueError):
            self.compile_with("obj,tip,")

    def test_item_numbers_and_derived_titles_follow_localization(self):
        data = ET.fromstring("""<data>
            <item id="fruit" perk="growth"/>
            <perk id="growth"><textvar s1="8%" s10="15%"/></perk>
            <item id="s_fruit" tip="scheme"/>
        </data>""")
        extra = {("item", "fruit"): ("Fruit", ""), ("pip", "recipe"): ("Recipe", ""),
                 ("info_item", "fruit"): ("#1 @1", "keyRun")}
        self.path.write_text("kind,id,text\nitem,fruit,Plum\ninfo_item,fruit,#10 @1 #1", encoding="utf-8")
        rows = translations(self.source, {("item", "s_fruit")}, self.path, extra, items=data)
        self.assertIn(("item", "s_fruit", "Recipe «Plum»", ""), rows)
        self.assertIn(("info_item", "fruit", "[15%] @1 [8%]", "keyRun"), rows)
        data.find("perk").remove(data.find("perk/textvar"))
        with self.assertRaisesRegex(ValueError, "missing #10"):
            translations(self.source, set(), self.path, extra, items=data)

    def test_reject_ambiguous_names_and_placeholder_drift(self):
        for row in ["txt,wrong,@1", "obj,tip,A\nobj,tip,B", "txt,tip,Run", "txt,tip,@2"]:
            with self.subTest(row=row), self.assertRaises(ValueError):
                self.compile_with(row)
