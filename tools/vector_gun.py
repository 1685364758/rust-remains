"""Player gun timelines, with the muzzle flash supplied separately by pulse."""
from functools import cache
from math import ceil, lcm

from PIL import Image, ImageFilter

from .audit_inventory import labels, tags
from .export_creature import bitmap
from .export_held import ZOOM
from .export_hud import instance_name
from .export_room import lossless, source, u16
from .vector_art import centered_extent
from .vector_shapes import (IDENTITY, IDENTITY_COLOR, RasterSource, Stream, colored,
                            colorize, compose, outline, tint)


# pfeUI DoABC: #1548 frame4 calls stop(). Other guns return to frame 1.
HOLD_AFTER_SHOT = {"vissawgun": 4}


class GunStream(Stream):
    def bitmap_fill(self, style):
        if style not in (0x41, 0x43):
            raise ValueError("unexpected tiled gun texture")
        number = self.word()
        a, b, c, d, x, y = self.matrix()
        return "bitmap", number, (a/20, b/20, c/20, d/20, x, y)


def inserts(pack, kind, data, color, image):
    """Keep paths interleaved with the SWF's original rectangular inserts."""
    s = GunStream(data, 2)
    s.rect()
    if kind == 83:
        s.rect()
        s.byte()
    for path, paint, width in outline(s, {2: 1, 22: 2, 32: 3, 83: 4}[kind]):
        if paint[0] != "bitmap":
            yield 0, pack.path(path), pack.paint(colored(paint, color)), width
            continue
        _, number, matrix = paint
        index = image(number, color)
        w, h, _ = pack.images[index]
        a, b, c, d, x, y = matrix
        corners = {(round(20*(a*u+c*v+x)), round(20*(b*u+d*v+y)))
                   for u in (0, w) for v in (0, h)}
        if len(path) != 6 or corners != {(round(20*u), round(20*v)) for _, u, v in path[:-1]}:
            raise ValueError(f"gun image {number} requires a clip")
        yield 4, index, matrix


def blurred_inserts(pack, root, blur):
    """Filter the original bitmap group as one premultiplied layer.

    Only the moving inserts use this effect. Preserve the pivot and leave
    the surrounding weapon, its mask and muzzle light sharp.
    """
    def layers(node, transform=IDENTITY):
        for op, child, matrix in pack.nodes[node]:
            tr = compose(transform, matrix)
            if op == 1:
                yield from layers(child, tr)
            elif op == 4 and tr[:4] == IDENTITY[:4]:
                yield pack.images[child], tr[4], tr[5]
            else:
                raise ValueError("expected unscaled bitmap layers for gun blur")

    cells = list(layers(root))
    bx, by, passes = blur
    radius = tuple(max(0., (n * ZOOM - 1) / 2) for n in (bx, by))
    px, py = (ceil(r * passes) + 1 for r in radius)
    left = min(x for _, x, _ in cells) - px / ZOOM
    top = min(y for _, _, y in cells) - py / ZOOM
    width = ceil(max(x + w - left for (w, _, _), x, _ in cells) * ZOOM) + px
    height = ceil(max(y + h - top for (_, h, _), _, y in cells) * ZOOM) + py
    group = Image.new("RGBA", (width, height))
    for (w, h, rgba), x, y in cells:
        layer = Image.frombytes("RGBA", (w, h), rgba)
        group.alpha_composite(layer.resize((w * ZOOM, h * ZOOM), Image.Resampling.BILINEAR),
                              (round((x - left) * ZOOM), round((y - top) * ZOOM)))
    group = group.convert("RGBa")
    for _ in range(passes):
        group = group.filter(ImageFilter.BoxBlur(radius))
    image = pack.image(width, height, group.convert("RGBA").tobytes())
    return pack.node([(4, image, (1 / ZOOM, 0., 0., 1 / ZOOM, left, top))])


def guns(art, firearms):
    pack, movie, ui = art.pack, art.movie, art.ui
    raw = source("pfeUI.swf")
    images = {u16(block): (code, block) for code, block in tags(raw) if code in (35, 36)}

    @cache
    def image(number, color):
        code, block = images[number]
        rgba = (bitmap if code == 35 else lossless)(block)
        if color != IDENTITY_COLOR:
            channels = zip(*(colorize((n,)*4, color) for n in range(256)))
            rgba = rgba.point([v for channel in channels for v in channel])
        return pack.image(*rgba.size, rgba.tobytes())

    @cache
    def child(number, frame, ratio, color):
        if number in ui.sprites:
            return body(movie.layers(number, frame), frame - 1, color)
        try:
            return movie.node(number, frame, ratio, color)
        except RasterSource as error:
            if str(error) != "bitmap":
                raise
            return pack.node(inserts(pack, *movie.symbols[number], color, image))

    @cache
    def filtered(node, blur):
        return blurred_inserts(pack, node, blur)

    def body(layers, clock, color=IDENTITY_COLOR):
        ops = []
        for _, part in layers:
            if part.end or part.effect not in ("", "filter", "blend 4"):
                raise ValueError(f"unsupported gun layer {part.number}")
            frame = 1
            if part.number in ui.sprites:
                # For sprite placements ratio is the first tick of this instance.
                frame += (clock - part.ratio) % u16(ui.sprites[part.number][2:])
            node = child(part.number, frame, part.ratio, tint(color, part.color))
            if pack.nodes[node]:
                if part.blur and any(part.blur[:2]) and part.blur[2]:
                    node = filtered(node, part.blur)
                ops.append((5 if part.effect == "blend 4" else 1, node, part.matrix))
        return pack.node(ops)

    for symbol in firearms:
        number = ui.symbols[symbol]
        sprite = ui.sprites[number]
        mark = labels(sprite)
        names = {name: u16(block[2 if code == 70 else 1:])
                 for code, block in tags(sprite, 4)
                 if code in (26, 70) and (name := instance_name(code, block))}
        idle = dict(movie.layers(number, 1))
        reload = mark["reload"]
        last_shot = dict(movie.layers(number, reload - 1))

        def pose(frame):
            layers = []
            for depth, part in movie.layers(number, frame):
                if depth == names.get("emit"):
                    continue
                # Some muzzle flashes persist into the first reload frame.
                if (frame >= reload and part.effect == "blend 4" and
                        part == last_shot.get(depth) and part != idle.get(depth)):
                    continue
                layers.append((depth, part))
            return body(layers, frame - 1)

        first = pose(1)
        tracks = {"reload": [pose(f) for f in range(reload, u16(sprite[2:]) + 1)]}
        if ready := mark.get("ready"):
            tracks["prep"] = [pose(f) for f in range(1, ready + 1)]
            period = lcm(*(u16(ui.sprites[p.number][2:]) for _, p in movie.layers(number, ready)
                           if p.number in ui.sprites))
            if period > 1:
                tracks["ready"] = [pose(f) for f in range(ready, ready + period)]
        if stop := HOLD_AFTER_SHOT.get(symbol):
            tracks["spent"] = [pose(stop)]
        tracks = {key: frames for key, frames in tracks.items()
                  if any(pack.nodes[node] for node in frames) and any(node != first for node in frames)}
        if not tracks:
            continue
        if "kor" in names:
            depth = names["kor"]
            tracks["mask"] = [body([(depth, idle[depth])], 0)]
        nodes = {node for frames in tracks.values() for node in frames if pack.nodes[node]}
        x, y = centered_extent(pack, nodes)
        matrix = ZOOM, 0., 0., ZOOM, x*ZOOM, y*ZOOM
        for key, frames in tracks.items():
            for index, node in enumerate(frames, 1):
                name = f"held/gun/{symbol}/{key}/{index:04d}"
                pack.roots[name] = pack.node([(1, node, matrix)])
                pack.sizes[name] = 2*x*ZOOM, 2*y*ZOOM
                art.report["held gun"] += 1
