"""Compile SWF shape edges and nested display lists into the native path library.

The input is data only. No ActionScript runs in the converter or in the game.
Coordinates are top-left, y-down in author pixels. All Flash-specific units,
layer depth, palette transforms and fill-side conventions are resolved here.
"""
from collections import defaultdict
import csv
from dataclasses import dataclass
import struct
import subprocess

from .audit_inventory import tags
from .audit_reference import ROOT

STAGE = ROOT / ".build/reference/work/actor-work/stage"
IDENTITY = (1., 0., 0., 1., 0., 0.)
IDENTITY_COLOR = ((1., 1., 1., 1.), (0., 0., 0., 0.))
# SWF blend modes map to the child variants in vector::scene::Op.
CHILD_OPS = {"": 1, "blend 4": 5, "blend 13": 7, "blend 14": 8}
CHILD_TAGS = frozenset(CHILD_OPS.values())


class RasterSource(ValueError):
    """A source bitmap or effect requires the authored composited image."""


def compose(outer, inner):
    a, b, c, d, x, y = outer
    e, f, g, h, u, v = inner
    return (a*e + c*f, b*e + d*f, a*g + c*h, b*g + d*h, a*u + c*v + x, b*u + d*v + y)


def tint(outer, inner):
    if outer == IDENTITY_COLOR:
        return inner
    if inner == IDENTITY_COLOR:
        return outer
    m, a = outer
    n, b = inner
    return (tuple(x*y for x, y in zip(m, n)), tuple(x*y+z for x, y, z in zip(m, b, a)))


def colorize(rgba, color):
    if color == IDENTITY_COLOR:
        return rgba
    return tuple(min(255, max(0, round(x*m+a))) for x, m, a in zip(rgba, *color))


def gradient_stops(stops, color):
    # Flash transforms the interpolated sample, then clamps each channel.
    # Clipping the endpoints first extends a fading gradient beyond its
    # visible radius and exposes the rectangular crop of an atlas cell.
    left, first = stops[0]
    yield left, colorize(first, color)
    for right, last in stops[1:]:
        cuts = set()
        if right > left:
            for x, y, mul, add in zip(first, last, *color):
                start, end = x * mul + add, y * mul + add
                for limit in (0, 255):
                    if min(start, end) < limit < max(start, end):
                        cuts.add((limit - start) / (end - start))
        for t in sorted(cuts):
            rgba = tuple(x + t * (y - x) for x, y in zip(first, last))
            yield left + t * (right - left), colorize(rgba, color)
        yield right, colorize(last, color)
        left, first = right, last


def colored(paint, color):
    if color == IDENTITY_COLOR:
        return paint
    if paint[0] == 0:
        return (0, colorize(paint[1], color))
    return (paint[0], paint[1], tuple(gradient_stops(paint[2], color)), *paint[3:])


class Stream:
    """MSB-first bits within a field, little endian for byte-aligned integers."""
    def __init__(self, data, start=0):
        self.data = data
        self.bit = start * 8

    def read(self, n, signed=False):
        if n == 0:
            return 0
        start = self.bit >> 3
        self.bit += n
        stop = (self.bit + 7) >> 3
        if stop > len(self.data):
            raise ValueError("truncated shape data")
        v = (int.from_bytes(self.data[start:stop], "big") >> (-self.bit % 8)) & ((1 << n) - 1)
        if signed and v & (1 << (n-1)):
            v -= 1 << n
        return v

    def align(self):
        self.bit = (self.bit + 7) & ~7

    def byte(self):
        self.bit += 8
        return self.data[(self.bit >> 3)-1]

    def word(self):
        self.bit += 16
        return struct.unpack_from("<H", self.data, (self.bit >> 3)-2)[0]

    def pair(self, width):
        return (self.read(width, True), self.read(width, True))

    def rect(self):
        width = self.read(5)
        bounds = self.pair(width) + self.pair(width)
        self.align()
        return bounds

    def matrix(self, gradient=False):
        a, d = self.pair(self.read(5)) if self.read(1) else (65536, 65536)
        b, c = self.pair(self.read(5)) if self.read(1) else (0, 0)
        x, y = self.pair(self.read(5))
        self.align()
        # Gradient space is a square [-16384,16384] mapped to local twips.
        unit = 16384 / 20 / 65536 if gradient else 1 / 65536
        return a*unit, b*unit, c*unit, d*unit, x / 20, y / 20

    def color(self, alpha=True):
        rgb = self.byte(), self.byte(), self.byte()
        return rgb + (self.byte() if alpha else 255,)

    def cx(self):
        add, mult, n = self.read(1), self.read(1), self.read(4)
        m = tuple(self.read(n, True)/256 for _ in range(4)) if mult else IDENTITY_COLOR[0]
        a = tuple(self.read(n, True) for _ in range(4)) if add else IDENTITY_COLOR[1]
        self.align()
        return m, a


def count(s, version):
    size = s.byte()
    return s.word() if size == 255 and version > 1 else size


def fill(s, version):
    style = s.byte()
    if 0x40 <= style <= 0x43:
        if read_bitmap := getattr(s, "bitmap_fill", None):
            return read_bitmap(style)
        raise RasterSource("bitmap")
    if style == 0:
        return 0, s.color(version >= 3)
    if style in (16, 18, 19):
        matrix = s.matrix(True)
        flags = s.byte()
        stops = tuple((s.byte()/255, s.color(version >= 3)) for _ in range(flags & 15))
        if flags & 0xf0 == 0x40 and style != 19:
            return (4 if style == 16 else 5), matrix, stops
        if flags & 0xf0:
            raise ValueError(f"unsupported spread or interpolation {style}/{flags}")
        if style == 19:
            focus = s.word()
            return 3, matrix, stops, (focus - 65536 if focus >= 32768 else focus) / 256
        return (1 if style == 16 else 2), matrix, stops
    raise ValueError(f"unsupported shape fill 0x{style:02x}")


def styles(s, version):
    fills = [None] + [fill(s, version) for _ in range(count(s, version))]
    lines = [None]
    for _ in range(count(s, version)):
        # Zero is reserved for fills in the native draw list. Keep hairlines
        # at the smallest SWF unit and let the renderer guarantee a device
        # pixel after applying the complete placement and display transform.
        width = max(1, s.word()) / 20
        if version == 4:
            flags = s.byte()
            s.byte()
            if (flags >> 4) & 3 == 2:
                s.word()
            paint = fill(s, version) if flags & 8 else (0, s.color())
        else:
            paint = (0, s.color(version >= 3))
        lines.append((paint, width))
    return fills, lines


def contours(edges, closed):
    """Join directed segments by their shared integer endpoints before scaling."""
    by_start = defaultdict(list)
    for i, edge in reversed(list(enumerate(edges))):
        by_start[edge[0]].append(i)
    used = set()
    for i, edge in enumerate(edges):
        if i in used:
            continue
        start = edge[0]
        yield 0, start[0]/20, start[1]/20
        while True:
            used.add(i)
            _, control, end = edges[i]
            if control is None:
                yield 1, end[0]/20, end[1]/20
            else:
                yield 2, control[0]/20, control[1]/20, end[0]/20, end[1]/20
            if end == start:
                yield (3,)
                break
            options = by_start[end]
            while options and options[-1] in used:
                options.pop()
            if not options:
                if closed:
                    yield (3,)
                break
            i = options.pop()


def outline(s, version, *, palette=None, geometry=None):
    fills, lines = styles(s, version) if palette is None else palette
    nfill, nline = s.read(4), s.read(4)
    left = right = line = 0
    x = y = 0
    fill_edges = defaultdict(list)
    line_edges = defaultdict(list)

    def flush():
        for i, edges in sorted(fill_edges.items()):
            yield tuple(contours(edges, True)), fills[i], 0.
        for i, edges in sorted(line_edges.items()):
            yield tuple(contours(edges, False)), *lines[i]
        fill_edges.clear()
        line_edges.clear()

    while True:
        if not s.read(1):
            flags = s.read(5)
            if not flags:
                yield from flush()
                return
            if flags & 1:
                x, y = s.pair(s.read(5))
            if flags & 2:
                left = s.read(nfill)
            if flags & 4:
                right = s.read(nfill)
            if flags & 8:
                line = s.read(nline)
            if flags & 16:
                if palette is not None:
                    raise ValueError("unexpected new styles in morph edges")
                yield from flush()
                s.align()
                fills, lines = styles(s, version)
                nfill, nline = s.read(4), s.read(4)
            continue
        straight, width = s.read(1), s.read(4) + 2
        old = x, y
        control = None
        if straight:
            general = s.read(1)
            vertical = False if general else s.read(1)
            x += 0 if vertical else s.read(width, True)
            y += s.read(width, True) if general or vertical else 0
        else:
            dx, dy = s.pair(width)
            control = x + dx, y + dy
            dx, dy = s.pair(width)
            x, y = control[0] + dx, control[1] + dy
        if geometry is not None:
            geometry.append((old, control, (x, y)))
        if left and left != right:
            fill_edges[left].append(((x, y), control, old))
        if right and left != right:
            fill_edges[right].append((old, control, (x, y)))
        if line:
            line_edges[line].append((old, control, (x, y)))


def static_morph(data, ratio):
    """DefineMorphShape with a fixed contour and animated paints."""
    s = Stream(data, 2)
    s.rect()
    s.rect()
    offset = s.word() | (s.word() << 16)
    end_edges = s.bit // 8 + offset
    t = ratio / 65535

    def lerp(a, b):
        return a + (b - a) * t

    def rgba(a, b):
        return tuple(round(v) for v in map(lerp, a, b))

    def paint():
        kind = s.byte()
        if kind == 0:
            return 0, rgba(s.color(), s.color())
        if kind not in (16, 18):
            raise ValueError(f"unsupported morph fill 0x{kind:02x}")
        matrix = tuple(map(lerp, s.matrix(True), s.matrix(True)))
        stops = []
        for _ in range(s.byte()):
            start, first = s.byte(), s.color()
            end, last = s.byte(), s.color()
            stops.append((lerp(start, end) / 255, rgba(first, last)))
        return (1 if kind == 16 else 2), matrix, tuple(stops)

    fills = [None] + [paint() for _ in range(count(s, 3))]
    lines = [None]
    for _ in range(count(s, 3)):
        width = lerp(s.word(), s.word())
        color = rgba(s.color(), s.color())
        lines.append(((0, color), max(1, width) / 20))

    # Only StartEdges carries the fill and line indices. Compare the raw
    # twip coordinates before joining or reversing any sides of a contour.
    first, last = [], []
    paths = list(outline(s, 3, palette=(fills, lines), geometry=first))
    s.align()
    if s.bit != end_edges * 8:
        raise ValueError("morph start edges size mismatch")
    end_paths = list(outline(s, 3, palette=(fills, lines), geometry=last))
    s.align()
    if s.bit != len(data) * 8 or end_paths or first != last:
        raise ValueError("expected identical unstyled morph end edges")
    # Flash emits an invisible stroke even on some fill-only shapes.
    return [(path, fill, width) for path, fill, width in paths if not width or fill[1][3]]


def shape(kind, data):
    s = Stream(data, 2)
    s.rect()
    if kind == 83:
        s.rect()
        s.byte()
    result = list(outline(s, {2: 1, 22: 2, 32: 3, 83: 4}[kind]))
    s.align()
    if s.bit != 8 * len(data):
        raise ValueError(f"shape size mismatch: {s.bit//8} of {len(data)} bytes")
    return result


@dataclass(frozen=True)
class Placement:
    number: int = 0
    matrix: tuple = IDENTITY
    color: tuple = IDENTITY_COLOR
    ratio: int = 0
    end: int = 0
    effect: str = ""
    blur: tuple = ()
    instance: bytes = b""
    start: int = 1


def timeline(data):
    layers = {}
    frame = 1
    for kind, record in tags(data, 4):
        if kind == 1:
            yield tuple(sorted(layers.items()))
            frame += 1
        elif kind == 28:
            layers.pop(int.from_bytes(record[:2], "little"), None)
        elif kind in (26, 70):
            s = Stream(record)
            flags = s.byte()
            extras = s.byte() if kind == 70 else 0
            depth = s.word()
            if extras & 8 or extras & 16 and flags & 2:
                s.bit = (record.index(0, s.bit//8) + 1) * 8
            prev = layers.get(depth, Placement()) if flags & 1 else Placement()
            number = s.word() if flags & 2 else prev.number
            matrix = s.matrix() if flags & 4 else prev.matrix
            color = s.cx() if flags & 8 else prev.color
            ratio = s.word() if flags & 16 else prev.ratio
            instance = prev.instance
            if flags & 32:
                stop = record.index(0, s.bit//8)
                instance = record[s.bit//8:stop]
                s.bit = (stop + 1) * 8
            end = s.word() if flags & 64 else prev.end
            effect, blur = prev.effect, prev.blur
            if extras & 1 and (filters := s.byte()):
                effect, blur = "filter", ()
                if filters == 1 and s.byte() == 1:  # SWF BLURFILTER
                    x, y, flags = struct.unpack_from("<IIB", record, s.bit // 8)
                    blur = x / 65536, y / 65536, flags >> 3
            elif extras & 2:
                blend = s.byte()
                effect, blur = f"blend {blend}" if blend > 1 else "", ()
            start = frame if flags & 2 else prev.start
            layers[depth] = Placement(number, matrix, color, ratio, end, effect, blur, instance, start)


class Movie:
    """Per-movie display list resolver. Different inputs share one Pack."""
    def __init__(self, pack, data, raw_tags=False):
        self.pack = pack
        self.symbols = {}
        self.names = {}
        self.frames = {}
        self.shapes = {}
        self.cache = {}
        self.active = set()
        for kind, record in tags(data, 0 if raw_tags else None):
            if kind in (2, 22, 32, 39, 46, 83, 84):
                self.symbols[int.from_bytes(record[:2], "little")] = kind, record
            elif kind == 76:
                at = 2
                for _ in range(int.from_bytes(record[:2], "little")):
                    stop = record.index(0, at+2)
                    self.names[record[at+2:stop].decode()] = int.from_bytes(record[at:at+2], "little")
                    at = stop+1

    def layers(self, number, frame):
        if number not in self.frames:
            self.frames[number] = list(timeline(self.symbols[number][1]))
        if not 1 <= frame <= len(self.frames[number]):
            raise ValueError(f"no frame {frame} of {number}")
        return self.frames[number][frame-1]

    def paths(self, number, ratio):
        key = number, ratio
        if key not in self.shapes:
            kind, data = self.symbols[number]
            if kind == 84:
                raise ValueError(f"unsupported DefineMorphShape2 {number}/{ratio}")
            self.shapes[key] = static_morph(data, ratio) if kind == 46 else shape(kind, data)
        return self.shapes[key]

    def mask(self, placement):
        if self.symbols[placement.number][0] == 39:
            raise ValueError(f"unsupported sprite mask {placement.number}")
        path = tuple(seg for edges, _, width in self.paths(placement.number, placement.ratio)
                     if not width for seg in edges)
        if not path:
            raise ValueError(f"empty clip {placement.number}")
        return self.pack.path(path)

    def node(self, number, frame=1, ratio=0, color=IDENTITY_COLOR):
        key = number, frame, ratio, color
        if key in self.cache:
            return self.cache[key]
        if number in self.active:
            raise ValueError(f"recursive sprite {number}")
        self.active.add(number)
        try:
            if self.symbols[number][0] == 39:
                ops = self.group(self.layers(number, frame), color)
            else:
                ops = [(0, self.pack.path(path), self.pack.paint(colored(paint, color)), width)
                       for path, paint, width in self.paths(number, ratio)]
            result = self.pack.node(ops)
            self.cache[key] = result
            return result
        finally:
            self.active.remove(number)

    def group(self, layers, color=IDENTITY_COLOR, *, resolve=None):
        clips = []
        ops = []
        for depth, part in layers:
            opcode = CHILD_OPS.get(part.effect)
            if opcode is None:
                # Empty attachment points can have a filter in anticipation
                # of a child being added by script. Empty pixels stay empty.
                if (part.effect == "filter" and not part.end and
                        self.symbols[part.number][0] == 39 and not self.layers(part.number, 1)):
                    continue
                raise RasterSource(part.effect)
            while clips and clips[-1] < depth:
                clips.pop()
                ops.append((3,))
            if part.end:
                if clips and clips[-1] < part.end:
                    raise ValueError("intersecting, non-nested clip ranges")
                clips.append(part.end)
                ops.append((2, self.mask(part), part.matrix))
            else:
                shade = tint(color, part.color)
                node = (self.node(part.number, 1, part.ratio, shade) if resolve is None
                        else resolve(part, shade))
                if self.pack.nodes[node]:
                    ops.append((opcode, node, part.matrix))
        return ops + [(3,)] * len(clips)

    def add(self, key, number, frame=1, matrix=IDENTITY):
        node = self.node(number, frame)
        if matrix != IDENTITY:
            node = self.pack.node([(1, node, matrix)])
        if key in self.pack.roots:
            raise ValueError(f"duplicate vector root {key}")
        self.pack.roots[key] = node
        return node


class Postcard(bytearray):
    """The unsigned varint, f32, tuple, sequence and UTF-8 subset of Postcard."""
    def uint(self, n):
        if not 0 <= n <= 0xffffffff:
            raise ValueError("index exceeds u32")
        while n > 127:
            self.append(128 | (n & 127))
            n >>= 7
        self.append(n)

    def floats(self, *values):
        self.extend(struct.pack(f"<{len(values)}f", *values))

    def rows(self, items):
        self.uint(len(items))
        return items


def intern(values, indices, value):
    index = indices.get(value)
    if index is None:
        index = len(values)
        values.append(value)
        indices[value] = index
    return index


class Pack:
    def __init__(self):
        self.paths, self.paints, self.nodes = [], [], []
        self._paths, self._paints, self._nodes = {}, {}, {}
        self.images, self._images = [], {}
        self.roots = {}
        self.sizes = {}
        self.glows = {}
        self.outfits = ()

    def node(self, ops):
        return intern(self.nodes, self._nodes, tuple(ops))

    def path(self, edges):
        return intern(self.paths, self._paths, tuple(edges))

    def paint(self, paint):
        return intern(self.paints, self._paints, paint)

    def image(self, width, height, rgba):
        if width <= 0 or height <= 0 or len(rgba) != width*height*4:
            raise ValueError("invalid RGBA image")
        return intern(self.images, self._images, (width, height, bytes(rgba)))

    def encode(self):
        out = Postcard()
        out.append(6)
        matrices, indices = [], {}
        for path in out.rows(self.paths):
            for tag, *points in out.rows(path):
                out.append(tag)
                out.floats(*points)
        for paint in out.rows(self.paints):
            out.append(paint[0])
            if paint[0] == 0:
                out.extend(paint[1])
            else:
                out.floats(*paint[1])
                for t, rgba in out.rows(paint[2]):
                    out.floats(t)
                    out.extend(rgba)
                if paint[0] == 3:
                    out.floats(paint[3])
        for node in out.rows(self.nodes):
            for op in out.rows(node):
                out.append(op[0])
                if op[0] == 0:
                    out.uint(op[1])
                    out.uint(op[2])
                    out.floats(op[3])
                elif op[0] in CHILD_TAGS or op[0] in (2, 4):
                    out.uint(op[1])
                    out.uint(intern(matrices, indices, op[2]))
                elif op[0] == 6:
                    out.uint(op[1])
                    for child in out.rows(op[2]):
                        out.uint(child)
                elif op[0] != 3:
                    raise ValueError(f"invalid vector opcode: {op[0]}")
        for key, node in out.rows(sorted(self.roots.items())):
            out.extend(out.rows(key.removesuffix(".png").encode("utf-8")))
            out.uint(node)
        for key, (w, h) in out.rows(sorted(self.sizes.items())):
            out.extend(out.rows(key.removesuffix(".png").encode("utf-8")))
            out.uint(w)
            out.uint(h)
        for w, h, pixels in out.rows(self.images):
            out.uint(w)
            out.uint(h)
            out.extend(out.rows(pixels))
        for matrix in out.rows(matrices):
            out.floats(*matrix)
        for node, (rgba, blur, strength) in out.rows(sorted(self.glows.items())):
            out.uint(node)
            out.extend(rgba)
            out.floats(blur, strength)
        for name in out.rows(self.outfits):
            out.extend(out.rows(name.encode("utf-8")))
        return out

    def write(self, output):
        data = self.encode()
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_bytes(data)
        print(f"{len(self.roots)} vector frames, {len(self.nodes)} nodes, "
              f"{len(self.paths)} paths, {len(self.paints)} paints, {len(data)} bytes")


class ActorMovie(Movie):
    """Resolve Obj.setColor / setHair / setEye at component boundaries."""

    def __init__(self, pack):
        super().__init__(pack, (STAGE / "vector-actor.tags").read_bytes(), raw_tags=True)
        with (STAGE / "vector-parts.csv").open(encoding="utf8", newline="") as stream:
            rows = csv.reader(stream)
            field, *names = next(rows)
            if field != "outfits" or not names or names[0] or names != sorted(set(names)) or len(names) > 256:
                raise ValueError("invalid actor outfit index")
            pack.outfits = tuple(names)
            self.parts = {int(key): (int(slot), tuple(map(int, frames)))
                          for key, slot, *frames in rows}

    def node(self, number, frame=1, ratio=0, color=IDENTITY_COLOR):
        if number not in self.parts:
            return super().node(number, frame, ratio, color)
        slot, frames = self.parts[number]
        choices = tuple(self.node(child, frame, ratio, color) for child in frames)
        return self.pack.node([(6, slot, choices)])


def actor(pack):
    subprocess.run(["node", ROOT / "tools/export_actor.mjs"], check=True)
    movie = ActorMovie(pack)
    with (STAGE / "vector-actor.csv").open(encoding="utf8", newline="") as stream:
        for row in csv.DictReader(stream):
            matrix = tuple(float(row[k]) for k in ("a", "b", "c", "d", "x", "y"))
            movie.add(row["key"], int(row["symbol"]), matrix=matrix)


def loot_pixels(alpha):
    """Outer occupied texel corners in the sprite's Y-up frame."""
    width, height = alpha.size
    peak = alpha.getextrema()[1]
    if not peak:
        raise ValueError("empty loot image")
    # Half coverage ignores the antialiasing fringe, including on artwork
    # whose brightest pixel is translucent. Only row extremes can survive
    # the hull. Use the texel edges, not the centers, for small pickups.
    mask = alpha.point(lambda a: 255 if 2 * a >= peak else 0).tobytes()
    points = set()
    for row in range(height):
        line = mask[row * width:(row + 1) * width]
        left = line.find(255)
        if left < 0:
            continue
        right = line.rfind(255) + 1
        y = height - row
        points.update(((left, y), (right, y), (left, y-1), (right, y-1)))
    return points


def loot_hull(points):
    """Reduce a pickup silhouette while preserving its four support planes."""
    def area(a, b, c):
        return (b[0]-a[0]) * (c[1]-a[1]) - (b[1]-a[1]) * (c[0]-a[0])

    def chain(order):
        edge = []
        for p in order:
            # Subpixel extrema that become collinear at f32 precision can
            # reverse the winding after serialization. Integer texel edges
            # have a minimum nonzero determinant of one.
            while len(edge) >= 2 and area(edge[-2], edge[-1], p) <= 2**-23:
                edge.pop()
            edge.append(p)
        return edge[:-1]

    ordered = sorted(set(points))
    hull = chain(ordered) + chain(reversed(ordered))
    if len(hull) < 3:
        raise ValueError("degenerate pickup outline")
    # Remove the least area per step without losing any of the four
    # support planes. Rectangular items naturally retain just four corners.
    limits = [(min(axis), max(axis)) for axis in zip(*hull)]
    while len(hull) > 12:
        candidates = []
        for i, b in enumerate(hull):
            a, c = hull[i-1], hull[(i+1) % len(hull)]
            if any(b[k] in limits[k] and b[k] not in (a[k], c[k]) for k in (0, 1)):
                continue
            candidates.append((area(a, b, c), i))
        hull.pop(min(candidates)[1])
    return hull


def loot_outline(alpha):
    width, height = alpha.size
    return [(x/width - 0.5, y/height - 0.5) for x, y in loot_hull(loot_pixels(alpha))]


def loot_shapes(reference, bodies, zoom):
    """Write normalized CCW polygons and physical extents in native pixels."""
    from PIL import Image
    files = sorted((reference / "art/room/loot").glob("*.png"))
    if not files:
        raise ValueError("missing loot artwork")
    with (reference / "loot_shapes.csv").open("w", encoding="utf8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("key", "x", "y", "width", "height"))
        for path in files:
            if path.stem in bodies:
                polygon, width, height = bodies[path.stem]
            else:
                with Image.open(path) as image:
                    width, height = image.width / zoom, image.height / zoom
                    alpha = image.convert("RGBA").getchannel("A")
                try:
                    polygon = loot_outline(alpha)
                except ValueError as e:
                    raise ValueError(f"{path.name}: {e}") from e
            writer.writerows((path.stem, x, y, width, height) for x, y in polygon)


if __name__ == "__main__":
    from .vector_art import main
    main()
