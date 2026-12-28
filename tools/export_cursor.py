"""Export Grafon.createCursors from 1.04. Run python -B -m tools.export_cursor."""

from PIL import Image

from .audit_inventory import graphics, tags
from .audit_reference import ROOT
from .export_room import lossless, source, u16


DEST = ROOT / ".build/reference/art/cursors"
# Registration order and hotspots from Grafon.createCursors. Native images
# are already exact bitmaps; there are no vector symbols to rasterize here.
SYMBOLS = ("visCurArrow", "visCurTarget", "visCurTarget1", "visCurTarget2")


def original_images():
    raw = source("pfeUI.swf")
    symbols, _ = graphics(raw)
    ids = {symbols[key] for key in SYMBOLS}
    images = {}
    for code, block in tags(raw):
        if code != 36 or u16(block) not in ids:
            continue
        image = lossless(block)
        if not image.getchannel("A").getbbox():
            raise ValueError("empty cursor bitmap")
        images[u16(block)] = image
    ordered = [images[symbols[key]] for key in SYMBOLS]
    if [im.size for im in ordered] != [(32, 32), (27, 27), (27, 27), (27, 27)]:
        raise ValueError("cursor dimensions changed; verify the source hotspots")
    return ordered


def main():
    images = original_images()
    DEST.mkdir(parents=True, exist_ok=True)
    # CustomCursorImage uses physical pixels. An odd crosshair extent keeps
    # the central pixel and its click location coincident at every scale.
    for percent in range(100, 501, 25):
        arrow = images[0].width * percent // 100
        cross = (images[1].width * percent // 200) * 2 + 1
        row = Image.new("RGBA", (arrow + 3 * cross, arrow))
        x = 0
        for index, image in enumerate(images):
            side = arrow if index == 0 else cross
            icon = image if image.width == side else image.resize((side, side), Image.Resampling.LANCZOS)
            row.paste(icon, (x, 0))
            x += side
        row.save(DEST / f"{percent}.png")
    print(f"{len(images)} cursor bitmaps, Windows DPI 100% to 500%")


if __name__ == "__main__":
    main()
