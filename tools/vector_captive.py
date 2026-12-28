"""Keep cage, resident and opening door independent, like visualCaptive."""
from collections import defaultdict
from itertools import groupby
import struct

from . import export_creature as creature
from .vector_art import points
from .vector_shapes import compose, tags


def filters(body):
    # The only PlaceObject3 filter on this timeline is the resident's
    # GlowFilter. Preserve the strength curve through the final fade.
    glow = None
    for kind, record in tags(body, 4):
        if kind == 70 and record[1] & 1:
            if record[-17:-15] != bytes((1, 2)) or creature.u16(record[2:]) != 4:
                raise ValueError("unexpected captive filter")
            rgba, x, y, strength, _ = struct.unpack("<4sIIHB", record[-15:])
            glow = tuple(rgba), (x + y) / (2 * 65536), strength / 256
        if kind == 1:
            yield glow


def register(art):
    movie, pack = art.movie, art.pack
    (_, body), = movie.layers(art.ui.symbols["visualCaptive"], 1)
    (_, rear), (_, pony), *_ = movie.layers(body.number, 1)
    timeline = art.ui.sprites[body.number]
    glow = list(filters(timeline))
    labels = creature.labels(timeline)
    if labels["open"] != 2 or labels["opened"] != len(glow):
        raise ValueError("unexpected captive opening timeline")
    rgba, blur, peak = glow[-1]
    # One shared atlas for all unfiltered drawings. Timings refer back to
    # their original cells, including long pauses between eye blinks.
    poses = defaultdict(list)
    for frame in range(1, creature.u16(art.ui.sprites[rear.number][2:]) + 1):
        node = movie.node(rear.number, frame)
        poses[node, compose(body.matrix, rear.matrix)].append(("rear", 0, frame, 1, 0))

    resting = set()
    for variant in range(1, 13):
        parts = movie.layers(pony.number, variant)
        eye, = (part for _, part in parts if part.number in art.ui.sprites)
        count = creature.u16(art.ui.sprites[eye.number][2:])

        def portrait(tick):
            return pack.node([(1, movie.node(p.number, tick if p == eye else 1, p.ratio, p.color),
                               p.matrix) for _, p in parts])

        end = 0
        for node, group in groupby(map(portrait, range(1, count + 1))):
            if not end:
                resting.add(node)
            end += sum(1 for _ in group)
            poses[node, compose(body.matrix, pony.matrix)].append(("pony", variant, end, 1, 0))

    for frame, fx in enumerate(glow, 1):
        _, (_, resident), *front = movie.layers(body.number, frame)
        node = pack.node(movie.group(front))
        poses[node, body.matrix].append(("door", 0, frame, resident.color[0][3],
                                         fx[2] / peak if fx else 0))

    cells, rows = [], []
    width = height = 0
    # Each part keeps the original foot registration, including the outer
    # transform. Don't include the fifteen unused pony selector frames.
    samples = []
    for (node, matrix), usages in poses.items():
        xs, ys = zip(*points(pack, node, matrix))
        pad = blur / 2 if node in resting else 0
        bounds = min(xs) - pad, max(xs) + pad, min(ys) - pad, max(ys) + pad
        _, _, _, *rect = next(creature.grid(bounds, 1))
        samples.append((usages, 0, node, matrix, *rect))
    for usages, _, node, matrix, x, y, w, h, ax, ay, scale in creature.shelves(samples, "captive"):
        cell = (1 / scale, 0., 0., 1 / scale, x + ax, y + ay)
        cells.append((1, node, compose(cell, matrix)))
        width, height = max(width, x + w + 1), max(height, y + h + 1)
        for usage in usages:
            rows.append((*usage, x, y, w, h, ax, ay, scale))
        kind, variant, *_ = usages[0]
        if kind == "pony" and node in resting:
            # Only the resting portrait needs an outline. A small, separately
            # requested canvas avoids filtering the complete animation sheet.
            key = f"creatures/captive-glow-{variant}"
            local = (1 / scale, 0., 0., 1 / scale, ax, ay)
            root = pack.node([(1, node, compose(local, matrix))])
            pack.roots[key] = root
            pack.sizes[key] = w, h
            pack.glows[root] = rgba, blur / scale, peak
            art.report["vector"] += 1
    pack.roots["creatures/captive"] = pack.node(cells)
    pack.sizes["creatures/captive"] = width, height
    art.report["vector"] += 1
    creature.table("captive.csv", "kind variant end alpha glow x y w h ax ay scale", sorted(rows))
