import csv
import hashlib
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from tools.audit_reference import read_checked
from tools.import_sources import FILES as SOURCES, stage


def movie(body=b"\0"):
    return b"FWS\x0a" + (len(body) + 8).to_bytes(4, "little") + body


ROOM = "Rooms/rooms_begin.xml"
FILES = {name: movie() if name.endswith(".swf") else b"<all/>" for name in SOURCES}
FILES["pfeUI.swf"] = movie(b"<all><unit id='training'/></all>"
                           b"<game><land id='first' file='rooms_begin'/></game>")
FILES[ROOM] = b"<all/>"


class ImportSources(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.output = self.root / "import"
        self.manifest = self.output / "manifest.csv"
        self.baseline = self.root / "baseline.csv"
        with self.baseline.open("w", encoding="utf-8", newline="") as stream:
            rows = csv.writer(stream)
            rows.writerow(("path", "bytes", "sha256"))
            for name, data in FILES.items():
                rows.writerow((f"DLC/{name}", len(data), hashlib.sha256(data).hexdigest()))

    def archive(self, entries):
        path = self.root / "game.zip"
        with ZipFile(path, "w") as archive:
            for name, data in entries.items():
                archive.writestr(name, data)
        return path

    def test_steam_prefers_dlc_and_checks_against_imported_bytes(self):
        game = self.root / "game"
        dlc = game / "DLC"
        (dlc / "Rooms").mkdir(parents=True)
        (game / "pfeUI.swf").write_bytes(b"launcher")
        for name, data in FILES.items():
            (dlc / name).write_bytes(data)
        updated = b"<all><room name='entrance'/></all>"
        (dlc / ROOM).write_bytes(updated)
        stage(game, output=self.output, baseline=self.baseline)
        self.assertEqual(read_checked(self.output, self.manifest)[ROOM], updated)
        (self.output / ROOM).write_bytes(FILES[ROOM])
        with self.assertRaises(ValueError):
            read_checked(self.output, self.manifest)

    def test_zip_stages_only_known_files_from_one_wrapped_source(self):
        for prefix in ("game/", "download/game/DLC/"):
            with self.subTest(prefix=prefix):
                entries = {prefix + name: data for name, data in FILES.items()}
                entries[prefix + "launcher.exe"] = b"ignored"
                entries["../pfeUI.swf"] = b"ignored"
                entries["/other/pfeUI.swf"] = b"ignored"
                if prefix.endswith("DLC/"):
                    entries["download/game/pfeUI.swf"] = b"old"
                stage(self.archive(entries), output=self.output, baseline=self.baseline)
                self.assertEqual((self.output / "pfeUI.swf").read_bytes(), FILES["pfeUI.swf"])
                paths = {p.relative_to(self.output).as_posix()
                         for p in self.output.rglob("*") if p.is_file()}
                self.assertEqual(paths, {*FILES, "manifest.csv"})
                self.assertFalse((self.root / "pfeUI.swf").exists())

    def test_invalid_sources_preserve_previous_import(self):
        stage(self.archive(FILES), output=self.output, baseline=self.baseline)
        manifest = self.manifest.read_bytes()
        missing = {"game/DLC/pfeUI.swf": b"next", "game/" + ROOM: b"old"}
        two_roots = {f"{folder}/{name}": b"next" for folder in ("a", "b") for name in FILES}
        duplicate = {**FILES, ROOM.upper(): b"other"}
        bad_xml = {**FILES, ROOM: b"<broken>"}
        bad_swf = {**FILES, "sprite.swf": b"wrong"}
        for entries in (missing, two_roots, duplicate, bad_xml, bad_swf):
            with self.subTest(entries=entries):
                path = self.archive(entries)
                with self.assertRaises(ValueError):
                    stage(path, output=self.output, baseline=self.baseline)
                self.assertEqual(self.manifest.read_bytes(), manifest)
                self.assertEqual(read_checked(self.output, self.manifest)[ROOM], FILES[ROOM])

    def test_check_only_leaves_import_and_export_cache_untouched(self):
        cache = self.root / "reference"
        original = self.archive(FILES)
        stage(original, output=self.output, baseline=self.baseline, cache=cache)
        cache.mkdir()
        marker = cache / "terrain.bin"
        marker.write_bytes(b"cached")
        stage(original, output=self.output, baseline=self.baseline, cache=cache)
        self.assertTrue(marker.exists())
        updated = self.archive({**FILES, ROOM: b"<all />"})
        stage(updated, output=self.output, baseline=self.baseline, cache=cache, check_only=True)
        self.assertTrue(marker.exists())
        self.assertEqual(read_checked(self.output, self.manifest)[ROOM], FILES[ROOM])
        stage(updated, output=self.output, baseline=self.baseline, cache=cache)
        self.assertFalse(marker.exists())

    def test_rejects_input_inside_replaced_directory(self):
        self.output.mkdir()
        source = self.archive(FILES).rename(self.output / "source.zip")
        with self.assertRaisesRegex(ValueError, "outside"):
            stage(source, output=self.output, baseline=self.baseline)
        self.assertTrue(source.is_file())
