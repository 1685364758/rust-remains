"""Register held bodies and optional kor masks on exactly the same canvas."""
import csv
from math import ceil, lcm

from .audit_inventory import weapon_model
from .export_held import DEST, ZOOM, kor_layer
from .export_room import u16
from .vector_shapes import RasterSource


def artwork(art, data):
    from .vector_gun import guns

    powered = {weapon_model(node, i, art.ui.symbols)[0] for node in data.findall("weapon")
               if node.get("tip") == "1" and int(node.find("vis").get("lasm", 0))
               for i in range(len(node.findall("char")))}
    manifest = DEST / "masks.csv"
    if not manifest.is_file():
        raise ValueError("Old baked glow cache. Run python -B -m tools.export_held")
    with manifest.open(encoding="utf8", newline="") as stream:
        masks = {row["path"] for row in csv.DictReader(stream)}
    firearms = []
    with (DEST / "index.csv").open(encoding="utf8", newline="") as stream:
        for row in csv.DictReader(stream):
            register(art, row, masks)
            number = art.ui.symbols[row["symbol"]]
            count = u16(art.ui.sprites[number][2:])
            if row["pose"] == "toss" and count > 1:
                art.centered_clip("held/flight/" + row["symbol"], number, count, ZOOM)
            elif row["symbol"] in powered:
                action(art, number, row["symbol"])
            elif row["pose"] == "follow":
                firearms.append(row["symbol"])
    if masks:
        raise ValueError(f"Unknown held masks: {sorted(masks)}")
    guns(art, firearms)


def register(art, row, masks):
    movie = art.movie
    number = art.ui.symbols[row["symbol"]]
    path = row["path"]
    size = tuple(round(float(row[key]) * ZOOM) for key in ("width", "height"))
    ax, ay = (round(float(row[key]) * ZOOM) for key in ("anchor_x", "anchor_y"))

    def canvas(name, layers):
        def draw(w, h):
            if (w, h) != size:
                raise ValueError(f"Wrong held canvas size: {name}")
            node = art.pack.node(movie.group(layers))
            yield 1, node, (ZOOM, 0., 0., ZOOM, ax, ay)

        art.atlas("held/" + name.removesuffix(".png"), draw)

    layers = movie.layers(number, int(row["frame"]))
    canvas(path, layers)
    if path in masks:
        masks.remove(path)
        depth, _ = kor_layer(art.ui, number)
        canvas("mask/" + path, [(depth, dict(layers)[depth])])


def action(art, number, symbol):
    """WClub selects the outer pose while its moving layers keep playing.

    A centered canvas keeps the handle fixed as the silhouette changes.
    Import the original lossless inserts only where the movie uses them.
    """
    from .export_swing import bitmap_fill

    pack, movie, ui = art.pack, art.movie, art.ui
    left, right, top, bottom = ui.bounds(number)
    x, y = (ceil(max(abs(a), abs(b)) + 1) * ZOOM for a, b in ((left, right), (top, bottom)))
    transform = ZOOM, 0., 0., ZOOM, x, y

    def register(name, ops):
        pack.roots[name] = pack.node([(1, pack.node(ops), transform)])
        pack.sizes[name] = 2*x, 2*y
        art.report["held motion"] += 1

    def parts(layers, clock):
        for _, part in layers:
            if part.end or part.effect not in ("", "blend 4", "filter"):
                raise ValueError(f"unsupported action layer in {symbol}")
            if part.number in ui.sprites:
                frame = 1 + clock % u16(ui.sprites[part.number][2:])
                child = pack.node(parts(movie.layers(part.number, frame), clock))
            else:
                try:
                    child = movie.node(part.number, 1, part.ratio, part.color)
                except RasterSource as error:
                    if str(error) != "bitmap":
                        raise
                    yield bitmap_fill(movie, part)
                    continue
            yield 5 if part.effect == "blend 4" else 1, child, part.matrix

    key = "held/action/" + symbol
    if mask := kor_layer(ui, number):
        depth, _ = mask
        register(key + "/mask", parts([(depth, dict(movie.layers(number, 1))[depth])], 0))
    for pose in (2, 3):
        layers = movie.layers(number, pose)
        length = lcm(*(u16(ui.sprites[p.number][2:]) for _, p in layers if p.number in ui.sprites))
        for clock in range(length):
            register(f"{key}/{pose}/{clock + 1}", parts(layers, clock))
