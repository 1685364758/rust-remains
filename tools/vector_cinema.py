"""Compile visualScene's timelines as shared native draw lists."""
from functools import cache
from io import BytesIO
from math import cos, sin, sqrt
from struct import Struct

from PIL import Image

from .audit_inventory import labels, tags
from .export_creature import bitmap
from .vector_shapes import IDENTITY_COLOR, RasterSource, Stream, tint


def photo(movie, number, jpeg):
    kind, shape = movie.symbols[number]
    s = Stream(shape, 2)
    s.rect()
    if kind == 83:
        s.rect()
        s.byte()
    fills = []
    for _ in range(s.byte()):
        if s.byte() not in (0x41, 0x43):
            raise ValueError("unexpected scene image fill")
        image, matrix = s.word(), s.matrix()
        if image != 0xffff:
            fills.append((image, matrix))
    (image, (a, b, c, d, x, y)), = fills
    tag, raw = jpeg[image]
    pixels = bitmap(raw) if tag == 35 else Image.open(BytesIO(raw[2:])).convert("RGBA")
    slot = movie.pack.image(*pixels.size, pixels.tobytes())
    return movie.pack.node([(4, slot, (a/20, b/20, c/20, d/20, x, y))])


def gameover(movie, scene, root):
    """The black emblem on a black stage is visible only through its filters."""
    pack = movie.pack
    (_, emblem), = ((depth, p) for depth, p in movie.layers(scene, 1) if p.effect == "filter")
    record, = (body for tag, body in tags(movie.symbols[scene][1], 4)
               if tag == 70 and body[1] & 1)
    # PlaceObject3 ends in a DropShadowFilter followed by an outer GlowFilter.
    filters = Struct("<BB4BIIiiHBB4BIIHB")
    (count, drop, r, g, b, alpha, _, _, angle, distance, strength, flags,
     glow, gr, gg, gb, ga, x, y, peak, mode) = filters.unpack(record[-filters.size:])
    if (count, drop, glow, flags & 0xe0, mode & 0xe0) != (2, 0, 2, 0x20, 0x20) or x != y:
        raise ValueError("unexpected gameover emblem filters")

    # The renderer supports one outer glow per root. Use the source silhouette
    # for the offset shadow underneath, without its separate 3px blur.
    color = (0., 0., 0., alpha / 255 * strength / 256), (r, g, b, 0.)
    shadow = movie.node(emblem.number, color=color)
    a, b, c, d, tx, ty = emblem.matrix
    dx = cos(angle / 65536) * distance / 65536
    dy = sin(angle / 65536) * distance / 65536
    node = pack.node([(1, shadow, (a, b, c, d, tx + dx, ty + dy)), *pack.nodes[root]])
    pack.glows[node] = (gr, gg, gb, ga), x / 65536 * sqrt(mode & 31), peak / 256
    return node


def register(art, raw):
    movie, pack = art.movie, art.pack
    scene = movie.names["visualScene"]
    jpeg = {int.from_bytes(body[:2], "little"): (tag, body)
            for tag, body in tags(raw) if tag in (21, 35)}
    fields = {int.from_bytes(body[:2], "little") for tag, body in tags(raw) if tag == 37}
    photos = {}

    @cache
    def ages(number):
        # A nested clip's clock starts when it appears at this depth.
        movie.layers(number, 1)
        frames = []
        previous = {}
        for layers in movie.frames[number]:
            previous = {(depth, p.number): previous.get((depth, p.number), -1) + 1
                        for depth, p in layers}
            frames.append(previous)
        return frames

    @cache
    def costume(number):
        # A labelled wardrobe is a selector, not a looping animation.
        # Each limb uses a different index for the same suit.
        return labels(movie.symbols[number][1]).get("ali")

    # Share the in-game actor palette and style selectors. Only the player's
    # named components belong to these slots, never the other flyer.
    def actor(name):
        return movie.names["pfe_fla." + name]

    slots = {actor("zrak_30"): 3, actor("magic_36"): 4, actor("eye0_29"): 5}
    for name in ("tail_run_453", "hair_31", "mane_run_464"):
        for _, layer in movie.layers(actor(name), 1):
            slots[layer.number] = {b"h0": 1, b"h1": 2}[layer.instance]
    for name in ("sleg2a0_4", "sleg10_6", "fleg10_10", "fleg20_12",
                 "fleg30_14", "korpus0_19", "neck0_21", "morda0_27",
                 "ear0_34", "horn_35", "fleg3a0_51", "sleg20_53", "horn2_48"):
        slots[actor(name)] = 0
    eye = actor("eye_28")

    @cache
    def resolve(number, age, ratio, color, hold=0, selected=None):
        kind, _ = movie.symbols[number]
        if kind != 39:
            if number in photos:
                return photos[number]
            try:
                return movie.node(number, ratio=ratio, color=color)
            except RasterSource:
                photos[number] = photo(movie, number, jpeg)
                return photos[number]

        starts = ages(number)
        if selected is None and number in slots:
            slot = slots[number]
            count = len(starts) if slot in (1, 2, 5) else 1
            choices = tuple(resolve(number, age, ratio, color, selected=i) for i in range(count))
            return pack.node([(6, slot, choices)])
        if selected is None and number == eye:
            selected = 0
        if selected is None and (outfit := costume(number)):
            selected = outfit - 1
        frame = age % len(starts) if selected is None else selected
        ops, clips = [], []
        for depth, part in movie.layers(number, frame+1):
            while clips and clips[-1] < depth:
                ops.append((3,))
                clips.pop()
            if part.number in fields:
                # The epilogue is a live text field bound to the language pack.
                continue
            if part.end:
                ops.append((2, movie.mask(part), part.matrix))
                clips.append(part.end)
                continue
            elapsed = age + hold if selected is not None else age - frame + starts[frame][depth, part.number] + hold
            child = resolve(part.number, elapsed, part.ratio, tint(color, part.color))
            if pack.nodes[child]:
                # Flash's decorative filters and hard-light highlights use
                # normal source-over where no corresponding blend is available.
                ops.append((5 if part.effect == "blend 4" else 1, child, part.matrix))
        return pack.node(ops + [(3,)] * len(clips))

    layout = labels(movie.symbols[scene][1])
    for label in ("thunder1", "thunder2", "thunder3", "endgame", "gameover"):
        (_, part), = movie.layers(scene, layout[label])
        for age in range(len(ages(part.number))):
            name = f"scene/{label}/{age+1:03}"
            node = resolve(part.number, age, 0, IDENTITY_COLOR)
            pack.roots[name] = gameover(movie, part.number, node) if label == "gameover" else node
            # Dialogue stops the camera, not the nested flight timeline.
            if (label, age+1) in {("thunder2", 2), ("thunder3", 2), ("thunder3", 50)}:
                flyer = movie.layers(part.number, age+1)[0][1]
                for tick in range(len(ages(flyer.number))):
                    pack.roots[f"hold/{name}/{tick:03}"] = resolve(
                        part.number, age, 0, IDENTITY_COLOR, hold=tick)
