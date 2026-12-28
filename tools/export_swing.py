"""Register both visVzz frames directly in the drawing library."""
import csv
from math import ceil, floor

from .audit_inventory import tags
from .export_held import ZOOM
from .export_room import lossless, source, u16
from .vector_art import ART
from .vector_shapes import Stream, compose


def bitmap_layer(movie, number):
    (_, layer), = movie.layers(number, 1)
    return bitmap_fill(movie, layer)


def bitmap_fill(movie, layer):
    # A single embedded bitmap fills the shape. Its matrix uses twips per pixel.
    number = layer.number
    kind, shape = movie.symbols[number]
    stream = Stream(shape, 2)
    stream.rect()
    if kind == 83:
        stream.rect()
        stream.byte()
    fills = []
    for _ in range(stream.byte()):
        if kind not in (2, 22, 32, 83) or stream.byte() not in (0x41, 0x43):
            raise ValueError(f"unexpected bitmap fill in {number}")
        bitmap, matrix = stream.word(), stream.matrix()
        if bitmap != 0xffff:
            fills.append((bitmap, matrix))
    (bitmap, matrix), = fills
    raw = source("pfeUI.swf")
    tag, block = next((code, b) for code, b in tags(raw) if code in (20, 35, 36) and u16(b) == bitmap)
    if tag == 35:
        from .export_creature import bitmap as jpeg_alpha
        image = jpeg_alpha(block)
    else:
        image = lossless(block, alpha=tag == 36)
    index = movie.pack.image(*image.size, image.tobytes())
    a, b, c, d, x, y = matrix
    return 4, index, compose(layer.matrix, (a / 20, b / 20, c / 20, d / 20, x, y))


def register(art):
    number = art.ui.symbols["visVzz"]
    if u16(art.ui.sprites[number][2:]) != 2:
        raise ValueError("unexpected visVzz frame count")
    # A shared canvas retains the pivot through rotation, mirroring and frame changes.
    left, right, top, bottom = art.ui.bounds(number)
    x, y = floor(left * ZOOM), floor(top * ZOOM)
    w, h = ceil(right * ZOOM) - x, ceil(bottom * ZOOM) - y
    matrix = (ZOOM, 0., 0., ZOOM, -x, -y)
    normal, empowered = "held/swing", "held/swing_empowered"
    node = art.pack.node([bitmap_layer(art.movie, number)])
    art.pack.roots[normal] = art.pack.node([(1, node, matrix)])
    art.movie.add(empowered, number, 2, matrix)
    art.pack.sizes[normal] = art.pack.sizes[empowered] = (w, h)
    art.report["embedded bitmap"] += 1
    art.report["vector"] += 1

    dest = ART / "held"
    dest.mkdir(parents=True, exist_ok=True)
    with (dest / "swing.csv").open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("id", "x", "y", "w", "h"))
        writer.writerow(("swing", x / ZOOM, y / ZOOM, w / ZOOM, h / ZOOM))
