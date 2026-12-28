"""Import one Steam installation or ZIP. Only the selected data files are read."""
import argparse
import csv
import hashlib
import sys
from contextlib import contextmanager
from pathlib import Path, PureWindowsPath
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET
from zipfile import BadZipFile, ZipFile

from .audit_inventory import unpack_swf
from .audit_reference import INPUT, MANIFEST, OUT, ROOT, TEXT_FILES, audit, read_checked, write_report, xml


BASELINE = ROOT / "original/manifests/steam-26511491.csv"
FILES = {
    "pfeUI.swf", "lang.xml", *TEXT_FILES,
    "sprite.swf", "sprite1.swf", "texture.swf", "texture1.swf",
    "sound.swf", "sound_unit.swf", "sound_weapon.swf",
}


def wanted(name):
    return (name in FILES or
            (name.startswith("Rooms/") and name.endswith(".xml")) or
            (name.startswith("Music/") and name.endswith(".mp3")))


def game_directory(path):
    for folder in (path, path / "steamapps/common/Remains", path / "common/Remains", path / "Remains"):
        if (folder / "DLC").is_dir():
            return folder / "DLC"
        if (folder / "pfeUI.swf").is_file():
            return folder
    raise ValueError(f"cannot find Remains/DLC or pfeUI.swf in {path}")


def zip_members(archive, names):
    # A game archive can contain both the launcher files and a complete DLC tree.
    entries = [(PureWindowsPath(entry.filename), entry)
               for entry in archive.infolist() if not entry.is_dir()]
    roots = [key.parent for key, _ in entries if key.name.lower() == "pfeui.swf"
             and not key.anchor and ".." not in key.parts]
    roots = [root for root in roots if root.name.lower() == "dlc"] or roots
    if len(roots) != 1:
        raise ValueError(f"expected one game directory containing pfeUI.swf in ZIP, found {len(roots)}")
    selected = {roots[0] / name: name for name in names}
    members = {}
    for key, entry in entries:
        if key in selected:
            name = selected[key]
            if name in members:
                raise ValueError(f"duplicate ZIP member: {name}")
            members[name] = entry
    return members


@contextmanager
def inputs(path, names):
    if path.is_dir():
        folder = game_directory(path)
        yield {name: folder / name for name in names if (folder / name).is_file()}, Path.read_bytes
    else:
        with ZipFile(path) as archive:
            yield zip_members(archive, names), archive.read


def collect(path, baseline, dest):
    with baseline.open(encoding="utf-8-sig", newline="") as stream:
        expected = {r["path"][4:]: r for r in csv.DictReader(stream)
                    if r["path"].startswith("DLC/") and wanted(r["path"][4:])}
    with inputs(path, expected) as (members, read):
        if missing := expected.keys() - members.keys():
            raise ValueError("missing source files: " + ", ".join(sorted(missing)))
        with (dest / MANIFEST.name).open("w", encoding="utf-8", newline="") as stream:
            writer = csv.writer(stream)
            writer.writerow(("path", "bytes", "sha256"))
            for name, row in expected.items():
                if Path(name).anchor or ".." in Path(name).parts:
                    raise ValueError(f"invalid reference path: {name}")
                data = read(members[name])
                if not data:
                    raise ValueError(f"empty source file: {name}")
                digest = hashlib.sha256(data).hexdigest()
                if digest != row["sha256"]:
                    print(f"Warning: {name} differs from the reference build; checking compatibility.",
                          file=sys.stderr)
                # Destination paths come from the repository, never from an archive entry.
                target = dest / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
                writer.writerow((row["path"], len(data), digest))
    print(f"Read {len(expected)} source files from {path}")


def validate(folder):
    for name in sorted(FILES):
        if name.endswith(".swf"):
            unpack_swf((folder / name).read_bytes(), name)
    xml("lang.xml", (folder / "lang.xml").read_bytes())
    return audit(read_checked(folder, folder / MANIFEST.name))


def stage(path, *, output=INPUT, baseline=BASELINE, check_only=False, cache=None):
    """Build a complete candidate before replacing the last usable import."""
    if not check_only:
        for generated in (output, cache):
            if generated and path.resolve().is_relative_to(generated.resolve()):
                raise ValueError(f"move the source outside the generated directory {generated}")
        output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=None if check_only else output.parent) as tmp:
        candidate = Path(tmp) / "import"
        candidate.mkdir()
        collect(path, baseline, candidate)
        report = validate(candidate)
        if check_only:
            print("Source layout, SWF headers, XML and game references checked. No build files changed.")
            return

        # FFDec caches frames by symbol number. A different SWF can reuse
        # those numbers for different art, even with the same game version.
        manifest = output / MANIFEST.name
        if cache and cache.exists() and (not manifest.is_file() or
                manifest.read_bytes() != (candidate / MANIFEST.name).read_bytes()):
            cache.rename(Path(tmp) / "stale")
            print("Source changed. Rebuilding exported assets.")
        previous = Path(tmp) / "previous"
        if output.exists():
            output.rename(previous)
        try:
            candidate.rename(output)
        except OSError:
            if previous.exists():
                previous.rename(output)
            raise
        return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Steam library, Remains or DLC directory, or a ZIP file")
    parser.add_argument("--check-only", action="store_true")
    args = parser.parse_args()
    try:
        report = stage(args.source, check_only=args.check_only, cache=OUT)
        if not args.check_only:
            write_report(OUT, *report)
    except (OSError, BadZipFile, ValueError, KeyError, ET.ParseError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
