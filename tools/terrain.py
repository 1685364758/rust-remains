"""Compile shared, unlit material patches and room display lists.

20 pixels is one quadrant of a 40-pixel terrain cell. Keeping the masked
quadrants preserves partial floors and filtered edges across material seams.
Only the opacity of the cast shadow needs its own (monochrome) patches.
"""
from collections import defaultdict
from pathlib import Path
import struct

from .vector_shapes import Postcard

# 32 patches occupy 50 KiB. Larger batches repeatedly evicted common
# material pages while loading neighbouring rooms.
PAGE_PATCHES = 32


class TerrainBank:
    def __init__(self, stream):
        self.stream = stream
        self.sprites = {}
        self.tiles = {}
        self.pages = {}
        self.count = 0

    def write(self, key, data):
        name = key.encode("utf8")
        self.stream.write(struct.pack("<HI", len(name), len(data)))
        self.stream.write(name)
        self.stream.write(data)

    def block(self):
        self.count += 1
        return self.count

    def sprite(self, image):
        pixels = image.tobytes()
        key = (image.size, pixels)
        if key not in self.sprites:
            index = self.block()
            self.sprites[key] = index
            self.write(f"terrain/{index}", pixels)
        return self.sprites[key], *image.size

    def patches(self, material, image):
        side = 40 if image.mode == "L" else 20
        cols = image.width // side
        assert image.width % side == image.height % side == 0
        bounds = image.getbbox()
        if not bounds:
            return []
        left, top, right, bottom = bounds
        # Read the layer once. Pillow's per-tile encoder allocates a large
        # scratch buffer for every 1600-byte patch on crowded maps.
        assert image.mode in ("L", "RGBA")
        raster = image.tobytes()
        pitch = side * len(image.getbands())
        stride = pitch * cols
        groups = defaultdict(list)
        for y in range(top // side, (bottom + side - 1) // side):
            for x in range(left // side, (right + side - 1) // side):
                start = y * side * stride + x * pitch
                pixels = b"".join(raster[i:i + pitch]
                                  for i in range(start, start + side * stride, stride))
                alpha = pixels[3::4] if image.mode == "RGBA" else pixels
                if not alpha.strip(b"\0"):
                    continue
                tile = (image.mode, pixels)
                location = self.tiles.get(tile)
                if location is None:
                    family = (image.mode, material)
                    if family not in self.pages:
                        self.pages[family] = (self.block(), bytearray())
                    page, data = self.pages[family]
                    # Both tile sizes use 1600 bytes. Group pages by material
                    # so a room reads only the terrain families it uses.
                    slot = len(data) // len(pixels)
                    opaque = image.mode == "RGBA" and not alpha.strip(b"\xff")
                    location = self.tiles[tile] = (page, slot, opaque)
                    data.extend(pixels)
                    if slot + 1 == PAGE_PATCHES:
                        self.write(f"terrain/{page}", data)
                        del self.pages[family]
                page, slot, opaque = location
                groups[page].append((y * cols + x, slot, opaque))
        return list(groups.items())

    def finish(self):
        for page, data in self.pages.values():
            self.write(f"terrain/{page}", data)
        self.stream.write(bytes(6))
        print(f"{len(self.tiles)} shared patches, {len(self.sprites)} shared images")


def palette(rgb):
    return bytes(min(255, max(0, round(i * factor))) for factor in rgb for i in range(256))


def recipe(size, wallpaper, darkness, rgb, layers, objects, transparent):
    out = Postcard()
    for n in (*size, *wallpaper):
        out.uint(n)
    out.extend((darkness, transparent))
    gain = max(1, 1 + (170 - darkness) / 33)
    for table in (palette(rgb), palette(tuple(c * gain for c in rgb))):
        out.extend(out.rows(table))
    for layer in layers:
        for page, patches in out.rows(layer):
            out.uint(page)
            for cell, slot, opaque in out.rows(patches):
                out.uint(cell)
                out.extend((slot, opaque))
    for kind, states, sprite, (x, y) in out.rows(objects):
        out.extend((kind, states))
        for n in sprite:
            out.uint(n)
        for n in (x, y):
            out.uint((n << 1) ^ (n >> 31))
    return out


def compile_bank(path: Path, draw, selected):
    pending = path.with_suffix(".tmp")
    with pending.open("wb") as stream:
        bank = TerrainBank(stream)
        for land, room, name in selected:
            bank.write(f"rooms/{name}.room", draw(bank, land, room, name))
        bank.finish()
    pending.replace(path)
