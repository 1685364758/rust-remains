"""Resolve inventory detail sources from the verified 1.04 UI, without rendering."""
import csv
import struct
import zlib
from collections import Counter
from typing import NamedTuple

from .audit_reference import INPUT, MANIFEST, OUT, definitions, has_alternate, read_checked, tables


def unpack_swf(data, name="movie"):
    """Verify the declared size after decompression, keeping the SWF header."""
    if len(data) < 9 or data[:3] not in (b"FWS", b"CWS"):
        raise ValueError(f"invalid SWF header for {name}")
    if data.startswith(b"CWS"):
        try:
            data = b"FWS" + data[3:8] + zlib.decompress(data[8:])
        except zlib.error as exc:
            raise ValueError(f"invalid compressed SWF for {name}") from exc
    if len(data) != int.from_bytes(data[4:8], "little") or len(data) < 9:
        raise ValueError(f"SWF length mismatch for {name}")
    return data


def rect_size(first_byte):
    """A SWF RECT stores a five-bit width followed by four signed coordinates."""
    return (5 + 4 * (first_byte >> 3) + 7) // 8


def tags(blob, at=None):
    """Read a whole SWF or a headerless timeline at an explicit offset."""
    if at is None:
        blob = unpack_swf(blob)
        # Header, FrameSize, FrameRate and FrameCount.
        at = 8 + rect_size(blob[8]) + 4
    while at + 2 <= len(blob):
        header, = struct.unpack_from("<H", blob, at)
        at += 2
        code, size = divmod(header, 64)
        if size == 63:
            if at + 4 > len(blob):
                raise ValueError("truncated SWF tag length")
            size, = struct.unpack_from("<I", blob, at)
            at += 4
        if at + size > len(blob):
            raise ValueError("truncated SWF tag")
        if code == 0:
            return
        yield code, blob[at:at + size]
        at += size
    raise ValueError("missing SWF End tag")


def graphics(swf):
    symbols = {}
    sprites = {}
    for code, body in tags(swf):
        if code == 39:  # DefineSprite
            number, = struct.unpack_from("<H", body)
            sprites[number] = body
        elif code == 76:  # SymbolClass
            count, = struct.unpack_from("<H", body)
            pos = 2
            for _ in range(count):
                number, = struct.unpack_from("<H", body, pos)
                end = body.index(b"\0", pos + 2)
                name = body[pos + 2:end].decode()
                if name in symbols:
                    raise ValueError(f"duplicate symbol {name}")
                symbols[name] = number
                pos = end + 1
    return symbols, sprites


def labels(sprite):
    frame = 1
    result = {}
    for code, body in tags(sprite, 4):
        if code == 1:  # ShowFrame
            frame += 1
        elif code == 43:  # FrameLabel
            name = body.partition(b"\0")[0].decode()
            if name in result:
                raise ValueError(f"duplicate frame label {name}")
            result[name] = frame
    if frame - 1 != int.from_bytes(sprite[2:4], "little"):
        raise ValueError("inconsistent sprite frame count")
    return result


class Detail(NamedTuple):
    preview: str
    symbol: str = ""
    frame: int = 0
    scale: float = 1


def weapon_model(node, variant, symbols):
    """Weapon.getVisParam and Res.getClass return a class or the stock fallback."""
    base = "vis" + node.attrib["id"]
    model = base + (f"_{variant}" if variant else "")
    for index, option in enumerate(node.findall("vis")):
        if index in (0, variant):
            model = option.get("vweap", model)
    if model in symbols:
        return model, False
    if base not in symbols and "visp10mm" in symbols:
        return "visp10mm", True
    return base, False


def detail(node, variant, symbols, frames):
    """PipPage.infoItem / setIco. Only the detail panel, never drop sprites."""
    name = node.attrib["id"]
    tip = node.get("tip")
    if node.tag == "item" and (name.startswith("s_") or tip == "a"):
        return Detail("hidden")
    if node.tag == "armor" and tip != "3":
        return Detail("outfit")
    if node.tag == "weapon" and tip == "0":
        return Detail("internal")
    if node.tag != "weapon" or tip == "5":
        if name in frames:
            return Detail("label", "itemIco", frames[name])
        return Detail("absent")

    # PipPage.setIco starts with the equipped class. A panel-only vico
    # replaces it and, if absent from the SWF, retries the ordinary base class.
    symbol, _ = weapon_model(node, variant, symbols)
    vis = node.find("vis")
    base = vis.attrib if vis is not None else {}
    if "vico" in base:
        icon = base["vico"]
        symbol = icon if icon in symbols else "vis" + name
    if symbol not in symbols:
        return Detail("unresolved", symbol)
    return Detail("model", symbol, 1, float(base.get("icomult", 1)))


def inventory(data, symbols, frames):
    weapons = {n.attrib["id"]: n for n in data.findall("weapon")}
    for node in data:
        kind = node.tag
        if kind not in {"item", "armor", "weapon"}:
            continue
        name = node.attrib["id"]
        tip = node.get("tip")
        source = node
        if kind == "item":
            role = {"e": "throwable", "spell": "spell_item"}.get(tip, "stack")
            if tip == "e":
                source = weapons[name]
                if source.get("tip") != "4":
                    raise ValueError(f"invalid throwable {name}")
            if tip == "spell" and weapons[name].get("spell") != "1":
                raise ValueError(f"invalid spell {name}")
        elif kind == "armor":
            role = "accessory" if tip == "3" else "outfit"
        elif tip == "0":
            role = "internal"
        elif node.get("spell") == "1":
            role = "spell"
        else:
            role = "equipment"
        for variant in range(2 if has_alternate(node) else 1):
            view = detail(source, variant, symbols, frames)
            yield (kind, name, variant, role, node.get("alicorn", "0"), *view)


def records(swf):
    data, game = tables(swf)
    definitions(data, game)
    symbols, sprites = graphics(swf)
    frames = labels(sprites[symbols["itemIco"]])
    return sorted(inventory(data, symbols, frames))


def main():
    rows = records(read_checked(INPUT, MANIFEST)["pfeUI.swf"])
    OUT.mkdir(parents=True, exist_ok=True)
    with (OUT / "inventory.csv").open("w", encoding="utf-8", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(("kind", "id", "variant", "role", "alicorn",
                         "preview", "symbol", "frame", "scale"))
        writer.writerows(rows)
    print(len(rows), "definitions including variants", dict(Counter(row[5] for row in rows)))
    for row in rows:
        if row[5] == "unresolved":
            print("unresolved", *row[:3], row[6])


if __name__ == "__main__":
    main()
