"""Compile HUD strips and filtered inventory artwork on their original canvases."""

import csv
import struct

from . import export_details as details, export_room as room
from .export_hud import children, find_child, instance_name, shape_layer
from .export_story import dialog_layers
from .vector_art import fit


def reload_strip(art):
    """Use one shared registration for every frame, just like the sprite export."""
    ui = art.ui
    number = ui.symbols["reloadBar"]
    count = room.u16(ui.sprites[number][2:])
    left, right, top, bottom = ui.bounds(number)

    def draw(width, height):
        step, remainder = divmod(width, count)
        if remainder:
            raise ValueError("misaligned reloadBar strip")
        sx, sy = step / (right - left), height / (bottom - top)
        for i in range(count):
            matrix = sx, 0., 0., sy, i * step - sx * left, -sy * top
            yield 1, art.movie.node(number, i + 1), matrix

    art.atlas("hud/reload", draw)


def story_panels(art):
    """Keep the work progress and mouse coordinates from export_story."""
    ui = art.ui
    visual = children(ui, ui.symbols["visualGUI"])
    dial = children(ui, find_child(visual, "dial")[0])

    # Preserve the original gradient and hairlines as paths. Bitmap fills
    # in the two device shells remain textures from the supplied movie.
    for key, layer in dialog_layers(ui, visual).items():
        art.layer(f"story/{key}", layer.shape)

    # pr_bar shares its unfilled outline with a much wider panel. Apply the
    # authored placement before Vello resolves a hairline to a device pixel.
    # The inner movie's registration stays at the center for pr.scaleX.
    bar, _ = find_child(visual, "pr_bar")
    group = children(ui, bar)
    for label, key in (("pr", "work"), (None, "work_frame")):
        number, place = find_child(group, label)
        layer = shape_layer(ui, number, (place,))
        w, h = round(layer.width), round(layer.height)
        # Snap the outline's path to pixel centers to keep it inside the canvas.
        inset = 0.5 if label is None else 0.
        matrix = fit(ui.shapes[layer.shape], w - 2*inset, h - 2*inset, inset, inset)
        name = f"story/{key}.png"
        art.movie.add(name, layer.shape, matrix=matrix)
        art.pack.sizes[name] = w, h
        art.report["vector"] += 1

    mouse, _ = find_child(dial, "lmb")
    bounds = ui.bounds(mouse)
    for i, frame in enumerate((1, 16)):
        def draw(w, h):
            yield 1, art.movie.node(mouse, frame), fit(bounds, w, h)
        art.atlas(f"story/mouse{i}", draw)


def label_glow(ui, page):
    # The named itemIco placement carries its own filter, different from
    # the model glow PipPage.setIco assigns dynamically.
    payload, = (body.split(b"item\0", 1)[1] for code, body in room.tags(ui.sprites[page], 4)
                if code == 70 and body[1] == 1 and instance_name(code, body) == "item")
    count, kind, r, g, b, a, x, y, strength, flags = struct.unpack("<BB4BIIHB", payload)
    if (count, kind, flags) != (1, 2, 33) or x != y:
        raise ValueError("expected one outer, single-pass itemIco glow")
    return (r, g, b, a), x * details.ZOOM / 65536, strength / 256


def inventory_previews(art):
    ui = art.ui
    page = ui.symbols["visPipInv"]
    panel = children(ui, page)
    _, label = find_child(panel, "item")
    _, ico = find_child(panel, "ico")
    glow = label_glow(ui, page)
    model_glow = (0, 255, 136, 255), 3. * details.ZOOM, 3.
    _, _, bounds, _ = details.graphics(room.source("pfeUI.swf"), ui)
    views = {(view.symbol, view.frame): view for view in details.selection(ui)}
    with (details.DEST / "index.csv").open(encoding="utf8", newline="") as stream:
        rows = list(csv.DictReader(stream))

    for row in rows:
        view = views[row["symbol"], int(row["frame"])]
        number = ui.symbols[view.symbol]
        if view.preview == "label":
            x, y = label.x, label.y
        else:
            # The original setIco scales only the horizontal getRect offset.
            left, right, _, _ = bounds(number)
            x0, _, y0, _ = bounds(number, True)
            x = ico.x + 140 - (x0 + (right - left) / 2) * view.scale
            y = ico.y - y0

        def draw(width, height):
            z = details.ZOOM
            # Preserve place()'s fixed-point scale and twip registration.
            # The crop has already moved the origin to a whole canvas pixel.
            scale = z * round(view.scale * 65536) / 65536
            tx = round((x - details.LEFT) * 20) * z / 20 - round((float(row["x"]) - details.LEFT) * z)
            ty = round((y - details.TOP) * 20) * z / 20 - round((float(row["y"]) - details.TOP) * z)
            if (width, height) != tuple(round(float(row[k]) * view.scale * z) for k in ("width", "height")):
                raise ValueError(f"stale inventory preview crop for {view.symbol}")
            yield 1, art.movie.node(number, view.frame), (scale, 0., 0., scale, tx, ty)

        key = "details/" + row["path"]
        art.atlas(key.removesuffix(".png"), draw)
        if key in art.pack.roots:
            root = art.pack.roots[key]
            params = glow if view.preview == "label" else model_glow
            if art.pack.glows.setdefault(root, params) != params:
                raise ValueError(f"inconsistent glow on shared preview {key}")


def compile_panels(art):
    reload_strip(art)
    story_panels(art)
    inventory_previews(art)
