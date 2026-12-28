"""Compile supplied 1.04 room artwork with FFDec and Pillow.

Run from the repository root with python -B -m tools.export_room MAP ROOM [ROOM ...].
The compiler reads verified local content; no SWF or script runs in the client.
"""
import argparse
import csv
import random
import subprocess
import zlib
from dataclasses import dataclass
from functools import lru_cache

from PIL import Image, ImageChops, ImageFilter, ImageOps

from .audit_inventory import graphics, labels, tags, unpack_swf
from .audit_reference import INPUT, ROOT, source, tables
from .stage_room import (art_variants, frame_cell, loot_records, open_air, selection, sky_for,
                         tile_rows, trial_nodes)
from .terrain import compile_bank, recipe
from .vector_shapes import Stream


STAGE = ROOT / ".build/reference/work/room-art"
OUTPUT = ROOT / ".build/reference/art/room"
TILE = 40
ZOOM = 2


def rect(data):
    return tuple(value / 20 for value in Stream(data).rect())


@dataclass(frozen=True)
class Matrix:
    sx: float = 1
    sy: float = 1
    skew_y: float = 0
    skew_x: float = 0
    x: float = 0
    y: float = 0

    def apply(self, x, y):
        return (self.x + x * self.sx + y * self.skew_x,
                self.y + x * self.skew_y + y * self.sy)


def transform(data):
    a, b, c, d, x, y = Stream(data).matrix()
    return Matrix(a, d, b, c, x, y)


def u16(data):
    if len(data) < 2:
        raise ValueError("truncated SWF integer")
    return int.from_bytes(data[:2], "little")


def lossless(block, *, alpha=True):
    """Decode a 32-bit DefineBitsLossless (XRGB) or Lossless2 (premultiplied ARGB)."""
    if len(block) < 7 or block[2] != 5:
        raise ValueError("expected a 32-bit lossless bitmap")
    size = u16(block[3:]), u16(block[5:])
    pixels = zlib.decompress(block[7:])
    if len(pixels) != size[0] * size[1] * 4:
        raise ValueError("malformed lossless bitmap")
    mode, channels = ("RGBa", "aRGB") if alpha else ("RGB", "XRGB")
    return Image.frombytes(mode, size, pixels, "raw", channels).convert("RGBA")


def placement_header(tag, data):
    """Read PlaceObject2/3 up to the optional transform."""
    flags = data[0]
    at = 2 if tag == 70 else 1
    depth = u16(data[at:])
    at += 2
    if tag == 70 and (data[1] & 8 or (data[1] & 16 and flags & 2)):
        at = data.index(b"\0", at) + 1
    if flags & 2:
        return depth, u16(data[at:]), at + 2
    return depth, None, at


def placements(sprite, first_only=False):
    """Track transforms by depth, including the light clipped over a button."""
    matrices = {}
    for tag, data in tags(sprite, 4):
        if first_only and tag == 1:
            return
        if tag == 28:  # RemoveObject2
            matrices.pop(u16(data), None)
        if tag not in (26, 70):  # PlaceObject2 / PlaceObject3
            continue
        depth, number, at = placement_header(tag, data)
        flags = data[0]
        if flags & 4:
            matrices[depth] = transform(data[at:])
        elif not flags & 1:
            matrices[depth] = Matrix()
        if number is not None:
            yield number, matrices.get(depth, Matrix())


def export(name, folder, *args):
    stage = STAGE / folder
    stage.mkdir(parents=True, exist_ok=True)
    command = ["java", "-Djava.awt.headless=true", "-Xmx2g", "-jar",
               ROOT / ".tool/ffdec/ffdec.jar", *args, stage, INPUT / f"{name}.swf"]
    with (STAGE / f"{folder}.log").open("wb") as log:
        subprocess.run(command, stdout=log, stderr=log, check=True)


class Movie:
    def __init__(self, name, data):
        self.name = name
        self.stage = STAGE / name
        data = unpack_swf(data, name)
        self.symbols, self.sprites = graphics(data)
        self.shapes = {u16(b): rect(b[2:]) for code, b in tags(data)
                       if code in (2, 22, 32, 83)}

    def bounds(self, number, first_only=False):
        """FFDec frames share the union of the sprite's shape bounds."""
        corners = []
        for shape, matrix in placements(self.sprites[number], first_only):
            if shape in self.sprites:
                left, right, top, bottom = self.bounds(shape, first_only)
            else:
                left, right, top, bottom = self.shapes[shape]
            corners.extend(matrix.apply(x, y) for x in (left, right) for y in (top, bottom))
        if not corners:
            raise ValueError(f"no registration bounds for sprite {number}")
        xs, ys = zip(*corners)
        return min(xs), max(xs), min(ys), max(ys)

    def folder(self, number):
        return next((d for d in self.stage.glob(f"DefineSprite_{number}*")
                     if d.name.split("_")[1] == str(number)), None)

    def prepare(self, numbers):
        missing = []
        for number in sorted(set(numbers)):
            path = self.folder(number)
            frames = u16(self.sprites[number][2:])
            if not path or not all((path / f"{i+1}.png").exists() for i in range(frames)):
                missing.append(str(number))
        if missing:
            export(self.name, self.name, "-selectid", ",".join(missing),
                   "-zoom", str(ZOOM), "-export", "sprite")

    @lru_cache(maxsize=256)
    def image(self, number, frame):
        with Image.open(self.folder(number) / f"{frame}.png") as im:
            return im.convert("RGBA")


def write_return_light(ui, out):
    # vischeckpoint.fiol tweens just one sprite. Store its native pixels once.
    from .export_hud import children, find_child
    light, _ = find_child(children(ui, ui.symbols["vischeckpoint"]), "fiol")
    (symbol,) = {n for n, _ in placements(ui.sprites[light])}
    ui.prepare([symbol])
    ui.image(symbol, 1).save(out / "checkpoint_return.png")


def write_checkpoint(ui, name, node, out):
    width, height = (int(node.attrib[key]) * TILE for key in ("size", "wid"))
    parent = ui.sprites[ui.symbols["vischeckpoint"]]
    if name == "checkpoint":
        write_return_light(ui, out)
    (body, offset), = ((number, at) for number, at in placements(parent, first_only=True)
                       if "reopen" in labels(ui.sprites[number]))
    timeline = ui.sprites[body]
    frames, count = labels(timeline), u16(timeline[2:])
    # cp_open_676.frame1 and frame45 stop the clip even without a frame label.
    if (frames["reopen"], frames["open"], count, ZOOM) != (26, 45, 45, 2):
        raise ValueError("unexpected checkpoint timeline or raster scale")
    ui.prepare([body])
    # The export includes uneven transparent padding from filtered layers.
    # Register all frames to the closed body, keeping the same anchor throughout.
    left, _, top, _ = ui.bounds(body, first_only=True)
    bounds = ui.image(body, 1).getbbox()
    cx = bounds[0] - round((offset.x + left) * ZOOM)
    cy = bounds[1] - round((offset.y + top + height / 2) * ZOOM)
    # A transparent SWF pixel around each frame accommodates the moving edge
    # of the door and keeps linear filtering from sampling a neighboring cell.
    w, h = (width + 2) * ZOOM, (height + 2) * ZOOM
    x, y = cx - w // 2, cy - h // 2
    sheet = Image.new("RGBA", (9 * w, 5 * h))
    for i in range(count):
        frame = ui.image(body, i + 1)
        x0, y0, x1, y1 = frame.getbbox()
        if not (x < x0 and y < y0 and x1 < x + w and y1 < y + h):
            raise ValueError(f"checkpoint frame {i + 1} exceeds its atlas cell")
        sheet.paste(frame.crop((x, y, x + w, y + h)), ((i % 9) * w, (i // 9) * h))
    sheet.save(out / f"{name}.png")
    return name, width, height, 0


def write_props(movie, props, out, ui):
    sizes = []
    for name, node in sorted(props.items()):
        if node.get("tip") == "checkpoint":
            sizes.append(write_checkpoint(ui, name, node, out))
            continue
        number = movie.symbols["vis" + name]
        left, right, top, bottom = movie.bounds(number, first_only=True)
        width = float(node.get("scx", right - left))
        height = float(node.get("scy", bottom - top))
        wall = int(node.get("wall", 0))
        shadow_offset = 0 if wall > 1 else (2 if wall else 6)
        sizes.append((name, f"{width:g}", f"{height:g}", shadow_offset))
        # Box.as places the SWF registration point at (X, Y), while the
        # physics center is (X, Y - scY/2). Keep any overhang in the image.
        states = labels(movie.sprites[number])
        offset_x, _, offset_y, lower = movie.bounds(number)
        frames = {"closed": states.get("close", 1)}
        # Box.setVisState catches missing labels without removing the clip.
        # An authored empty frame, on the other hand, must remain transparent.
        if "open" in states or node.get("inter") or node.get("door"):
            frames["open"] = states.get("open", frames["closed"])
        if "die" in states:
            frames["die"] = states["die"]
        if "active" in states and node.get("allact") in ("alarm", "robocell"):
            frames["active"] = states["active"]
        for state, frame in frames.items():
            pixels = movie.image(number, frame)
            cx = round(-offset_x * ZOOM)
            cy = round((-offset_y - height / 2) * ZOOM)
            # A vertical sliding entrance moves above its initial bounds.
            # FFDec keeps the same padded union in every exported frame.
            if "comein" in states:
                cy += max(0, pixels.height - round((lower - offset_y) * ZOOM))
            half_x = max(cx, pixels.width - cx)
            half_y = max(cy, pixels.height - cy)
            image = Image.new("RGBA", (2 * half_x, 2 * half_y))
            image.alpha_composite(pixels, (half_x - cx, half_y - cy))
            image.save(out / f"{name}-{state}.png")
            if state == "closed" and "comein" in states:
                # Interact.beginAct plays the entrance before travel. Preserve
                # held frames, including the return motion on sliding doors.
                seq = range(states["comein"], u16(movie.sprites[number][2:]) + 1)
                strip = Image.new("RGBA", (len(seq) * image.width, image.height))
                for i, frame_id in enumerate(seq):
                    strip.alpha_composite(movie.image(number, frame_id),
                                          (i * image.width + half_x - cx, half_y - cy))
                strip.save(out / f"{name}-enter.png")
            if shadow_offset:
                # Box.as moves the shadow clip independently. Pad all three
                # blur passes symmetrically, keeping the same center as the art.
                blur = 8 * ZOOM
                padding = 3 * (blur // 2) + 1
                alpha = ImageOps.expand(image.getchannel("A"), border=padding, fill=0)
                shadow(alpha, blur, 0, 0.8).save(out / f"{name}-{state}-shadow.png")
    with (out / "sizes.csv").open("w", encoding="utf-8", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["id", "width", "height", "shadow_offset"])
        writer.writerows(sizes)


@dataclass
class Cell:
    front: str = ""
    beam: str = ""
    back: str = ""
    solid: bool = False
    shelf: bool = False
    stair: int = 0
    water: bool = False
    cut: int = 0
    details: tuple[tuple[int, bool], ...] = ()
    door: bool = False

    def frame(self, border):
        # AS cuts passages before mainFrame. Our rim is cut at runtime, so
        # only replace its front. Even an empty back reveals the room wallpaper.
        self.front, self.solid, self.cut = border, True, 0
        self.details = tuple((frame, True) for frame, _ in self.details)


def decode(room, forms):
    primary = {f.get("id"): f for f in forms if f.get("ed") == "1"}
    overlays = {f.get("id"): f for f in forms if f.get("ed") != "1"}
    grid = []
    for y, cells in enumerate(tile_rows(room)):
        line = []
        if len(cells) != 48 or not all(code for code, _ in cells):
            raise ValueError(f"invalid room row {y}, expected 48 cells")
        for x, (code, water) in enumerate(cells):
            wall = primary.get(code[0])
            cell = Cell(water=water)
            if wall is not None:
                cell.front = code[0]
                cell.solid = wall.get("phis") == "1"
            for char in code[1:]:
                if char in ",;:":
                    cell.cut = (",;:".index(char) + 1) * TILE // 4
                elif char != "*":
                    form = overlays[char]
                    if form.get("ed") == "2":
                        cell.back = char
                    elif "vid" in form.attrib:
                        if "stair" in form.attrib:
                            ladder = len(cell.details)
                            cell.stair = int(form.get("stair"))
                        cell.details += ((int(form.get("vid")), form.get("rear") == "1"),)
                    else:
                        if "shelf" in form.attrib:
                            cell.beam = char
                            cell.shelf = True
                        else:
                            cell.front = char
            if wall is not None and not cell.cut:
                cell.back = wall.get("back", cell.back)
            # Location sets an automatic shelf at the head of an open ladder.
            if (cell.stair and y and not cell.solid and not cell.shelf
                    and cell.stair != grid[-1][x].stair):
                cell.shelf = True
                cell.details = tuple((frame + (i == ladder), rear)
                                     for i, (frame, rear) in enumerate(cell.details))
            line.append(cell)
        grid.append(line)
    if len(grid) != 25:
        raise ValueError("invalid room height, expected 25 rows")
    return grid

def contour(grid, x, y, front, sky=False):
    """Location.tileKontur / insKontur. Each corner is a five-frame clip."""
    cell = grid[y][x]

    def occupied(i, j, diagonal=False):
        if i < 0 or j < 0 or j >= len(grid) or i >= len(grid[j]):
            return True
        neighbor = grid[j][i]
        if front or cell.solid:
            if neighbor.solid or neighbor.door:
                return True
            # A solid tile extends its backing under an adjoining wall or
            # beam. Diagonals still follow the foreground contour.
            return not front and not diagonal and (neighbor.shelf or bool(neighbor.back))
        return (neighbor.solid or neighbor.shelf or neighbor.back == cell.back
                or sky and bool(neighbor.back))

    def corner(dx, dy):
        top = occupied(x, y + dy)
        side = occupied(x + dx, y)
        if top and side:
            return 1 if occupied(x + dx, y + dy, diagonal=True) else 2
        if side:
            return 3
        if top:
            return 4
        return 5

    return tuple(corner(dx, dy) for dy in (-1, 1) for dx in (-1, 1))


def mask_layers(movie, name):
    number = movie.symbols[name]
    parts = list(placements(movie.sprites[number]))
    if all(child in movie.sprites for child, _ in parts):
        return parts
    return [(number, Matrix())]


def bitmaps(names):
    source("texture.swf")
    folder = STAGE / "texture"

    def paths():
        return {p.stem.split("_", 1)[1]: p for p in folder.glob("*_*.png")}

    files = paths()
    if names.difference(files):
        export("texture", "texture", "-format", "image:png", "-export", "image")
        files = paths()
    return {name: Image.open(files[name]).convert("RGBA") for name in names}


def repeat(texture, size):
    image = Image.new("RGBA", size)
    for y in range(0, size[1], texture.height):
        for x in range(0, size[0], texture.width):
            image.paste(texture, (x, y))
    return image


def natural(image):
    return image.resize((round(image.width / ZOOM), round(image.height / ZOOM)),
                        Image.Resampling.LANCZOS)


def apply_mask(bitmap, mask):
    bitmap.putalpha(ImageChops.multiply(bitmap.getchannel("A"), mask))
    return bitmap


def shadow(alpha, blur, dy, strength):
    # Flash's quality=3 blur consists of three passes.
    shadow = Image.new("RGBA", alpha.size)
    opacity = alpha.filter(ImageFilter.GaussianBlur(blur / 2))
    shadow.paste((0, 0, 0), (0, dy, alpha.width, alpha.height + dy),
                 opacity.point(lambda x: x * strength))
    return shadow


def material_filter(surface, effect):
    """Approximate Material.as bitmap effects on the combined masked texture."""
    if not effect:
        return surface
    alpha = surface.getchannel("A")
    for color, mask in material_tints(alpha, effect):
        surface.paste(color, (0, 0, *surface.size), mask)
    if effect == "plitka":
        return Image.alpha_composite(shadow(alpha, 5, 0, 0.5), surface)
    surface.putalpha(alpha)
    return surface


def inner_glow(alpha, blur, strength):
    # An inner glow depends on the uncovered neighbourhood. The original
    # coverage is applied once when the surface is composited over the wall.
    rim = alpha.filter(ImageFilter.GaussianBlur(blur / 2))
    return rim.point(lambda a: (255 - a) * strength)


def material_tints(alpha, effect):
    """The filter masks depend on geometry, not the texture colors."""
    if effect in ("cont", "cont_metal", "cont_th"):
        passes = {"cont": [(15, 1)], "cont_metal": [(2, 2), (15, 1)],
                  "cont_th": [(5, 1), (2, 2)]}
        for blur, strength in passes[effect]:
            yield "black", inner_glow(alpha, blur, strength)
        return
    if effect == "potek":
        inside = ImageChops.subtract(alpha, ImageChops.offset(alpha, 0, -10))
        inside = inside.filter(ImageFilter.GaussianBlur((0.5, 5)))
        yield "black", ImageChops.add(inside.point(lambda a: a / 2), inner_glow(alpha, 2, 4))
        return
    if effect in ("dyrka", "cloud"):
        # Material.fils uses the same bevel after the inner shadow. The
        # cloud wall has a shorter, blue shadow with different X/Y blur.
        if effect == "cloud":
            offset, blur, tint = (0, 5), (2.5, 3.5), "#375774"
        else:
            offset, blur, tint = (3, 9), 5, "black"
        inset = Image.new("L", alpha.size)
        inset.paste(alpha, offset)
        shade = ImageOps.invert(inset.filter(ImageFilter.GaussianBlur(blur)))
        yield tint, shade
        soft = alpha.filter(ImageFilter.GaussianBlur(1.5))
        for color, offset in (("white", -1), ("black", 1)):
            edge = ImageChops.subtract(soft, ImageChops.offset(soft, offset, 2 * offset))
            yield color, edge.point(lambda a: a * 0.7)
        return
    if effect == "plitka":
        light = ImageChops.subtract(alpha, ImageChops.offset(alpha, 1, 2))
        shade = ImageChops.subtract(alpha, ImageChops.offset(alpha, -1, -2))
        for mask, color in [(light, "white"), (shade, "black")]:
            yield color, mask.point(lambda x: x * 0.5)
        return
    raise ValueError(f"unsupported material effect {effect}")


class Terrain:
    def __init__(self, ui, materials, textures, grid, *, sky=False):
        self.ui = ui
        self.materials = materials
        self.textures = textures
        self.grid = grid
        self.sky = sky
        self.size = (len(grid[0]) * TILE, len(grid) * TILE)

    @lru_cache(maxsize=256)
    def corner(self, symbol, frame, matrix):
        if matrix.skew_x or matrix.skew_y or abs(matrix.sx) != 1 or abs(matrix.sy) != 1:
            raise ValueError(f"non-reflection transform in four-corner mask {symbol}")
        sx, sy, ax, ay = matrix.sx, matrix.sy, matrix.x, matrix.y
        image = self.ui.image(symbol, frame).getchannel("A")
        # FFDec registers a clip at the union's left/top, then rounds
        # its raster dimensions outwards. Reflect the whole pixel canvas
        # about that same registration point, including the padded edge.
        left, _, top, _ = self.ui.bounds(symbol)
        dx = round((TILE / 2 + ax + sx * left) * ZOOM)
        dy = round((TILE / 2 + ay + sy * top) * ZOOM)
        if sx < 0:
            image = ImageOps.mirror(image)
            dx -= image.width
        if sy < 0:
            image = ImageOps.flip(image)
            dy -= image.height
        return image, dx, dy

    @lru_cache(maxsize=256)
    def tile_mask(self, symbol, frames, cut=0):
        # Grafon scales the assembled texture and border masks around a
        # common origin. Rounding four independent heights leaves a slit
        # in half-height and quarter-height blocks.
        full = TILE * ZOOM
        tile = Image.new("L", (full, full))
        clips = mask_layers(self.ui, symbol)
        for i, (child, matrix) in enumerate(clips):
            pixels, x, y = self.corner(child, frames[i] if len(clips) > 1 else 1, matrix)
            tile.paste(255, (x, y, x + pixels.width, y + pixels.height), pixels)
        return tile.resize((full, (TILE - cut) * ZOOM), Image.Resampling.BOX) if cut else tile

    def layers(self, key, *, home=False):
        rear, letter = key
        material = self.materials[key]
        cells = []
        for y, row in enumerate(self.grid):
            for x, cell in enumerate(row):
                if letter == (cell.back if rear else cell.front) or (not rear and letter == cell.beam):
                    frames = contour(self.grid, x, y, not rear, self.sky)
                    cells.append((x, y, frames, 0 if rear else cell.cut))
        for part in material:
            if "tex" not in part.attrib:
                continue
            name = part.get("mask", "TileMask")
            clips = mask_layers(self.ui, name)
            mask = Image.new("L", tuple(d * ZOOM for d in self.size))
            for x, y, frames, cut in cells:
                if cut and part.tag != "floor":
                    pixels = self.tile_mask(name, frames, cut)
                    dx, dy = x * TILE * ZOOM, (y * TILE + cut) * ZOOM
                    mask.paste(255, (dx, dy, dx + pixels.width, dy + pixels.height), pixels)
                    continue
                for i, (symbol, matrix) in enumerate(clips):
                    frame = frames[i] if len(clips) > 1 else 1
                    pixels, dx, dy = self.corner(symbol, frame, matrix)
                    pos = x * TILE * ZOOM + dx, (y * TILE + cut) * ZOOM + dy
                    mask.paste(255, (*pos, pos[0] + pixels.width, pos[1] + pixels.height), pixels)
            if part.tag == "main":
                # A solid material mask represents coverage. At 2x the
                # adjoining quarters must agree on each subsample before
                # box filtering. Border and floor layers retain their own
                # translucent paint.
                mask = mask.point(lambda alpha: 255 if alpha >= 128 else 0)
            texture = part.get("alt") if home and part.tag == "main" else None
            yield texture or part.get("tex"), mask.resize(self.size, Image.Resampling.BOX)

    def surface(self, key, *, home=False):
        result = Image.new("RGBA", self.size)
        for texture, mask in self.layers(key, home=home):
            result.alpha_composite(apply_mask(repeat(self.textures[texture], self.size), mask))
        effect = self.materials[key].find("filter")
        return material_filter(result, effect.get("f") if effect is not None else None)

    def details(self, water_type, rear=None):
        front = Image.new("RGBA", self.size)
        sprite = self.ui.symbols["tileFront"]
        dx, _, dy, _ = self.ui.bounds(sprite)
        # Flash draws the details before painting the surrounding tile masks.
        for x in range(len(self.grid[0])):
            for y, row in enumerate(self.grid):
                cell = row[x]
                for frame, behind in cell.details:
                    detail = natural(self.ui.image(sprite, frame))
                    layer = rear if behind and rear is not None else front
                    layer.alpha_composite(detail, (x * TILE + round(dx), y * TILE + round(dy)))
        return front, self.water(water_type)

    def water(self, water_type, level=None):
        water = Image.new("RGBA", self.size)
        liquids = list(placements(self.ui.sprites[self.ui.symbols["tileVoda"]]))
        fluid, placement = liquids[water_type]
        left, _, top, _ = self.ui.bounds(fluid)
        water_x, water_y = placement.apply(left, top)
        frames = {}
        for x in range(len(self.grid[0])):
            for y, row in enumerate(self.grid):
                if row[x].water or level is not None and y >= level:
                    above = self.grid[y - 1][x] if y > 0 else Cell()
                    covered = above.water or above.solid or level is not None and y > level
                    frame = 1 if covered else 2
                    if frame not in frames:
                        frames[frame] = natural(self.ui.image(fluid, frame))
                    water.alpha_composite(frames[frame],
                                          (x * TILE + round(water_x), y * TILE + round(water_y)))
        water.putalpha(water.getchannel("A").point(lambda a: a * 0.6))
        return water


# Location.colorFilter, applied to each world bitmap before lighting.
COLORS = {
    "green": (0.8, 1.16, 0.8), "red": (1.1, 0.9, 0.7), "fire": (1.1, 0.7, 0.5),
    "lab": (0.9, 1.1, 0.7), "black": (0.5, 0.6, 0.7), "blue": (0.8, 0.8, 1.16),
    "sky": (0.85, 1.12, 1.12), "yellow": (1.25, 1.2, 0.9), "purple": (1.08, 0.8, 1.12),
    "pink": (1.1, 0.9, 1), "blood": (1.08, 0.6, 0.6), "blood2": (1, 0.1, 0.1),
    "dark": (0, 0, 0), "mf": (0.5, 0.5, 1.08),
}


def decorations(data, room, scenery):
    specs = {s.attrib["id"]: s for s in data.findall("back")}
    for obj in room.findall("back"):
        spec = specs[obj.attrib["id"]]
        base = "back_" + spec.get("tid", spec.attrib["id"])
        ids = {s: scenery.symbols[base + "_" + s] for s in ("t", "e", "l")
               if base + "_" + s in scenery.symbols}
        if not ids:
            raise ValueError(f"missing decoration {base}")
        yield obj, spec, ids


def decorate(bank, entries, scenery, randomizer, opts):
    """BackObj and Grafon.drawLoc split distant art, lit props and light masks."""
    mode = int(opts.get("lon", 0))
    layers = []
    for obj, spec, ids in entries:
        layer = -2 if "er" in spec.attrib else int(spec.get("s", 0))
        mirror = spec.get("mirr") == "2" and randomizer.random() < 0.5
        frame = spec.get("fr")
        if frame is None:
            frame = spec.get("lon" if mode > 0 else "loff") if mode else None
        if frame is None:
            frame = randomizer.randint(1, u16(scenery.sprites[ids["t"]][2:])) if "t" in ids else 1
        frame = int(obj.get("fr", frame))
        if "lon" in obj.attrib:
            switch = int(obj.attrib["lon"])
            if switch != 1:
                frame = int(spec.get("lon" if switch > 1 else "loff", frame))
        layers.append((layer, obj, spec, ids, frame, mirror))

    for layer, obj, spec, ids, frame, mirror in sorted(layers, key=lambda t: t[0]):
        x, y = float(obj.get("x")) * TILE, float(obj.get("y")) * TILE
        sx, sy = float(obj.get("w", 1)), float(obj.get("h", 1))
        if mirror:
            x += float(obj.get("w", spec.get("x2", 1))) * TILE
        opacity = float(obj.get("a", spec.get("alpha", 1)))
        for kind, number in ids.items():
            count = u16(scenery.sprites[number][2:])
            # BackObj.onoff changes only timelines with an authored override.
            # Share the same stamp when the initial, on and off frames coincide.
            variants = {}
            for state, key in ((1, None), (2, "lon"), (4, "loff")):
                selected = (int(spec.get(key, 0)) or frame) if key else frame
                index = min(max(selected, 1), count)
                variants[index] = variants.get(index, 0) | state
            for index, states in variants.items():
                pixels = scenery.image(number, index)
                # Some lights have an empty base timeline and a separate glow.
                if pixels.getbbox() is None:
                    continue
                left, right, top, bottom = scenery.bounds(number)
                # FFDec expands some filtered timelines equally on both sides.
                width, height = pixels.width / ZOOM, pixels.height / ZOOM
                left = (left + right - width) / 2
                top = (top + bottom - height) / 2
                sprite = pixels.resize((round(width * sx), round(height * sy)), Image.Resampling.LANCZOS)
                if mirror and "w" not in obj.attrib:
                    sprite = ImageOps.mirror(sprite)
                    left = -left - width
                pos = (round(x + left * sx), round(y + top * sy))
                if kind != "e" and opacity != 1:
                    sprite.putalpha(sprite.getchannel("A").point(lambda a: a * opacity))
                if kind == "e":
                    plane = 1  # erase
                elif kind == "l":
                    plane = 2  # light mask
                elif layer > 0:
                    # The renderer applies brightness for the actual power
                    # state before compositing overlapping near decorations.
                    plane = 5 if "l" in ids else 3
                elif layer == -2:
                    plane = 6 if spec.get("blend") == "overlay" else 4
                else:
                    plane = 7 if spec.get("blend") == "multiply" else 0
                yield plane, states, bank.sprite(sprite), pos


def loot_frame(ui, data, item_id):
    """Loot.as uses ground timelines independently of inventory detail artwork."""
    base, _, variant = item_id.partition("^")
    item = data.find(f"item[@id='{base}']")
    weapon = data.find(f"weapon[@id='{base}']")
    tip = item.get("tip") if item is not None else ""
    if tip == "a":
        symbol = "visualAmmo"
        label = item.get("base", base)
    elif tip == "e" or (weapon is not None and item is None):
        display = weapon.find("vis") if weapon is not None else None
        if display is None or "loot" not in display.attrib:
            symbol = "vis" + base
            if symbol not in ui.symbols and display is not None:
                # Unique equipment can share another model's drawing.
                symbol = display.get("vweap", symbol)
            if variant and symbol + "_" + variant in ui.symbols:
                symbol += "_" + variant
            return ui.symbols[symbol], 1
        symbol, label = "visualItem", display.get("loot")
    else:
        symbol = "visualItem"
        label = "scheme" if tip == "scheme" else base
    number = ui.symbols[symbol]
    frames = labels(ui.sprites[number])
    if label not in frames and tip in {"compa", "compw", "compe", "compp", "key", "paint", "food"}:
        label = tip
    return number, frames.get(label, 1)


def single_shape(ui, number, frame):
    """Export standalone, untransformed shapes without timeline padding."""
    layers = {}
    for tag, body in tags(ui.sprites[number], 4):
        if tag == 1:
            frame -= 1
            if frame == 0:
                break
        elif tag == 28:
            layers.pop(u16(body), None)
        elif tag in (26, 70):
            offset = 1 if tag == 26 else 2
            depth = u16(body[offset:])
            # A replacement without a matrix inherits the prior transform.
            if tag == 26 and body[0] == 6 and transform(body[5:]) == Matrix():
                layers[depth] = u16(body[3:])
            elif tag == 26 and body[0] == 3 and layers.get(depth) is not None:
                layers[depth] = u16(body[3:])
            else:
                layers[depth] = None
    if len(layers) == 1:
        shape, = layers.values()
        if shape in ui.shapes:
            left, right, _, bottom = ui.shapes[shape]
            # An odd number of twips leaves a centered shape one twip wider on one side.
            if abs(round(left * 20) + round(right * 20)) <= 1 and bottom == 0:
                return shape
    return None


def write_loot(ui, data, selected, out):
    from . import stage_population
    from .stage_loot import gear, pool_entries, drop_rules, resident_items
    from .stage_pip import droppable
    names = sorted({key for _, room, _ in selected for _, key, _ in loot_records(data, room)}
                   | {key for land, room, _ in selected for _, key, _, _ in gear(data, land, room)}
                   | {key for _, key, _, _, _ in stage_population.gear(data)}
                   | {entry.id for entry in pool_entries(data, selected)}
                   | {e.id for e in resident_items(data, drop_rules(data, stage_population.SPECIES))}
                   | {item.attrib["id"] for item in data.findall("item") if droppable(item)})
    if not names:
        return
    frames = {name: loot_frame(ui, data, name) for name in names}
    shapes = {name: single_shape(ui, *frame) for name, frame in frames.items()}
    folder = STAGE / "loot-shapes"
    missing = [str(i) for i in sorted(set(shapes.values()) - {None})
               if not (folder / f"{i}.png").exists()]
    if missing:
        export("pfeUI", "loot-shapes", "-selectid", ",".join(missing),
               "-format", "shape:png", "-zoom", str(ZOOM), "-export", "shape")
    ui.prepare(number for name, (number, _) in frames.items() if shapes[name] is None)
    target = out / "loot"
    target.mkdir(exist_ok=True)
    for name, (number, frame) in frames.items():
        image = target / f"{name}.png"
        if shapes[name] is not None:
            image.write_bytes((folder / f"{shapes[name]}.png").read_bytes())
        else:
            # FFDec renders nested and transformed placements as a group.
            art = ui.image(number, frame)
            bounds = art.getbbox()
            if not bounds:
                raise ValueError(f"empty loot frame for {name}: {number}/{frame}")
            art.crop(bounds).save(image)

def write_debris(ui, data, out):
    """Grafon.tileDie/dyrka and Emitter.cast. Keep the SWF registration points."""
    # Indexed by material 1..6, followed by the three small impact emitters.
    parts = ("metal", "kusok", "schep", "kusokB", "steklo", "kusokD",
             "kusoch", "schepoch", "kusochB")
    clips = []
    for row, name in enumerate(parts):
        part = data.find(f"part[@id='{name}']")
        # These shared constants are used in the client's ballistic trajectory.
        expected = dict(minliv=20, rliv=40, grav=1, minv=2, rv=10 if row < 6 else 6,
                        dy=-5, rot=1, alph=1, ctrans=1, rsc=0.4 if name == "metal" else 0)
        if any(float(part.get(k, 0)) != v for k, v in expected.items()):
            raise ValueError(f"changed 1.04 particle motion for {name}")
        clips.append(part.get("vis"))
    # Keep the authored order contiguous. The CPU patcher samples the two
    # layers of each mark separately (alpha erase, then normal/hard light).
    effects = {
        "block_dyr": 1, "block_tre": 3, "punch_tre": 4, "block_bur": 1,
        "block_plav": 1, "block_pla": 1, "bullet_metal": 1, "metal_tre": 3,
        "bullet_dyr": 1, "bullet_tre": 5, "expl_tre": 5, "bullet_wood": 3,
        "fire_soft": 1, "laser_tre": 1, "plasma_soft": 3, "plasma_dyr": 1,
        "plasma_tre": 1, "bluplasma_tre": 1, "pinkplasma_tre": 1,
        "cryo_soft": 1, "plaexpl_tre": 5,
    }
    ui.prepare([ui.symbols[name] for name in (*clips, *effects)])

    def paste(sheet, name, count, start, size, columns):
        number = ui.symbols[name]
        if u16(ui.sprites[number][2:]) != count:
            raise ValueError(f"unexpected frame count in {name}")
        left, _, top, _ = ui.bounds(number)
        for i in range(count):
            frame = ui.image(number, i + 1)
            x = round((left + size / 2) * ZOOM)
            y = round((top + size / 2) * ZOOM)
            if min(x, y, size * ZOOM - x - frame.width, size * ZOOM - y - frame.height) < 0:
                raise ValueError(f"clipped {name} registration point")
            cell = Image.new("RGBA", (size * ZOOM, size * ZOOM))
            cell.paste(frame, (x, y))
            sheet.paste(natural(cell), ((start + i) % columns * size, (start + i) // columns * size))

    masks = Image.new("RGBA", (4 * 2 * TILE, ((sum(effects.values()) + 3) // 4) * 2 * TILE))
    start = 0
    for name, count in effects.items():
        paste(masks, name, count, start, 2 * TILE, 4)
        start += count
    masks.save(out / "breakage.png")
    particles = Image.new("RGBA", (5 * 48, len(clips) * 48))
    for row, name in enumerate(clips):
        paste(particles, name, 5, 5 * row, 48, 5)
    particles.save(out / "debris.png")


def material_grid(data, room, scenery, props):
    grid = decode(room, data.findall("mat"))
    if border := room.get("frame"):
        for y, row in enumerate(grid):
            for x in range(len(row)):
                if frame_cell(room, x, y, len(row), len(grid), row[x].solid):
                    row[x].frame(border)
    for obj in room.findall("obj"):
        name = obj.get("id")
        spec = props.get(name)
        # Only tile-aligned doors and check points affect terrain cells.
        # Furniture keeps its fractional placement in the scene.
        if spec is None or (spec.get("tip") != "checkpoint" and "door" not in spec.attrib):
            continue
        x, y = int(obj.get("x")), int(obj.get("y"))
        size = int(spec.get("size", 1))
        if spec.get("tip") == "checkpoint" and y + 1 < len(grid):
            for cell in grid[y + 1][x:x + size]:
                cell.shelf = True
        if "door" in spec.attrib:
            num = scenery.symbols["vis" + name]
            _, _, top, bottom = scenery.bounds(num, first_only=True)
            height = round(float(spec.get("scy", bottom - top)) / TILE)
            for row in grid[max(0, y + 1 - height):y + 1]:
                for cell in row[x:x + size]:
                    cell.front = ""
                    cell.door = True
                    cell.solid = obj.get("open") != "1"

    forms = {(node.get("ed") == "2", node.get("id")): node for node in data.findall("mat")}
    keys = {(rear, code) for row in grid for cell in row
            for rear, code in [(False, cell.front), (False, cell.beam), (True, cell.back)] if code}
    materials = {key: forms[key] for key in sorted(keys)}
    return grid, materials


def backdrop_form(room, opts):
    # Location derives wallpaper cuts from ramka 5/6 (tower geometry), not
    # the XML template's tip. PI's roof/pass are ordinary indoor rooms.
    default = {"pass": 1, "roof": 2, "surface": 3}.get(room.get("form"), 0)
    return int(opts.get("backform", default))


def draw_room(data, land, room, ui, scenery, props, entries, seed, bank, room_path, haze=None):
    opts = {}
    for node in (land.find("options"), room.find("options")):
        if node is not None:
            opts.update(node.attrib)
    wall = opts.get("backwall") or land.find("options").get("backwall") or "tBackWall"
    water_type = int(opts.get("wtip", 0))
    darkness = max(0, min(255, 170 + int(opts.get("dark", opts.get("darkness", 0)))))
    grid, materials = material_grid(data, room, scenery, props)
    parts = [part for mat in materials.values() for part in mat if "tex" in part.attrib]
    numbers = {num for part in parts for num, _ in mask_layers(ui, part.get("mask", "TileMask"))}
    fluid, _ = list(placements(ui.sprites[ui.symbols["tileVoda"]]))[water_type]
    ui.prepare(numbers | {ui.symbols["tileFront"], fluid})
    sky = wall == "sky"
    names = {part.get("tex") for part in parts}
    # Land's peaceful home and its assault share the same source templates.
    # Grafon substitutes main.@alt on the back wall only during peacetime.
    variants = tuple(art_variants(land, room))
    home = "home" in variants
    if home:
        names.update(part.get("alt") for part in parts if "alt" in part.attrib)
    if not sky:
        names.add(wall)
    if "right" in variants:
        names.add("tWindows2")
    textures = bitmaps(names)
    terrain = Terrain(ui, materials, textures, grid, sky=sky)
    steps = Image.new("RGBA", terrain.size)
    front, water = terrain.details(water_type, steps)
    walls, rear = [], []
    # Grafon.drawBackWall keeps the tile origin fixed on either side of a
    # bridge. Only the covered patches enter the shared terrain dictionary.
    form = backdrop_form(room, opts)
    wallpaper = (0, 0, 0)
    if not sky and form:
        panel = repeat(textures[wall], terrain.size)
        w, h = terrain.size
        if form == 1:
            cut = (11 * TILE - 10, 0, w - 11 * TILE + 10, h)
        elif form in (2, 3):
            cut = (0, 0, w, (16 if form == 2 else 24) * TILE + 10)
        else:
            raise ValueError(f"unknown backdrop {form}")
        panel.paste((0, 0, 0, 0), cut)
        walls.extend(bank.patches("windows", panel))
    elif not sky:
        wallpaper = bank.sprite(textures[wall])
    home_walls = walls.copy() if home else None
    ground = bank.patches("details", front)
    for key, mat in materials.items():
        surface = terrain.surface(key)
        if key[0]:
            patches = bank.patches(key, surface)
            walls.extend(patches)
            if home_walls is not None:
                if mat.find("main[@alt]") is not None:
                    patches = bank.patches(key, terrain.surface(key, home=True))
                home_walls.extend(patches)
            continue
        elif mat.get("rear") == "1":
            destination = rear
        else:
            destination = ground
            front.alpha_composite(surface)
        destination.extend(bank.patches(key, surface))
    rear.extend(bank.patches("steps", steps))
    shade = shadow(front.getchannel("A"), 16, 7, 0.75).getchannel("A")
    shadows = bank.patches("shadow", shade)
    objects = list(decorate(bank, entries, scenery, random.Random(seed), opts))
    if haze:
        objects.append(haze)
    rgb = COLORS.get(opts.get("color"), (1, 1, 1))
    print(f"{room.attrib['name']} {terrain.size}: {len(entries)} decorations, "
          f"{len(materials)} materials")
    def compose_room(surface, background=wallpaper, wall_layer=walls):
        layers = (wall_layer, rear, ground, bank.patches("water", surface), shadows)
        return recipe(terrain.size, background, darkness, rgb, layers, objects, open_air(land, room))
    # Variants only add pages for tiles that actually differ.
    for variant in variants:
        if variant == "home":
            art = compose_room(water, wall_layer=home_walls)
        elif variant == "right":
            art = compose_room(water, bank.sprite(textures["tWindows2"]))
        else:
            art = compose_room(terrain.water(water_type, int(variant)))
        bank.write(f"rooms/{room_path}@{variant}.room", art)
    return compose_room(water)


def compile_rooms(map_name, room_names, seed=0, out=OUTPUT, other=()):
    ui_data = source("pfeUI.swf")
    ui = Movie("pfeUI", ui_data)
    scenery = Movie("texture1", source("texture1.swf"))
    data, game = tables(ui_data)
    selected = list(selection(game, source, [(map_name, *room_names), *other]))
    wanted = {path: room for land, room, path in selected}
    cutouts = {b.get("id") for b in data.findall("back[@er]")}
    skies = {key for land, room, _ in selected if (key := sky_for(land, room, cutouts))}
    if skies:
        texture = Movie("texture", source("texture.swf"))
        texture.prepare(texture.symbols[sky] for sky in skies)
        (out.parent / "skies").mkdir(exist_ok=True, parents=True)
        for sky in skies:
            number = texture.symbols[sky]
            natural(texture.image(number, 1)).save(out.parent / "skies" / f"{sky}.png")
    names = {obj.attrib["id"] for room in wanted.values() for obj in room.findall("obj")}
    if any(trial_nodes(land) for land, _, _ in selected):
        names.update(("doorprob", "doorboss"))
    props = {obj.attrib["id"]: obj for obj in data.findall("obj")
             if obj.get("id") in names and obj.get("tip") in ("box", "door", "checkpoint")}
    entries = {name: list(decorations(data, room, scenery)) for name, room in wanted.items()}
    ids = {scenery.symbols["vis" + name] for name, spec in props.items()
           if spec.get("tip") != "checkpoint"}
    scenery.prepare(ids | {n for group in entries.values() for _, _, ids in group for n in ids.values()})
    out.mkdir(parents=True, exist_ok=True)
    write_props(scenery, props, out, ui)
    write_loot(ui, data, selected, out)
    write_debris(ui, data, out)

    @lru_cache(maxsize=1)
    def haze(bank):
        # Grafon places this unlit layer after the lamps and before the stairs.
        number = scenery.symbols["back_pink_t"]
        scenery.prepare([number])
        cloud = natural(scenery.image(number, 1))
        cloud.putalpha(cloud.getchannel("A").point(lambda a: a * 0.3))
        left, _, top, _ = scenery.bounds(number)
        return 8, 7, bank.sprite(cloud), (round(left), round(520 + top))

    def draw(bank, land, room, name):
        fog = (land.get("conf") == "5" and "frame" in room.attrib
               and room.find("options").get("tip") != "beg0")
        return draw_room(data, land, room, ui, scenery, props, entries[name], seed, bank, name,
                         haze(bank) if fog else None)

    compile_bank(out.parent.parent / "terrain.bin", draw, selected)
    print(f"{map_name}: {len(wanted)} rooms with {len(props)} shared prop types")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("map")
    parser.add_argument("room", nargs="+")
    parser.add_argument("--seed", type=int, default=0,
                        help="deterministic decoration frame and reflection choices")
    parser.add_argument("--land", nargs="+", action="append", default=[])
    args = parser.parse_args()
    compile_rooms(args.map, args.room, args.seed, other=args.land)


if __name__ == "__main__":
    main()
