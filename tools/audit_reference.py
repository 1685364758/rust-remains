"""Offline source inventory. Counts source records, never feature completion."""
import argparse
import csv
import hashlib
import re
from collections import Counter
from pathlib import Path
from xml.etree import ElementTree as ET


ROOT = Path(__file__).resolve().parents[1]
INPUT = ROOT / ".build" / "import"
MANIFEST = INPUT / "manifest.csv"
OUT = ROOT / ".build" / "reference"
LANGUAGES = ("zh", "en", "ru")
TEXT_FILES = {f"text_{lang}.xml" for lang in LANGUAGES}


def verified(data, row):
    if hashlib.sha256(data).hexdigest() != row["sha256"]:
        raise ValueError(f"unexpected source data in {row['path']}")
    return data


def source(name):
    """Read a single staged asset against the same manifest as the bulk import."""
    with MANIFEST.open(encoding="utf-8-sig", newline="") as stream:
        row, = (r for r in csv.DictReader(stream) if r["path"] == f"DLC/{name}")
    return verified((INPUT / name).read_bytes(), row)


def read_checked(base, manifest):
    """Check staged inputs against the files accepted for this build."""
    files = {}
    with manifest.open(encoding="utf-8-sig", newline="") as stream:
        for row in csv.DictReader(stream):
            path = row["path"]
            if not path.startswith("DLC/"):
                continue
            name = path[4:]
            if not (name == "pfeUI.swf" or name in TEXT_FILES
                    or name.startswith("Rooms/") and name.endswith(".xml")):
                continue
            if name in files or Path(name).is_absolute() or ".." in Path(name).parts:
                raise ValueError(f"invalid or duplicate manifest entry {path}")
            files[name] = verified((base / name).read_bytes(), row)
    return files


def tables(swf):
    if swf[:3] != b"FWS" or int.from_bytes(swf[4:8], "little") != len(swf):
        raise ValueError("expected the supplied uncompressed SWF")
    data, = (block for block in re.findall(rb"<all>.*?</all>", swf, re.S)
             if b"<unit id='training'" in block[:128])
    game, = re.findall(rb"<game>.*?</game>", swf, re.S)
    # Both tables contain disabled editor comments with invalid XML syntax.
    return (ET.fromstring(re.sub(rb"<!--.*?-->", b"", data, flags=re.S)),
            ET.fromstring(game.replace(b'<! act="control off"/>', b"")))


def xml(name, data):
    try:
        return ET.fromstring(data)
    except ET.ParseError as exc:
        raise ValueError(f"{name}: {exc}") from exc


def add(rows, scope, kind, owner, name):
    key = scope, kind, owner, name
    if not name or key in rows:
        raise ValueError(f"missing or duplicate reference key {key!r}")
    rows.add(key)


def has_alternate(node):
    """PipBuck adds one preview for a weapon with a second stat block."""
    return node.tag == "weapon" and node.get("tip") != "0" and node.find("char[2]") is not None


def definitions(data, game):
    rows = set()
    for node in data:
        name = node.attrib["id"]
        if node.tag == "back" and not name and set(node.attrib) == {"id", "n"}:
            add(rows, "editor", "heading", "", node.attrib["n"])
            continue
        scope = "auxiliary" if node.tag == "weapon1" else "data"
        layer = node.attrib["ed"] if node.tag == "mat" else ""
        add(rows, scope, node.tag, layer, name)
        if has_alternate(node):
            add(rows, "variant", "weapon", "1", name)
    for node in game:
        scope = "auxiliary" if node.tag == "land1" else "game"
        add(rows, scope, node.tag, "", node.attrib["id"])
    return rows


def audit(files):
    data, game = tables(files["pfeUI.swf"])
    rows = definitions(data, game)
    maps = {Path(path).stem: xml(path, blob) for path, blob in files.items()
            if path.startswith("Rooms/")}
    used = {land.attrib["file"] for land in game.findall("land")}
    if missing := used - maps.keys():
        raise ValueError(f"missing region files {sorted(missing)}")
    goods = {name for scope, kind, _, name in rows
             if scope == "data" and kind in {"item", "armor", "weapon"}}
    props = {name for scope, kind, _, name in rows
             if scope == "data" and kind in {"obj", "unit"}}
    for vendor in game.findall("vendor"):
        for offer in vendor.findall("buy"):
            key = offer.attrib["id"]
            if key.split("^")[0] not in goods:
                raise ValueError(f"unknown vendor entry {key}")
            add(rows, "game", "offer", vendor.attrib["id"], key)
    counts = Counter()
    for stem, tree in maps.items():
        scope = "map" if stem in used else "editor" if stem == "z_shablon" else "auxiliary"
        for room in tree.findall("room"):
            name = room.attrib["name"]
            add(rows, scope, "room", stem, name)
            if stem not in used:
                continue
            # Object codes repeat across rooms. Background sprites can repeat
            # even inside one room and have no persistent instance identity.
            owner = f"{stem}/{name}"
            for obj in room.findall("obj"):
                add(rows, scope, "object", owner, obj.attrib["code"])
                if obj.attrib["id"] not in props:
                    raise ValueError(f"{owner} unknown object {obj.attrib['id']}")
                for item in obj.findall("item"):
                    if item.attrib["id"].split("^")[0] not in goods:
                        raise ValueError(f"{owner} unknown item {item.attrib['id']}")
                    counts["authored loot entries"] += 1
            for back in room.findall("back"):
                if ("data", "back", "", back.attrib["id"]) not in rows:
                    raise ValueError(f"{owner} unknown background {back.attrib['id']}")
                counts["placed backgrounds"] += 1
    for lang in LANGUAGES:
        name = f"text_{lang}.xml"
        native = xml(name, files[name])
        # Multiple entries under one text key are valid.
        counts[f"{lang} top-level text entries"] = len(native)
    return rows, counts


def write_report(output, rows, counts):
    output.mkdir(parents=True, exist_ok=True)
    with (output / "source.csv").open("w", encoding="utf-8-sig", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(("scope", "kind", "owner", "id"))
        writer.writerows(sorted(rows))
    for (group, kind), count in sorted(Counter(row[:2] for row in rows).items()):
        print(group, kind, count)
    for name, count in sorted(counts.items()):
        print(name, count)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, default=INPUT)
    parser.add_argument("--output", type=Path, default=OUT)
    args = parser.parse_args()
    write_report(args.output, *audit(read_checked(args.input, args.input / MANIFEST.name)))
