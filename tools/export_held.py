"""Render the equipped idle poses from 1.04. Run python -B -m tools.export_held.

Keep a sharp registered body. The runtime draws the player's aura behind it,
using a separate, identically registered mask for named kor sublayers.
"""
import argparse
import csv
import struct
from collections import Counter

from PIL import Image

from .audit_inventory import tags, weapon_model
from .audit_reference import OUT, ROOT, tables
from .export_details import (HEIGHT, LEFT, STAGE, TOP, WIDTH, ZOOM, crop,
                             export_frames, graphics, place, sprite, tag)
from .export_hud import instance_name
from .export_room import Movie, source


WORK = STAGE / "held"
DEST = ROOT / ".build/reference/art/held"


def posture(node):
    if node.get("tip") == "1":
        mode = {"0": "swing", "1": "point", "2": "center"}[node.get("mtip", "0")]
        geometry = node.find("phis")
        length = float(geometry.get("long", 50))
        inset = float(geometry.get("minlong", length))
        return mode, length, inset
    return ("toss" if node.get("tip") == "4" else "follow"), 0, 0


def models(data, movie, names, *, include_fallback=True):
    nodes = {n.attrib["id"]: n for n in data.findall("weapon")}
    views = {}
    found = set()
    with (OUT / "inventory.csv").open(encoding="utf-8", newline="") as stream:
        for row in csv.DictReader(stream):
            name = row["id"]
            if row["kind"] != "weapon" or row["preview"] != "model" or names and name not in names:
                continue
            found.add(name)
            node = nodes[name]
            variant = int(row["variant"])
            held, fallback = weapon_model(node, variant, movie.symbols)
            # 1.04 has matching symbols here. Reject a future panel-only vico
            # instead of silently displaying that portrait on the character.
            if held not in movie.symbols or held != row["symbol"] or row["frame"] != "1":
                raise ValueError(f"missing held mapping for {name} variant {variant}")
            if fallback and not include_fallback:
                continue
            prop = posture(node)
            if views.setdefault(held, prop) != prop:
                raise ValueError(f"different held poses for {held}")
    if names - found:
        raise ValueError(f"no held appearance for {sorted(names - found)}")
    return dict(sorted(views.items()))


def kor_layer(movie, number):
    """UnitPon.weaponLevit uses only the named placement when present."""
    layer = None
    for code, body in tags(movie.sprites[number], 4):
        if code == 1:
            break
        if code in (26, 70) and instance_name(code, body) == "kor":
            if layer is not None or body[0] & 1 or not body[0] & 2:
                raise ValueError(f"unsupported kor layer {number}")
            depth, = struct.unpack_from("<H", body, 2 if code == 70 else 1)
            layer = depth, tag(code, body)
    return layer


def export(names):
    raw = source("pfeUI.swf")
    movie = Movie("pfeUI", raw)
    data, _ = tables(raw)
    views = models(data, movie, names)
    definitions, freeze, bounds, next_id = graphics(raw, movie)
    timeline = []
    origins = []
    count = 0

    def render(number, x, y):
        nonlocal count
        if timeline:
            timeline.append(tag(28, struct.pack("<H", 1)))
        timeline.extend((place(number, x, y, 1, b"\0"), tag(1)))
        count += 1
        return count

    for symbol in views:
        number = movie.symbols[symbol]
        freeze(number)
        left, right, top, bottom = bounds(number)
        x = LEFT + round((WIDTH - left - right) / 2)
        y = TOP + round((HEIGHT - top - bottom) / 2)
        main = render(number, x, y)
        mask = None
        if layer := kor_layer(movie, number):
            definitions.append(sprite(next_id, layer[1]))
            mask = render(next_id, x, y)
            next_id += 1
        origins.append((x, y, main, mask))
    export_frames(WORK, definitions, timeline, count)
    (DEST / "mask").mkdir(parents=True, exist_ok=True)
    rows = []
    masks = []
    for symbol, (x, y, main, mask) in zip(views, origins, strict=True):
        image, left, top = crop(WORK, main, symbol)
        path = f"{symbol}-1.png"
        image.save(DEST / path)
        if mask is not None:
            # Keep the full body's crop. Cropping kor independently shifts
            # the glow relative to the visible prop during rotation.
            dx, dy = round((left - LEFT) * ZOOM), round((top - TOP) * ZOOM)
            with Image.open(WORK / f"{mask}.png") as source_image:
                alpha = source_image.convert("RGBA").getchannel("A")
            region = alpha.crop((dx, dy, dx + image.width, dy + image.height))
            if not region.getbbox() or region.histogram()[1:] != alpha.histogram()[1:]:
                raise ValueError(f"empty or clipped kor mask: {symbol}")
            if region.tobytes() != image.getchannel("A").tobytes():
                output = Image.new("RGBA", image.size, (255, 255, 255, 0))
                output.putalpha(region)
                output.save(DEST / "mask" / path)
                masks.append((path,))
        geometry = (image.width / ZOOM, image.height / ZOOM, x - left, y - top)
        rows.append((symbol, 1, path, *(round(v, 6) for v in geometry), *views[symbol]))
    with (DEST / "index.csv").open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("symbol", "frame", "path", "width", "height", "anchor_x", "anchor_y",
                         "pose", "length", "inset"))
        writer.writerows(rows)
    with (DEST / "masks.csv").open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("path",))
        writer.writerows(masks)
    print("Exported", len(rows), "held images and", len(masks), "kor masks",
          dict(Counter(v[0] for v in views.values())))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("names", nargs="*", help="optional subset of base inventory names")
    export(set(parser.parse_args().names))
