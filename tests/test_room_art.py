"""Room export invariants. No Java process or original game needed for unit tests."""
import unittest
import zlib
from dataclasses import replace
from xml.etree import ElementTree as ET

from tools import export_room as art


def signed(value, bits):
    return f"{value % (1 << bits):0{bits}b}"


class Registration(unittest.TestCase):
    def test_backing_joins_across_materials_without_squaring_the_foreground(self):
        grid = [[art.Cell(back="outer") for _ in range(3)] for _ in range(3)]
        cell = grid[1][1] = art.Cell(front="wall", solid=True, back="inner")
        grid[0][0].door = True
        grid[2][1] = art.Cell()
        self.assertEqual(art.contour(grid, 1, 1, True), (5, 5, 5, 5))
        self.assertEqual(art.contour(grid, 1, 1, False), (1, 2, 3, 3))
        cell.solid = False
        self.assertEqual(art.contour(grid, 1, 1, False), (5, 5, 5, 5))
        self.assertEqual(art.contour(grid, 1, 1, False, sky=True), (1, 1, 3, 3))

    def test_partial_coverage_has_no_bright_fringe_outside_the_inner_rim(self):
        # A rounded concrete corner transitions through these coverages.
        wall = art.Image.new("RGBA", (24, 24), (160, 160, 160, 255))
        alpha = art.Image.new("L", wall.size)
        alpha.putdata(([0] * 7 + [6, 84, 209, 234] + [255] * 13) * 24)
        wall.putalpha(alpha)
        result = art.material_filter(wall, "potek")
        self.assertEqual(result.getchannel("A").tobytes(), alpha.tobytes())
        row = [result.getpixel((x, 12))[0] for x in range(7, 16)]
        self.assertEqual(row, sorted(row))
        self.assertLess(row[0], row[-1])

    def test_movie_tags_start_after_the_variable_frame_rect(self):
        # Three bits per coordinate put a 17-bit FrameSize in three bytes.
        timeline = b"\x40\0\0\0"  # ShowFrame, End
        body = b"\x18\0\0\0\x1e\x01\0" + timeline
        header = b"WS\x0a" + (len(body) + 8).to_bytes(4, "little")
        for movie in (b"F" + header + body, b"C" + header + zlib.compress(body)):
            self.assertEqual(list(art.tags(movie)), [(1, b"")])
        self.assertEqual(list(art.tags(timeline, 0)), [(1, b"")])
        self.assertEqual(list(art.tags(b"\x01\0\x01\0" + timeline, 4)), [(1, b"")])
        with self.assertRaisesRegex(ValueError, "truncated SWF tag length"):
            list(art.tags(b"\x7f\0\x03", 0))

    def test_lossless_swf_bitmaps_have_distinct_alpha_formats(self):
        header = b"\x01\0\x05\x01\0\x01\0"  # ID 1, format 5, 1 x 1
        block = header + zlib.compress(bytes([85, 5, 20, 85]))
        self.assertEqual(art.lossless(block).getpixel((0, 0)), (15, 60, 255, 85))
        self.assertEqual(art.lossless(block, alpha=False).getpixel((0, 0)), (5, 20, 85, 255))
        with self.assertRaisesRegex(ValueError, "malformed lossless"):
            art.lossless(header + zlib.compress(bytes(5)))

    def test_matrix_retains_rotation_reflection_and_registration_point(self):
        # SWF FIXED 16.16 values with signed twips for translations.
        binary = ("1" + signed(18, 5) + signed(-65536, 18) + signed(65536, 18)
                  + "1" + signed(17, 5) + signed(-32768, 17) + signed(16384, 17)
                  + signed(9, 5) + signed(-50, 9) + signed(120, 9))
        binary += "0" * (-len(binary) % 8)
        data = int(binary, 2).to_bytes(len(binary) // 8, "big")
        self.assertEqual(art.transform(data).apply(4, 2), (-6, 6))
        with self.assertRaisesRegex(ValueError, "truncated"):
            art.transform(data[:-1])

    def test_truncated_movie_and_shape_do_not_turn_into_empty_sprites(self):
        with self.assertRaisesRegex(ValueError, "length mismatch"):
            art.Movie("partial", b"FWS\x0f\x18\0\0\0\x12")
        with self.assertRaisesRegex(ValueError, "truncated"):
            art.rect(b"\xff")
        with self.assertRaisesRegex(ValueError, "truncated"):
            art.u16(b"\x01")

    def test_incomplete_room_is_rejected_before_rendering(self):
        with self.assertRaisesRegex(ValueError, "expected 48 cells"):
            art.decode(ET.fromstring("<room><a>_._.</a></room>"), [])
        row = ".".join("_" for _ in range(48))
        with self.assertRaisesRegex(ValueError, "expected 25 rows"):
            art.decode(ET.fromstring(f"<room><a>{row}</a></room>"), [])

    def test_template_role_does_not_open_indoor_wallpaper(self):
        for role, form in (("pass", 1), ("roof", 2), ("passroof", 0)):
            room = ET.fromstring(f'<room frame="A"><options tip="{role}"/></room>')
            opts = room.find("options").attrib
            self.assertEqual(art.backdrop_form(room, opts), 0)
            self.assertTrue(art.frame_cell(room, 20, 0, 48, 25, False))
            room.set("form", role)
            self.assertEqual(art.backdrop_form(room, opts), form)
            self.assertFalse(art.frame_cell(room, 20, 0, 48, 25, False))
            self.assertEqual(art.backdrop_form(room, {**opts, "backform": "3"}), 3)

    def test_windows_reveal_the_landscape_without_opening_the_roof(self):
        land = ET.fromstring('<land><options fon="clouds"/></land>')
        room = ET.fromstring('<room><options/><back id="window"/></room>')
        self.assertEqual(art.sky_for(land, room, {"window"}), "clouds")
        self.assertFalse(art.open_air(land, room))
        self.assertEqual(art.sky_for(land, room, set()), "")


@unittest.skipUnless((art.INPUT / "texture1.swf").exists(), "1.04 content not imported")
class SteamRoomArt(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        ui_data = art.source("pfeUI.swf")
        cls.ui = art.Movie("pfeUI", ui_data)
        cls.props = art.Movie("texture1", art.source("texture1.swf"))
        data, cls.game = art.tables(ui_data)
        room = ET.fromstring(art.source("Rooms/rooms_begin.xml")).find("room[@name='room_4_1']")
        cls.grid = art.decode(room, data.findall("mat"))

    def test_prop_geometry_and_open_states_use_source_labels(self):
        for name, expected in [
            ("wallcab", (-16, 16, -38, 2)),
            ("woodbox", (-30, 30, -60, 0)),
            ("platform1", (-60, 60, -40, 0)),
            ("knop1", (-12, 12, -40, 0)),
        ]:
            number = self.props.symbols["vis" + name]
            self.assertEqual(self.props.bounds(number, first_only=True), expected)
            self.assertEqual(self.props.bounds(number), expected)
            if name != "woodbox":
                self.assertEqual(art.labels(self.props.sprites[number])["open"], 2)
        button = self.props.sprites[self.props.symbols["visknop1"]]
        _, matrix = list(art.placements(button))[1]
        self.assertEqual(matrix.apply(0, 0), (0.25, -27.1))

    def test_ladders_use_actual_tile_front_frames(self):
        self.assertEqual(self.ui.bounds(self.ui.symbols["tileFront"]), (-5, 45, -30, 80))
        for x, y, stair, frame, shelf in [
            (40, 0, 1, 3, False),   # continuing through the ceiling
            (20, 4, 1, 4, True),    # freestanding right cap
            (23, 10, -1, 2, True),  # freestanding left cap
            (23, 11, -1, 1, False),
            (46, 10, 1, 3, True),   # existing beam suppresses the extra cap
        ]:
            cell = self.grid[y][x]
            self.assertEqual((cell.stair, cell.details, cell.shelf), (stair, ((frame, False),), shelf))

    def test_carving_a_framed_exit_exposes_both_beam_and_ladder(self):
        cell = replace(self.grid[10][46])
        beam = cell.beam
        self.assertTrue(beam)
        cell.frame("A")
        self.assertTrue(cell.solid)
        self.assertEqual((cell.front, cell.beam, cell.stair, cell.details), ("A", beam, 1, ((3, True),)))

    def test_ladder_in_front_of_steps_keeps_both_details(self):
        room = ET.fromstring(art.source("Rooms/rooms_stable.xml")).find("room[@name='коридор2']")
        data, _ = art.tables(art.source("pfeUI.swf"))
        cell = art.decode(room, data.findall("mat"))[23][4]
        self.assertEqual((cell.stair, cell.details), (-1, ((1, False), (10, True))))

    def test_pi_corridor_stays_indoors_but_authored_alicorn_room_stays_open(self):
        rooms = art.selection(self.game, art.source, [
            ("stable_pi", "комнаты", "комнаты_1", "конец"),
            ("rooms_mtn", "bossalicorn"),
        ])
        resolved = {}
        for land, room, _ in rooms:
            opts = land.find("options").attrib | room.find("options").attrib
            resolved[room.get("name")] = (opts["backwall"], art.backdrop_form(room, opts))
        self.assertEqual(resolved["комнаты"], ("tStConcrete", 0))
        self.assertEqual(resolved["комнаты_1"], ("tStPlates", 0))
        self.assertEqual(resolved["конец"], ("tTiles", 0))
        self.assertEqual(resolved["bossalicorn"], ("tWindows", 1))

    def test_exit_frame_preserves_authored_wall_and_exposed_wallpaper(self):
        for back in ("P", "R", ""):
            cell = art.Cell(back=back)
            cell.frame("A")
            self.assertEqual((cell.front, cell.back), ("A", back))

    def test_water_placement_and_level_are_preserved(self):
        self.assertEqual(sum(c.water for line in self.grid for c in line), 123)
        clip = self.ui.sprites[self.ui.symbols["tileVoda"]]
        number, matrix = next(art.placements(clip))
        left, _, top, _ = self.ui.bounds(number)
        self.assertEqual(matrix.apply(left, top), (0, 0))

    @unittest.skipUnless((art.STAGE / "pfeUI").is_dir(), "room frames not exported")
    def test_water_uses_both_depth_frames_and_no_opaque_fill(self):
        terrain = art.Terrain(self.ui, {}, {}, self.grid)
        _, water = terrain.details(0)
        self.assertEqual(water.getbbox(), (0, 440, 720, 880))
        self.assertEqual(water.getchannel("A").getextrema(), (0, 153))
        top = water.crop((200, 440, 240, 480))
        submerged = water.crop((200, 480, 240, 520))
        self.assertNotEqual(top.tobytes(), submerged.tobytes())
        self.assertEqual(water.getpixel((200, 439)), (0, 0, 0, 0))


if __name__ == "__main__":
    unittest.main()
