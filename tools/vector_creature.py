"""Compile the action and particle sheets from the authored display lists.

Blitted characters use JPEG strips. The bloat's three wing frames also
contain bitmap fills. The bat's nested poses are vector paths except
when its wing blur requires the authored composite. Equipment uses a
separate emitter mask in vector_held.
"""
import csv
from dataclasses import replace
import struct
from math import ceil, sqrt

from PIL import Image

from . import export_creature, export_hazards, export_pulse, export_room, export_swing, vector_captive
from .vector_art import Artwork, ART, table
from .vector_shapes import IDENTITY_COLOR, RasterSource, compose, timeline, tint


def rows(path):
    with path.open(encoding="utf-8", newline="") as stream:
        yield from csv.DictReader(stream)


def frame_node(movie, layers, index=1):
    # A single screen or multiply layer on a transparent stage contributes
    # just its source color. World blending belongs to the particle emitter.
    # Multiple overlapping layers need their original internal blend.
    if len(layers) == 1:
        (_, part), = layers
        if part.effect in ("blend 3", "blend 4") and not part.end:
            kind, record = movie.symbols[part.number]
            length = export_room.u16(record[2:]) if kind == 39 else 1
            child = movie.node(part.number, 1 + (index - 1) % length, part.ratio, part.color)
            return movie.pack.node([(1, child, part.matrix)])
    return movie.pack.node(movie.group(layers))


def mixed_sheet(art, name, samples, resolve):
    """Keep each packed rectangle at its existing registration and scale."""
    pack = art.pack

    def draw(width, height):
        seen = set()
        with Image.open(ART / f"{name}.png") as atlas:
            for row in samples:
                x, y, w, h = (int(row[k]) for k in ("x", "y", "width", "height"))
                if x < 0 or y < 0 or x + w > width or y + h > height:
                    raise ValueError(f"{name} frame outside canvas: {row}")
                if (x, y) in seen:  # Identical cropped frames share one slot.
                    continue
                seen.add((x, y))
                origin = (1., 0., 0., 1., x, y)
                try:
                    node = resolve(row)
                except RasterSource:
                    image = atlas.crop((x, y, x + w, y + h)).convert("RGBA")
                    yield 4, pack.image(w, h, image.tobytes()), origin
                    continue
                # Crop against the same alpha bounds that packed the atlas.
                # Very faint gradient tails can otherwise enter the next slot.
                rect = pack.path([(0, 0., 0.), (1, w, 0.), (1, w, h), (1, 0., h), (3,)])
                z = 1 / float(row["scale"])
                yield 2, rect, origin
                yield 1, node, (z, 0., 0., z, x + float(row["ax"]), y + float(row["ay"]))
                yield (3,)

    art.atlas(name, draw)


def hazard_node(movie, ui, row):
    name, frame = row["clip"], int(row["frame"])
    if name == "visualHealBonusFade":
        # A second sequence on visualHealBonus, not a separate symbol.
        name, frame = "visualHealBonus", frame + export_hazards.HEAL_FADE_START - 1
    root = ui.symbols[name]
    state = export_hazards.ANIMATED_STATE.get(name)
    if state is None or frame < state:
        return movie.node(root, frame)
    # Expand the animated state for one full cycle at its own registration.
    layers = movie.layers(root, state)
    (_, animated), = [(d, p) for d, p in layers if p.number in ui.sprites
                      and export_room.u16(ui.sprites[p.number][2:]) > 1]
    duration = export_room.u16(ui.sprites[animated.number][2:])
    if frame >= state + duration:
        return movie.node(root, frame - duration + 1)
    parts = []
    for _, layer in layers:
        if layer != animated:
            node = movie.node(layer.number, 1, layer.ratio, layer.color)
        else:
            children = []
            for _, child in movie.layers(layer.number, frame - state + 1):
                sprite = ui.sprites.get(child.number)
                count = export_room.u16(sprite[2:]) if sprite is not None else 1
                tick = (frame - state) % count + 1
                node = movie.node(child.number, tick, child.ratio, child.color)
                children.append((5 if child.effect == "blend 4" else 1, node, child.matrix))
            node = movie.pack.node(children)
        parts.append((1, node, layer.matrix))
    return movie.pack.node(parts)


def defensive_magic(art):
    """Resolve the actual named player overlays and their authored pivots."""
    from .export_hud import children, find_child
    from .vector_art import centered_extent

    player = children(art.ui, art.ui.symbols["visualPlayer"])
    art.centered_clip("spells/fetter", find_child(player, "fetter")[0], 1, 2)
    art.centered_clip("spells/inhibitor", find_child(player, "inh")[0], 30, 2)
    art.centered_clip("spells/shield", find_child(player, "shit")[0], 20, 2)
    # A cast lasts ten ticks, the display list clears at tick eight.
    art.centered_clip("spells/blast", art.ui.symbols["visualBlast"], 7, 1)
    root, _ = find_child(player, "cryst")
    # Frames 5 through 10 share the same pose. The release starts at 10.
    frames = (1, 2, 3, 4, 5, 10, 11, 12, 13)
    x, y = centered_extent(art.pack, (art.movie.node(root, f) for f in frames))
    for frame in frames:
        key = f"spells/crystal/{frame}"
        art.movie.add(key, root, frame, (2., 0., 0., 2., 2*x, 2*y))
        art.pack.sizes[key] = 4*x, 4*y
        art.report["vector"] += 1


def action_sheets(art, parts):
    defensive_magic(art)
    ui, movie = art.ui, art.movie
    flashes = {}

    def pulse(row):
        key, frame = row["key"], int(row["frame"])
        if key.endswith("/flash"):
            if key not in flashes:
                symbol = key.removesuffix("/flash")
                _, count, tags = export_pulse.flash(ui.sprites[ui.symbols[symbol]])
                # Isolate the shoot timeline without the stationary held pose.
                clip = struct.pack("<HH", 0, count) + tags + b"\0\0"
                flashes[key] = list(timeline(clip))
            return frame_node(movie, flashes[key][frame - 1], frame)
        if key in ui.symbols:
            number = ui.symbols[key]
        else:
            part = parts[key]
            if "blit" in part.attrib:
                raise RasterSource("bitmap")
            number = ui.symbols[part.attrib["vis"]]
        return frame_node(movie, movie.layers(number, frame))

    def hazard(row):
        return hazard_node(movie, ui, row)

    mixed_sheet(art, "pulse", rows(export_pulse.TABLES / "frames.csv"), pulse)
    mixed_sheet(art, "hazards", rows(ART / "hazards.csv"), hazard)
    export_swing.register(art)


def nest(art, data):
    # visualBloatEmitter stays on frame one. Its nested sacs loop independently
    # of the static body. Reuse the same paths for every instance and frame.
    vis = data.find("unit[@id='ebloat']/vis")
    root = art.ui.symbols[vis.attrib["vclass"]]
    (_, body), = art.movie.layers(root, 1)
    layers = art.movie.layers(body.number, 1)
    width = height = 0
    cells = []
    for index, x, y, w, h, ax, ay, scale in export_creature.nest_layout(art.ui, root):
        parts = []
        for _, layer in layers:
            count = export_room.u16(art.ui.sprites[layer.number][2:])
            child = art.movie.node(layer.number, (index - 1) % count + 1, layer.ratio, layer.color)
            parts.append((1, child, layer.matrix))
        cell = (1 / scale, 0., 0., 1 / scale, x + ax, y + ay)
        cells.append((1, art.pack.node(parts), compose(cell, body.matrix)))
        width, height = max(width, x + w + 1), max(height, y + h + 1)
    key = "creatures/ebloat"
    art.pack.roots[key] = art.pack.node(cells)
    art.pack.sizes[key] = width, height
    art.report["vector"] += 1


def ultra_pose(art, root, frame, color=IDENTITY_COLOR):
    if root not in art.ui.sprites:
        return art.movie.node(root, 1, 0, color)
    count = export_room.u16(art.ui.sprites[root][2:])
    parts = art.movie.layers(root, 1 + (frame - 1) % count)
    return art.pack.node([
        (1, ultra_pose(art, p.number, frame, tint(color, p.color)), p.matrix)
        for _, p in parts
    ])


def scythe_pose(art, root, tick):
    # The original rotates osn and vzz about the same registration point.
    # Keep the source's screen blend and independent fade-in over 20/50 ticks.
    parts = []
    for (_, layer), duration in zip(art.movie.layers(root, 1), (20, 50), strict=True):
        fade = ((1., 1., 1., min(tick / duration, 1.)), (0., 0., 0., 0.))
        node = art.movie.node(layer.number, 1, layer.ratio, tint(layer.color, fade))
        parts.append((5 if layer.effect == "blend 4" else 1, node, layer.matrix))
    return art.pack.node(parts)


def single_timeline(art, data, name):
    vis = data.find(f"unit[@id='{name}']/vis")
    root = art.ui.symbols[export_creature.BODY.get(name) or vis.attrib["vclass"]]
    clip = root
    matrix = (1., 0., 0., 1., 0., 0.)
    if name in (*export_creature.BLOAT_KING, "vortex", "transmitter", "spectre"):
        (_, rotor), = art.movie.layers(root, 1)
        clip, matrix = rotor.number, rotor.matrix
    count = export_creature.timeline_frames(art.ui, name, root, clip)
    cells = []
    width = height = 0
    tween = art.movie if name in (*export_creature.SLIMES, *export_creature.BLOAT_KING) else None
    for index, x, y, w, h, ax, ay, scale in export_creature.vector_layout(art.ui, root, count, tween=tween):
        cell = (1 / scale, 0., 0., 1 / scale, x + ax, y + ay)
        if name == "bossultra":
            node = ultra_pose(art, root, index)
        elif name == "scythe":
            node = scythe_pose(art, root, index)
        elif name in ("spectre", "transmitter"):
            # Each frame of osn is a lossless fill including its own origin.
            from .export_swing import bitmap_fill
            (_, layer), = art.movie.layers(clip, index)
            node = art.pack.node([bitmap_fill(art.movie, layer)])
        else:
            node = art.movie.node(clip, index)
        cells.append((1, node, compose(cell, matrix)))
        width, height = max(width, x + w + 1), max(height, y + h + 1)
    key = "creatures/" + name
    art.pack.roots[key] = art.pack.node(cells)
    art.pack.sizes[key] = width, height
    art.report["vector"] += 1


def thunder(art, name):
    symbol = {"destr1": "visualStolp", "ttur": "visualTTurret", "dront": "visualMegaDron"}[name]
    (_, body), *_ = art.movie.layers(art.ui.symbols[symbol], 1)
    cells = []
    for _, frame, x, y, w, h, ax, ay, _ in export_creature.thunder_frames(name):
        if name == "dront":
            cells.append((1, art.movie.node(body.number, 1), (1.5, 0., 0., 1.5, ax, ay - 60)))
        elif name == "destr1":
            # Layer four is the animated energy column. The live reactor
            # emits its moving light independently from the two solid shells.
            base = compose((1., 0., 0., 1., x + ax, ay), body.matrix)
            for _, layer in art.movie.layers(body.number, frame):
                if not layer.effect:
                    cells.append((1, art.movie.node(layer.number, 1), compose(base, layer.matrix)))
        else:
            (_, turret), (_, shield) = art.movie.layers(body.number, 1)
            base = (3., 0., 0., 3., x + ax, ay)
            flip = (-1., 0., 0., -1., 0., 0.) if frame in (2, 4) else (1., 0., 0., 1., 0., 0.)
            cells.append((1, art.movie.node(turret.number, 1), compose(compose(base, turret.matrix), flip)))
            if frame > 2:
                cells.append((5, art.movie.node(shield.number, 1, 0, shield.color), compose(base, shield.matrix)))
    key = "creatures/" + name
    art.pack.roots[key] = art.pack.node(cells)
    art.pack.sizes[key] = x + w, y + h
    art.report["vector"] += 1


def pony_boss_pose(movie, pose, action, index):
    """Apply the shared pony frame scripts without playing unrelated selectors."""
    if action not in ("stay", "derg", "die", "run", "cast"):
        return movie.node(pose.number, index, pose.ratio, pose.color)

    def head(part, color):
        frame = 1
        if part.instance == b"eye":
            # body_derg and body_die enter on eye 2. Both death stops
            # (the ground and airborne segments) close the eye.
            frame = 3 if action == "die" and index in (20, 33) else 2
        elif part.instance == b"morda" and action == "die":
            frame = 2
        return movie.node(part.number, frame, part.ratio, color)

    def body(part, color):
        if part.instance == b"sleg1" and action in ("stay", "derg"):
            visible = ((d, p) for d, p in movie.layers(part.number, 1) if p.instance != b"mark")
            return movie.pack.node(movie.group(visible, color))
        if part.instance == b"head" and action in ("die", "derg"):
            return movie.pack.node(movie.group(movie.layers(part.number, 1), color, resolve=head))
        frame = 1
        if (action == "run" and part.instance == b"tail"
                or action == "cast" and part.number == movie.names.get("visualNecroNoise")):
            # A newly placed MovieClip starts at 1, even mid-cast. Moving
            # its transform on following frames does not restart it.
            count = export_room.u16(movie.symbols[part.number][1][2:])
            frame = 1 + (index - part.start) % count
        return movie.node(part.number, frame, part.ratio, color)

    return movie.pack.node(movie.group(movie.layers(pose.number, index), pose.color, resolve=body))


def nested(art, data, name):
    symbol = export_creature.BODY.get(name) or data.find(f"unit[@id='{name}']/vis").attrib["vclass"]
    root = art.ui.symbols[symbol]
    cells = []
    width = height = 0
    for _, _, node, matrix, x, y, w, h, ax, ay, scale in export_creature.nested(art.movie, root, name):
        cell = (1 / scale, 0., 0., 1 / scale, x + ax, y + ay)
        cells.append((1, node, compose(cell, matrix)))
        width, height = max(width, x + w + 1), max(height, y + h + 1)
    key = "creatures/" + name
    art.pack.roots[key] = art.pack.node(cells)
    art.pack.sizes[key] = width, height
    art.report["vector"] += 1


def turrets(art, data):
    """Body depth, tracking pivot and indicator use the original named layers."""
    from .vector_art import centered_extent
    from .export_hud import find_child
    movie, pack = art.movie, art.pack

    def register(key, layers, extent=None):
        node = pack.node(layers)
        x, y = extent or centered_extent(pack, [node])
        z = export_creature.ZOOM
        path = "creatures/turrets/" + key
        pack.roots[path] = pack.node([(1, node, (z, 0., 0., z, z*x, z*y))])
        pack.sizes[path] = 2*x*z, 2*y*z
        art.report["vector"] += 1

    variants = export_creature.turret_profiles(data)
    for index in range(6):
        key = f"turret{index}"
        vis = data.find(f"unit[@id='{key}']/vis")
        root = art.ui.symbols[vis.attrib["vclass"]]
        layers, (arm, _) = export_creature.turret_parts(art.ui, root)
        (_, selector), = movie.layers(root, 1)
        if index == 0:
            # The retractable body has a mask, a moving pivot and a
            # separate unfolding sequence. Keep its authored transforms.
            for frame in range(2, export_room.u16(art.ui.sprites[selector.number][2:]) + 1):
                parts = movie.layers(selector.number, frame)
                mask, = (part for _, part in parts if part.end)
                clip = pack.node([(1, movie.node(mask.number), compose(selector.matrix, mask.matrix))])
                extent = centered_extent(pack, [clip])
                for variant in variants:
                    (_, head), = movie.layers(arm, variant)
                    layers_with_head = [
                        (depth, replace(part, number=head.number,
                                        matrix=compose(part.matrix, head.matrix))
                         if part.number == arm else part)
                        for depth, part in parts
                    ]
                    node = pack.node(movie.group(layers_with_head))
                    register(f"fold{variant}/{frame}", [(1, node, selector.matrix)], extent)
        poses = movie.layers(selector.number, 1)
        base = []
        cover = []
        current = base
        for (label, _, _), (_, part) in zip(layers, poses, strict=True):
            if label == "puha":
                current = cover
                continue
            matrix = compose(selector.matrix, part.matrix)
            if label == "light":
                light_matrix = matrix
            elif part.effect == "blend 14":
                # Hard light can be drawn with the existing multiply and
                # screen pipelines, even over the independently turning head.
                # The gradient compiler splits each channel at its midpoint.
                for suffix, bias in (("multiply", 0.), ("screen", -255.)):
                    transform = ((2., 2., 2., 1.), (bias, bias, bias, 0.))
                    node = movie.node(part.number, 1, part.ratio, tint(transform, part.color))
                    register(f"{key}/{suffix}", [(1, node, matrix)])
            else:
                blend = 5 if part.effect == "blend 4" else 1
                current.append((blend, movie.node(part.number, 1, part.ratio, part.color), matrix))
        register(key, base)
        light, _ = find_child(layers, "light")
        for state in range(5):
            ops = list(cover)
            if state:
                ops.append((1, movie.node(light, state + 1), light_matrix))
            if ops:
                register(f"{key}/{state}", ops)
    for variant in variants:
        (_, pose), = movie.layers(arm, variant)
        count = export_room.u16(art.ui.sprites[pose.number][2:])
        for index in range(1, count + 1):
            register(f"head{variant}/{index}", [(1, movie.node(pose.number, index), pose.matrix)])


def mixed_poses(art, data, name):
    vis = data.find(f"unit[@id='{name}']/vis")
    symbol = export_creature.BODY.get(name, vis.attrib["vclass"])
    poses = {key: (clip, matrix) for key, clip, matrix in
             export_creature.flight_states(art.ui, symbol)}

    def resolve(row):
        clip, matrix = poses[row["clip"]]
        node = art.movie.node(clip, int(row["frame"]))
        return art.pack.node([(1, node, matrix)])

    # The corpse reuses the last die frame. Only one copy belongs in the atlas.
    samples = (dict(row, width=row["w"], height=row["h"], ax=row["anchor_x"], ay=row["anchor_y"])
               for row in rows(ART / "creatures/frames.csv")
               if row["id"] == name and row["clip"] != "death")
    mixed_sheet(art, "creatures/" + name, samples, resolve)


def particles(art, parts):
    # The final burst spans nearly the entire screen. Render individual
    # vector poses on demand instead of allocating a 44,550-pixel strip.
    for name in export_creature.BURSTS:
        blast = parts[name]
        if blast.get("anim") != "1" or set(blast.attrib) - {"id", "vis", "minliv", "anim", "imp"}:
            raise ValueError(f"{name} needs particle motion or blending")
        symbol = art.ui.symbols[blast.attrib["vis"]]
        for frame in range(1, int(blast.attrib["minliv"]) + 1):
            art.pack.roots[f"creatures/{name}/{frame:03}"] = art.movie.node(symbol, frame)
    seen = set()
    for row in rows(ART / "creatures/secretions.csv"):
        if not row["symbol"] or row["symbol"] in seen:
            continue
        seen.add(row["symbol"])
        def droplet(_w, _h):
            zoom = 1 / float(row["scale"])
            for frame in range(int(row["frames"])):
                x = float(row["ax"]) + frame * int(row["width"])
                matrix = (zoom, 0., 0., zoom, x, float(row["ay"]))
                yield 1, art.movie.node(art.ui.symbols[row["symbol"]], frame + 1), matrix

        art.atlas("creatures/" + row["symbol"], droplet)

    for row in rows(ART / "creatures/effects.csv"):
        part = parts[row["id"]]
        if "blit" in part.attrib or row["id"] in export_creature.ENCLAVE_ARMS:
            # These weapon clips contain bitmap fills in the source movie.
            continue
        number = art.ui.symbols[part.attrib["vis"]]

        def strip(w, h):
            count = int(row["count"])
            width = int(row["w"])
            columns = int(row["columns"])
            height = int(row["h"])
            if (columns * width, ((count + columns - 1) // columns) * height) != (w, h):
                raise ValueError(f"mismatched particle sheet: {row['id']}")
            z = 1 / float(row["scale"])
            ax, ay = float(row["ax"]), float(row["ay"])
            for i in range(count):
                layers = art.movie.layers(number, i + 1)
                if layers:
                    node = frame_node(art.movie, layers)
                    yield 1, node, (z, 0., 0., z, i % columns * width + ax, i // columns * height + ay)

        art.atlas("creatures/" + row["id"], strip)

    def sign(w, h):
        part = parts["sign1"]
        number = art.ui.symbols[part.attrib["vis"]]
        slot = table("hud/sign.csv")["sign"]
        # export_sign retains the intentionally blank first frame and gutter.
        left, top, width, height = (float(slot[k]) * 2 for k in ("x", "y", "width", "height"))
        columns = int(w / width)
        count = int(part.attrib["minliv"])
        if columns * width != w or columns * h != count * height:
            raise ValueError("mismatched tutorial marker sheet")
        for i in range(count):
            node = art.movie.node(number, i + 1)
            if art.pack.nodes[node]:
                yield 1, node, (2., 0., 0., 2., i % columns * width - left, i // columns * height - top)

    art.atlas("hud/sign", sign)


def wall_glows(ui, symbol):
    """Read each PlaceObject3's single outer glow, before blend/cache flags."""
    for tag, body in export_room.tags(ui.sprites[symbol], 4):
        if tag != 70 or not body[1] & 1:
            continue
        tail = int(bool(body[1] & 2)) + int(bool(body[1] & 4))
        glow = struct.Struct("<BB4BIIHB")
        count, kind, r, g, b, a, x, y, strength, flags = glow.unpack_from(
            body, len(body) - tail - glow.size)
        if (count, kind, flags & 0xe0) != (1, 2, 0x20) or x != y:
            raise ValueError("expected a single symmetric outer wall glow")
        # Match the variance of the source's repeated blur passes.
        yield (r, g, b, a), x / 65536 * sqrt(flags & 31), strength / 256


def summons(art):
    """The moon spins around osn. The field opens about its body center."""
    from .export_swing import bitmap_fill
    from .vector_art import centered_extent
    movie, pack = art.movie, art.pack
    (_, moon), = movie.layers(art.ui.symbols["visualMoon"], 1)
    art.centered_clip("spells/moon", moon.number, 2, 2)
    # The owl's gun has no resting artwork or emit offset. Its shoot
    # timeline contains four shrinking screen-blended flashes at (0, 0).
    laser = art.ui.symbols["visowllaser"]
    if movie.layers(laser, 1) or export_room.u16(art.ui.sprites[laser][2:]) != 5:
        raise ValueError("unexpected owl muzzle timeline")
    poses = [frame_node(movie, movie.layers(laser, i), i) for i in range(2, 6)]
    x, y = centered_extent(pack, poses)
    pack.roots["spells/owllaser"] = pack.node([
        (1, node, (2., 0., 0., 2., x * 2, (2 + 4 * i) * y))
        for i, node in enumerate(poses)
    ])
    pack.sizes["spells/owllaser"] = 4*x, 4*y*len(poses)
    art.report["vector"] += 1
    # The source ghost tile is a single lossless 40px bitmap.
    (_, tile), = movie.layers(art.ui.symbols["tileGwall"], 1)
    op = bitmap_fill(movie, tile)
    pack.roots["spells/gwall"] = pack.node([op])
    pack.sizes["spells/gwall"] = pack.images[op[1]][:2]
    art.report["vector"] += 1
    for name, symbol, height, pivot in (("mwall", "vismwall", 150, 60),
                                         ("gwall", "visualGwall", 40, 0)):
        root = art.ui.symbols[symbol]
        glows = list(wall_glows(art.ui, root))
        if len(glows) != export_room.u16(art.ui.sprites[root][2:]):
            raise ValueError(f"incomplete wall animation: {symbol}")
        pad = 1 + ceil(max(g[1] for g in glows) / 2)
        width, height = (40 + 2 * pad) * 2, (height + 2 * pad) * 2
        origin = (2., 0., 0., 2., width / 2, height / 2 + pivot * 2)
        # The ghost placement emitter ends one frame before the clip.
        if name == "gwall":
            glows.pop()
        for frame, (rgba, blur, strength) in enumerate(glows, 1):
            key = f"spells/{name}/{frame}"
            (_, part), = movie.layers(root, frame)
            placement = compose(origin, part.matrix)
            if name == "gwall":
                w, h, pixels = pack.images[op[1]]
                alpha = part.color[0][3]
                tinted = bytearray(pixels)
                tinted[3::4] = bytes(round(a * alpha) for a in pixels[3::4])
                layer = (4, pack.image(w, h, tinted), compose(placement, op[2]))
            else:
                layer = (1, movie.node(part.number, 1, part.ratio, part.color), placement)
            # Identical geometry can carry different filters at different times.
            # The geometry is shared, the filtered root must stay distinct.
            node = len(pack.nodes)
            pack.nodes.append((layer,))
            pack.roots[key] = node
            pack.sizes[key] = width, height
            if blur and strength:
                pack.glows[node] = rgba, blur * 2, strength
            art.report["vector"] += 1


def portrait(art, symbol, color=IDENTITY_COLOR):
    """Unit.initIcos uses the first pose, with no combat overlays or timers."""
    try:
        return art.movie.node(symbol, color=color)
    except RasterSource:
        if symbol not in art.ui.sprites:
            raise
    # Keep mixed poses as references to the same paths and embedded fills.
    # An isolated portrait has no world backdrop for a filter or hard light.
    parts = []
    for _, layer in art.movie.layers(symbol, 1):
        if layer.end:
            raise ValueError(f"unexpected portrait mask in {symbol}")
        try:
            child = portrait(art, layer.number, tint(color, layer.color))
        except RasterSource as error:
            if str(error) != "bitmap":
                raise
            parts.append(export_swing.bitmap_fill(art.movie, layer))
        else:
            parts.append((5 if layer.effect == "blend 4" else 1, child, layer.matrix))
    return art.pack.node(parts)


def bestiary(art, data):
    from .vector_art import points
    from math import floor

    icons = []
    for unit in data.findall("unit[@cat='3']"):
        name = unit.attrib["id"]
        vis = unit.find("vis").attrib
        if "blit" in vis:
            # The three Enclave pilots share a single journal record.
            sheet = "bossencl1" if name == "bossencl" else name
            path = f"creatures/{sheet}"
            w = int(vis["sprX"])
            h = int(vis.get("sprY", w))
            x, y = int(vis.get("icoX", 0)) * w, int(vis.get("icoY", 0)) * h
            with Image.open(ART / f"{path}.png") as strip:
                if x + w > strip.width or y + h > strip.height:
                    raise ValueError(f"missing portrait cell for {name}")
        else:
            path = f"bestiary/{name}"
            node = portrait(art, art.ui.symbols[vis["vclass"]])
            xs, ys = zip(*points(art.pack, node))
            left, top = floor(min(xs)), floor(min(ys))
            w, h = ceil(max(xs)) - left + 2, ceil(max(ys)) - top + 2
            x = y = 0
            art.pack.roots[path] = art.pack.node([(1, node, (1., 0., 0., 1., 1-left, 1-top))])
            art.pack.sizes[path] = w, h
        icons.append((name, path, x, y, w, h))
    export_creature.table("bestiary.csv", "id path x y width height", icons)


def artwork(art: Artwork, data):
    bestiary(art, data)
    from . import vector_thunder
    vector_thunder.register(art)
    # -ReuseArt must not mix the old, premultiplied cache with screen.wesl.
    effects = [f"creatures/{row['id']}.png" for row in rows(ART / "creatures/effects.csv")
               if row["blend"] in ("screen", "multiply")]
    for path in ["pulse.png", *effects]:
        with Image.open(ART / path) as image:
            if image.info.get("ScreenAlpha") != "straight":
                raise ValueError(
                    f"Stale screen atlas {path}. Before using -ReuseArt, run "
                    "'python -B -m tools.export_creature' and 'python -B -m tools.export_pulse'.")
    parts = {part.attrib["id"]: part for part in data.findall("part")}
    parts.update((part.attrib["id"], part) for part in export_creature.attachments(data))
    parts.update((part.attrib["id"], part) for part in export_creature.electric_parts(data, art.ui))
    action_sheets(art, parts)
    turrets(art, data)
    summons(art)
    nest(art, data)
    vector_captive.register(art)
    for name in export_creature.SPECIES:
        if name in (*export_creature.THUNDER_CHILDREN, "destr1"):
            thunder(art, name)
        elif name in export_creature.NESTED:
            nested(art, data, name)
        elif name in (*export_creature.BLOAT_KING, *export_creature.SLIMES, "eant", "vortex", "bossultra", "scythe", "transmitter", "spectre"):
            single_timeline(art, data, name)
    for name in ("bloodwing", "bloodwing2", "sentinel"):
        mixed_poses(art, data, name)
    particles(art, parts)
