"""Extract the supplied Pip-Buck artwork and text metrics.

Run python -B -m tools.export_pip after importing the original archives.
Coordinates are original stage units, not PNG pixels. At 1280x720 the
Pip-Buck is anchored at (0, 0) with a uniform scale of 0.9.
"""
import argparse
import csv
import struct
import subprocess
from dataclasses import replace

from PIL import Image

from .audit_inventory import labels, rect_size, tags
from .export_details import bits, tag
from .export_hud import children, find_child, shape_layer
from .export_room import INPUT, ROOT, Matrix, Movie, placements, rect, source, u16
from .vector_shapes import Stream


OUT = ROOT / ".build/reference/art/pip"
STAGE = ROOT / ".build/reference/work/pip-art/shape"
ZOOM = 2
# Both panels use the same authored shield. Bake its subpixel strokes at
# native scale so a fractional UI position can't sample past the centerline.
SHIELDS = ("icon_armor1", "stat_8")


def raster_icon(key):
    return key in SHIELDS or key.startswith("numb")


def text_fields(raw):
    """Read DefineEditText geometry and style, never the authored sample text."""
    return {u16(body): body[2:] for tag, body in tags(raw) if tag == 37}


def field(body, x, y):
    left, right, top, bottom = rect(body)
    at = rect_size(body[0])
    flags = int.from_bytes(body[at:at + 2], "big")
    if flags & 0x07A0 != 0x0520:  # Font ID, color and layout, no class or max length.
        raise ValueError(f"unexpected Pip-Buck edit text flags {flags:#x}")
    size = u16(body[at + 4:]) / 20
    color = body[at + 6:at + 9].hex().upper()
    align = ("left", "right", "center", "justify")[body[at + 10]]
    return (x + left, y + top, right - left, bottom - top, size, color, align)


def depth_frames(sprite, depth=None):
    """Keep the last placement over keyframes with no replacement.

    These timelines put a single background or icon at the lowest depth. Higher
    depths contain labels that the player must be able to localize at run time.
    """
    if depth is None:
        depth = min(u16(body[1 if tag == 26 else 2:])
                    for tag, body in tags(sprite, 4) if tag in (26, 70))
    entries = iter(placements(sprite))
    layer = None
    for tag, body in tags(sprite, 4):
        if tag in (26, 70):
            entry = next(entries) if body[0] & 2 else None
            if u16(body[1 if tag == 26 else 2:]) == depth:
                if entry is None or body[0] & 8:
                    raise ValueError("unexpected Pip-Buck transform-only or tinted keyframe")
                layer = entry
        elif tag == 28 and u16(body) == depth:
            layer = None
        elif tag == 1:
            yield layer


def describe(movie, texts):
    """Resolve source placements plus the dynamic offsets of PipPage and PipBuck."""
    layers, fields = {}, {}
    buck = children(movie, movie.symbols["visPipBuck"])
    inv = children(movie, movie.symbols["visPipInv"])
    item = children(movie, movie.symbols["visPipInvItem"])
    vault = children(movie, movie.symbols["visPipVaultItem"])
    slot = children(movie, movie.symbols["visPipOptItem"])
    stat = children(movie, movie.symbols["visPipRItem"])
    # PipPage.as:84-85,107-108 and PipBuck.as:137-138.
    page = Matrix(x=165, y=72)
    row = Matrix(x=page.x + 30, y=page.y + 100)
    _, panel = find_child(buck, "pr")
    right = Matrix(x=panel.x + 5, y=panel.y + 40)

    def place(parent, name, base=Matrix()):
        num, mat = find_child(parent, name)
        return num, replace(mat, x=base.x + mat.x, y=base.y + mat.y)

    def add_field(key, parent, name, base=Matrix()):
        num, at = place((entry for entry in parent if entry[1] in texts), name, base)
        fields[key] = field(texts[num], at.x, at.y)

    def layer(parent, name, base=Matrix()):
        num, at = place(parent, name, base)
        return shape_layer(movie, num, (at,))

    def button(key, parent, name, base=Matrix(), active=False, text="text"):
        num, at = place(parent, name, base)
        frames = iter(depth_frames(movie.sprites[num]))
        for suffix in (("", "_active") if active else ("",)):
            child, transform = next(frames)
            layers[key + suffix] = shape_layer(movie, child, (at, transform))
        if text is not False:
            add_field(key, children(movie, num), text, at)
        return frames

    # Keep the vector contours separate from the bitmap skin. The window
    # clips the decorative surround at runtime, never during export.
    layers["shadow"] = layer(buck, None)
    layers["screen"] = layer(buck, "fon")
    frame = layer(buck, "skin")
    layers["page_border"] = layer(inv, "InstanceName_0", page)
    layers["right_panel"] = layer(buck, "pr")
    button("main", buck, "but1", active=True)
    button("journal", buck, "but3", active=True)
    # PipBuck.onoff(7) exposes the fourth side button for the current
    # crafting station. PipPageWork reuses visPipInv and visPipInvItem.
    button("work_main", buck, "but4", active=True)
    signs = button("tab", inv, "but1", page, active=True)
    button("help", buck, "butHelp", text=None)
    button("mass", buck, "butMass", text=None)
    button("top", buck, "toptext", text="txt")
    error, offset = place(buck, "pipError")
    failure = children(movie, error)
    add_field("pip_error_title", failure, "nazv", offset)
    add_field("pip_error_info", failure, "info", offset)
    button("ok", inv, "butOk", page)
    # PipPageOpt uses the same panel, tabs and confirmation button as inventory.
    # The file button is butDef and the list uses its own four text columns.
    button("save_main", buck, "but5", active=True)
    button("save_file", inv, "butDef", page)
    layers["save_row"] = layer(slot, "back", row)
    for cell in ("key1", "key2"):
        key, pos = place(slot, cell, row)
        layers[cell] = layer(children(movie, key), None, pos)
    # First frame is a keycap and its label. Following frames add one
    # mouse picture, registered on the secondary keycap.
    frames = list(placements(movie.sprites[key]))
    for label, index in labels(movie.sprites[key]).items():
        num, transform = frames[index]
        layers["key_" + label] = shape_layer(movie, num, (pos, transform))
    # PipPageInfo uses a narrower row and a wider text pane than PipPageInv.
    journal = children(movie, movie.symbols["visPipInfo"])
    quest = children(movie, movie.symbols["visPipQuestItem"])
    layers["journal_row"] = layer(quest, "back", row)
    icons, origin = place(quest, "mq", row)
    for i, (num, at) in enumerate(depth_frames(movie.sprites[icons])):
        layers[f"journal_icon{i}"] = shape_layer(movie, num, (origin, at))
    add_field("journal_empty", journal, "emptytext", page)
    add_field("journal_name", quest, "nazv", row)
    _, y, *style = fields["journal_name"]
    fields["journal_name"] = (row.x + 32, y, *style)
    # PipPageInfo hides the note badge and uses an indented name and
    # right-aligned defeat count for its fifth page.
    fields["bestiary_name"] = (row.x + 5, y, *style)
    add_field("bestiary_count", quest, "kol", row)
    # setSubPages overwrites x and width. statInfo aligns quest bodies to
    # the illustration slot, notes to the top of the title.
    _, icon = place(journal, "ico", page)
    for key, name, width in [("journal_title", "nazv", 413), ("journal_info", "info", 458)]:
        add_field(key, journal, name, page)
        _, y, _, *style = fields[key]
        fields[key] = (page.x + 458, icon.y - 2 if name == "info" else y, width, *style)
    for key, name in [("save_slot", "nazv"), ("save_player", "ggName"),
                      ("save_land", "land"), ("save_date", "numb")]:
        add_field(key, slot, name, row)
    # The four authored text boxes overlap. Keep the outer slot and date
    # anchors while sharing the middle between the player and region names.
    player = fields["save_player"][0]
    date = fields["save_land"][0] + fields["save_land"][2]
    middle = (player + date) / 2
    for key, start, end in [
        ("save_slot", fields["save_slot"][0], player),
        ("save_player", player, middle),
        ("save_land", middle, date),
        ("save_date", date, fields["save_date"][0] + fields["save_date"][2]),
    ]:
        _, y, _, *style = fields[key]
        # The full-width fields are also used by controls and volume sliders.
        target = {"save_slot": "save_label", "save_date": "save_stamp"}.get(key, key)
        fields[target] = (start, y, end - start, *style)
    # PipPageOpt.showSaveInfo places the text below the character preview.
    info, text_at = place(inv, "info", page)
    _, portrait = place(inv, "pers", page)
    fields["save_info"] = field(texts[info], text_at.x, portrait.y + 25)
    help_box = children(movie, movie.symbols["visPipHelp"])
    help_at = Matrix(x=168, y=138)
    layers["help_panel"] = layer(help_box, None, help_at)
    add_field("help_panel", help_box, "txt", help_at)
    group, origin = place(inv, "cats", page)
    cat, pos = place(children(movie, group), "cat0", origin)
    button("filter", children(movie, cat), "fon", pos, active=True, text=False)
    layers["row"] = layer(item, "back", row)
    layers["stat_row"] = layer(stat, None, right)
    # The row and category strip use a shared labeled timeline. The blank
    # first frame represents no icon, including items with an unknown label.
    icons, pos = place(item, "trol", row)
    sprite = movie.sprites[icons]
    frames = list(depth_frames(sprite))
    for label, index in labels(sprite).items():
        num, transform = frames[index - 1]
        layers["icon_" + label] = shape_layer(movie, num, (pos, transform))
    icons, pos = place(stat, "trol", right)
    for index, (num, transform) in enumerate(depth_frames(movie.sprites[icons])):
        at = replace(pos, y=pos.y + index * 30)
        layers[f"stat_{index}"] = shape_layer(movie, num, (at, transform))
    for key, name in [("title", "nazv"), ("footer", "bottext"), ("empty", "emptytext"),
                      ("info", "info")]:
        add_field(key, inv, name, page)
    # PipPage.setIco and infoItem reset the empty preview position and height.
    _, pos = place(inv, "ico", page)
    x, _, width, _, *style = fields["info"]
    fields["info"] = (x, pos.y - 2, width, page.y + 680 - pos.y, *style)
    fields["skill_info"] = (x, pos.y + 220 - 2, width, page.y + 680 - pos.y - 220, *style)
    for key, name in [("vault_name", "nazv"), ("vault_carried", "kol"),
                      ("vault_mass", "mass"), ("vault_total", "mass2")]:
        add_field(key, vault, name, row)
    # PipPageStat uses the same back as the save slots. Its numeric field is
    # moved by setStat according to the row type, including the list header.
    status = children(movie, movie.symbols["visPipStatItem"])
    add_field("status_name", status, "nazv", row)
    num, pos = find_child(status, "numb")
    for name, offset in [("status", 335), ("skill", 525), ("post", 215), ("effect", 500)]:
        fields[name + "_value"] = field(texts[num], row.x + offset, row.y + pos.y)
    health, origin = place(status, "hpbar", row)
    layers["status_hp"] = layer(children(movie, health), "bar", origin)
    layers["status_hp_frame"] = layer(children(movie, health), None, origin)
    progress = place(status, "progress", row)
    # Both UIScrollBars use the first frame for their bounds. At runtime
    # fl.controls.ScrollBar replaces the component placeholder with its skins.
    for key, parent, name in [("scroll_list", inv, "scBar"), ("scroll_text", inv, "scText"),
                              ("journal_list", journal, "scBar"), ("journal_text", journal, "scText")]:
        component, pos = place(parent, name, page)
        placeholder, at = next(placements(movie.sprites[component]))
        area = shape_layer(movie, placeholder, (pos, at))
        track = shape_layer(movie, movie.symbols["ScrollTrack_skin"], ())
        layers[key] = replace(area, shape=track.shape)
    # Up and down share the idle arrow. Down-state and over-state graphics
    # are identical for all three buttons.
    for key, symbol in [("arrow", "ScrollArrowUp_upSkin"),
                        ("up", "ScrollArrowUp_overSkin"), ("down", "ScrollArrowDown_overSkin"),
                        ("thumb", "ScrollThumb_upSkin"), ("active", "ScrollThumb_overSkin"),
                        ("grip", "ScrollBar_thumbIcon")]:
        layers["scroll_" + key] = shape_layer(movie, movie.symbols[symbol], ())
    icons, pos = place(inv, "skill", page)
    sprite = movie.sprites[icons]
    frames = list(depth_frames(sprite))
    skills = {}
    for label, index in labels(sprite).items():
        num, transform = frames[index - 1]
        skills["skill_" + label] = shape_layer(movie, num, (pos, transform))
    for key, name in [("name", "nazv"), ("fav", "fav"), ("hp", "hp"), ("ammo", "ammo"),
                      ("type", "ammotip"), ("weight", "mass")]:
        add_field(key, item, name, row)
    add_field("stat", stat, "txt", right)
    # visualNumb carries a distinct edit-text style for each kind of feedback.
    numbers = movie.sprites[movie.symbols["visualNumb"]]
    for index, (num, at) in enumerate(depth_frames(numbers), 1):
        fields[f"numb{index}"] = field(texts[num], at.x, at.y)
    for index, icon in enumerate(depth_frames(numbers, depth=2), 1):
        if icon is not None:
            num, at = icon
            layers[f"numb{index}_icon"] = shape_layer(movie, num, (at,))
    # GUI.floatText uses visBulb.text.text. GUI.resizeScreen moves info to
    # stageWidth - 20 while keeping its authored vertical placement.
    wrapper, at = find_child(children(movie, movie.symbols["visBulb"]), "text")
    add_field("pickup", children(movie, wrapper), "text", at)
    info, at = find_child(children(movie, movie.symbols["visualGUI"]), "info")
    add_field("hud_info", children(movie, info), "infoText", replace(at, x=0))
    # The collection stand is a separate panel. Reuse the catalog's inventory
    # previews and outfit portraits for the objects on its shelves.
    stand = children(movie, movie.symbols["visualStand"])
    layers["stand"] = layer(stand, "fon")
    button("stand_tab", stand, "butclose", active=True)
    button("stand_top", stand, "toptext", text="txt")
    button_id, origin = find_child(stand, "butclose")
    icons, pos = place(children(movie, button_id), "ico", origin)
    for index, (num, mat) in enumerate(depth_frames(movie.sprites[icons])):
        # Some button icons have a second visible component and an empty
        # emitter marker. Keep the original transforms for each visible part.
        parts = children(movie, num) if num in movie.sprites else [(None, num, Matrix())]
        for i, (name, part, transform) in enumerate(p for p in parts if p[0] != "emit"):
            layers[f"stand_icon{index}_{i}"] = shape_layer(movie, part, (pos, mat, transform))
    slot = children(movie, movie.symbols["itemStand"])
    add_field("stand_name", slot, "nazv")
    add_field("stand_art", children(movie, movie.symbols["itemArt"]), "nazv")
    stars, pos = find_child(slot, "goldstar")
    for index, star in enumerate(depth_frames(movie.sprites[stars])):
        if star:
            num, mat = star
            layers[f"stand_star{index}"] = shape_layer(movie, num, (pos, mat))
    tooltip = children(movie, movie.symbols["visualStandInfo"])
    layers["stand_tip"] = layer(tooltip, "fon")
    add_field("stand_title", tooltip, "nazv")
    add_field("stand_info", tooltip, "info")
    return frame, layers, fields, skills, signs, progress


def extract(ids, stage=STAGE, zoom=ZOOM):
    missing = [str(i) for i in sorted(ids) if not (stage / f"{i}.png").exists()]
    if missing:
        stage.mkdir(parents=True, exist_ok=True)
        with stage.with_suffix(".log").open("wb") as log:
            subprocess.run([
                "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar",
                ROOT / ".tool/ffdec/ffdec.jar", "-selectid", ",".join(missing),
                "-format", "shape:png", "-zoom", str(zoom), "-export", "shape",
                stage, INPUT / "pfeUI.swf",
            ], stdout=log, stderr=log, check=True)


def artwork(layer, stage=STAGE, zoom=ZOOM):
    with Image.open(stage / f"{layer.shape}.png") as raw:
        result = raw.convert("RGBA")
    size = (round(layer.width * zoom), round(layer.height * zoom))
    if result.size != size:
        result = result.resize(size, Image.Resampling.LANCZOS)
    return result


def shield_art(layer):
    high = artwork(layer)
    # Filter coverage before GPU minification. Preserve the stroke color even
    # at transparent texels so bilinear sampling only attenuates coverage once.
    width = 2 * int(layer.width / 2) + 1  # Center the middle stroke in a texel.
    mask = high.getchannel("A").resize(
        (width, round(layer.height)), Image.Resampling.LANCZOS)
    color = max(high.getdata(), key=lambda pixel: pixel[3])[:3]
    image = Image.new("RGBA", mask.size, (*color, 255))
    image.putalpha(mask)
    return image


def tab_signs(movie, tab, signs):
    """Each notification on the tab offsets the RGB channels of the idle art."""
    base = artwork(tab)
    for index, (clip, _) in enumerate(signs, 1):
        sprite = movie.sprites[clip]
        atlas = Image.new("RGBA", (base.width, base.height * u16(sprite[2:])))
        frame, y = base, 0
        for code, body in tags(sprite, 4):
            if code == 26 and body[0] & 8:  # PlaceObject2.CXFORMWITHALPHA
                if body[0] & 6:
                    raise ValueError("unexpected tab sign placement")
                transform = Stream(body, 3)
                add, mul, width = transform.read(1), transform.read(1), transform.read(4)
                if mul:
                    raise ValueError("unexpected tab sign multiplier")
                shift = [transform.read(width, True) for _ in range(4)] if add else [0] * 4
                frame = base.point([min(255, max(0, p + c)) for c in shift for p in range(256)])
            elif code == 1:
                atlas.paste(frame, (0, y))
                y += base.height
        key = f"tab_sign{index}"
        atlas.save(OUT / f"{key}.png")
        yield key, tab.left, tab.top, tab.width, tab.height


def skill_bars(movie, raw, progress, origin):
    """Render the three progress states with the authored rank numerals.

    Replace each animated cell by its corresponding shape. Keep the original
    placements, fonts and text in a script-free stage for FFDec.
    """
    contents = children(movie, progress)
    cells = {num: [n for n, _ in placements(movie.sprites[num])]
             for name, num, _ in contents if name}
    ids = {n for frames in cells.values() for n in frames}
    ids.update(n for name, n, _ in contents if not name)
    definitions = [tag(code, b) for code, b in tags(raw)
                   if code in (10, 48, 75, 91) or code in (2, 22, 32, 83, 37) and u16(b) in ids]
    layers = [b for code, b in tags(movie.sprites[progress], 4) if code == 26]
    names = ("skill_empty", "skill_owned", "skill_pending")
    timeline = []
    for state in range(len(names)):
        for placement in layers:
            num = u16(placement[3:])
            if num in cells:
                shape = struct.pack("<H", cells[num][state])
                if state:  # move + replace at the same depth, inheriting the matrix
                    placement = b"\x03" + placement[1:3] + shape
                else:
                    placement = placement[:3] + shape + placement[5:]
            elif state:
                continue
            timeline.append(tag(26, placement))
        timeline.append(tag(1))
    first, at = find_child(contents, "p1")
    _, second = find_child(contents, "p2")
    cell = shape_layer(movie, cells[first][0], (at,))
    width = (second.x - at.x) * sum(1 for name, _, _ in contents if name)
    bounds = cell.left, cell.left + width, cell.top, cell.top + cell.height
    header = bits((5, 16), *((16, round(v * 20)) for v in bounds))
    body = b"".join((header, struct.pack("<HH", 30 * 256, len(names)), tag(69, bytes(4)),
                     *definitions, *timeline, tag(0)))
    stage = STAGE.parent / "skills"
    stage.mkdir(parents=True, exist_ok=True)
    swf = stage / "skills.swf"
    swf.write_bytes(b"FWS\x0a" + struct.pack("<I", len(body) + 8) + body)
    with stage.with_suffix(".log").open("wb") as log:
        subprocess.run([
            "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar",
            ROOT / ".tool/ffdec/ffdec.jar", "-ignorebackground", "-zoom", str(ZOOM),
            "-format", "frame:png", "-export", "frame", stage, swf,
        ], stdout=log, stderr=log, check=True)
    for index, name in enumerate(names, 1):
        (OUT / f"{name}.png").write_bytes((stage / f"{index}.png").read_bytes())
        yield name, origin.x + cell.left, origin.y + cell.top, width, cell.height


def write_table(path, columns, rows):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(columns.split())
        for row in rows:
            writer.writerow([round(v, 4) if isinstance(v, float) else v for v in row])


def write_art(group, stage, zoom):
    for key, layer in group.items():
        image = shield_art(layer) if key in SHIELDS else artwork(layer, stage, zoom)
        image.save(OUT / f"{key}.png")
        yield key, layer.left, layer.top, layer.width, layer.height


def compile_pip(fields_only=False):
    raw = source("pfeUI.swf")
    movie = Movie("pfeUI", raw)
    frame, layers, fields, skills, signs, progress = describe(movie, text_fields(raw))
    write_table(OUT / "fields.csv", "id x y width height size color align",
                ((name, *values) for name, values in fields.items()))
    if fields_only and all((OUT / name).is_file() for name in ("page_border.png", "layout.csv")):
        refreshed = {key: layer for key, layer in layers.items() if raster_icon(key)}
        with (OUT / "layout.csv").open(encoding="utf-8", newline="") as stream:
            reader = csv.reader(stream)
            next(reader)
            layout = {row[0]: row for row in reader}
        extract({layer.shape for layer in refreshed.values()})
        for row in write_art(refreshed, STAGE, ZOOM):
            layout[row[0]] = row
        write_table(OUT / "layout.csv", "id x y width height", layout.values())
        return
    # The screen has a tiled 16 px scanline fill. Like the casing and skill
    # pictures it needs no supersampling at the native display ceiling.
    bitmaps = {"frame": frame, "screen": layers.pop("screen"), **skills}
    extract({layer.shape for layer in layers.values()})
    icons = STAGE.parent / "icons"
    extract({layer.shape for layer in bitmaps.values()}, icons, 1)
    layout = []
    for group, stage, zoom in [(layers, STAGE, ZOOM), (bitmaps, icons, 1)]:
        layout.extend(write_art(group, stage, zoom))
    layout.extend(tab_signs(movie, layers["tab"], signs))
    layout.extend(skill_bars(movie, raw, *progress))
    write_table(OUT / "layout.csv", "id x y width height", layout)
    print(f"Compiled {len(layout)} Pip-Buck layers and {len(fields)} text placements")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--fields-only", action="store_true")
    compile_pip(parser.parse_args().fields_only)
