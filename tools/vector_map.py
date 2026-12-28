"""The Pip-Buck maps keep their authored coordinates and destination names."""
import csv
from dataclasses import replace

from .audit_inventory import labels, tags
from .export_hud import children, find_child
from .export_room import u16
from .export_swing import bitmap_fill
from .vector_art import ART
from .vector_shapes import Stream


def button(movie, raw, number, over):
    # DefineButton2 gives us paths for the up and over states.
    data = next(b for tag, b in tags(raw) if tag == 34 and u16(b) == number)
    stream = Stream(data, 5)
    parts = []
    while flags := stream.byte():
        shape, depth = stream.word(), stream.word()
        matrix, color = stream.matrix(), stream.cx()
        if flags & (2 if over else 1):
            parts.append((depth, (1, movie.node(shape, color=color), matrix)))
    return movie.pack.node([op for _, op in sorted(parts)])


def register(art, raw):
    ui, movie, pack = art.ui, art.movie, art.pack
    world, local = (ui.symbols[name] for name in ("visPipWMap", "visPipMap"))
    rows = []

    def canvas(key, node, w, h, centered=False):
        if centered:
            node = pack.node([(1, node, (1., 0., 0., 1., w / 2, h / 2))])
        pack.roots["pip/" + key] = node
        pack.sizes["pip/" + key] = w, h
        art.report["vector"] += 1

    # The atlas background is a lossless bitmap in the movie. Store it
    # once beside the paths, independent of the discovered destinations.
    (_, background), *_ = movie.layers(world, 1)
    op = bitmap_fill(movie, background)
    w, h, _ = pack.images[op[1]]
    canvas("map_world", pack.node([op]), w, h)
    x, y = 165 + 17, 72 + 80
    rows.append(("map_world", x, y, w, h))
    positions = children(ui, world)
    _, marker, _ = next(p for p in positions if p[0])
    parts = children(ui, marker)
    base, _ = find_child(parts, "zad")
    icon, _ = find_child(parts, "sim")
    sign, _ = find_child(parts, "sign")
    frames = labels(ui.sprites[icon])
    for name, _, at in positions:
        if not name or name not in frames:
            continue
        size = 42 * at.sx
        rows.append(("map_" + name, x + at.x - size / 2, y + at.y - size / 2, size, size))
        canvas("map_" + name, movie.node(icon, frames[name]), 42, 42, True)
    for index in (1, 2):
        canvas("map_ring" + str(index), movie.node(base, index), 42, 42, True)
    # One shared stack of timeline poses for all unvisited locations.
    def strip(key, count, size, draw):
        ops = [(1, draw(i+1), (1., 0., 0., 1., (i%2+0.5)*size, (i//2+0.5)*size))
               for i in range(count)]
        canvas(key, pack.node(ops), size * 2, size * (count // 2))

    strip("map_new", 40, 120, lambda i: movie.node(sign, i))
    x, y = 165 + 12, 72 + 75
    contents = children(ui, local)
    frame, at = find_child(contents, "fon")
    left, right, top, bottom = ui.bounds(frame, True)
    width, height = (right-left)*at.sx, (bottom-top)*at.sy
    rows.append(("map_local", x+at.x+left*at.sx, y+at.y+top*at.sy, width, height))
    mat = (at.sx, 0., 0., at.sy, -left * at.sx, -top * at.sy)
    canvas("map_local", pack.node([(1, movie.node(frame), mat)]), round(width), round(height))
    for key, name in (("map_in", "butZoomP"), ("map_out", "butZoomM"), ("map_center", "butCenter")):
        clip, at = find_child(contents, name)
        rows.append((key, x+at.x-13, y+at.y-13, 26, 26))
        canvas(key, button(movie, raw, clip, False), 26, 26, True)
        canvas(key + "_over", button(movie, raw, clip, True), 26, 26, True)
    layer, _ = find_child(contents, "vmap")
    player, _ = find_child(children(ui, layer), "plTag")

    def pointer(i):
        # Flash inverts the map behind the reticle. Preserve its paths
        # and animated center on transparent pixels using the source tint.
        parts = [(d, replace(p, effect="") if p.effect == "blend 10" else p)
                 for d, p in movie.layers(player, i)]
        return pack.node(movie.group(parts))

    # Pack two columns to stay within the current target atlas dimensions.
    strip("map_player", 30, 200, pointer)
    with (ART / "pip/maps.csv").open("w", encoding="utf8", newline="") as f:
        csv.writer(f).writerows([("id", "x", "y", "width", "height"), *rows])
