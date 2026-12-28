"""Resolve the UI movie's title stage without running any ActionScript.

MainMenu.setMenuSize uses the 1280 x 800 stage as its reference. Export
anchors in this space, leaving screen-dependent offsets to the client.
"""
import csv
import shutil
import struct
import subprocess
from dataclasses import replace
from math import ceil, hypot

from PIL import Image, ImageChops, ImageFilter

from .audit_inventory import rect_size, tags, unpack_swf
from .export_details import tag
from .export_hud import children, find_child
from .export_pip import extract, field, text_fields
from .export_room import ROOT, Movie, Matrix, source, u16
from .vector_shapes import Stream


OUT = ROOT / ".build/reference/art/title"
WORK = ROOT / ".build/reference/work/title-art"
STAGE = (1280, 800)


def at(base, local):
    if local.skew_x or local.skew_y:
        raise ValueError("unexpected rotation of an interactive menu control")
    x, y = base.apply(local.x, local.y)
    return Matrix(base.sx * local.sx, base.sy * local.sy, x=x, y=y)


def placed(movie, parent, name):
    number, base = parent
    child, local = find_child(children(movie, number), name)
    return child, at(base, local)


def region(matrix, bounds):
    left, right, top, bottom = bounds
    a, b = matrix.apply(left, top), matrix.apply(right, bottom)
    return min(a[0], b[0]), min(a[1], b[1]), abs(b[0] - a[0]), abs(b[1] - a[1])


def edit_text(data):
    # DefineEditText's optional MaxLength sits immediately before its layout.
    pos = rect_size(data[0])
    if data[pos] & 2:
        data = bytes((*data[:pos], data[pos] & ~2)) + data[pos + 1:pos + 10] + data[pos + 12:]
    return field(data, 0, 0)


def arrow(movie, raw):
    button = find_child(children(movie, movie.symbols["dialVid"]), "b2Eye")[0]
    body, = (body for tag, body in tags(raw) if tag == 34 and u16(body) == button)
    record = Stream(body, 5)  # DefineButton2
    while flags := record.byte():
        child = record.word()
        record.word()
        record.matrix()
        record.cx()
        if flags & 1 and child in movie.shapes:
            return child
    raise ValueError("missing dialVid arrow")


class Stage:
    def __init__(self, movie, raw):
        self.movie = movie
        self.texts = text_fields(raw)
        self.arrow = arrow(movie, raw)
        self.main = movie.symbols["visMainMenu"], Matrix()
        self.layout, self.fields, self.vectors, self.portraits = {}, {}, {}, {}
        self.shapes, self.sprites = {}, {}
        self.rings = {}
        self.front()
        story = self.child((movie.symbols["visualWait"], Matrix()), "story")
        self.bitmap("prologue", self.child(story, None))
        self.label("prologue_text", story, "txt")
        mouse, transform = self.child(story, "lmb")
        from .vector_shapes import Movie as VectorMovie
        frames = VectorMovie(None, raw)
        for frame, key in ((1, "prologue_down"), (16, "prologue_up")):
            shape = dict(frames.layers(mouse, frame))[1].number
            self.bitmap(key, (shape, transform))
        for dialog in ("dialNew", "dialLoad", "dialAbout", "dialVid"):
            self.dialog(dialog)

    def child(self, parent, name):
        return placed(self.movie, parent, name)

    def label(self, key, parent, name):
        number, m = self.child(parent, name)
        x, y, w, h, size, color, align = edit_text(self.texts[number])
        left, top = m.apply(x, y)
        if key == "dialLoad_info":
            # PipPageOpt.showSaveInfo positions the text field below the hooves.
            top += self.child(parent, "pers")[1].y + 25 - m.y
        self.fields[key] = (left, top, w * m.sx, h * m.sy, size * m.sy,
                            int(color, 16), align)

    def vector(self, key, item, frame=1):
        number, m = item
        bounds = self.bounds(number)
        self.layout[key] = region(m, bounds)
        self.vectors[key] = number, frame, bounds, m.sx < 0

    def bounds(self, number):
        return (self.movie.shapes[number] if number in self.movie.shapes
                else self.movie.bounds(number))

    def bitmap(self, key, item):
        number, m = item
        while number in self.movie.sprites:
            number, m = self.child((number, m), None)
        self.shapes[key] = number
        self.layout[key] = region(m, self.bounds(number))

    def front(self):
        w, h = STAGE
        sky, city, logo = [(number, m) for name, number, m in children(self.movie, self.main[0])
                           if name is None]
        for key, item in (("sky", sky), ("city", city), ("logo", logo)):
            self.bitmap(key, item)
        self.landscape()
        for key in ("butContGame", "butLoadGame", "butNewGame", "butOpt", "butAbout"):
            button = self.child(self.main, key)
            self.label(key, button, "glow")
            hit, m = self.child(button, None)
            self.layout[key + "_hit"] = region(m, self.bounds(hit))
            shape, m = self.child(button, "fon")
            self.vector(key, (shape, m))
            self.vector(key + "_active", (shape, replace(m, sx=button[1].sx)))
        # One reusable control anchored at the bottom right.
        button = self.movie.symbols["butLang"], Matrix(x=w - 30, y=h - 50)
        self.label("lang", button, "lang")
        number, m = next((n, at(button[1], t)) for k, n, t in children(self.movie, button[0])
                         if k is None and n in self.movie.sprites)
        self.vector("lang", (number, m))
        self.label("loading", self.main, "loading")
        self.label("version", self.main, "version")
        x, _, *style = self.fields["version"]
        self.fields["version"] = x, h - 58, *style
        self.label("adv", self.main, "adv")
        x, _, width, height, *style = self.fields["adv"]
        self.fields["adv"] = x, h - height - 40, width, height, *style
        link, m = self.child(self.main, "link")
        links = link, replace(m, y=h - 125)
        self.bitmap("link", self.child(links, None))
        for key in ("l1", "l2"):
            self.label("link_" + key, links, key)
        info = self.child(self.main, "info")
        self.label("info", info, "txt")
        x, y, width, _, *style = self.fields["info"]
        self.fields["info"] = x, y, width, links[1].y - info[1].y - 20, *style

    def landscape(self):
        pony = self.child(self.main, "pipka")
        eye, m = self.child(pony, "eye")
        for frame in range(1, u16(self.movie.sprites[eye][2:]) + 1):
            key = f"eye{frame}"
            self.sprites[key] = eye, frame
            self.layout[key] = region(m, self.bounds(eye))
        for key in ("displ1", "displ2"):
            self.bitmap(key, self.child(pony, key))
        overlays = [(number, at(pony[1], local))
                    for name, number, local in children(self.movie, pony[0]) if name is None]
        for key, layer in zip(("mane", "ear"), overlays, strict=True):
            self.bitmap(key, layer)
        for key in ("horn", "pistol"):
            item = self.child(pony, key)
            self.sprites[key] = item[0], 1
            for name in (["magic"] if key == "horn" else ["magic", "magic2"]):
                effect, m = self.child(item, name)
                ring = key + "_ring" + name[5:]
                self.layout[ring] = region(m, self.bounds(effect))
                self.layout[key] = region(m, self.bounds(effect))
                self.rings[ring] = find_child(children(self.movie, effect), None)[0], effect
        storm = self.child(self.main, "groza")
        self.glow = self.child(self.child(storm, None), None)[0]
        self.clouds = self.child(self.child(storm, "tuchi"), None)[0]
        self.bolt = self.child(self.child(storm, "moln"), "moln")[0]
        for frame in range(1, u16(self.movie.sprites[self.bolt][2:]) + 1):
            self.layout[f"storm{frame}"] = region(self.child((storm[0], Matrix()), None)[1],
                                                  self.bounds(self.glow))

    def dialog(self, name):
        width, height = STAGE
        number = (self.movie.symbols[name] if name == "dialVid"
                  else self.child(self.main, name)[0])
        origin = (self.child(self.main, name)[1] if name == "dialAbout"
                  else Matrix(x=width / 2, y=max(280, height - 400)))
        entries = children(self.movie, number)
        panel, pos = entries[0][1:]
        self.bitmap(name, (panel, at(origin, pos)))
        self.shapes["panel"] = self.shapes.pop(name)
        for index, (label, num, local) in enumerate(entries[1:]):
            m = at(origin, local)
            obj = num, m
            if label is None:
                key = "dialNew_inputName" if name == "dialNew" else f"dialVid_frame{index}"
                self.vector(key, obj)
                continue
            key = name + "_" + label
            if num in self.texts:
                self.label(key, (number, origin), label)
            elif label == "pers":
                self.portraits[name] = number, m
            elif label.startswith("slot"):
                self.vector(key, self.child(obj, "back"))
                for column in ("nazv", "ggName", "land", "date"):
                    self.label(key + "_" + column, obj, column)
            elif label.startswith("dif") or label == "butVid":
                self.label(key, obj, "mode")
                self.vector(key, self.child(obj, "fon"))
                self.vector(key + "_active", self.child(obj, "fon"), 2)
            elif label.startswith("but"):
                self.label(key, obj, "text")
                self.vector(key, self.child(obj, None))
            elif label.startswith("check"):
                # CheckBox widths include an empty label. The icon is drawn
                # unscaled at the left, centered in the 22 px component.
                for suffix, skin in (("", "upIcon"), ("_active", "selectedUpIcon")):
                    icon = self.movie.symbols["CheckBox_" + skin]
                    self.vector(key + suffix, (icon, Matrix(x=m.x, y=m.y + 4)))
            elif label.startswith(("color", "sl", "scroll")):
                shape, matrix = self.child(obj, None)
                self.layout[key] = region(matrix, self.bounds(shape))
            elif label.startswith(("b1", "b2")):
                # The button's up state uses an invisible rectangle plus
                # a single triangle. The left arrow mirrors that triangle.
                self.vector(key, (self.arrow, m))
            else:
                raise ValueError(f"unknown title control {key}")

    def save(self):
        OUT.mkdir(parents=True, exist_ok=True)
        for filename, columns, values in (("layout", "name x y width height", self.layout),
                                          ("fields", "id x y width height size color align", self.fields)):
            with (OUT / f"{filename}.csv").open("w", encoding="utf8", newline="") as fp:
                rows = csv.writer(fp)
                rows.writerow(columns.split())
                for key, dims in values.items():
                    rows.writerow((key, *(round(x, 4) if isinstance(x, float) else x for x in dims)))


def vectors(art, raw):
    """UI controls stay paths. The artwork loader scales them at the actual UI density."""
    stage = Stage(art.ui, raw)
    for key, (page, placement) in stage.portraits.items():
        art.portrait(key, page, placement)
    for key, (symbol, frame, bounds, flip) in stage.vectors.items():
        left, right, top, bottom = bounds
        w, h = (ceil(n) for n in stage.layout[key][2:])
        sx, sy = w / (right - left), h / (bottom - top)
        transform = (-sx if flip else sx, 0., 0., sy, sx * (right if flip else -left), -sy * top)
        path = "title/" + key
        art.movie.add(path, symbol, frame, transform)
        art.pack.sizes[path] = w, h
        art.report["vector"] += 1


def clips(stage, raw):
    """Isolate the original placements and their filters from the rotating screen layers."""
    movie = stage.movie
    selected = {n for n, _ in stage.sprites.values()} | {stage.bolt}
    for name in ("horn", "pistol"):
        number = stage.sprites[name][0]
        body = movie.sprites[number]
        layers = [tag(k, b) for k, b in tags(body, 4) if not (k == 70 and b"magic" in b)]
        movie.sprites[number] = body[:4] + b"".join(layers) + tag(0)
    # FFDec needs the original JPEG tables and nested definitions, but no
    # ABC or stage instances. Remove all executable tags before export.
    raw = unpack_swf(raw)
    graphics = [tag(k, movie.sprites[u16(b)] if k == 39 else b)
                for k, b in tags(raw) if k in (2, 6, 8, 20, 21, 22, 32, 35, 36, 39, 83)]
    data = b"".join((raw[8:8 + rect_size(raw[8]) + 2], b"\x01\x00", *graphics, tag(1), tag(0)))
    clip = WORK / "layers.swf"
    clip.write_bytes(b"FWS\x0a" + struct.pack("<I", len(data) + 8) + data)
    folder = WORK / "frames"
    with (WORK / "clips.log").open("wb") as log:
        subprocess.run([
            "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar", ROOT / ".tool/ffdec/ffdec.jar",
            "-selectid", ",".join(map(str, sorted(selected))), "-format", "sprite:png",
            "-export", "sprite", folder, clip,
        ], stdout=log, stderr=log, check=True)

    def path(number, frame):
        return folder / f"DefineSprite_{number}" / f"{frame}.png"

    for key, (number, frame) in stage.sprites.items():
        target = OUT / f"{key}.png"
        if key.startswith("eye"):
            shutil.copyfile(path(number, frame), target)
            continue
        # The exporter centers its extra filter padding about the clip.
        # Restore the pivot relative to the ring, independent of that padding.
        width, height = map(round, stage.layout[key][2:])
        left, right, top, bottom = stage.bounds(number)
        with Image.open(path(number, frame)) as picture:
            x = round((width - picture.width + right + left) / 2)
            y = round((height - picture.height + bottom + top) / 2)
            layer = Image.new("RGBA", (width, height))
            layer.paste(picture, (x, y))
            layer.save(target)
    return [path(stage.bolt, frame + 1) for frame in range(u16(movie.sprites[stage.bolt][2:]))]


def screen_mask(image):
    """Encode Screen over black as a transparent glow for ordinary UI blending."""
    red, green, blue = image.split()
    alpha = ImageChops.lighter(ImageChops.lighter(red, green), blue)
    return Image.merge("RGBa", (red, green, blue, alpha)).convert("RGBA")


def ring_frames(base, modulation, matrix):
    # krug multiplies the screen layer. Rotating the whole clip would turn
    # its silhouette, which Displ keeps still as the highlights move.
    scale = hypot(matrix.sx, matrix.skew_y)
    width = round(scale * modulation.width)
    texture = modulation.resize((width, width), Image.Resampling.BILINEAR)
    for i in range(12):
        degrees = i * 30 + (90 if matrix.skew_y else 0)
        rotated = texture.rotate(-degrees, resample=Image.Resampling.BILINEAR, expand=True)
        factor = Image.new("RGB", base.size, "white")
        origin = (base.width - rotated.width) // 2, (base.height - rotated.height) // 2
        factor.paste(rotated, origin, rotated.getchannel("A"))
        yield screen_mask(ImageChops.multiply(base, factor))


def storm(stage, bolts, shapes):
    # Four native bolts and four offsets of the source cloud sheet. The
    # title clock varies event position, duration, flash strength and size.
    with Image.open(shapes / f"{stage.clouds}.png") as clouds, \
            Image.open(shapes / f"{stage.glow}.png") as mask:
        w, h = mask.size
        moln = stage.child(stage.main, "groza")[0]
        _, bolt = stage.child((moln, Matrix()), "moln")
        for i, path in enumerate(bolts):
            x = round(i * (clouds.width - w) / (len(bolts) - 1))
            y = round(((i + 1) % len(bolts)) * (clouds.height - h) / (len(bolts) - 1))
            cut = clouds.crop((x, y, x + w, y + h))
            flash = ImageChops.screen(mask.convert("RGB"), cut.convert("RGB"))
            flash.putalpha(mask.getchannel("A"))
            with Image.open(path) as source:
                width, height = source.size
                streak = source.resize((width, round(height * bolt.sy)), Image.Resampling.LANCZOS)
                glow = Image.new("RGBA", streak.size, "#ff6600")
                glow.putalpha(streak.getchannel("A").filter(ImageFilter.GaussianBlur((6, 2))))
                origin = round((w - width) / 2 + bolt.x), round(h - streak.height / 2 + bolt.y)
                flash.alpha_composite(glow, origin)
                flash.alpha_composite(streak, origin)
            flash.save(OUT / f"storm{i + 1}.png")


def export():
    raw = source("pfeUI.swf")
    movie = Movie("pfeUI", raw)
    stage = Stage(movie, raw)
    stage.save()
    shapes = WORK / "shapes"
    ring, _ = find_child(children(movie, next(iter(stage.rings.values()))[1]), "krug")
    modulation = find_child(children(movie, ring), None)[0]
    extract(set(stage.shapes.values()) | {stage.glow, stage.clouds, modulation} |
            {n for n, _ in stage.rings.values()}, shapes, 1)
    for key, shape in stage.shapes.items():
        shutil.copyfile(shapes / f"{shape}.png", OUT / f"{key}.png")
    bolts = clips(stage, raw)
    storm(stage, bolts, shapes)
    with Image.open(shapes / f"{modulation}.png") as texture:
        for key, (number, effect) in stage.rings.items():
            _, transform = find_child(children(movie, effect), "krug")
            with Image.open(shapes / f"{number}.png") as base:
                for i, layer in enumerate(ring_frames(base.convert("RGB"), texture, transform)):
                    layer.save(OUT / f"{key}{i + 1}.png")
    print(f"title: {len(stage.layout)} placements, {len(stage.fields)} labels, "
          f"{len(stage.vectors)} vector controls")


if __name__ == "__main__":
    export()
