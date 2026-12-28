"""Export the 1.04 in-game equipment readout. Run python -B -m tools.export_equipped."""
import csv
import subprocess

from PIL import Image

from .export_hud import children, find_child
from .export_pip import field, text_fields
from .export_room import INPUT, ROOT, Movie, source, u16


OUT = ROOT / ".build/reference/art/hud"
STAGE = ROOT / ".build/reference/work/equipped-art"


def readout(movie, data):
    # GUI.setWeapon controls the textWeapon origin at runtime. Its only
    # children are three text fields. No itemIco or world model is drawn here.
    root = children(movie, movie.symbols["visualGUI"])
    number, _ = find_child(root, "textWeapon")
    layers = children(movie, number)
    fields = text_fields(data)
    for key, alignment in [("weapon", "right"), ("holder", "center"), ("ammo", "left")]:
        child, offset = find_child(layers, key)
        x, y, width, height, size, color, align = field(fields[child], offset.x, offset.y)
        if (size, color, align) != (16, "00FF99", alignment):
            raise ValueError(f"unexpected style on visualGUI.textWeapon.{key}")
        yield "equipped_" + key, x, y, width, height


def progress(movie):
    # UnitPlayer.otherVisual selects 1 + floor(remaining * 11).
    number = movie.symbols["reloadBar"]
    count = u16(movie.sprites[number][2:])
    if count != 12:
        raise ValueError(f"unexpected reloadBar length {count}")
    left, right, top, bottom = movie.bounds(number)
    STAGE.mkdir(parents=True, exist_ok=True)
    with (STAGE / "export.log").open("wb") as log:
        subprocess.run([
            "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar", ROOT / ".tool/ffdec/ffdec.jar",
            "-selectid", str(number), "-zoom", "4", "-format", "sprite:png",
            "-export", "sprite", STAGE, INPUT / "pfeUI.swf",
        ], stdout=log, stderr=log, check=True)
    folder, = STAGE.glob(f"DefineSprite_{number}_*")
    sheet = None
    for i in range(count):
        with Image.open(folder / f"{i + 1}.png") as source_image:
            image = source_image.convert("RGBA")
        if sheet is None:
            sheet = Image.new("RGBA", (image.width * count, image.height))
        if image.width * count != sheet.width or image.height != sheet.height or not image.getbbox():
            raise ValueError(f"inconsistent reloadBar frame {i + 1}")
        sheet.paste(image, (i * image.width, 0))
    sheet.save(OUT / "reload.png")
    return "equipped_reload", left, top, right - left, bottom - top


def main():
    data = source("pfeUI.swf")
    movie = Movie("pfeUI", data)
    OUT.mkdir(parents=True, exist_ok=True)
    layout = [*readout(movie, data), progress(movie)]
    with (OUT / "equipped.csv").open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("id", "x", "y", "width", "height"))
        writer.writerows(layout)
    print("Exported textWeapon metrics and 12 reloadBar frames")


if __name__ == "__main__":
    main()
