"""Render inventory previews from the supplied 1.04 UI with headless FFDec.

Run python -B -m tools.export_details after tools.audit_inventory. The PNGs
include the original glow. x, y and info_y are visPipInv page coordinates.
Multiply width and height by the catalog scale when drawing the cropped art.
"""
import csv
import struct
import subprocess
from collections import Counter
from dataclasses import dataclass
from functools import cache

from PIL import Image

from .audit_inventory import labels, rect_size, tags
from .audit_reference import OUT, ROOT
from .export_hud import children, find_child, instance_name
from .export_room import Movie, placements, rect, source, u16


STAGE = ROOT / ".build/reference/work/detail-art"
DEST = ROOT / ".build/reference/art/details"
ZOOM = 3
# An isolated stage around the detail area, with room for the outer glow.
LEFT, TOP, WIDTH, HEIGHT = 630, 120, 280, 260


def tag(code, body=b""):
    return struct.pack("<HI", code * 64 + 63, len(body)) + body


def bits(*fields):
    data = length = 0
    for size, value in fields:
        if not -(1 << (size - 1)) <= value < (1 << size):
            raise ValueError("SWF field out of range")
        data = data << size | value & ((1 << size) - 1)
        length += size
    return (data << (-length % 8)).to_bytes((length + 7) // 8, "big")


def place(number, x, y, scale, filters):
    fixed = round(scale * 65536)
    matrix = bits((1, 1), (5, 20), (20, fixed), (20, fixed), (1, 0),
                  (5, 16), (16, round((x - LEFT) * 20)), (16, round((y - TOP) * 20)))
    return tag(70, struct.pack("<BBHH", 6, 1, 1, number) + matrix + filters)


def sprite(number, layers):
    return tag(39, struct.pack("<HH", number, 1) + layers + tag(1) + tag(0))


def label_layers(movie, number):
    """itemIco replaces a graphic at a depth, inheriting its old transform."""
    layers = {}
    for code, body in tags(movie.sprites[number], 4):
        if code == 28:
            del layers[u16(body)]
        elif code == 26:
            depth = u16(body[1:])
            if body[0] == 3:
                previous = layers[depth]
                body = previous[:3] + body[3:5] + previous[5:]
            elif body[0] not in (6, 22):
                raise ValueError("unexpected itemIco placement")
            layers[depth] = body
        elif code == 1:
            yield b"".join(tag(26, body) for _, body in sorted(layers.items()))
        elif code != 43:
            raise ValueError(f"unexpected itemIco tag {code}")


@dataclass(frozen=True)
class Detail:
    symbol: str
    frame: int
    scale: float
    preview: str


def selection(movie):
    frames = labels(movie.sprites[movie.symbols["itemIco"]])
    selected = {}
    counts = Counter()
    with (OUT / "inventory.csv").open(encoding="utf-8", newline="") as file:
        for row in csv.DictReader(file):
            mode = row["preview"]
            counts[mode] += 1
            if mode not in ("label", "model"):
                if mode == "unresolved":
                    print("Unresolved inventory preview:", row["id"], row["symbol"])
                continue
            view = Detail(row["symbol"], int(row["frame"]), float(row["scale"]), mode)
            if mode == "label" and (view.symbol != "itemIco" or frames[row["id"]] != view.frame):
                raise ValueError(f"wrong label in inventory table: {row}")
            if mode == "model" and (view.frame != 1 or view.symbol not in movie.symbols):
                raise ValueError(f"unresolved model in inventory table: {row}")
            if selected.setdefault((view.symbol, view.frame), view) != view:
                raise ValueError(f"inconsistent preview scale: {row}")
    print("Catalog:", dict(counts))
    return [selected[key] for key in sorted(selected)]


def graphics(data, movie):
    # Retain the original bitmap fills and the exact first-frame placements,
    # including nested color transforms. No ABC or frame scripts are copied.
    definitions = []
    shapes = {}
    edges = {}
    next_id = max(*movie.symbols.values(), *movie.shapes, *movie.sprites) + 1
    for code, body in tags(data):
        if code in (6, 8, 20, 21, 35, 36):
            if code != 8:  # JPEGTables has no character ID.
                next_id = max(next_id, u16(body) + 1)
            definitions.append(tag(code, body))
        elif code in (2, 22, 32, 83):
            shapes[u16(body)] = tag(code, body)
            if code == 83:  # DefineShape4 has separate un-stroked EdgeBounds.
                pos = 2 + rect_size(body[2])
                edges[u16(body)] = rect(body[pos:])

    @cache
    def freeze(number):
        if number in shapes:
            definitions.append(shapes[number])
            return
        layers = []
        for code, body in tags(movie.sprites[number], 4):
            if code == 1:
                break
            if code in (26, 70):
                layers.append(tag(code, body))
            elif code != 43:
                raise ValueError(f"unknown nested timeline tag {code} on {number}")
        for child, _ in placements(movie.sprites[number], first_only=True):
            freeze(child)
        definitions.append(sprite(number, b"".join(layers)))

    @cache
    def bounds(number, unstroked=False):
        if number in shapes:
            if unstroked and number in edges:
                return edges[number]
            return movie.shapes[number]
        points = []
        for child, matrix in placements(movie.sprites[number], first_only=True):
            child_rect = bounds(child, unstroked)
            if child_rect is None:  # Empty markers have no drawable geometry.
                continue
            left, right, top, bottom = child_rect
            points.extend(matrix.apply(x, y) for x in (left, right) for y in (top, bottom))
        if points:
            xs, ys = zip(*points)
            return min(xs), max(xs), min(ys), max(ys)

    return definitions, freeze, bounds, next_id


def render(data, movie, views):
    definitions, freeze, bounds, next_id = graphics(data, movie)
    page = movie.symbols["visPipInv"]
    panel = children(movie, page)
    _, ico = find_child(panel, "ico")
    item, label = find_child(panel, "item")
    item_filters, = (body.split(b"item\0", 1)[1] for code, body in tags(movie.sprites[page], 4)
                     if code == 70 and body[1] == 1 and instance_name(code, body) == "item")
    # PipPage.itemTrans is the identity. itemFilter is GlowFilter(0x00ff88,1,3,3,3,1).
    model_filters = struct.pack("<BB4BIIHB", 1, 2, 0, 255, 136, 255, 3 << 16, 3 << 16, 3 << 8, 33)
    layers = list(label_layers(movie, item))
    timeline, captions = [], []
    for view in views:
        if timeline:
            timeline.append(tag(28, struct.pack("<H", 1)))
        if view.preview == "label":
            number = next_id
            next_id += 1
            movie.sprites[number] = struct.pack("<HH", number, 1) + layers[view.frame - 1] + tag(1) + tag(0)
            _, _, top, bottom = bounds(number)
            timeline.append(place(number, label.x, label.y, view.scale, item_filters))
            captions.append(label.y + (bottom - top) * view.scale + 25)
        else:
            number = movie.symbols[view.symbol]
            left, right, top, bottom = bounds(number)
            x0, _, y0, _ = bounds(number, True)
            # PipPage.setIco scales the horizontal getRect offset only.
            x = ico.x + 140 - (x0 + (right - left) / 2) * view.scale
            timeline.append(place(number, x, ico.y - y0, view.scale, model_filters))
            captions.append(ico.y + (bottom - top) * view.scale + 10)
        freeze(number)
        timeline.append(tag(1))

    export_frames(STAGE, definitions, timeline, len(views))
    return captions


def export_frames(stage, definitions, timeline, count):
    header = bits((5, 16), (16, 0), (16, WIDTH * 20), (16, 0), (16, HEIGHT * 20))
    movie_data = b"".join((header, struct.pack("<HH", 30 * 256, count),
                           tag(69, bytes(4)), *definitions, *timeline, tag(0)))
    stage.mkdir(parents=True, exist_ok=True)
    file = stage / "details.swf"
    file.write_bytes(b"FWS\x0a" + struct.pack("<I", len(movie_data) + 8) + movie_data)
    with (stage / "export.log").open("wb") as log:
        subprocess.run([
            "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar", ROOT / ".tool/ffdec/ffdec.jar",
            "-ignorebackground", "-zoom", str(ZOOM), "-format", "frame:png", "-export", "frame",
            stage, file,
        ], stdout=log, stderr=log, check=True)
    if b"SEVERE:" in (stage / "export.log").read_bytes():
        raise ValueError("FFDec reported malformed artwork. Check the export log.")


def crop(stage, index, key):
    with Image.open(stage / f"{index}.png") as source_image:
        page = source_image.convert("RGBA")
    box = page.getchannel("A").getbbox()
    if not box or min(box[:2]) <= 0 or box[2] >= page.width or box[3] >= page.height:
        raise ValueError(f"empty or clipped preview: {key}")
    return page.crop(box), LEFT + box[0] / ZOOM, TOP + box[1] / ZOOM


def compile_details():
    data = source("pfeUI.swf")
    movie = Movie("pfeUI", data)
    views = selection(movie)
    captions = render(data, movie, views)
    DEST.mkdir(parents=True, exist_ok=True)
    rows = []
    for i, (view, info_y) in enumerate(zip(views, captions, strict=True), 1):
        preview, x, y = crop(STAGE, i, view)
        path = f"{view.symbol}-{view.frame}.png"
        preview.save(DEST / path)
        unit = ZOOM * view.scale
        coords = (preview.width / unit, preview.height / unit, x, y, info_y)
        rows.append((view.symbol, view.frame, path, *(round(n, 6) for n in coords)))
    with (DEST / "index.csv").open("w", encoding="utf-8", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(("symbol", "frame", "path", "width", "height", "x", "y", "info_y"))
        writer.writerows(rows)
    print("Exported", len(rows), "distinct inventory previews")


if __name__ == "__main__":
    compile_details()
