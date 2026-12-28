"""Compile staged NPC poses in source pixels, anchored at the feet."""
import csv
from math import lcm

from .audit_inventory import weapon_model
from .export_room import labels, source, tags, u16
from .export_swing import bitmap_fill, bitmap_layer
from .vector_art import ART
from .vector_shapes import IDENTITY_COLOR, RasterSource, Stream, compose, outline, tint


def insignia(movie, number):
    """The wandering trader's sewn markings are a single embedded text glyph.

    Resolve the glyph outline here, once. No system font or bitmap replacement
    should change the decoration on the costume.
    """
    raw = source("pfeUI.swf")
    symbols = {u16(body): body for kind, body in tags(raw) if kind in (11, 75)}
    text = Stream(symbols[number], 2)
    text.rect()
    matrix = text.matrix()
    glyph_bits, advance_bits = text.byte(), text.byte()
    if text.byte() != 0x8e:
        raise ValueError("unsupported insignia text run")
    font = Stream(symbols[text.word()], 2)
    rgba = text.color(False)
    baseline, height = text.word(), text.word()
    if text.byte() != 1:
        raise ValueError("expected one insignia glyph")
    index = text.read(glyph_bits)
    text.read(advance_bits)
    text.align()
    if text.byte() != 0:
        raise ValueError("unexpected extra insignia runs")
    flags = font.byte()
    font.byte()  # language
    name_length = font.byte()
    font.bit += 8 * name_length
    count = font.word()
    if flags & 8 or not index < count:
        raise ValueError("unsupported embedded font offsets")
    base = font.bit // 8
    offsets = [base + font.word() for _ in range(count + 1)]
    glyph = font.data[offsets[index]:offsets[index + 1]]
    # DefineFont3 outlines use 20 units per em subdivision. Supply the
    # single implicit fill before sharing the regular vector shape decoder.
    scale = height / (20 * 1024)
    a, b, c, d, tx, ty = compose(matrix, (scale, 0., 0., scale, 0., baseline / 20))

    def segment(op, *points):
        xy = []
        for x, y in zip(points[::2], points[1::2]):
            xy.extend((a * x + c * y + tx, b * x + d * y + ty))
        return op, *xy

    stream = Stream(bytes((1, 0, *rgba, 0)) + glyph)
    movie.shapes[number, 0] = [(tuple(segment(*s) for s in path), paint, width)
                               for path, paint, width in outline(stream, 3)]
    movie.symbols[number] = 11, symbols[number]


def idle(art, number, variant=None, color=IDENTITY_COLOR):
    """Gather the independent eye or gesture timeline inside a fixed pose."""
    movie, ui = art.movie, art.ui
    count = u16(ui.sprites[number][2:])
    if count > 1 and variant is None:
        for frame in range(1, count + 1):
            for _, part in movie.layers(number, frame):
                if part.number not in movie.symbols:
                    insignia(movie, part.number)
                # The patient blinks on vector layers over a lossless bed.
                # Register the local bitmap, leaving group transforms intact.
                if part.number in ui.shapes and color == part.color == IDENTITY_COLOR:
                    try:
                        movie.node(part.number, 1, part.ratio)
                    except RasterSource as error:
                        if str(error) != "bitmap":
                            raise
                        from dataclasses import replace
                        local = replace(part, matrix=(1., 0., 0., 1., 0., 0.))
                        movie.cache[part.number, 1, part.ratio, color] = art.pack.node([bitmap_fill(movie, local)])
            yield movie.node(number, frame, color=color)
        return
    frame = 1
    if count > 1:
        # MovieClip.gotoAndStop clamps to the end of the timeline.
        # UnitPonPon rolls 1..33 for the 32-frame stable resident clip.
        frame, variant = min(variant, count), None
    parts = movie.layers(number, frame)
    children = [p for _, p in parts if p.number in ui.sprites]
    if not children:
        if variant is not None:
            raise ValueError(f"missing NPC variant {variant} in {number}")
        try:
            yield movie.node(number, frame, color=color)
        except RasterSource as error:
            if str(error) != "bitmap" or color != IDENTITY_COLOR:
                raise
            yield art.pack.node([bitmap_layer(movie, number)])
        return
    # A portrait can have independent eye, gesture and glow layers.
    # Leave static children and empty registration marks at their own depths.
    if variant is not None and len(children) != 1:
        raise ValueError(f"ambiguous NPC variant {variant} in {number}")
    tracks = []
    for child in children:
        palette = tint(color, child.color)
        poses = list(idle(art, child.number, variant, palette))
        if len(poses) > 1 or variant is not None:
            tracks.append((child, palette, poses))
    ops = movie.group(parts, color)
    slots = []
    for child, palette, poses in tracks:
        anchor = movie.node(child.number, 1, child.ratio, palette)
        mode = 5 if child.effect == "blend 4" else 1
        index = ops.index((mode, anchor, child.matrix))
        slots.append((index, mode, child.matrix, poses))
    for tick in range(lcm(*(len(row[3]) for row in slots))):
        for index, mode, matrix, poses in slots:
            ops[index] = (mode, poses[tick % len(poses)], matrix)
        yield art.pack.node(ops)


def tracks(art, symbol, pose):
    movie, ui = art.movie, art.ui
    (_, root), = movie.layers(ui.symbols[symbol], 1)
    label = labels(ui.sprites[root.number])[pose]
    (_, body), = movie.layers(root.number, label)
    matrix = compose(root.matrix, body.matrix)
    color = tint(root.color, body.color)
    # The idle pose is stopped, even when the body also has sitting animation.
    if pose == "stay":
        yield art.pack.node([(1, movie.node(body.number, 1, body.ratio, color), matrix)])
        return

    count = u16(ui.sprites[body.number][2:])
    frames = [movie.layers(body.number, i + 1) for i in range(count)]
    # Both wings move on their own timeline, independent of the body cycle.
    lengths = {p.number: u16(ui.sprites[p.number][2:]) if p.number in ui.sprites else 1
               for frame in frames for _, p in frame}
    for i in range(lcm(count, *lengths.values())):
        layers = []
        for _, part in frames[i % count]:
            if part.effect or part.end:
                raise ValueError(f"unsupported NPC layer in {symbol}/{pose}")
            node = movie.node(part.number, 1 + i % lengths[part.number], part.ratio,
                              tint(color, part.color))
            layers.append((1, node, compose(matrix, part.matrix)))
        yield art.pack.node(layers)


def dialogue_icons(art):
    """Keep the sign's own playhead inside the important dialogue badge."""
    movie = art.movie
    symbol = art.ui.symbols["visNPCIco"]
    poses = labels(art.ui.sprites[symbol])
    art.pack.roots["npc/status/dial1/0000"] = movie.node(symbol, poses["dial1"])
    parts = movie.layers(symbol, poses["dial2"])
    badge = movie.group([(depth, p) for depth, p in parts
                         if p.number != art.ui.symbols["visualSign1"]])
    sign, = (p for _, p in parts if p.number == art.ui.symbols["visualSign1"])
    for frame in range(1, u16(art.ui.sprites[sign.number][2:]) + 1):
        child = movie.node(sign.number, frame, sign.ratio, sign.color)
        layers = [*badge, (1, child, sign.matrix)]
        art.pack.roots[f"npc/status/dial2/{frame:04d}"] = art.pack.node(layers)
    art.pack.roots["npc/status/quiet/0000"] = art.pack.node(badge)
    return symbol


def artwork(art, game, data):
    actors = set()
    scene = ART.parent / "scene"
    with (scene / "region.csv").open(encoding="utf8", newline="") as stream:
        for room in csv.DictReader(stream):
            folder = scene / room["folder"]
            with (folder / "props.csv").open(encoding="utf8", newline="") as props:
                actors.update((row["id"], row["flying"] == "1")
                              for row in csv.DictReader(props) if row["kind"] == "npc")
    with (scene / "encounters.csv").open(encoding="utf8", newline="") as stream:
        actors.update((row["id"], False) for row in csv.DictReader(stream) if row["kind"] == "npc")
    status = dialogue_icons(art)
    for name, flying in sorted(actors):
        variant = None
        icon = 1
        if name.startswith(("ponpon/", "zebpon/", "stabpon/")):
            family, frame = name.split("/")
            symbol = {"ponpon": "visualPonPon", "zebpon": "visualZebPon", "stabpon": "visualStabPon"}[family]
            variant = int(frame)
        elif name in ("vendor", "doctor"):
            # UnitNPC uses its own class when a placement has no named NPC.
            symbol = "visualDoctor" if name == "doctor" else "visualVendor"
        else:
            speaker, = game.findall(f"npc[@id='{name}']")
            symbol = "visual" + speaker.attrib["vis"]
            icon = int(speaker.get("ico", 1))
            # UnitNPC attaches the idle equipment even to a passive speaker.
            # Keep its pivot independent of the body, as in UnitPon.
            if item := speaker.get("weap"):
                key, _, tier = item.partition("^")
                model, = data.findall(f"weapon[@id='{key}']")
                held, _ = weapon_model(model, int(tier or 0), art.ui.symbols)
                art.pack.roots[f"npc/{name}/held/0000"] = next(idle(art, art.ui.symbols[held]))
        if icon > 1:
            art.pack.roots[f"npc/{name}/icon/0000"] = art.movie.node(status, icon)
        number = art.ui.symbols[symbol]
        mobile = any("fly" in labels(art.ui.sprites[p.number])
                     for _, p in art.movie.layers(number, 1) if p.number in art.ui.sprites)
        for pose in (("stay", "fly") if flying else ("stay",)):
            frames = tracks(art, symbol, pose) if mobile else idle(art, number, variant)
            frames = list(frames)
            # Static eye poses and SpriteBot.osn's calm/combat selector.
            # A civilian monitor never switches to UnitSpriteBot.zlo().
            if symbol in ("visualMentor2", "visualSpriteBot"):
                frames = frames[:1]
            # A static embedded bitmap (the mainframe mural) already has a
            # native density. Upsampling it into a 4K actor cache adds no detail.
            if pose == "stay" and len(frames) == 1:
                ops = art.pack.nodes[frames[0]]
                if len(ops) == 1 and ops[0][0] == 4:
                    pose = "native"
            for index, node in enumerate(frames):
                art.pack.roots[f"npc/{name}/{pose}/{index:04d}"] = node
                art.report["vector"] += 1
