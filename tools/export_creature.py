"""Compile the supplied 1.04 blitted creature artwork and movement records.

Run python -B -m tools.export_creature. The graphic symbols in sprite.swf are
JPEG3 and lossless strips. Unit.initBlit copies a cell without scaling or recentering.
Remove transparent margins in frame metadata only, preserving the foot origin.
"""
import csv
import json
from io import BytesIO
from math import ceil, floor, lcm, sqrt
import subprocess
import zlib
from xml.etree import ElementTree as ET

from PIL import Image
from PIL.PngImagePlugin import PngInfo

from .audit_inventory import graphics, labels, tags, unpack_swf
from .audit_reference import INPUT, ROOT, tables
from .export_room import Matrix, Movie, lossless, placements, source, u16
from .stage_loot import COMMANDER_GEAR
from .stage_population import ALICORNS, BLOAT_KING, COMMANDERS, ENCLAVE, CREATURES, MERCENARIES, PLACEMENTS, SLIMES, SPECIES, unit_layers
from . import export_details


OUT = ROOT / ".build/reference/art/creatures"
STAGE = ROOT / ".build/reference/work/vision-research/sprite"
ZOOM = 2


def strips(filename, kind):
    raw = unpack_swf(source(filename), filename)
    symbols, _ = graphics(raw)
    blobs = {u16(body): body for code, body in tags(raw) if code == kind}
    return {name: blobs[n] for name, n in symbols.items() if n in blobs}


def preserve_jpeg_strips():
    """Keep the original JPEG stream only for sheets matching the staged RGBA."""
    import hashlib
    import struct
    def identity(image):
        return image.size, hashlib.sha256(image.tobytes()).digest()
    sources = {}
    for name in ("sprite.swf", "sprite1.swf"):
        for blob in strips(name, 35).values():
            sources[identity(bitmap(blob))] = blob
    path = ROOT / ".build/reference/creature-jpeg.bin"
    with path.with_suffix(".tmp").open("wb") as output:
        for file in sorted(OUT.glob("*.png")):
            with Image.open(file) as im:
                image = im.convert("RGBA")
            blob = sources.get(identity(image))
            if blob is None:
                continue
            key = file.relative_to(OUT.parent).as_posix().encode()
            end = 6 + int.from_bytes(blob[2:6], "little")
            jpeg = blob[6:end]
            output.write(struct.pack("<HII", len(key), zlib.crc32(image.tobytes()), len(jpeg)))
            output.write(key)
            output.write(jpeg)
    path.with_suffix(".tmp").replace(path)


def bitmap(block):
    end = 6 + int.from_bytes(block[2:6], "little")
    with Image.open(BytesIO(block[6:end])) as image:
        canvas = image.convert("RGB")
    alpha = zlib.decompress(block[end:])
    if len(alpha) != canvas.width * canvas.height:
        raise ValueError("invalid DefineBitsJPEG3 transparency plane")
    canvas.putalpha(Image.frombytes("L", canvas.size, alpha))
    return canvas


def pets(data):
    # UnitPet has no corpse, map placement or enemy AI. Keep its two
    # authored poses in one strip, omitting the owl's unused tail columns.
    sheets = strips("sprite.swf", 36)
    for name in ("phoenix", "owl"):
        unit = data.find(f"unit[@id='{name}']")
        vis = unit.find("vis")
        image = lossless(sheets[vis.attrib["blit"]])
        width, height = (int(vis.attrib[key]) for key in ("sprX", "sprY"))
        fly = unit.find("blit[@id='fly']")
        columns = int(fly.attrib["ff"]) + int(fly.attrib["len"])
        if (image.height != height or image.width % width or columns * width > image.width
                or any(not image.crop((i*width, 0, (i+1)*width, height)).getbbox()
                       for i in range(columns))):
            raise ValueError(f"incomplete pet animation: {name}")
        image.crop((0, 0, columns * width, height)).save(OUT / f"{name}.png")


def save_effects(image, path):
    # The same atlas can contain normal and screen layers. Store both as
    # straight sRGB so the material can also sample native vector canvases.
    metadata = PngInfo()
    metadata.add_text("ScreenAlpha", "straight")
    image.save(path, pnginfo=metadata)


def table(name, fields, values):
    with (OUT / name).open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(fields.split())
        writer.writerows(values)


def sprite_strip(movie, part):
    number = movie.symbols[part.attrib["vis"]]
    folder = STAGE / f"DefineSprite_{number}"
    if not folder.is_dir():
        folder, = STAGE.glob(f"DefineSprite_{number}_*")
    left, right, top, bottom = movie.bounds(number)
    count = u16(movie.sprites[number][2:])
    if count == 1:
        with Image.open(folder / "1.png") as frame:
            return frame.convert("RGBA"), 1, -left * ZOOM, -top * ZOOM

    # Part.initVis picks a static variant at birth. Animated clips instead
    # play from frame one and may expire before the end of their timeline.
    if int(part.get("anim", 0)) and "rliv" not in part.attrib:
        count = min(count, int(part.attrib["minliv"]))
    with Image.open(folder / "1.png") as first:
        width, height = first.width + 2, first.height + 2
        # Map the common registration point onto FFDec's shared canvas.
        ax = 1 - first.width * left / (right - left)
        ay = 1 - first.height * top / (bottom - top)
    image = Image.new("RGBA", (count * width, height))
    for i in range(count):
        with Image.open(folder / f"{i + 1}.png") as frame:
            if frame.size != (width - 2, height - 2):
                raise ValueError(f"particle frame changed size: {folder}/{i + 1}")
            # Keep a transparent texel around each frame for linear sampling.
            image.paste(frame, (i * width + 1, 1))
    return image, count, ax, ay


def flight_states(movie, symbol):
    """The root stops at osn. UnitBat selects a labelled pose inside osn."""
    root = movie.symbols[symbol]
    (body, outer), = placements(movie.sprites[root])
    sprite = movie.sprites[body]
    states = labels(sprite)
    if not states:
        states = {"fly": 1}
        poses = [(body, Matrix())]
    else:
        poses = list(placements(sprite))
        if len(poses) != len(states) or len(states) != u16(sprite[2:]):
            raise ValueError(f"expected one pose per state in {symbol}")
    if u16(movie.sprites[root][2:]) != 1:
        raise ValueError(f"unexpected flight timeline {symbol}")
    for key, index in states.items():
        clip, inner = poses[index - 1]
        if (outer.skew_x or outer.skew_y or outer.sx != outer.sy or
                inner.skew_x or inner.skew_y or inner.sx != 1 or inner.sy != 1):
            raise ValueError(f"unexpected flight registration in {symbol}")
        x, y = outer.apply(inner.x, inner.y)
        yield key, clip, (outer.sx, 0., 0., outer.sy, x, y)


def flight_sheet(movie, raw, symbol, name, frames, animations):
    definitions, freeze, _, _ = export_details.graphics(raw, movie)
    ox = export_details.LEFT + export_details.WIDTH // 2
    oy = export_details.TOP + export_details.HEIGHT // 2
    timeline, poses = [], []
    for key, clip, transform in flight_states(movie, symbol):
        for child, _ in placements(movie.sprites[clip]):
            freeze(child)
        count = u16(movie.sprites[clip][2:])
        definitions.append(export_details.tag(39, movie.sprites[clip]))
        if timeline:
            timeline.append(export_details.tag(28, b"\x01\x00"))
        scale, _, _, _, dx, dy = transform
        timeline.append(export_details.place(clip, ox + dx, oy + dy, scale, b"\0"))
        timeline.append(export_details.tag(1) * count)
        poses.extend((key, i + 1) for i in range(count))
        animations.append((name, key, 1, 0 if key == "fly" else -1))
    stage = STAGE / name
    export_details.export_frames(stage, definitions, timeline, len(poses))
    samples = [export_details.crop(stage, i + 1, name) for i in range(len(poses))]
    width = max(image.width for image, _, _ in samples) + 2
    height = max(image.height for image, _, _ in samples) + 2
    columns = ceil(sqrt(len(poses)))
    sheet = Image.new("RGBA", (columns * width, ceil(len(poses) / columns) * height))
    zoom = export_details.ZOOM
    for i, (image, left, top) in enumerate(samples):
        key, index = poses[i]
        x, y = 1 + i % columns * width, 1 + i // columns * height
        sheet.paste(image, (x, y))
        frames.append((name, key, index, x, y, *image.size, round((ox - left) * zoom),
                       round((oy - top) * zoom), 1 / zoom))
        if key == "die" and (i + 1 == len(poses) or poses[i+1][0] != key):
            # UnitBat leaves the die timeline stopped on its last pose.
            animations.append((name, "death", 1, -1))
            frames.append((name, "death", 1, *frames[-1][3:]))
    sheet.save(OUT / f"{name}.png")


def nest_layout(movie, number):
    # The root is stopped, while all its nested sacs play the same loop.
    body, = (child for child, _ in placements(movie.sprites[number]))
    count, = {u16(movie.sprites[child][2:]) for child, _ in placements(movie.sprites[body])
              if u16(movie.sprites[child][2:]) > 1}
    yield from vector_layout(movie, number, count)


def ultra_cycle(movie, number):
    """Rotor movement and blade animation have independent timelines."""
    if number not in movie.sprites:
        return 1
    clip = movie.sprites[number]
    return lcm(u16(clip[2:]), *(ultra_cycle(movie, child)
                               for child, _ in placements(clip, first_only=True)))


def timeline_frames(movie, name, root, clip):
    if name == "bossultra":
        return ultra_cycle(movie, root)
    if name == "scythe":
        # UnitScythe.animate fades its two layers at 0.05 and 0.02 / tick.
        return 50
    return u16(movie.sprites[clip][2:])


def vector_layout(movie, number, count, *, tween=None):
    if tween is None:
        bounds = movie.bounds(number)
    else:
        # A Move record changes the matrix without placing a new symbol.
        # Measure the actual curves for the full cycle, preserving the pivot.
        from .vector_art import points
        from .vector_shapes import IDENTITY
        transform = IDENTITY
        if u16(movie.sprites[number][2:]) == 1 and count > 1:
            # UnitBloat stops the outer registration while the three wing
            # poses play inside it. Each form scales that same child differently.
            (_, body), = tween.layers(number, 1)
            number, transform = body.number, body.matrix
        xs, ys = zip(*(point for frame in range(1, count + 1)
                        for point in points(tween.pack, tween.node(number, frame), transform)))
        bounds = min(xs), max(xs), min(ys), max(ys)
    yield from grid(bounds, count)


def grid(bounds, count):
    left, right, top, bottom = bounds
    x, y = floor(left * ZOOM), floor(top * ZOOM)
    w, h = ceil(right * ZOOM) - x, ceil(bottom * ZOOM) - y
    columns = ceil(sqrt(count))
    for index in range(count):
        yield (index + 1, 1 + index % columns * (w + 2), 1 + index // columns * (h + 2),
               w, h, -x, -y, 1 / ZOOM)


BOSSES = {"bossraider": "visualRaiderBoss2", "bossraider1": "visualRaiderBoss"}
# The two scripted boss appearances share their unit entry. Only the default
# data identity participates in the population tables.
DRONES = ("dron1", "dron2", "dron3", "bossdron")
NESTED = {*DRONES, "roller", "roller2", "msp", "spritebot", "robobrain", "fish1", "fish2", "fish3", "bossnecr", *BOSSES}
# The unit XML holds composite panel portraits. The constructors create the
# moving body and attach the equipment and energy field separately.
BODY = {**BOSSES, "sentinel": "visualSentinel", "bossultra": "visualUltraSentinel",
        **{name: "visualBloat" + name.removeprefix("bloat") for name in BLOAT_KING},
        "scythe": "visualScythe", "transmitter": "visualTransmitter", "spectre": "visualSpectre"}


def drone(movie, root, name):
    """UnitDron rotates its body and electrical discharge independently."""
    from .vector_art import points
    samples = []
    for action, (_, layer) in zip(("stay", "signal"), movie.layers(root, 1), strict=True):
        count = u16(movie.symbols[layer.number][1][2:])
        for index in range(1, count + 1):
            node = movie.node(layer.number, index, layer.ratio, layer.color)
            # Four blank frames between arcs carry the clip's timing.
            xy = list(points(movie.pack, node, layer.matrix))
            if xy:
                xs, ys = zip(*xy)
                bounds = min(xs), max(xs), min(ys), max(ys)
            else:
                bounds = (0., 1., 0., 1.)
            _, _, _, w, h, ax, ay, scale = next(grid(bounds, 1))
            samples.append(((action, -1), index, node, layer.matrix, w, h, ax, ay, scale))
    yield from shelves(samples, name)


def pose_playback(name, action, clip):
    """Return the playable length and zero-based loop target of a child."""
    count = u16(clip[2:])
    loop = action in ("trot", "walk", "run", "plav", "laz", "derg", "bac")
    loop |= action == "attack" and name in ("roller", "roller2")
    marks = labels(clip)
    # body_stay stops before the crouch poses. body_die stops before
    # the separate airborne death. Neither selector advances past stop().
    stop = {"stay": "sit", "die": "jump"}.get(action)
    if stop in marks:
        count = marks[stop] - 1
    # body_trot enters at trot1, then redirects to trot on each cycle.
    repeat = marks.get(action, 1) - 1 if loop else -1
    if not count or repeat >= count:
        raise ValueError(f"invalid playback range: {name}/{action}")
    return count, repeat


def nested(movie, root, name):
    """Stop the outer pose selector and play the chosen child timeline."""
    from .vector_art import points
    from .vector_creature import pony_boss_pose
    from .vector_shapes import compose
    if name in DRONES:
        yield from drone(movie, root, name)
        return
    (_, selector), = movie.layers(root, 1)
    body = movie.symbols[selector.number][1]
    states = labels(body) or {"stay": 1, "attack": 2}
    samples = []
    for action, frame in states.items():
        # UnitBossNecr.animate only selects these children. The remaining
        # labels in the generic pony selector have no matching state.
        if name == "bossnecr" and action not in ("stay", "trot", "run", "jump", "derg", "cast", "die"):
            continue
        (_, pose), = movie.layers(selector.number, frame)
        matrix = compose(selector.matrix, pose.matrix)
        count, repeat = pose_playback(name, action, movie.symbols[pose.number][1])
        for index in range(1, count + 1):
            if name in BOSSES or name == "bossnecr":
                node = pony_boss_pose(movie, pose, action, index)
            else:
                node = movie.node(pose.number, index, pose.ratio, pose.color)
            left = top = float("inf")
            right = bottom = float("-inf")
            for x, y in points(movie.pack, node, matrix):
                left, right = min(left, x), max(right, x)
                top, bottom = min(top, y), max(bottom, y)
            # Use a per-pose crop. The widest kick and the highest jump
            # rarely occur in the same frame. Keep the original anchor so
            # tightening the crop has no effect on the feet or attachment.
            bounds = left, right, top, bottom
            _, _, _, w, h, ax, ay, scale = next(grid(bounds, 1))
            samples.append(((action, repeat), index, node, matrix, w, h, ax, ay, scale))
    yield from shelves(samples, name)


def shelves(samples, name):
    # Decreasing-height shelves, with a transparent texel on every edge.
    # Placement order is independent of the clip's playback order.
    widths = [row[4] + 2 for row in samples]
    heights = [row[5] + 2 for row in samples]
    width = max(max(widths), ceil(sqrt(sum(w*h for w, h in zip(widths, heights)))))
    slots = [None] * len(samples)
    x = y = shelf = 0
    for i in sorted(range(len(samples)), key=heights.__getitem__, reverse=True):
        if x + widths[i] > width:
            y += shelf
            x = shelf = 0
        slots[i] = (x + 1, y + 1)
        x += widths[i]
        shelf = max(shelf, heights[i])
    # Vello's coarse pass supports at most 256 bins per canvas.
    if ceil(width / 256) * ceil((y + shelf) / 256) > 256:
        raise ValueError(f"{name} exceeds the vector canvas limit")
    for (action, index, node, matrix, *rect), slot in zip(samples, slots, strict=True):
        yield (action, index, node, matrix, *slot, *rect)


def turret_parts(ui, root):
    from .export_hud import children, find_child
    selector, = placements(ui.sprites[root])
    layers = children(ui, selector[0])
    return layers, find_child(layers, "puha")


def turret_profiles(data):
    # UnitTurret.tr also accepts authored profiles outside the random pool.
    return sorted(int(suffix) for node in data.findall("weapon")
                  if (suffix := node.attrib["id"].removeprefix("turret")).isdigit()
                  and node.attrib["id"].startswith("turret"))


def turret_tables(data, movie):
    rows = []
    for index in range(6):
        name = f"turret{index}"
        node, = data.findall(f"unit[@id='{name}']")
        root = movie.symbols[node.find("vis").attrib["vclass"]]
        _, (arm, matrix) = turret_parts(movie, root)
        physics = node.find("phis").attrib
        move = node.find("move").attrib
        combat = node.find("comb").attrib
        vulnerable = node.find("vulner").attrib if node.find("vulner") is not None else {}
        rows.append((name, index, matrix.x, -matrix.y, node.find("snd").attrib["die"],
                     physics["massa"], physics.get("massafix", physics["massa"]),
                     str(move.get("fixed") == "1").lower(), move.get("damwall", 0), move.get("knocked", 1),
                     *(combat.get(attr, 0) for attr in
                       ("armor", "marmor", "armorhp", "aqual", "damage", "tipdam")),
                     *(vulnerable.get(attr, 1) for attr in ("fire", "cryo", "spark", "expl", "acid"))))
    table("turrets.csv", "id body x y sound mass mount_mass fixed damwall knocked "
          "armor magic_armor armor_hp armor_chance damage contact "
          "fire cryo spark explosive acid", rows)
    from .vector_shapes import timeline
    layers = list(timeline(movie.sprites[arm]))
    for profile in turret_profiles(data):
        (_, armature), = layers[profile - 1]
        frames = u16(movie.sprites[armature.number][2:])
        yield f"turret{profile}", frames


ENCLAVE_ARMS = ("visencl", *("vis" + key for key in COMMANDER_GEAR))
THUNDER_WEAPONS = tuple(f"ttweap{i}" for i in range(1, 7))
THUNDER_CHILDREN = ("ttur", "dront")


def thunder_frames(key):
    # UnitThunderHead uses the centre of the bitmap. The reactor and
    # attachments retain their own registration points at the feet.
    if key == "ttur":
        for i in range(4):
            yield "stay", i + 1, i * 200, 0, 200, 232, 100, 165, 1
    elif key == "dront":
        yield "stay", 1, 0, 0, 160, 160, 80, 140, 1
    elif key == "destr1":
        yield "stay", 1, 0, 0, 164, 884, 82, 882, 1
        yield "stay", 2, 164, 0, 164, 884, 82, 882, 1


def attachments(data):
    for weapon in THUNDER_WEAPONS:
        symbol = data.find(f"weapon[@id='{weapon}']/vis").attrib["vweap"]
        yield ET.Element("part", id=symbol, vis=symbol)
    for symbol in ENCLAVE_ARMS:
        # The opening pose, fire cycle and reload all share a registration point.
        yield ET.Element("part", id=symbol, vis=symbol)
    for symbol in ("visShit", "visShit2", "visalilight", "visShit3", "visbloodlight", "visalimray",
                   *(f"visualGrifArm{i}" for i in range(1, len(MERCENARIES) + 1))):
        yield ET.Element("part", id=symbol, vis=symbol)
    for key in ("eqd", "sentinel", "bossultra"):
        for choice in machine_choices(data, key):
            symbol = data.find(f"weapon[@id='{choice.get('id')}']/vis").get("vweap")
            if symbol:
                yield ET.Element("part", id=symbol, vis=symbol)


def machine_choices(data, key):
    if key in THUNDER_CHILDREN:
        return [ET.Element("w", id=model) for model in THUNDER_WEAPONS]
    if key in ENCLAVE:
        grenades = data.find(f"unit[@id='{key}']/un[@grenader]")
        return [ET.Element("w", id="mercgr", f="1")] if grenades is not None else []
    if key == "bossnecr":
        return [ET.Element("w", id="necrbullet")]
    if key == "bossalicorn":
        # Constructor order. Only the last two entries in the unit XML
        # reference equipment, not the four phase choices.
        return [ET.Element("w", id=name) for name in ("alilight2", "aliblade", "alipsy2", "alimray")]
    if key in ALICORNS:
        choices = [ET.Element("w", id="alilight")]
        if key == "alicorn3":
            choices.append(ET.Element("w", id="alipsy", f="1"))
        return choices
    unit = data.find(f"unit[@id='{key}']")
    if unit.get("parent") == "ranger":
        # Some primary attacks deal only radial damage. Use their authored
        # moving effect as well as the two built-in secondary effects.
        return [option for option in unit.findall("w") if "f" in option.attrib or
                data.find(f"weapon[@id='{option.attrib['id']}']/char[@damexpl]") is not None]
    if key in MERCENARIES:
        return unit.findall("w[@f]") if unit.find("un[@grenader]") is not None else []
    if key == "spritebot":
        return [ET.Element("w", id="robolaser")]
    if key == "ant3":
        # UnitAnt creates this internal weapon directly for its third form.
        return [ET.Element("w", id="antfire")]
    if unit.get("parent") == "zombie":
        attacks = {"3": "zombivenom", "4": "zombiacid", "7": "zombinecro", "8": "zombipink"}
        traits = unit.find("un")
        attack = attacks.get(traits.get("ss")) if traits is not None else None
        return [ET.Element("w", id=attack)] if attack else []
    choices = data.find(f"unit[@id='{key}']").findall("w")
    if key == "gutsy1":
        # UnitGutsy constructs the secondary effect for both configurations.
        choices.append(ET.Element("w", id="robofire", f="1"))
    if key == "bossultra":
        # The upgraded appearance is created in UnitBossUltra's constructor.
        choices.append(ET.Element("w", id="robogatp2", f="1"))
    return choices


class EffectMovie(Movie):
    def bounds(self, number, first_only=False):
        # Empty attachment markers have no geometry of their own.
        if not any(placements(self.sprites[number], first_only)):
            return (0., 0., 0., 0.)
        return super().bounds(number, first_only)


def electric_parts(data, movie):
    """Emitter scales the four-frame bolt and moves its endpoint independently."""
    from .export_hud import children, find_child
    arc = data.find("part[@id='moln']")
    root = arc.attrib["vis"]
    layers = children(movie, movie.symbols[root])
    for instance in ("len", "fl"):
        number, _ = find_child(layers, instance)
        part = ET.Element("part", **arc.attrib)
        symbol = f"{root}/{instance}"
        movie.symbols[symbol] = number
        part.set("vis", symbol)
        part.set("id", f"moln_{instance}")
        yield part


# Full-size, stationary MovieClips. Each frame retains its own pivot and
# curves, independent of the maximum width of a particle sheet.
BURSTS = ("bloodblast", "bloodblast2", "necrblast", "necrblast2", "necrblast3",
          "baleblast", "radioblast", "sparkleexpl")


def projectile_visual(data, weapon):
    """An explicit empty flare suppresses Weapon's fallback to the bullet name."""
    vis = weapon.find("vis")
    flare = vis.get("flare", vis.get("vbul", ""))
    if flare and data.find(f"part[@id='{flare}']") is None:
        flare = ""
    # WThrow creates a physical projectile without applying Weapon's blend.
    screen = weapon.get("tip") != "4" and "phisbul" not in vis.attrib
    return flare, str(screen).lower(), str("shell" in vis.attrib).lower()


def projectile_playback(movie, symbol, weapon):
    """Weapon.shoot starts a stopped Bullet clip only for @bulanim."""
    from .export_hud import children
    vis = weapon.find("vis")
    spring = int(vis.get("spring", 1))
    stretch = "speed" if spring == 1 else "fixed"
    if spring >= 2 and symbol and any(
            name == "laser" for name, *_ in children(movie, movie.symbols[symbol])):
        stretch = "beam"
    return stretch, str("bulanim" in vis.attrib).lower()


def effect_grid(image, count, scale, ax, ay):
    """Keep native detail on long clips without allocating a full 2x canvas for large blasts."""
    w, h = image.width // count, image.height
    if image.width <= 8192:
        return image, w, h, scale, ax, ay
    # Large composites use one texel per logical pixel; smaller artwork keeps 2x.
    density = 1 if image.width * h > 8192 * 1024 else 2
    ratio = min(1., scale * density)
    cw, ch = ceil(w * ratio), ceil(h * ratio)
    columns = min(8192 // cw, ceil(sqrt(count * ch / cw)))
    rows = ceil(count / columns)
    if rows * ch > 8192:
        raise ValueError("effect exceeds atlas dimensions")
    grid = Image.new("RGBA", (cw * columns, ch * rows))
    for i in range(count):
        cell = image.crop((i * w, 0, (i + 1) * w, h))
        if cell.size != (cw, ch):
            cell = cell.resize((cw, ch), Image.Resampling.LANCZOS)
        grid.paste(cell, (i % columns * cw, i // columns * ch))
    return grid, cw, ch, scale / ratio, ax * ratio, ay * ratio


def effects(data, raw):
    sheets = strips("sprite1.swf", 36)
    jpeg_sheets = strips("sprite1.swf", 35)
    movie = EffectMovie("pfeUI", raw)
    names = ("red", "green", "blood", "gblood", "pblood", "bloodexpl1", "bloodexpl2", "bloodexpl3", "miniexpl", "shmatok", "bloat_kap", "noise", "bum", "buma", "bumn", "die_spark", "gold_spark", "bubble",
             "stun", "discharge", "burn", "flame", "plakap", "krupa", "metal", "poison", "unlock", "schep", "vsos", "lift",
             "laser", "plasma", "spark", "pole", "blue_spark", "green_spark", "orange_spark", "fake", "expl", "explw", "iskr_bul", "iskr",
             "tele", "teleport", "telered", "redray", "gas", "acidexpl", "acidkap", "plaexpl", "slow",
             "impexpl", "iceexpl", "snow", "balefire", "fireexpl",
             "flare", "fire", "acid", "black", "pinkgas", "pinkplevok", "necronoise", "blind", "magsymbol", "electro",
             "zzz", "pole2", "magrun", "iskr_wall", "bur", "plav")
    parts = [data.find(f"part[@id='{name}']") for name in names]
    parts.extend(attachments(data))
    parts.extend(electric_parts(data, movie))
    ids = [str(movie.symbols[part.attrib["vis"]]) for part in parts if "vis" in part.attrib]
    secretions = []
    for key in (*CREATURES, "bossultra", "bossnecr", "bossdron"):
        unit = data.find(f"unit[@id='{key}']")
        if unit.get("parent") not in ("bloat", "ranger", "zombie") and key not in (*BLOAT_KING, *SLIMES, "ant3", "spritebot",
                                                         "gutsy", "gutsy1", "protect", "protect1", "robobrain",
                                                         "eqd", "sentinel", "bossultra",
                                                         *ALICORNS, *MERCENARIES, *ENCLAVE, *DRONES, *THUNDER_CHILDREN, "bossalicorn", "bossnecr"):
            continue
        choices = machine_choices(data, key)
        for drop in choices:
            prototype = data.find(f"weapon[@id='{drop.attrib['id']}']")
            visual = prototype.find("vis").get("vbul")
            symbol = "visbul" + visual if visual else (
                "vis" + prototype.attrib["id"] if prototype.get("id") in ("roboplagr", "mercgr", "drongr") else "visualBullet")
            ids.append(str(movie.symbols[symbol]))
            secretions.append((key, symbol, prototype, drop, 0))
    # UnitMonstrik equips WPunch. visualPunch is an empty timeline. The
    # visible swing comes from the creature's own attack animation.
    for unit in data.findall("unit[@cont='scorp']"):
        key = unit.attrib["id"]
        if key in CREATURES:
            strike = "scorp" if key == "scorp1" else key
            weapon, = data.findall(f"weapon[@id='{strike}punch'][@punch='1']")
            secretions.append((key, "", weapon, ET.Element("w"), 0))
    for key, model in zip(COMMANDERS, COMMANDER_GEAR, strict=True):
        prototype = data.find(f"weapon[@id='{model}']")
        visual = prototype.find("vis").get("vbul")
        symbol = "visbul" + visual if visual else "visualBullet"
        ids.append(str(movie.symbols[symbol]))
        secretions.append((key, symbol, prototype, ET.Element("w"), 0))
    for model, frames in turret_tables(data, movie):
        prototype, = data.findall(f"weapon[@id='{model}']")
        visual = prototype.find("vis").get("vbul")
        symbol = "visbul" + visual if visual else "visualBullet"
        ids.append(str(movie.symbols[symbol]))
        secretions.append(("turret", symbol, prototype, ET.Element("w"), frames))
    STAGE.mkdir(parents=True, exist_ok=True)
    with (STAGE / "export.log").open("wb") as log:
        subprocess.run([
            "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar", ROOT / ".tool/ffdec/ffdec.jar",
            "-selectid", ",".join(dict.fromkeys(ids)), "-zoom", str(ZOOM), "-format", "sprite:png",
            "-export", "sprite", STAGE, INPUT / "pfeUI.swf",
        ], stdout=log, stderr=log, check=True)
    rows = []
    for key, symbol, prototype, choice, recoil in secretions:
        punch = prototype.get("punch") == "1"
        if punch:
            width = height = count = ax = ay = 0
        else:
            part = ET.Element("part", vis=symbol)
            image, count, ax, ay = sprite_strip(movie, part)
            if image.getbbox() is None:
                raise ValueError(f"unexpected droplet timeline: {symbol}")
            image.save(OUT / f"{symbol}.png")
            width, height = image.width // count, image.height
        display, movement = prototype.find("char"), prototype.find("phis")
        snd = prototype.find("snd")
        sound = snd.get("shoot", snd.get("prep", "")) if snd is not None else ""
        if punch:
            sound = "m_med"
        extra = prototype.find("dop")
        effect = extra.get("effect", "") if extra is not None else ""
        ammo = prototype.find("ammo")
        splash = display.get("damexpl", 0)
        if key in COMMANDERS:
            ammo.set("holder", str(int(ammo.get("holder")) // int(ammo.get("rashod", 1))))
            if prototype.get("id") == "mlau":
                movement.set("speed", "12")
                movement.set("accel", "0.6")
                ammo.set("reload", "30")
                splash = float(splash) * 0.6
        if prototype.get("id") == "robomlau" and data.find(f"unit[@id='{key}'][@parent='ranger']") is not None:
            splash = float(splash) * 0.8  # UnitRanger constructor
        rows.append((key, symbol, width, height, ax, ay, 1 / ZOOM, display.get("damage", 0),
                     display.get("tipdam", 0), display.attrib["rapid"], movement.attrib["speed"],
                     movement.get("grav2", movement.get("grav", 0)), movement.get("deviation", 0), sound, count,
                     choice.get("ch", 1), choice.get("dif", 0), int("f" in choice.attrib), recoil,
                     prototype.attrib["id"], prototype.find("vis").get("vweap", "") if key in
                     ("eqd", "sentinel", "bossultra", "bossalicorn", *THUNDER_CHILDREN) else "", movement.get("accel", 0),
                     display.get("expl", 0), splash, 5 if punch else display.get("time", 0),
                     display.get("kol", 1), display.get("explkol", 1),
                     display.get("prep", 0), movement.get("drot", 0), movement.get("drot2", 0), movement.get("navod", 0), effect,
                     extra.get("ch", 1) if effect else 0,
                     extra.get("damage", 0) if effect else 0,
                     ammo.get("holder", 0) if ammo is not None else 0,
                     ammo.get("reload", 0) if ammo is not None else 0,
                     movement.get("flame", 0), display.get("destroy", 0), display.get("prec", 0),
                     display.get("knock", 0), display.get("pier", 0),
                     extra.get("probiv", 0) if extra is not None else 0,
                     display.get("crit", 1), display.get("critdam", 0), prototype.find("vis").get("tipdec", 0),
                     *projectile_visual(data, prototype), str(punch).lower(),
                     str("distexpl" in movement.attrib).lower(), str("volna" in movement.attrib).lower(),
                     *projectile_playback(movie, symbol, prototype)))
    table("secretions.csv", "id symbol width height ax ay scale damage kind delay speed gravity spread sound "
          "frames chance level secondary recoil model mount acceleration radius splash lifetime count pulses "
          "warmup turn tracking_turn guidance effect effect_chance effect_power capacity reload stream destroy precision knock "
          "penetration pierce crit crit_damage decal flare screen shell punch airburst wave stretch animated", rows)
    rows = []
    for part in parts:
        name = part.attrib["id"]
        if "blit" in part.attrib:
            symbol = part.get("blit")
            image = bitmap(jpeg_sheets[symbol]) if symbol in jpeg_sheets else lossless(sheets[symbol])
            size = image.size
            w, h = int(part.get("blitx")), int(part.get("blity"))
            if size[0] % w or size[1] != h:
                raise ValueError(f"invalid effect strip {name}")
            count, scale, ax, ay = size[0] // w, 1, w / 2, h / 2
        else:
            image, count, ax, ay = sprite_strip(movie, part)
            w, h, scale = image.width // count, image.height, 1 / ZOOM
            image, w, h, scale, ax, ay = effect_grid(image, count, scale, ax, ay)
        if not image.getbbox():
            raise ValueError(f"empty effect strip {name}")
        blend = part.get("blend")
        if blend not in ("screen", "multiply"):
            blend = "normal"
        save_effects(image, OUT / f"{name}.png")
        # Emitter reads rot for a random starting angle. Only rdr, absent on
        # these particles, sets angular speed. The source's rr is ignored.
        rows.append((name, w, h, ax, ay, scale, count, image.width // w, str(part.get("maxkol") == "1").lower(), part.get("minliv", 20),
                     *(part.get(k, 0) for k in ("rliv", "grav", "minv", "rv", "dy", "rot", "anim")),
                     int("alph" in part.attrib), part.get("sloy", 3),
                     *(part.get(k, 0) for k in ("rgrav", "rdx", "rdy", "rsc", "rx", "ry")), blend,
                     part.get("brake", 1), part.get("water", 0), str("ctrans" in part.attrib).lower(),
                     part.get("blitd", 1), str("prealph" in part.attrib).lower()))
    table("effects.csv", "id w h ax ay scale count columns cloud minliv rliv grav minv rv dy rot anim alph sloy "
          "rgrav rdx rdy rsc rx ry blend brake water tint frame_step fade_in", rows)


def mount_poses():
    """The exported blit strips omit the independent arm and spell origin."""
    STAGE.mkdir(parents=True, exist_ok=True)
    subprocess.run([
        "java", "-Djava.awt.headless=true", "-Xmx1g", "-jar", ROOT / ".tool/ffdec/ffdec.jar",
        "-selectclass", "fe.serv.BlitAnim", "-export", "script", STAGE, INPUT / "pfeUI.swf",
    ], stdout=subprocess.DEVNULL, check=True)
    script = (STAGE / "scripts/fe/serv/BlitAnim.as").read_text(encoding="utf-8")
    # These arrays use literal objects only, with no AS expressions.
    return {key: json.loads(script.split(f"wPos{var}:Array = ", 1)[1].split(";", 1)[0])
            for key, var in (("raider_m", "Raider1"), ("raider_w", "Raider2"),
                              ("merc", "Griffon1"), ("alicorn", "Alicorn"),
                             ("encl", "Encl1"), ("bossalicorn", "AlicornBoss"), ("ranger", "Ranger1"),
                             ("zebra", "Zebra1"), ("gutsy", "Gutsy"))}


def armor_health(layers):
    # Unit.getXmlParam resets durability on each <comb>. Without an override
    # it uses the unit's current HP, including the selected difficulty.
    combat = next((node for layer in reversed(layers) for node in layer.findall("comb")), None)
    return combat.get("armorhp", 0) if combat is not None else 0


def unit_orders(ai):
    """A stationary patrol and a death throw are independent of the primary weapon."""
    return str("stay" in ai).lower(), ai.get("drop", "")


def main():
    from .export_hud import children, find_child
    from .vector_shapes import Movie as VectorMovie, Pack
    raw = source("pfeUI.swf")
    data, _ = tables(raw)
    ui = Movie("pfeUI", raw)
    vector = VectorMovie(Pack(), raw)
    sources = strips("sprite.swf", 35) | strips("sprite1.swf", 35)
    OUT.mkdir(parents=True, exist_ok=True)
    frames, animations, units = [], [], []
    poses = mount_poses()
    mounts = {}
    for name in SPECIES:
        layers = unit_layers(data, name)
        base = layers[0].get("cont", layers[0].attrib["id"])
        base = PLACEMENTS.get(base, base)
        placement = {"bossultra": "ultra", "bossdron": "megadron"}.get(base, base)
        prototype = data.find(f"obj[@id='{placement}']")
        unit_class = prototype.get("cl") if prototype is not None else None

        def params(tag):
            return {k: v for unit in layers for item in unit.findall(tag) for k, v in item.items()}

        vis, motion, combat = params("vis"), params("move"), params("comb")
        if name in BODY:
            vis["vclass"] = BODY[name]
        traits, ai, resist = params("param"), params("un"), params("vulner")
        if name in COMMANDERS:
            vis["blit"] = "sprEnclboss" + name[-1]
            armor, magic, resistances = ((20, 0, ("bul", "phis", "blade")),
                                         (0, 20, ("laser", "plasma", "spark")),
                                         (10, 10, ("expl", "fire", "cryo")))[COMMANDERS.index(name)]
            combat.update(armor=armor, marmor=magic)
            resist.update(dict.fromkeys(resistances, 0.7))
        flying = unit_class in ("UnitBloat", "UnitBat", "UnitSpriteBot", "UnitVortex", "UnitBossUltra", "UnitNecros", "UnitSpectre", "UnitDron", "UnitBossDron", "UnitBossEncl")
        rig = base if base in {"ant", "roller", "msp", "spritebot", "robot", "protect", "gutsy", "fish", "vortex",
                               "bossraider", "bossultra", "eqd", "sentinel", "zebra", "necros", "dron", "bossdron",
                               "encl", "hellhound", "bossencl", "merc", "alicorn", "ranger", "bossalicorn", "scythe", "bossnecr"} else "normal"
        if name in ("spectre", "transmitter", "thunderhead", "destr1", *THUNDER_CHILDREN):
            rig = name
        if name in ("thunderhead", "dront"):
            flying = True
        slime = unit_class == "UnitSlime"
        ghoul = unit_class == "UnitZombie"
        pony = traits.get("pony") == "1" or rig == "encl"
        walker = ai.get("walker") == "1"
        fixed = motion.get("fixed") == "1"
        clips = {row.attrib["id"]: row for unit in layers for row in unit.findall("blit")}
        corpse = name not in ("spectre", "thunderhead", "destr1", *COMMANDERS) and int(traits.get("trup", "1")) > 0
        if "blit" in vis and corpse and "death" not in clips:
            raise ValueError(f"missing death clip for {name}")
        # Unit.massaMove starts at 1 and reads phis.massa / 50. Keep the
        # original units for collision and convert at spawn for lifting.
        phis = params("phis")
        mass = phis.get("massa", 50)
        # Unit.die keeps the feet fixed and switches to the sitting bounds.
        sit_x = phis.get("sitX", phis["sX"])
        sit_y = phis.get("sitY", float(phis["sY"]) / 2)
        levit = float(motion.get("levit", 1)) > 0
        if rig in ("thunderhead", "destr1", *THUNDER_CHILDREN):
            levit = False
            fixed = rig in ("destr1", "ttur")
            motion["knocked"] = 0
        if rig == "spectre":
            levit = False
            motion["knocked"] = 0
        if rig == "scythe":
            # The blades inherit the summoner's side, have no material
            # collision, and cannot be levitated (UnitScythe constructor).
            levit = False
        if rig == "bossalicorn":
            motion["knocked"] = 0
        # UnitMonstrik opts into jumping across gaps for rats.
        blood = {"0": "metal", "1": "blood", "2": "gblood", "3": "pblood"}[traits.get("blood", "0")]
        if rig == "necros":
            blood = "black"
        elif rig == "bossalicorn":
            blood = "blood"
        # Unit.getXmlParam applies these immunities after merging the layers.
        bleed = 0 if traits.get("blood") == "0" or "mech" in traits or "robot" in traits else resist.get("bleed", 1)
        fragments = {"tarakan": 2, "bloat": 4, "ebloat": 16, "eant": 16, "transm": 4}.get(base, 0)
        # Unit.getXmlParam adds comb.observ for each ancestor and subtype.
        observ = sum(float(c.get("observ", 0)) for unit in layers for c in unit.findall("comb"))
        overlook = int(traits.get("overlook", 1)) > 0
        speed = float(motion.get("speed", 0))
        # UnitRaider derives lazSpeed before reducing a walker's ground pace.
        can_climb = (unit_class in ("UnitRaider", "UnitSlaver", "UnitRanger", "UnitZebra")
                     and "flyer" not in ai and "laz" in clips)
        climb = speed * 1.1 if can_climb else 0
        # UnitRaider and UnitBat derive running from base speed even when
        # the walking animation is slowed down for a walker.
        run = speed * 2 if unit_class in ("UnitRaider", "UnitSlaver", "UnitRanger", "UnitBat", "UnitMerc", "UnitEncl") else motion.get("run", 0)
        if rig == "hellhound":
            climb = float(run) * 0.6
        if rig == "bossraider":
            run = speed * 6
        elif rig in ("vortex", "zebra", "protect", "bossnecr", "dron", "dront"):
            run = speed * 3
        elif rig == "eqd":
            run = speed * 2.5
        elif rig in ("sentinel", "necros", "spectre", "gutsy", "robot", "fish"):
            run = speed * 2
        elif rig in ("roller", "msp", "bossdron"):
            run = speed
        sound = params("snd").get("die", "")
        female = vis.get("sex") == "w"
        if sound == "rm" and female:
            sound = "rw"
        brake = float(motion["accel"]) / 2 if slime else motion.get("brake", 0)
        arm, grip_x, grip_y = "", 0., 0.
        if rig == "merc":
            arm = "visualGrifArm" + name.removeprefix("merc")
        elif "enclweap" in ai:
            arm = "visencl"
        elif name in COMMANDERS:
            arm = "vis" + COMMANDER_GEAR[COMMANDERS.index(name)]
        if arm:
            _, grip = find_child(children(ui, ui.symbols[arm]), "emit")
            grip_x, grip_y = grip.x, -grip.y
        aspect = {"alicorn1": "veil", "alicorn2": "blink", "alicorn3": "psy"}.get(name, "")
        # UnitRaider.control waits before the first attack on a newly seen
        # player. Ranger and Merc shorten this delay in their constructors.
        reaction = {"UnitRaider": 40, "UnitSlaver": 40, "UnitZebra": 10,
                    "UnitEncl": 10, "UnitMerc": 10, "UnitRanger": 10}.get(unit_class, 0)
        # UnitBossNecr sets its own step height. UnitHellhound.control
        # resets the prototype's 20 pixels before attempting to walk.
        step_height = {"bossnecr": 45, "hellhound": 10}.get(rig, motion.get("porog", 10))
        units.append((name, mass, 2.5 if walker else speed, run, motion.get("accel", 0),
                      motion.get("jump", 0), brake, combat.get("damage", 0), combat["hp"],
                      int(ghoul or name in ("rat", "molerat")),
                      blood, sound, fragments,
                      vis.get("noise", 200), next((u.get("fraction") for u in reversed(layers)
                                                    if "fraction" in u.attrib), 1 if rig == "scythe" else 0), combat.get("ear", 1),
                      str(levit).lower(), motion.get("levit_max", 0), motion.get("levitaccel", 1.6),
                      traits.get("acttrap", 2), str(flying).lower(), 1.5 if rig in ("merc", "encl") else combat.get("vision", 1),
                      observ, str(overlook).lower(),
                      ai.get("attr", 400), ai.get("attch", 0.4), combat.get("skin", 0),
                      *(resist.get(key, 1) for key in ("bul", "fire", "laser", "plasma", "cryo")),
                      motion.get("damwall", 0), step_height, int(vis.get("telecolor", "0"), 0),
                      vis.get("replic", ""), str(female).lower(), bleed, str(fixed).lower(), combat.get("tipdam", 2),
                      combat.get("raddamage", 0),
                      *(resist.get(key, 1) for key in ("blade", "phis", "venom", "acid")),
                      str(pony).lower(), combat.get("armor", 0), combat.get("aqual", 0), combat.get("skill", 1),
                      str(unit_class == "UnitBat").lower(),
                      ai.get("dist", {"bossraider": 500, "bossraider1": 2000}.get(name, 1000)),
                      ai.get("stalk", 500), str(combat.get("krep") == "0").lower(), str("sniper" in ai).lower(),
                      str("gren" in ai).lower(),
                      str(slime).lower(), str(ghoul).lower(), rig, combat.get("marmor", 0),
                      *(resist.get(key, 0 if key == "emp" else 1) for key in ("emp", "spark", "expl", "poison", "pink")),
                      str(corpse).lower(), sit_x, sit_y, motion.get("float", 1), ai.get("ss", 0) if ghoul else 0,
                      str(ghoul and "res" in ai).lower(), str("gryz" in ai).lower(),
                      motion.get("knocked", 1), str(int(traits.get("retdam", 0)) > 0).lower(),
                      arm, grip_x, grip_y, ai.get("och", 0), ai.get("grenader", 0), aspect, reaction,
                      str("hbonus" in traits).lower(), climb, armor_health(layers),
                      str("robot" in traits).lower(), str("mech" in traits).lower(), combat.get("levitatk", 1),
                      *unit_orders(ai)))
        if name == "thunderhead":
            ship = bitmap(sources["sprThunderHead"])
            ship.save(OUT / f"{name}.png")
            animations.append((name, "stay", 1, -1))
            frames.append((name, "stay", 1, 0, 0, ship.width, ship.height, ship.width / 2, ship.height / 2, 3))
            continue
        if name in (*THUNDER_CHILDREN, "destr1"):
            animations.append((name, "stay", 1, -1))
            frames.extend((name, *row) for row in thunder_frames(name))
            continue
        if name in NESTED:
            root = ui.symbols[vis["vclass"]]
            if rig == "fish":
                # UnitFish rotates the entire osn selector. Child poses
                # have different offsets relative to this shared origin.
                (_, selector), = vector.layers(root, 1)
                pivot = selector.matrix[4], -selector.matrix[5]
            for (key, repeat), frame, _, matrix, *rect in nested(vector, root, name):
                if rig == "fish":
                    mounts[name, key, frame] = pivot
                elif name in DRONES:
                    mounts[name, key, frame] = matrix[4], -matrix[5]
                if frame == 1:
                    animations.append((name, key, 1, repeat))
                frames.append((name, key, frame, *rect))
            if corpse and any(row[:2] == (name, "die") for row in frames):
                last = next(r for r in reversed(frames) if r[:2] == (name, "die"))
                animations.append((name, "death", 1, -1))
                frames.append((name, "death", 1, *last[3:]))
            continue
        if slime or name in (*BLOAT_KING, "eant", "vortex", "bossultra", "scythe", "transmitter", "spectre"):
            movie = Movie("pfeUI", raw)
            root = movie.symbols[vis["vclass"]]
            clip = root
            if name in (*BLOAT_KING, "vortex", "transmitter"):
                (clip, _), = placements(movie.sprites[root])
            count = timeline_frames(movie, name, root, clip)
            layout = vector_layout(movie, root, count,
                                   tween=vector if slime or name in BLOAT_KING else None)
            action = "fly" if name in BLOAT_KING else "stay"
            frames.extend((name, action, *row) for row in layout)
            animations.append((name, action, 1, -1 if name == "scythe" else 0))
            continue
        if fixed:
            movie = Movie("pfeUI", raw)
            frames.extend((name, "stay", *row) for row in nest_layout(movie, movie.symbols[vis["vclass"]]))
            animations.append((name, "stay", 1, 0))
            continue
        if rig == "sentinel" or flying and "blit" not in vis:
            flight_sheet(Movie("pfeUI", raw), raw, vis["vclass"], name, frames, animations)
            continue
        image = bitmap(sources[vis["blit"]])
        width = int(vis["sprX"])
        height = int(vis.get("sprY", width))
        ax = float(vis.get("sprDX", width / 2))
        ay = float(vis.get("sprDY", height - 10))
        if image.width % width or image.height % height:
            raise ValueError(f"misaligned sprite strip for {name}")
        # UnitRaider uses the sex-specific foreleg animation for both
        # levitated guns and fixed mounts. Their aiming rules differ.
        mount_rig = rig
        if pony and rig == "normal":
            mount_rig = "raider_w" if female else "raider_m"
        for key, clip in clips.items():
            if pony and key == "walk" and not walker:
                continue
            first, count = int(clip.get("ff", 0)), int(clip.get("len", 1))
            y = int(clip.get("y", 0)) * height
            # BlitAnim.retf is an absolute bitmap column. The runtime uses
            # a zero-based offset into this clip, whose first column is ff.
            repeat = int(clip.get("rf", 0)) - first if "rep" in clip.attrib else -1
            if "rep" in clip.attrib and not 0 <= repeat < count:
                raise ValueError(f"invalid repeat column for {name}/{key}")
            # Hellhound walk and crawl loop to column one after the last
            # painted column. The loop endpoint lies outside the bitmap.
            if rig == "hellhound" and repeat == 1:
                count = min(count, image.width // width - first)
            animations.append((name, key, clip.get("df", 1), repeat))
            for i in range(count):
                x = (first + i) * width
                if arm in ENCLAVE_ARMS and key not in ("die", "death", "fall"):
                    mounts[name, key, i + 1] = (0, float(phis["sY"]) * (0.58 if name in COMMANDERS else 0.5))
                elif mount_rig in poses and key not in ("die", "death", "fall"):
                    pose = poses[mount_rig][y // height][first + i]
                    mounts[name, key, i + 1] = (pose["x"] - ax, ay - pose["y"])
                cell = x, y, x + width, y + height
                bounds = image.crop(cell).getchannel("A").getbbox()
                # A non-looping attack may end in an unpainted atlas slot.
                # Hold the last visible pose for the remaining action time.
                if key == "attack" and not bounds and i > 0 and i == count - 1 and cell[2] <= image.width:
                    break
                if cell[2] > image.width or cell[3] > image.height or not bounds:
                    raise ValueError(f"empty or missing frame {name}/{key}/{i + 1}")
                # Match Sats.drawUnit's clickable bounds to the visible frame.
                # Shifting the anchor by the same amount also preserves flips.
                left, top, right, bottom = bounds
                frames.append((name, key, i + 1, x + left, y + top, right - left,
                               bottom - top, ax - left, ay - top, 1))
        image.save(OUT / f"{name}.png")
    table("frames.csv", "id clip frame x y w h anchor_x anchor_y scale mount_x mount_y",
          ((*row, *mounts.get(row[:3], ("", ""))) for row in frames))
    table("motion.csv", "id clip rate repeat", animations)
    table("units.csv", "id mass walk run acceleration jump brake damage max_hp agile blood sound fragments "
          "noise faction hearing levit levit_max levit_accel acttrap flying vision observ overlook rush_range rush_chance "
          "skin bul fire laser plasma cryo damwall step_height telecolor speech female bleed fixed contact contact_radiation blade phis venom acid "
          "pony armor armor_chance skill roost engagement stalk floating_weapon sniper ignores_grenades slime ghoul rig magic_armor emp spark explosive poison pink "
          "corpse sit_x sit_y water_gravity ghoul_power resurrects clings knocked retaliates arm grip_x grip_y burst grenades aspect reaction heal_bonus climb armor_hp robot mechanism levit_attack "
          "no_stroll death_throw", units)
    pets(data)
    effects(data, raw)
    preserve_jpeg_strips()
    print(len(units), "creature sheets,", len(animations), "motions,", len(frames), "samples")


if __name__ == "__main__":
    main()
