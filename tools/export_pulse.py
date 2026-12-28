"""Export the 1.04 single-pulse visual effects. Run python -B -m tools.export_pulse."""
import csv
import struct

from PIL import Image

from .audit_inventory import tags, weapon_model
from .audit_reference import ROOT, tables
from .export_creature import bitmap, save_effects, strips
from .export_details import (HEIGHT, LEFT, TOP, WIDTH, ZOOM, crop, export_frames,
                             graphics, place, tag)
from .export_held import models
from .export_hud import instance_name
from .export_room import Movie, lossless, placements, source, transform, u16
from .stage_pip import direct_weapons, variants


WORK = ROOT / ".build/reference/work/pulse"
TABLES = ROOT / ".build/reference/pulse"
OUT = ROOT / ".build/reference/art"
BITMAPS = ("iskr_bul", "kap", "iskr", "expl", "react")
MOVIES = ("steam", "gilza", "flare", "laser2")


def table(name, columns, rows):
    TABLES.mkdir(parents=True, exist_ok=True)
    with (TABLES / name).open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(columns.split())
        writer.writerows(rows)


def flash(sprite):
    """Keep the layers animated by shoot, not the stationary held artwork.

    Some timelines move a glow placed on frame one or during preparation.
    Others add several temporary layers and replace one midway through.
    A movement of an ordinary base layer is not itself a flash.
    """
    timeline = []
    emitter = None
    started = False
    active, glows = set(), {}
    count = 0
    for code, data in tags(sprite, 4):
        if code == 43:
            if started:
                break
            started = data.rstrip(b"\0") == b"shoot"
        elif code in (26, 70):
            at = 2 if code == 70 else 1
            layer = u16(data[at:])
            if instance_name(code, data) == "emit":
                matrix = transform(data[at + 4:])
                emitter = (matrix.x, matrix.y)
                continue
            if not started:
                if code == 70 and data[0] & 2 and data[1] & 2 and data[-1] == 4:
                    glows[layer] = tag(code, data)
                continue
            if layer not in active:
                if data[0] & 1:
                    if layer not in glows:
                        continue
                    timeline.append(glows[layer])
                active.add(layer)
            timeline.append(tag(code, data))
        elif code == 28:
            layer = u16(data)
            glows.pop(layer, None)
            if layer in active:
                active.remove(layer)
                timeline.append(tag(code, data))
        elif code == 1 and started:
            if not active:
                break
            timeline.append(tag(1))
            count += 1
    if not started:
        raise ValueError("missing shoot timeline")
    return emitter, count, b"".join(timeline)


def particles(image, node):
    w, h = int(node.get("blitx")), int(node.get("blity"))
    if image.width % w or image.height != h:
        raise ValueError("uneven particle strip")
    for x in range(0, image.width, w):
        frame = image.crop((x, 0, x + w, h))
        # Part.initBlit anchors the untrimmed frame at its center.
        bounds = frame.getbbox()
        if not bounds:
            raise ValueError(f"empty frame in {node.get('blit')}")
        yield frame.crop(bounds), w / 2 - bounds[0], h / 2 - bounds[1]


def pack_cells(cells, width=1024):
    # Fit two full-size flare frames per row, growing for longer timelines.
    x = y = step = 0
    rows = [None] * len(cells)
    packed = []
    seen = {}
    # Pack tallest strips first. Different origins may still share an
    # identical cropped flash, so keep registration separate from the rect.
    for i, cell in sorted(enumerate(cells), key=lambda item: -item[1][2].height):
        key, index, image, ax, ay, scale, glow = cell
        if image.width + 2 > width or not image.getbbox():
            raise ValueError(f"invalid {key} frame {index}")
        signature = image.size, image.tobytes(), glow
        if signature not in seen:
            if x + image.width + 2 > width:
                x, y, step = 0, y + step, 0
            seen[signature] = x+1, y+1
            packed.append((image, x+1, y+1))
            x += image.width + 2
            step = max(step, image.height + 2)
        rows[i] = (key, index, *seen[signature], *image.size, round(ax, 6), round(ay, 6), scale, int(glow))
    if y + step > 4096:
        if width >= 4096:
            raise ValueError("pulse atlas exceeds 4096 by 4096")
        return pack_cells(cells, width * 2)
    result = Image.new("RGBA", (width, y + step))
    for image, x, y in packed:
        result.paste(image, (x, y))
    return result, rows, len(seen)


def atlas(cells):
    result, rows, count = pack_cells(cells)
    save_effects(result, OUT / "pulse.png")
    table("frames.csv", "key frame x y width height ax ay scale screen", rows)
    print(f"{len(rows)} samples, {count} unique images in {result.width}x{result.height}")


def emitters(data, impacts):
    # Creature weapons can use the same emitters without a held weapon profile.
    # Retain the particle's own lifetime and motion, independent of frame count.
    effects = []
    fields = "minliv rliv minv rv dy rx ry rdx rdy grav rsc rot alph"
    for name in dict.fromkeys((*BITMAPS, *MOVIES, "quake", *filter(None, impacts))):
        part = data.find(f"part[@id='{name}']")
        random_frame = "blit" in part.attrib and not int(part.get("anim", 0))
        effects.append((name, int(random_frame), str("ctrans" in part.attrib).lower(),
                        str(part.get("maxkol") == "1").lower(), *(part.get(key, 0) for key in fields.split())))
    table("effects.csv", "id random_frame tint cloud " + fields, effects)


def main():
    raw = source("pfeUI.swf")
    movie = Movie("pfeUI", raw)
    data, _ = tables(raw)
    WORK.mkdir(parents=True, exist_ok=True)
    OUT.mkdir(parents=True, exist_ok=True)
    definitions, freeze, _, number = graphics(raw, movie)
    timeline, markers, cells, metadata = [], [], [], []
    origin = LEFT + WIDTH // 2, TOP + HEIGHT // 2
    loaded, rendered = set(), {}

    def import_child(child):
        if child in loaded:
            return
        loaded.add(child)
        if child not in movie.sprites:
            freeze(child)
            return
        # Consecutive flashes can use different nested vector shapes.
        clip = movie.sprites[child]
        for sub, _ in placements(clip):
            import_child(sub)
        if any(code not in (1, 26, 28, 70) for code, _ in tags(clip, 4)):
            raise ValueError(f"unexpected effect tag on {child}")
        definitions.append(tag(39, clip + tag(0)))

    def render(key, sequence, count, glow):
        nonlocal number
        if count <= 0 or not sequence:
            raise ValueError(f"invalid frame count for {key}")
        clip = struct.pack("<HH", number, count) + sequence + tag(0)
        for child, _ in placements(clip):
            import_child(child)
        definitions.append(tag(39, clip))
        if timeline:
            timeline.append(tag(28, struct.pack("<H", 1)))
        # Keep large translucent particles at 1.5x while the thin flight
        # and impact shapes get the full 3x raster resolution.
        # The 25-frame eclipse fills several hundred source pixels. Keep
        # the vector registration while reserving a smaller fallback cell.
        zoom = {"steam": 0.5, "quake": 0.5, "flare": 0.5, "visbulrail": 0.5,
                "eclipse": 0.2}.get(key, 1.)
        timeline.extend((place(number, *origin, zoom, b"\0"), tag(1) * count))
        metadata.extend((key, i + 1, glow, zoom) for i in range(count))
        number += 1

    def clip(key, symbol, count, glow):
        sprite = movie.sprites[movie.symbols[symbol]]
        # Some particle definitions omit @blend, while their main layer
        # explicitly requests screen in PlaceObject3. The optional bitmap
        # cache byte follows the blend-mode field.
        # A mixed composition needs alpha on the flattened clip. Applying
        # screen (4) to its hard-light (14) layers erases dark silhouettes.
        modes = {body[-2 if body[1] & 4 else -1]
                 for code, body in tags(sprite, 4) if code == 70 and body[1] & 2}
        glow = glow or modes == {4}
        signature = symbol, count, glow
        if key in rendered:
            if rendered[key] != signature:
                raise ValueError(f"incompatible effect reused as {key}")
            return
        frames = []
        depths = set()
        length = last_visible = 0
        for code, body in tags(sprite, 4):
            if code not in (1, 26, 28, 70):
                raise ValueError(f"unexpected display-list tag {code} on {symbol}")
            frames.append(tag(code, body))
            if code in (26, 70):
                depths.add(u16(body[2 if code == 70 else 1:]))
            elif code == 28:
                depths.discard(u16(body))
            elif code == 1:
                length += 1
                if depths:
                    last_visible = length
                    end = len(frames)
                if length == count:
                    break
        if count != length or not last_visible:
            raise ValueError(f"missing frames on {symbol}")
        # Some animated streams end with an empty RemoveObject2 frame.
        render(key, b"".join(frames[:end]), last_visible, glow)
        rendered[key] = signature

    # Resolve variants and shared appearances through the held-art pipeline.
    # A quest item may deliberately point to an existing standard symbol.
    profiles = {}
    for node in direct_weapons(data):
        name = node.attrib["id"]
        # A missing model borrows an existing clip. Only its owner can
        # define the shared symbol's visual profile.
        magic = node.get("tip") == "5"
        appearances = ({node.find("vis").get("vweap", "vis" + name)}
                       if magic else models(data, movie, {name}, include_fallback=False))
        if not appearances:
            continue
        for tier, _ in enumerate(node.findall("char")):
            symbol, fallback = ((next(iter(appearances)), False) if magic
                                else weapon_model(node, tier, movie.symbols))
            if fallback or symbol not in appearances:
                continue
            vis = variants(node, "vis", tier)
            visual = "visbul" + vis.get("vbul") if vis.get("vbul") else "visualBullet"
            key = vis.get("visexpl", vis.get("flare", vis.get("vbul", "")))
            part = data.find(f"part[@id='{key}']") if key else None
            impact = part.get("id") if part is not None else ""
            sprite = movie.sprites[movie.symbols[visual]]
            # Bullet.step stretches only the named laser child from the initial
            # emit point. The other profiles draw independent segments.
            beam = int(vis.get("spring", 1)) >= 2 and any(
                code in (26, 70) and instance_name(code, body) == "laser"
                for code, body in tags(sprite, 4))
            animated = "bulanim" in vis or vis.get("spring") == "3"
            state = visual, impact, int("shell" in vis), int(beam)
            profile = symbol
            if symbol in profiles:
                if profiles[symbol] == state:
                    continue
                # A variant can change the flight while reusing the held art.
                profile = f"{symbol}#{tier}"
            marker, count, sequence = flash(movie.sprites[movie.symbols[symbol]])
            if magic:
                # The origin of WMagic is the horn, not a child placement.
                marker = (0., 0.)
            elif marker is None:
                raise ValueError(f"missing emission marker on {symbol}")
            if count and symbol not in profiles:
                render(symbol + "/flash", sequence, count, True)
            profiles[profile] = state
            markers.append((profile, *marker, *state, int(count > 0)))
            # visualBullet's last frame is empty. Only frames 2 and 3 are visible
            # after gotoAndPlay(2). Weapon.bulAnim plays the full flight clip.
            length = u16(sprite[2:]) if animated else 1
            clip(visual, visual, 3 if visual == "visualBullet" else length, True)
            if impact and part.get("vis"):
                # A static particle selects one of the authored variations.
                # Its lifetime can exceed the length of the source timeline.
                symbol = part.get("vis")
                count = min(int(part.get("minliv")), u16(movie.sprites[movie.symbols[symbol]][2:]))
                clip(impact, symbol, count, part.get("blend") == "screen")
    # Bullet substitutes the trail and contact frames only. The original
    # weapon keeps its own flash, casing and muzzle marker.
    clip("visualRainbow", "visualRainbow", 3, True)
    markers.append(("visualRainbow", 0., 0., "visualRainbow", "", 0, 0, 0))
    table("emit.csv", "symbol x y visual impact shell beam flash", markers)
    print(f"{len(profiles)} unique appearances, {len(rendered)} shared visual sequences")
    for name in MOVIES:
        part = data.find(f"part[@id='{name}']")
        count = int(part.get("minliv")) if part.get("anim") else 1
        clip(name, part.get("vis"), count, part.get("blend") == "screen")
    # visualQuake itself uses screen blending and removes its only layer
    # before the emitter expires. Skip the empty tail of the timeline.
    quake = data.find("part[@id='quake']").get("vis")
    frames = 0
    for code, _ in tags(movie.sprites[movie.symbols[quake]], 4):
        if code == 28:
            break
        frames += code == 1
    clip("quake", quake, frames, True)
    export_frames(WORK, definitions, timeline, len(metadata))
    for i, (key, frame, glow, zoom) in enumerate(metadata, 1):
        image, x, y = crop(WORK, i, key)
        cells.append((key, frame, image, (origin[0]-x)*ZOOM, (origin[1]-y)*ZOOM, 1 / (ZOOM*zoom), glow))
    sheets = strips("sprite1.swf", 36)
    jpeg = strips("sprite1.swf", 35)
    for name in BITMAPS:
        part = data.find(f"part[@id='{name}']")
        key = part.get("blit")
        strip = bitmap(jpeg[key]) if key in jpeg else lossless(sheets[key])
        for i, (image, ax, ay) in enumerate(particles(strip, part), 1):
            cells.append((name, i, image, ax, ay, 1, part.get("blend") == "screen"))
    emitters(data, (marker[4] for marker in markers))
    atlas(cells)


if __name__ == "__main__":
    main()
