"""Map the game's Flash registrations and atlas slots onto vector roots.

Geometry comes directly from the supplied SWFs. Staged PNGs provide canvas
dimensions and the original bitmap cells of mixed sheets. Bitmap-only art,
CPU pixel masks and unsupported filtered effects keep their original images.
"""
from collections import Counter
import csv
import struct
from dataclasses import replace
from math import ceil, floor, sqrt

from PIL import Image

from . import export_hud as hud, export_pip as pip, export_room as room, export_sats as sats
from .vector_shapes import (CHILD_TAGS, IDENTITY, Movie, Pack, RasterSource, ROOT, actor,
                            compose, loot_hull, loot_pixels, loot_shapes)

ART = ROOT / ".build/reference/art"


def table(name):
    with (ART / name).open(encoding="utf-8", newline="") as f:
        return {row["id"]: row for row in csv.DictReader(f)}


def fit(bounds, width, height, x=0, y=0):
    left, right, top, bottom = bounds
    a, d = width/(right-left), height/(bottom-top)
    return a, 0., 0., d, x-a*left, y-d*top


def scaled(bounds, scale, x=0, y=0):
    left, _, top, _ = bounds
    return scale, 0., 0., scale, x-scale*left, y-scale*top


def points(pack, node, transform=IDENTITY):
    """Extrema in stage space for tight crops of nested inventory graphics."""
    a, b, c, d, x, y = transform
    for tag, *args in pack.nodes[node]:
        if tag in CHILD_TAGS:
            child, matrix = args
            yield from points(pack, child, compose(transform, matrix))
            continue
        if tag == 4:
            image, matrix = args
            w, h, _ = pack.images[image]
            i, j, k, l, dx, dy = compose(transform, matrix)
            for u, v in ((0, 0), (w, 0), (w, h), (0, h)):
                yield i*u + k*v + dx, j*u + l*v + dy
            continue
        if tag != 0:
            raise ValueError("nested loot has a clipping mask")
        path, _, width = args
        dx = width * (a*a + c*c)**0.5 / 2
        dy = width * (b*b + d*d)**0.5 / 2
        for verb, *v in pack.paths[path]:
            if verb == 3:
                continue
            u, w = v[-2:]
            end = a*u+c*w+x, b*u+d*w+y
            yield end[0]-dx, end[1]-dy
            yield end[0]+dx, end[1]+dy
            if verb == 2:
                u, w = v[:2]
                control = a*u+c*w+x, b*u+d*w+y
                for start, mid, stop in zip(prev, control, end):
                    k = start - 2*mid + stop
                    if k and 0 < (t := (start - mid)/k) < 1:
                        px, py = ((1-t)**2*p + 2*t*(1-t)*q + t*t*r
                                  for p, q, r in zip(prev, control, end))
                        yield px-dx, py-dy
                        yield px+dx, py+dy
            prev = end


def centered_extent(pack, nodes):
    """Half extents about the authored pivot, with a margin for linear sampling."""
    x = y = 0
    for node in nodes:
        xs, ys = zip(*points(pack, node))
        x = max(x, ceil(max(map(abs, xs))) + 1)
        y = max(y, ceil(max(map(abs, ys))) + 1)
    return x, y


class Artwork:
    def __init__(self, movie, ui):
        self.movie = movie
        self.ui = ui
        self.pack = movie.pack
        self.report = Counter()

    def atlas(self, key, build):
        key += ".png"
        if key in self.pack.roots:
            raise ValueError(f"duplicate vector root: {key}")
        with Image.open(ART / key) as source:
            size = source.size
        try:
            ops = list(build(*size))
        except RasterSource as e:
            self.report[str(e)] += 1
            return
        if not ops:
            self.report["blank"] += 1
            return
        self.pack.roots[key] = self.pack.node(ops)
        self.pack.sizes[key] = size
        self.report["vector"] += 1

    def layer(self, key, shape):
        def build(w, h):
            yield 1, self.movie.node(shape), fit(self.ui.shapes[shape], w, h)
        self.atlas(key, build)

    def centered_clip(self, key, number, count, scale):
        """Keep the author's pivot fixed when a sprite rotates or changes frame."""
        frames = range(1, count + 1)
        x, y = centered_extent(self.pack, (self.movie.node(number, f) for f in frames))
        # No intermediate image is needed for these all-vector clips.
        matrix = scale, 0., 0., scale, scale*x, scale*y
        for frame in frames:
            name = f"{key}/{frame}"
            self.movie.add(name, number, frame, matrix)
            self.pack.sizes[name] = 2*x*scale, 2*y*scale
            self.report["vector"] += 1
        return -x, -y, 2*x, 2*y

    def visibility(self, visual):
        """GUI.setVisibility selects a pose. The nested cross plays on its own clock."""
        clip, _ = hud.find_child(visual, "visibility")
        # The same instance continues from frame 40 to the end of the parent.
        # krest_149 stops on an empty frame 30, after its last visible pulse.
        layers = self.movie.layers(clip, 40)
        (_, cross), = layers
        if (room.u16(self.ui.sprites[clip][2:]) != 90 or cross.effect or cross.end
                or any(self.movie.layers(clip, f) != layers for f in range(41, 91))
                or room.u16(self.ui.sprites[cross.number][2:]) != 30
                or self.movie.layers(cross.number, 30)):
            raise ValueError("unexpected visibility timeline")
        brackets = [self.movie.node(clip, f) for f in range(1, 40)]
        pulse = []
        for f in range(1, 30):
            node = self.movie.node(cross.number, f, cross.ratio, cross.color)
            pulse.append(self.pack.node([(1, node, cross.matrix)]))

        # One vector canvas, one slot per distinct drawing. Preserve all frame
        # indices, including repeated flashes and the cross's subpixel offset.
        z = hud.RASTER
        rows = [("id", "x", "y", "width", "height")]
        ops = []
        width = top = 0
        for name, frames in (("visibility", brackets), ("detected", pulse)):
            x, y = centered_extent(self.pack, dict.fromkeys(frames))
            rows.append((name, -x, -y, 2*x, 2*y))
            w, h = 2*x*z, 2*y*z
            if not width:
                width = w * ceil((len(frames)*h/w)**0.5)
            columns = width // w
            slots = {}
            for index, node in enumerate(frames, 1):
                if node not in slots:
                    left = len(slots) % columns * w
                    row = top + len(slots) // columns * h
                    slots[node] = left, row, w, h
                    ops.append((1, node, (z, 0., 0., z, left + x*z, row + y*z)))
                rows.append((f"{name}/{index}", *slots[node]))
            top += ceil(len(slots)/columns) * h
        self.pack.roots["hud/visibility"] = self.pack.node(ops)
        self.pack.sizes["hud/visibility"] = width, top
        self.report["vector"] += 1
        with (ART / "hud/visibility.csv").open("w", encoding="utf8", newline="") as f:
            csv.writer(f).writerows(rows)

    def portrait(self, key, page, m):
        """Register the shared body with the placement filter of this particular dialog."""
        tag, raw = next((tag, raw) for tag, raw in room.tags(self.ui.sprites[page], 4)
                        if tag in (26, 70) and hud.instance_name(tag, raw) == "pers")
        if room.placement_header(tag, raw)[1] != self.ui.symbols["visBodyStay"]:
            raise ValueError(f"unexpected portrait in {key}")
        transform = (m.sx, m.skew_y, m.skew_x, m.sy, m.x, m.y)
        pose = "portrait/customize" if key in ("dialNew", "dialVid") else "portrait"
        root = self.pack.node([(1, self.pack.roots[pose], transform)])
        self.pack.roots[f"portrait/{key}"] = root
        if tag == 26 or not raw[1] & 1:
            return
        payload = raw.split(b"pers\0", 1)[1]
        count, kind, r, g, b, a, x, y, strength, flags = struct.unpack("<BB4BIIHB", payload)
        if (count, kind, flags) != (1, 2, 0x21) or x != y or m.sx != m.sy:
            raise ValueError(f"expected one outer glow on {key} portrait")
        self.pack.glows[root] = (r, g, b, a), x / 65536 * m.sy, strength / 256

    def condition(self, visual):
        """Pers.setPonpon selects the six condition tracks independently."""
        def affine(m):
            return m.sx, m.skew_y, m.skew_x, m.sy, m.x, m.y

        status, outer = hud.find_child(visual, "status")
        pon, inner = hud.find_child(hud.children(self.ui, status), "pon")
        # Preserve the mirrored registration in the original HUD's coordinate space.
        origin = compose(affine(outer), affine(inner))
        payload, = (body.split(b"pon\0", 1)[1] for tag, body in room.tags(self.ui.sprites[status], 4)
                    if tag == 70 and body[1] == 1 and hud.instance_name(tag, body) == "pon")
        count, kind, r, g, b, a, x, y, strength, flags = struct.unpack("<BB4BIIHB", payload)
        if (count, kind, flags) != (1, 2, 0x23) or x != y:
            raise ValueError("expected a three-pass outer glow on status.pon")
        # The GPU canvas supports one box filter. Match the variance of the
        # three source passes per part and leave room for linear sampling.
        blur = x / 65536 * abs(origin[3]) * sqrt(3)
        pad = ceil(blur / 2) + 1
        z = hud.RASTER
        rows = [("id", "x", "y", "width", "height")]
        cells = []
        for name, number, placement in hud.children(self.ui, pon):
            key = f"status/{name or 'tail'}"
            count = room.u16(self.ui.sprites[number][2:]) if name else 1
            matrix = compose(origin, affine(placement))
            poses = [self.movie.node(number, frame) for frame in range(1, count + 1)]
            visible = dict.fromkeys(node for node in poses if self.pack.nodes[node])
            xs, ys = zip(*(p for node in visible for p in points(self.pack, node, matrix)))
            left, top = floor(min(xs)) - pad, floor(min(ys)) - pad
            w, h = ceil(max(xs)) + pad - left, ceil(max(ys)) + pad - top
            rows.append((key, left, top, w, h))
            for node in visible:
                ids = [f"{key}/{i}" for i, pose in enumerate(poses, 1) if pose == node]
                transform = compose((z, 0., 0., z, -left*z, -top*z), matrix)
                cells.append((w*z, h*z, node, transform, ids))
            # No warning icon is drawn in the first two magic, blood or
            # armor frames. A zero source rectangle tells the HUD to hide it.
            for i, node in enumerate(poses, 1):
                if node not in visible:
                    rows.append((f"{key}/{i}", 0, 0, 0, 0))

        # Pack the unique drawings in shelves of decreasing height.
        width = max(max(c[0] for c in cells), ceil(sqrt(sum(w*h for w, h, *_ in cells))))
        x = y = bottom = 0
        ops = []
        for w, h, node, transform, ids in sorted(cells, key=lambda c: -c[1]):
            if x + w > width:
                x, y = 0, bottom
            rows.extend((key, x, y, w, h) for key in ids)
            ops.append((1, node, compose((1., 0., 0., 1., x, y), transform)))
            x += w
            bottom = max(bottom, y+h)
        root = self.pack.node(ops)
        self.pack.roots["hud/status"] = root
        self.pack.sizes["hud/status"] = width, bottom
        self.pack.glows[root] = (r, g, b, a), blur*z, strength/256
        self.report["vector"] += 1
        with (ART / "hud/status.csv").open("w", encoding="utf8", newline="") as f:
            csv.writer(f).writerows(rows)

    def spray(self):
        z = room.ZOOM
        self.centered_clip("paint/can", self.ui.symbols["visualpaint"], 1, z)
        # WPaint replaces RGB but preserves the authored alpha gradient.
        white = ((0., 0., 0., 1.), (255., 255., 255., 0.))
        for symbol in ("paintbrush", "paintaero"):
            node = self.movie.node(self.ui.symbols[symbol], color=white)
            x, y = centered_extent(self.pack, [node])
            key = "paint/" + symbol
            self.pack.roots[key] = self.pack.node([(1, node, (z, 0., 0., z, z*x, z*y))])
            self.pack.sizes[key] = 2*x*z, 2*y*z
            self.report["vector"] += 1

    def throw(self, data):
        visual = hud.children(self.ui, self.ui.symbols["visualGUI"])
        arrow, _ = hud.find_child(visual, "tharrow")
        port, _ = hud.find_child(visual, "portCel")
        if room.u16(self.ui.sprites[port][2:]) != 3:
            raise ValueError("unexpected teleport indicator timeline")
        # A hairline is one raster pixel. Render at 1:1 and snap the three
        # stems (5.1 source pixels apart) to pixel centres at 12, 17 and 22.
        # Linear sprite blending needs a lighter fill alpha on dark walls.
        key = "hud/signpost/1"
        gain = (1 - .08) / (1 - .20)
        color = ((1., 1., 1., gain), (0., 0., 0., 255 * (1 - gain)))
        post = self.movie.node(self.ui.symbols["signPost"], color=color)
        scale = 5 / 5.1
        pivot = 27 - 12.5 + 15.2 * scale
        self.pack.roots[key] = self.pack.node([(1, post, (scale, 0., 0., 1., pivot, 11.))])
        self.pack.sizes[key] = 54, 22
        self.report["vector"] += 1
        marker = self.centered_clip("hud/port", port, 3, hud.RASTER)
        part = data.find("part[@id='throw']")
        clip = self.ui.symbols[part.attrib["vis"]]
        # Part.initVis starts on frame 1. The rest of visualThrow after
        # Emitter.minliv consists of empty frames, outside the particle's life.
        duration = int(part.attrib["minliv"])
        if room.u16(self.ui.sprites[arrow][2:]) != 2 or duration != 5 or part.get("anim") != "1":
            raise ValueError("unexpected throw timeline")
        aim = self.centered_clip("hud/throw_arrow", arrow, 2, hud.RASTER)
        burst = self.centered_clip("fx/throw", clip, duration, room.ZOOM)
        with (ART / "hud/throw.csv").open("w", encoding="utf8", newline="") as f:
            csv.writer(f).writerows([("id", "x", "y", "width", "height"),
                                     ("throw_arrow", *aim), ("throw", *burst), ("port", *marker)])

    def interface(self, texts):
        _, layers, _, skills, signs, _ = pip.describe(self.ui, texts)
        for group in (layers, skills):
            for key, layer in group.items():
                # Do not shadow the small icons from the bitmap pack. In
                # particular, the shield's middle stroke needs baked coverage.
                if not pip.raster_icon(key):
                    self.layer("pip/" + key, layer.shape)
        shape = layers["tab"].shape
        for index, (clip, _) in enumerate(signs, 1):
            def tabs(w, h):
                count = room.u16(self.ui.sprites[clip][2:])
                for i in range(count):
                    (_, place), = self.movie.layers(clip, i+1)
                    n = self.movie.node(shape, color=place.color)
                    yield 1, n, fit(self.ui.shapes[shape], w, h/count, 0, i*h/count)
            self.atlas(f"pip/tab_sign{index}", tabs)
        layers, _ = sats.describe(self.ui, texts)
        for name, layer in layers.items():
            # Both OD bars are precomposed through a bitmap alpha mask.
            if name not in ("satsOd", "satsOd2", "satsMask"):
                self.layer("sats/" + name, layer.shape)

    def vitals(self, texts):
        """GUI.hpBarBoss scales its fill around the center. Unit.visDetails
        instead picks one of twenty drawings above an ordinary enemy."""
        from .export_swing import bitmap_fill

        rows = []
        def track(key, source, child, y=0, frames=1):
            clip, at = hud.find_child(hud.children(self.ui, source), child)
            left, right, top, bottom = self.ui.bounds(clip, True) if clip in self.ui.sprites else self.ui.shapes[clip]
            width, height = right - left, bottom - top
            rows.append((key, at.x + left, y + at.y + top, width, height))
            ops = []
            for frame in range(frames):
                if child == "goldstar":
                    (_, layer), = self.movie.layers(clip, 1)
                    node = self.pack.node([bitmap_fill(self.movie, layer)])
                else:
                    node = self.movie.node(clip, frame + 1)
                ops.append((1, node, (1., 0., 0., 1., -left, frame * height - top)))
            path = "hud/" + key
            self.pack.roots[path] = self.pack.node(ops)
            self.pack.sizes[path] = round(width), round(height * frames)
            self.report["vector"] += 1

        gui = hud.children(self.ui, self.ui.symbols["visualGUI"])
        boss, at = hud.find_child(gui, "hpbarboss")
        track("boss_hp", boss, "bar", at.y)
        track("boss_frame", boss, None, at.y)
        unit = self.ui.symbols["hpBar"]
        track("unit_hp", unit, "bar", frames=20)
        track("unit_field", unit, "armor", frames=20)
        track("unit_star", unit, "goldstar")
        # hpPet reuses the player's first HP gradient at half height.
        # Its outline and icon must remain separate from the permanent HUD.
        pet, origin = hud.find_child(gui, "hpPet")
        parts = hud.children(self.ui, pet)
        for key, child in (("pet_icon", "ico"), ("pet_hp", "hp"), ("pet_frame", None)):
            clip, offset = hud.find_child(parts, child)
            layer = hud.shape_layer(self.ui, clip, (origin, offset))
            rows.append((key, layer.left, layer.top, layer.width, layer.height))
            size = round(layer.width * hud.RASTER), round(layer.height * hud.RASTER)
            path = "hud/" + key
            self.movie.add(path, layer.shape, matrix=fit(self.ui.shapes[layer.shape], *size))
            self.pack.sizes[path] = size
            self.report["vector"] += 1
        child, offset = hud.find_child(parts, "txt")
        x, y, w, h, size, color, align = pip.field(texts[child], origin.x + offset.x, origin.y + offset.y)
        if (size, color, align) != (12, "00FF99", "left"):
            raise ValueError("unexpected style on visualGUI.hpPet.txt")
        rows.append(("pet_timer", x, y, w, h))
        with (ART / "hud/vitals.csv").open("w", encoding="utf8", newline="") as f:
            writer = csv.writer(f)
            writer.writerow(("id", "x", "y", "width", "height"))
            writer.writerows(rows)

    def status(self):
        layout = table("hud/layout.csv")
        layers = hud.status_layers(self.ui)
        for name, layer in layers.items():
            if not name.endswith("_frame") and name != "hp":
                self.layer("hud/" + name, layer.shape)

        # The XP divider is a Flash hairline. On the shared 2x HP sheet
        # its one-device-pixel stroke shrinks again when sampled, and the
        # right edge is clipped. Put its original paths on pixel centers
        # with a half-pixel margin around the registered fill rectangle.
        xp = layers.pop("xp_frame")
        width, height = round(xp.width), round(xp.height)
        matrix = fit(self.ui.shapes[xp.shape], width, height, 0.5, 0.5)
        self.movie.add("hud/xp_frame", xp.shape, matrix=matrix)
        self.pack.sizes["hud/xp_frame"] = width + 1, height + 1
        self.report["vector"] += 1

        def frame(w, h):
            z = hud.FRAME_SCALE
            for name, layer in layers.items():
                if name.endswith("_frame"):
                    x, y = round(layer.left*z), round(layer.top*z)
                    width = round((layer.left+layer.width)*z) - x
                    height = round((layer.top+layer.height)*z) - y
                    matrix = fit(self.ui.shapes[layer.shape], width, height, x, y)
                    yield 1, self.movie.node(layer.shape), matrix

        self.atlas("hud/frame", frame)
        visual = hud.children(self.ui, self.ui.symbols["visualGUI"])
        self.visibility(visual)
        self.condition(visual)

        def gradients(w, h):
            bar, _ = hud.find_child(visual, "hpBar")
            hp, _ = hud.find_child(hud.children(self.ui, bar), "hp")
            slots = set()
            for i, (shape, _) in enumerate(room.placements(self.ui.sprites[hp]), 1):
                slot = layout[f"hp/{i}"]
                y = int(slot["y"])
                if y not in slots:
                    slots.add(y)
                    # This sheet stores a single column from the vertical
                    # gradient. Extend the original paint into both 1px
                    # gutters while keeping its center and stops fixed.
                    z = hud.RASTER
                    _, paint, width = self.movie.paths(shape, 0)[0]
                    if width or paint[0] != 1 or paint[1][0] != 0:
                        raise ValueError("HP pulse is no longer a vertical gradient")
                    height = int(slot["height"])
                    path = self.pack.path([(0, 0, -1), (1, w, -1), (1, w, height+1),
                                           (1, 0, height+1), (3,)])
                    matrix = compose(scaled(self.ui.shapes[shape], z), paint[1])
                    brush = self.pack.paint((1, matrix, paint[2]))
                    n = self.pack.node([(0, path, brush, 0.)])
                    yield 1, n, (1., 0., 0., 1., 0., y)

        def effects(w, h):
            clip, _ = hud.find_child(visual, "eff0")
            icon, pos = hud.find_child(hud.children(self.ui, clip), "vis")
            timeline = self.ui.sprites[icon]
            frames = list(pip.depth_frames(timeline))
            icons = {}
            for key, i in room.labels(timeline).items():
                number, at = frames[i-1]
                icons[key] = hud.shape_layer(self.ui, number, (pos, at))
            left = floor(min(v.left for v in icons.values()))
            top = floor(min(v.top for v in icons.values()))
            slots = set()
            z = hud.RASTER
            for key, v in icons.items():
                slot = layout["effects/" + key]
                x, y = int(slot["x"]), int(slot["y"])
                if (x, y) in slots:
                    continue
                slots.add((x, y))
                x += round((v.left-left)*z)
                y += round((v.top-top)*z)
                yield 1, self.movie.node(v.shape), scaled(self.ui.shapes[v.shape], z, x, y)

        self.atlas("hud/hp", gradients)
        self.atlas("hud/effects", effects)

    def glowing_loot(self, key, layers):
        """Center the complete drawing on the solid pickup, including under rotation."""
        from .export_swing import bitmap_fill

        ops, body, canvas = [], [], []
        for depth, part in layers:
            light = part.effect == "blend 4"
            # The first SCREEN layer draws onto clear pixels. Further highlights
            # blend against the painted item and must retain their blend mode.
            if light and not ops:
                part = replace(part, effect="")
            if part.end:
                raise ValueError(f"unsupported mask on glowing pickup {key}")
            try:
                layer = self.movie.group(((depth, part),))
                vertices = list(points(self.pack, self.pack.node(layer)))
            except RasterSource as error:
                if str(error) != "bitmap" or light:
                    raise
                op = bitmap_fill(self.movie, part)
                layer = [op]
                _, index, (a, b, c, d, x, y) = op
                w, h, rgba = self.pack.images[index]
                alpha = Image.frombytes("RGBA", (w, h), rgba).getchannel("A")
                vertices = [(a*u + c*(h-v) + x, b*u + d*(h-v) + y)
                            for u, v in loot_pixels(alpha)]
            ops.extend(layer)
            canvas.extend(vertices)
            if not light:
                body.extend(vertices)

        xs, ys = zip(*body)
        width, height = max(xs) - min(xs), max(ys) - min(ys)
        cx, cy = (max(xs) + min(xs))/2, (max(ys) + min(ys))/2
        hull = loot_hull(((x-cx)/width, (cy-y)/height) for x, y in body)
        z = room.ZOOM
        rx = ceil(z * max(abs(x-cx) for x, _ in canvas))
        ry = ceil(z * max(abs(y-cy) for _, y in canvas))
        transform = (z, 0., 0., z, rx - z*cx, ry - z*cy)
        self.pack.roots[key] = self.pack.node([(1, self.pack.node(ops), transform)])
        self.pack.sizes[key] = (2*rx, 2*ry)
        self.report["vector"] += 1
        return hull, width, height

    def loot(self, data):
        # Loot.shine adds a single shared timeline over variant weapons.
        # Keep it out of the weapon's own bounds and the pickup hull.
        shine = self.ui.symbols["lootShine"]
        for frame in range(room.u16(self.ui.sprites[shine][2:])):
            node = self.movie.node(shine, frame + 1)
            self.pack.roots[f"loot-shine/{frame:03}"] = self.pack.node([
                (1, node, (1., 0., 0., 1., 40., 40.))
            ])

        bodies = {}
        names = {v.get("id") for tag in ("item", "weapon") for v in data.findall(tag)}
        for path in sorted((ART / "room/loot").glob("*.png")):
            if path.stem.partition("^")[0] not in names:
                continue  # Stale assets can remain when reusing a previous import.
            number, frame = room.loot_frame(self.ui, data, path.stem)
            shape = room.single_shape(self.ui, number, frame)
            if shape is not None:
                self.layer("room/loot/" + path.stem, shape)
                continue
            layers = self.movie.layers(number, frame)
            if number == self.ui.symbols["visualItem"] and layers and layers[0][1].effect == "blend 4":
                bodies[path.stem] = self.glowing_loot("room/loot/" + path.name, layers)
                continue

            def crop(w, h):
                n = self.pack.node(self.movie.group(layers))
                xs, ys = zip(*points(self.pack, n))
                z = room.ZOOM
                x = (w - z*(min(xs) + max(xs)))/2
                y = (h - z*(min(ys) + max(ys)))/2
                yield 1, n, (z, 0., 0., z, x, y)
            self.atlas("room/loot/" + path.stem, crop)
        return bodies

    def checkpoint(self):
        """Export the security panel separately from the checkpoint doors."""
        children = hud.children(self.ui, self.ui.symbols["vischeckpoint"])
        lock, at = hud.find_child(children, "lock")
        if room.u16(self.ui.sprites[lock][2:]) != 5:
            raise ValueError("unexpected checkpoint lock timeline")
        sizes = table("room/sizes.csv")["checkpoint"]
        z = room.ZOOM
        height = float(sizes["height"])
        # Four faces use a single native bitmap each. The broken panel
        # combines eight fills, so export only that pose as a composite.
        from .export_swing import bitmap_fill
        self.ui.prepare([lock])
        left, right, top, bottom = self.ui.bounds(lock)
        dx, dy = at.x, at.y + height/2
        w = 2*z*(ceil(max(abs(left+dx), abs(right+dx))) + 1)
        h = 2*z*(ceil(max(abs(top+dy), abs(bottom+dy))) + 1)
        cells = []
        for i in range(5):
            if i == 2:
                im = self.ui.image(lock, i+1)
                index = self.pack.image(*im.size, im.tobytes())
                op = 4, index, (1/z, 0., 0., 1/z, left, top)
            else:
                (_, layer), = self.movie.layers(lock, i+1)
                op = bitmap_fill(self.movie, layer)
            cells.append((1, self.pack.node([op]), (z, 0., 0., z, (i+0.5)*w + dx*z, h/2 + dy*z)))
        self.pack.roots["room/checkpoint_lock"] = self.pack.node(cells)
        self.pack.sizes["room/checkpoint_lock"] = 5*w, h
        self.report["vector"] += 1

    def scenery(self):
        raw = room.source("texture1.swf")
        movie = Movie(self.pack, raw)
        sizes = table("room/sizes.csv")
        for path in sorted((ART / "room").glob("*.png")):
            if not path.stem.endswith(("-closed", "-open", "-die", "-active")):
                continue
            name, state = path.stem.rsplit("-", 1)
            if name not in sizes:
                continue
            number = movie.names["vis" + name]
            labels = room.labels(movie.symbols[number][1])
            frame = labels.get(state, labels.get("close", 1))

            def prop(w, h):
                n = movie.node(number, frame)
                if self.pack.nodes[n]:
                    z = room.ZOOM
                    y = (h + z*float(sizes[name]["height"]))/2
                    yield 1, n, (z, 0., 0., z, w/2, y)
            self.atlas("room/" + path.stem, prop)

    def fixtures(self, data):
        # Scripted stationary units live in the UI movie. Keep their native
        # registration relative to the physical center, including overhangs.
        for key in table("../scene/fixtures.csv"):
            # The client draws mounts through vector_creature.turrets,
            # including their independent indicator and folding timeline.
            if key.startswith("turret"):
                continue
            unit_id = "training" if key == "training_armor" else key
            unit = data.find(f"unit[@id='{unit_id}']")
            if unit is not None:
                visual = unit.find("vis")
                symbol = visual.attrib["vclass"] if visual is not None else "vis" + key
                if unit_id == "training":
                    symbol = "visualTrainArmor" if key == "training_armor" else "visualTrain"
                height = float(unit.find("phis").attrib["sY"])
            else:
                symbol = "vis" + key
                height = float(data.find(f"weapon[@id='{key}']").attrib["sY"])
            number = self.ui.symbols[symbol]
            left, right, top, bottom = self.ui.bounds(number)
            z = room.ZOOM
            x = ceil(max(-left, right) * z)
            y = ceil(max(-top - height/2, bottom + height/2) * z)
            name = f"room/{key}-closed"
            origin = (z, 0., 0., z, x, y + z*height/2)
            # Mine starts on the second artwork frame. The active clip
            # resumes there and loops in its authored order.
            self.movie.add(name, number, 2 if unit is None else 1, origin)
            self.pack.sizes[name] = (2*x, 2*y)
            self.report["vector"] += 1
            if unit is None:
                count = room.u16(self.ui.sprites[number][2:])
                layers = [(1, self.movie.node(number, 1 + (i + 1) % count),
                           (z, 0., 0., z, x + i * 2*x, y + z*height/2))
                          for i in range(count)]
                strip = f"room/{key}-open"
                self.pack.roots[strip] = self.pack.node(layers)
                self.pack.sizes[strip] = (2*x*count, 2*y)
                self.report["vector"] += 1

    def debris(self, data):
        parts = ("metal", "kusok", "schep", "kusokB", "steklo", "kusokD",
                 "kusoch", "schepoch", "kusochB")
        clips = [(data.find(f"part[@id='{name}']").get("vis"), 5) for name in parts]

        def grid(w, h):
            with Image.open(ART / "room/debris.png") as atlas:
                for row, (symbol, count) in enumerate(clips):
                    size = w//count
                    if w != size*count or h != size*len(clips):
                        raise ValueError("invalid debris sheet")
                    for i in range(count):
                        x, y = i*size, row*size
                        try:
                            n = self.movie.node(self.ui.symbols[symbol], i+1)
                        except RasterSource:
                            im = atlas.crop((x, y, x+size, y+size)).convert("RGBA")
                            yield 4, self.pack.image(size, size, im.tobytes()), (1., 0., 0., 1., x, y)
                        else:
                            yield 1, n, (1., 0., 0., 1., x+size/2, y+size/2)
        # room/breakage is read as a CPU erasure mask at its exact byte resolution.
        self.atlas("room/debris", grid)


def artwork(pack):
    from . import export_title, vector_creature, vector_held, vector_lift, vector_npc, vector_panels

    raw = room.source("pfeUI.swf")
    ui = room.Movie("pfeUI", raw)
    movie = Movie(pack, raw)
    art = Artwork(movie, ui)
    texts = pip.text_fields(raw)
    art.interface(texts)
    page = ui.symbols["visPipInv"]
    _, m = hud.find_child(hud.children(ui, page), "pers")
    art.portrait("pip", page, replace(m, x=m.x + 165, y=m.y + 72))
    art.status()
    art.vitals(texts)
    from . import vector_cinema, vector_map
    vector_map.register(art, raw)
    vector_cinema.register(art, raw)
    data, game = room.tables(raw)
    art.spray()
    art.throw(data)
    bodies = art.loot(data)
    art.checkpoint()
    art.scenery()
    art.fixtures(data)
    art.debris(data)
    vector_creature.artwork(art, data)
    vector_npc.artwork(art, game, data)
    vector_lift.register(art, data)
    vector_held.artwork(art, data)
    vector_panels.compile_panels(art)
    export_title.vectors(art, raw)
    print("Artwork sheets:", dict(art.report))
    return bodies


def main():
    pack = Pack()
    actor(pack)
    bodies = artwork(pack)
    loot_shapes(ROOT / ".build/reference", bodies, room.ZOOM)
    pack.write(ROOT / ".build/reference/vector.bin")
    manifest = ROOT / ".build/reference/vector-assets.csv"
    with manifest.open("w", encoding="utf8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("path", "width", "height"))
        for key, size in sorted(pack.sizes.items()):
            writer.writerow((key, *size))
