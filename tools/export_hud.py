"""Export status layers from the 1.04 visualGUI timeline. No text is rasterized.

Run python -B -m tools.export_hud after exporting the room art.
layout.csv records logical screen pixels and name/frame source rectangles.
"""
import csv
import math
import subprocess
from dataclasses import dataclass

from PIL import Image

from .audit_inventory import labels, tags
from .audit_reference import tables
from .export_room import INPUT, ROOT, Movie, placement_header, placements, source, u16
from .vector_shapes import Stream


STAGE = ROOT / ".build/reference/work/hud-work/shape"
OUT = ROOT / ".build/reference/art/hud"
RASTER = 3
FRAME_SCALE = 2


@dataclass(frozen=True)
class Layer:
    shape: int
    left: float
    top: float
    width: float
    height: float


def instance_name(tag, body):
    if not body[0] & 32:
        return None
    _, _, pos = placement_header(tag, body)
    stream = Stream(body, pos)
    if body[0] & 4:
        stream.matrix()
    if body[0] & 8:
        stream.cx()
    pos = stream.bit // 8
    if body[0] & 16:
        pos += 2
    return body[pos:body.index(b"\0", pos)].decode()


def children(movie, number):
    """Resolve the authored first-frame names and placements of a status clip."""
    sprite = movie.sprites[number]
    bodies = (instance_name(t, b) for t, b in tags(sprite, 4) if t in (26, 70) and b[0] & 2)
    return [(body, child, matrix) for body, (child, matrix)
            in zip(bodies, placements(sprite, first_only=True))]


def find_child(layers, name):
    entry, = ((n, m) for label, n, m in layers if label == name)
    return entry


def shape_layer(movie, number, transforms):
    while number not in movie.shapes:
        (_, number, matrix), = children(movie, number)
        transforms = (*transforms, matrix)
    left, right, top, bottom = movie.shapes[number]
    corners = [(left, top), (right, bottom)]
    for placement in reversed(transforms):
        if placement.skew_x or placement.skew_y or placement.sx <= 0 or placement.sy <= 0:
            raise ValueError(f"unexpected status layer transform on shape {number}")
        corners = [placement.apply(x, y) for x, y in corners]
    (left, top), (right, bottom) = corners
    return Layer(number, left, top, right - left, bottom - top)


def status_layers(movie):
    visual = children(movie, movie.symbols["visualGUI"])
    layers = {}
    for name, components in [
        ("hp", ["hp", "rad", "drad"]),
        ("mana", ["mana"]),
        ("xp", ["xp"]),
    ]:
        bar, placement = find_child(visual, name + "Bar")
        contents = children(movie, bar)
        for key in [*components, None]:
            child, matrix = find_child(contents, key)
            layers[key or name + "_frame"] = shape_layer(movie, child, (placement, matrix))
    marker, _ = find_child(visual, "levit_poss")
    layers["levit_poss"] = shape_layer(movie, marker, ())
    return layers


def extract(layers, extra=()):
    ids = sorted({layer.shape for layer in layers.values()}.union(extra))
    missing = [str(i) for i in ids if not (STAGE / f"{i}.png").exists()]
    if missing:
        STAGE.mkdir(parents=True, exist_ok=True)
        with (STAGE.parent / "shape.log").open("wb") as log:
            subprocess.run([
                "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar",
                ROOT / ".tool/ffdec/ffdec.jar", "-selectid", ",".join(missing),
                "-format", "shape:png", "-zoom", str(RASTER), "-export", "shape",
                STAGE, INPUT / "pfeUI.swf",
            ], stdout=log, stderr=log, check=True)


def atlas(writer, key, frames, names=None):
    """Keep authored timing, sharing identical frames and padding each tile for filtering."""
    w, h = frames[0].size
    unique = {}
    # Keep small status icons on a grid, not a strip taller than 4096 px.
    columns = math.ceil(math.sqrt(len(frames))) if names is not None else 1
    names = range(1, len(frames) + 1) if names is None else names
    for index, frame in zip(names, frames, strict=True):
        if frame.size != (w, h):
            raise ValueError(f"inconsistent {key} frame size")
        slot = unique.setdefault(frame.tobytes(), len(unique))
        writer.writerow((f"{key}/{index}", (slot % columns) * (w + 2),
                         (slot // columns) * (h + 2) + 1, w, h))
    rows = math.ceil(len(unique) / columns)
    strip = Image.new("RGBA", ((w + 2) * columns - 2, rows * (h + 2)))
    for pixels, slot in unique.items():
        frame = Image.frombytes("RGBA", (w, h), pixels)
        x, y = (slot % columns) * (w + 2), (slot // columns) * (h + 2)
        strip.paste(frame.crop((0, 0, w, 1)), (x, y))
        strip.paste(frame, (x, y + 1))
        strip.paste(frame.crop((0, h - 1, w, h)), (x, y + h + 1))
    strip.save(OUT / f"{key}.png")


def effect_icons(movie, raw, visual, writer):
    # The Pip-Buck exporter also uses these HUD placement helpers.
    from .export_pip import depth_frames, field, text_fields

    clip, _ = find_child(visual, "eff0")
    wrapper = children(movie, clip)
    icon, placement = find_child(wrapper, "vis")
    timeline = movie.sprites[icon]
    frames = list(depth_frames(timeline))
    layers = {}
    for name, index in labels(timeline).items():
        number, matrix = frames[index - 1]
        layers[name] = shape_layer(movie, number, (placement, matrix))
    extract(layers)

    # Keep a common registration point, including the empty area around
    # narrower shapes, so changing status never moves the counter.
    left = math.floor(min(layer.left for layer in layers.values()))
    top = math.floor(min(layer.top for layer in layers.values()))
    width = math.ceil(max(layer.left + layer.width for layer in layers.values())) - left
    height = math.ceil(max(layer.top + layer.height for layer in layers.values())) - top
    images = []
    for layer in layers.values():
        frame = Image.new("RGBA", (width * RASTER, height * RASTER))
        with Image.open(STAGE / f"{layer.shape}.png") as image:
            frame.alpha_composite(image.convert("RGBA"), (round((layer.left - left) * RASTER),
                                                          round((layer.top - top) * RASTER)))
        images.append(frame)
    atlas(writer, "effects", images, layers)

    text, offset = find_child(wrapper, "txt")
    x, y, w, h, size, color, align = field(text_fields(raw)[text], offset.x, offset.y)
    if (size, color, align) != (12, "00FF99", "left"):
        raise ValueError("unexpected effect timer style")
    writer.writerow(("effect_timer", x - left, y - top, w, h))
    # GUI.setEffects uses these named instances in numeric order.
    for name, number, pos in visual:
        if number == clip:
            index = int(name.removeprefix("eff"))
            writer.writerow((f"effect_slot/{index}", pos.x + left, pos.y + top, width, height))


def quick_items(movie, raw, visual, writer):
    """GUI.setItems reuses visualItem by exact frame, including the first-frame fallback."""
    from .export_pip import field, text_fields
    from .export_room import ZOOM, loot_frame
    from .stage_pip import droppable, quick_items as ordered_items
    from .vector_art import points
    from .vector_shapes import Movie as VectorMovie, Pack

    # GUI.setOtstup places textMana at the same origin as textItem until
    # an item is shown, when the client moves the status readout down.
    fields = text_fields(raw)
    _, origin = find_child(visual, "textItem")
    for key, group, name, tint in (
        ("quick_name", "textItem", "kolItem", "00FF99"),
        ("quick_status", "textMana", "mana", "9999FF"),
    ):
        clip, pos = find_child(visual, group)
        child, offset = find_child(children(movie, clip), name)
        x, y, w, h, size, color, align = field(fields[child], pos.x + offset.x, origin.y + offset.y)
        if (size, color, align) != (16, tint, "left"):
            raise ValueError(f"unexpected style on visualGUI.{group}.{name}")
        writer.writerow((key, x, y, w, h))

    clip, pos = find_child(visual, "vItem")
    frames = labels(movie.sprites[clip])
    data, _ = tables(raw)
    items = ordered_items(data)
    # A non-droppable item can have the same art as a droppable one.
    # Use the symbol and frame as identity, never a guessed substitute.
    assets = {}
    for item in items:
        if droppable(item):
            name = item.attrib["id"]
            assets.setdefault(loot_frame(movie, data, name), f"room/loot/{name}")
    vectors = VectorMovie(Pack(), raw)
    rows = []
    for item in items:
        name = item.attrib["id"]
        frame = frames.get(name, 1)
        art = assets[clip, frame]
        # Undo the tight crop in Artwork.loot so the original registration
        # point stays at (vItem.x, 70) even for asymmetric shapes.
        with Image.open(OUT.parent / f"{art}.png") as image:
            w, h = image.width / ZOOM, image.height / ZOOM
        xs, ys = zip(*points(vectors.pack, vectors.node(clip, frame)))
        x = pos.x + (min(xs) + max(xs) - w) / 2
        y = 70 + (min(ys) + max(ys) - h) / 2
        writer.writerow((f"quick_item/{name}", x, y, w, h))
        rows.append((name, art))
    with (OUT / "quick_item.csv").open("w", encoding="utf-8", newline="") as stream:
        aliases = csv.writer(stream)
        aliases.writerow(("id", "art"))
        aliases.writerows(rows)


def health(movie, visual, layers, writer):
    bar, _ = find_child(visual, "hpBar")
    contents = children(movie, bar)
    hp, matrix = find_child(contents, "hp")
    if find_child(contents, "healhp") != (hp, matrix):
        raise ValueError("expected the preview and HP bar to share their fill")
    # hp_bar2_165 stops on frame 1. Frame 19 only jumps back to frame 2.
    shapes = [shape for shape, _ in placements(movie.sprites[hp])]
    if len(shapes) != u16(movie.sprites[hp][2:]) - 1:
        raise ValueError("unexpected HP pulse timeline")
    extract(layers, shapes)
    gradients = []
    for shape in shapes:
        with Image.open(STAGE / f"{shape}.png") as source_image:
            image = source_image.convert("RGBA")
        # All columns of each vertical gradient are identical in the source.
        column = image.crop((0, 0, 1, image.height))
        if column.resize(image.size, Image.Resampling.NEAREST) != image:
            raise ValueError("HP fill is no longer a vertical gradient")
        gradients.append(column)
    atlas(writer, "hp", gradients)

    # blood_153 animates both a glow filter and additive alpha offsets.
    # Bake the filters at the artwork's native size, including their margin.
    blood, placement = find_child(visual, "blood")
    layer = shape_layer(movie, blood, (placement,))
    timeline = STAGE.parent / "timeline"
    timeline.mkdir(parents=True, exist_ok=True)
    symbol, = (name for name, number in movie.symbols.items() if number == blood)
    folder = timeline / f"DefineSprite_{blood}_{symbol}"
    frames = [folder / f"{i + 1}.png" for i in range(u16(movie.sprites[blood][2:]))]
    if not all(path.is_file() for path in frames):
        with (timeline / "blood.log").open("wb") as log:
            subprocess.run([
                "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar",
                ROOT / ".tool/ffdec/ffdec.jar", "-selectid", str(blood),
                "-zoom", "1", "-export", "sprite", timeline, INPUT / "pfeUI.swf",
            ], stdout=log, stderr=log, check=True)
    images = []
    for path in frames:
        with Image.open(path) as image:
            images.append(image.convert("RGBA"))
    if images.pop().getbbox() is not None:  # frame 57 stops and hides the clip
        raise ValueError("expected a blank final blood frame")
    w, h = images[0].size
    writer.writerow(("blood", layer.left - (w - layer.width) / 2,
                     layer.top - (h - layer.height) / 2, w, h))
    atlas(writer, "blood", images)


def compile_hud():
    raw = source("pfeUI.swf")
    movie = Movie("pfeUI", raw)
    layers = status_layers(movie)
    OUT.mkdir(parents=True, exist_ok=True)
    frames = [v for k, v in layers.items() if k.endswith("_frame")]
    width = math.ceil(max(f.left + f.width for f in frames) / 2) * 2
    height = math.ceil(max(f.top + f.height for f in frames) / 2) * 2
    overlay = Image.new("RGBA", (width * FRAME_SCALE, height * FRAME_SCALE))
    with (OUT / "layout.csv").open("w", encoding="utf-8", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(("id", "x", "y", "width", "height"))
        visual = children(movie, movie.symbols["visualGUI"])
        health(movie, visual, layers, writer)
        effect_icons(movie, raw, visual, writer)
        for name, layer in layers.items():
            with Image.open(STAGE / f"{layer.shape}.png") as image:
                image = image.convert("RGBA")
            if name.endswith("_frame"):
                left = round(layer.left * FRAME_SCALE)
                top = round(layer.top * FRAME_SCALE)
                right = round((layer.left + layer.width) * FRAME_SCALE)
                bottom = round((layer.top + layer.height) * FRAME_SCALE)
                scaled = image.resize((right - left, bottom - top), Image.Resampling.LANCZOS)
                overlay.alpha_composite(scaled, (left, top))
            else:
                if name != "hp":
                    image.save(OUT / f"{name}.png")
                writer.writerow((name, layer.left, layer.top, layer.width, layer.height))
        overlay.save(OUT / "frame.png")
        writer.writerow(("frame", 0, 0, width, height))
        quick_items(movie, raw, visual, writer)
    print(f"Compiled {len(frames)} status outlines, {len(layers) - len(frames)} independent layers")


if __name__ == "__main__":
    compile_hud()
