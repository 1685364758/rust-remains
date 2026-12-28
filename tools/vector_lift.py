"""Area effects from the supplied UI and particle sheet."""
from itertools import groupby
import struct
import zlib

from PIL import Image

from .export_creature import strips
from .export_room import tags, u16
from .vector_shapes import IDENTITY


def register(art, data):
    # Area draws visPort from the lower left of a 100 x 100 region. Preserve
    # the halo beyond it. The particle's registration point is its center.
    part, = data.findall("part[@id='purple_spark']")
    for key, clip, w, h, x, y in (
        ("area/portal", "visPort", 126, 126, 13, 113),
        ("area/necr", "visNecr", 126, 126, 13, 113),
        ("area/purple_spark", part.attrib["vis"], 22, 31, 11, 15.5),
    ):
        symbol = art.ui.symbols[clip]
        left, right, top, bottom = art.ui.bounds(symbol)
        if not (-x <= left < right <= w-x and -y <= top < bottom <= h-y):
            raise ValueError(f"geometry outside {clip} canvas")
        art.movie.add(key, symbol, matrix=(2., 0., 0., 2., 2*x, 2*y))
        art.pack.sizes[key] = (2*w, 2*h)

    for key, symbol_name in (("area/lift", "vislift"), ("area/jump", "visjmp")):
        # Both symbols have a horizontal gradient with a vertical blur.
        # Because the color is constant along Y, the three blur passes affect
        # only the coverage at either end. Keep each band as vector geometry.
        symbol = art.ui.symbols[symbol_name]
        (_, layer), = art.movie.layers(symbol, 1)
        body, = (b for tag, b in tags(art.ui.sprites[symbol], 4) if tag == 70)
        count, kind, x, y, flags = struct.unpack("<BBIIB", body[-11:])
        if (count, kind, x, y, flags) != (1, 1, 0, 10 << 16, 3 << 3):
            raise ValueError("unexpected lift filter")
        if art.ui.bounds(layer.number) != (-50., 50., -50., 50.):
            raise ValueError("unexpected lift geometry")
        width, passes = y >> 16, flags >> 3
        coverage = [0.] * (width * passes // 2)
        coverage = coverage + [1.] * 100 + coverage
        for _ in range(passes):
            pad = [0.] * (width // 2)
            samples = pad + coverage + pad
            coverage = [(sum(samples[i:i+width+1]) - (samples[i]+samples[i+width])/2) / width
                        for i in range(len(coverage))]
        layers, top = [], 0
        for alpha, group in groupby(coverage):
            height = len(list(group))
            node = art.movie.node(layer.number, color=((1., 1., 1., alpha * layer.color[0][3]), (0., 0., 0., 0.)))
            layers.append((1, node, (3., 0., 0., height/100, 150., top+height/2)))
            top += height
        art.pack.roots[key] = art.pack.node(layers)
        art.pack.sizes[key] = (300, top)

    part, = data.findall("part[@id='lift']")
    block = strips("sprite1.swf", 36)[part.attrib["blit"]]
    size = u16(block[3:]), u16(block[5:])
    if block[2] != 5 or size != (int(part.attrib["blitx"]), int(part.attrib["blity"])):
        raise ValueError("expected a single lossless lift particle")
    source = Image.frombytes("RGBa", size, zlib.decompress(block[7:]), "raw", "aRGB")
    image = art.pack.image(*size, source.convert("RGBA").tobytes())
    art.pack.roots["area/lift_spark"] = art.pack.node([(4, image, IDENTITY)])
    art.pack.sizes["area/lift_spark"] = size
