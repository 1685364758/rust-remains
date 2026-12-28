"""Export tutorial art and layout from the supplied visualGUI, without sample text."""
import csv
import shutil
import subprocess

from PIL import Image

from .audit_inventory import labels
from .export_hud import children, find_child, shape_layer
from .export_pip import field, text_fields
from .export_room import INPUT, ROOT, Movie, source
from .stage_story import LANGUAGES, STAGE


OUT = ROOT / ".build/reference/art/story"
WORK = ROOT / ".build/reference/work/story-work"


def rasterize(kind, numbers, zoom):
    folder = WORK / kind
    folder.mkdir(parents=True, exist_ok=True)
    with (WORK / f"{kind}.log").open("wb") as log:
        subprocess.run([
            "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar",
            ROOT / ".tool/ffdec/ffdec.jar", "-selectid", ",".join(map(str, numbers)),
            "-zoom", str(zoom), "-format", f"{kind}:png", "-export", kind,
            folder, INPUT / "pfeUI.swf",
        ], stdout=log, stderr=log, check=True)
    return folder


def mouse_rect(movie, parent, origin=None):
    mouse, at = find_child(parent, "lmb")
    left, right, top, bottom = movie.bounds(mouse)
    x, y = origin or (at.x, at.y)
    return x + left * at.sx, y + top * at.sy, (right - left) * at.sx, (bottom - top) * at.sy


# GUI.resizeScreen registers imp 50 px above the center of the stage.
LESSON_Y = -50


def dialog_layers(movie, visual):
    """Extract only the empty surfaces. Text, controls and faces stay live."""
    def surfaces(name):
        return [shape_layer(movie, number, (at,))
                for label, number, at in children(movie, find_child(visual, name)[0])
                if label is None and number in movie.shapes]

    shade, frame = surfaces("dial")
    info, = surfaces("inform")
    lesson, = surfaces("imp")
    return {"dial_shade": shade, "dial_frame": frame,
            "info_frame": info, "imp_frame": lesson}


def lesson_panel(movie, visual, fields, layout):
    """GUI.resizeScreen positions imp relative to the center of the stage."""
    imp = children(movie, find_child(visual, "imp")[0])
    offset = LESSON_Y
    layout["imp_mouse"] = mouse_rect(movie, imp, (205.15, 311.2 + offset))
    number, icon = find_child(imp, "ico")
    with (OUT / "fields.csv").open("w", encoding="utf-8", newline="") as fp:
        writer = csv.writer(fp)
        writer.writerow(("id", "x", "y", "width", "height", "size", "color", "align"))
        for key, child in (("imp_title", "title"), ("imp_text", "txt")):
            num, at = find_child(imp, child)
            x, y, *style = field(fields[num], at.x, at.y)
            if child == "txt":
                # The runtime adds the displayed itemIco height and one gap.
                y = icon.y
            writer.writerow((key, x, y + offset, *style))
    return number


def portraits(frames, labels_by_name, pos, wanted):
    # FFDec renders every frame on a canvas shared by all 70 portrait poses.
    # The first full-size face establishes local (0, 0), not a clipping
    # rectangle. Taller faces can extend above it and smaller icons use
    # offsets inside the same registration. The authored mask is in the
    # rendered alpha, so a tight crop only changes the layout origin.
    with Image.open(frames / f"{min(labels_by_name.values())}.png") as reference:
        x, y, _, _ = reference.getbbox()
        size = reference.size
    for key in sorted(wanted):
        with Image.open(frames / f"{labels_by_name[key]}.png") as frame:
            box = frame.getbbox()
            if not box or frame.size != size:
                raise ValueError(f"incompatible portrait frame for {key}: {frame.size}, {box}")
            face = frame.crop(box)
            face.save(OUT / f"face_{key}.png")
        left, top = pos.apply((box[0] - x) / 2, (box[1] - y) / 2)
        yield f"face_{key}", (left, top, face.width * pos.sx / 2, face.height * pos.sy / 2)


def export():
    raw = source("pfeUI.swf")
    movie = Movie("pfeUI", raw)
    visual = children(movie, movie.symbols["visualGUI"])
    dialogue = children(movie, find_child(visual, "dial")[0])
    info = children(movie, find_child(visual, "inform")[0])
    portrait, portrait_at = find_child(dialogue, "portret")
    mouse, _ = find_child(dialogue, "lmb")
    labels_by_name = labels(movie.sprites[portrait])
    # GUI.dialText selects this frame at runtime while the armor is worn.
    wanted = {"lpa"}
    for lang in LANGUAGES:
        with (STAGE / f"{lang}.csv").open(encoding="utf-8", newline="") as fp:
            wanted.update(row["portrait"] for row in csv.DictReader(fp) if row["portrait"])
    OUT.mkdir(parents=True, exist_ok=True)
    panels = dialog_layers(movie, visual)
    progress = children(movie, find_child(visual, "pr_bar")[0])
    for name, key in (("pr", "work"), (None, "work_frame")):
        num, at = find_child(progress, name)
        panels[key] = shape_layer(movie, num, (at,))
    button, offset = find_child(info, "but0")
    number, pos = find_child(children(movie, button), None)
    panels["info_help"] = shape_layer(movie, number, (offset, pos))
    fields = text_fields(raw)
    layout = {}
    icon = lesson_panel(movie, visual, fields, layout)
    shape = rasterize("shape", [p.shape for p in panels.values()], 1)
    for key, p in panels.items():
        top = p.top + LESSON_Y if key == "imp_frame" else p.top
        layout[key] = p.left, top, p.width, p.height
        shutil.copyfile(shape / f"{p.shape}.png", OUT / f"{key}.png")

    sprites = rasterize("sprite", (portrait, mouse, icon), 2)
    # Pull the art from GUI.imp.ico itself, without the inventory preview's
    # filters. AS has a sphera label here but no potHP or potMP frame.
    icon_dir, = sprites.glob(f"DefineSprite_{icon}_*")
    frame = labels(movie.sprites[icon])["sphera"]
    with Image.open(icon_dir / f"{frame}.png") as image:
        orb = image.crop(image.getbbox())
        orb.save(OUT / "lesson_sphera.png")
        layout["lesson_sphera"] = 0, 0, orb.width / 2, orb.height / 2
    frames = sprites / f"DefineSprite_{portrait}"
    layout.update(portraits(frames, labels_by_name, portrait_at, wanted))
    layout["info_mouse"] = mouse_rect(movie, info)
    for i, frame in enumerate((1, 16)):  # 30 frames, two held mouse drawings.
        name = f"mouse{i}"
        shutil.copyfile(sprites / f"DefineSprite_{mouse}" / f"{frame}.png", OUT / f"{name}.png")
        layout[name] = mouse_rect(movie, dialogue, (1144.55, 181.55))
    with (OUT / "layout.csv").open("w", encoding="utf-8", newline="") as fp:
        writer = csv.writer(fp)
        writer.writerow(("name", "left", "top", "width", "height"))
        writer.writerows((key, *values) for key, values in layout.items())
    print(f"Exported tutorial dialogue layers with {len(wanted)} portrait poses")


if __name__ == "__main__":
    export()
