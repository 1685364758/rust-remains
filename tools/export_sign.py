"""Export the 1.04 tutorial marker's actual visible lifetime. Run python -B -m tools.export_sign."""
import csv
import subprocess

from PIL import Image

from .audit_reference import INPUT, ROOT, tables
from .export_room import Movie, source


STAGE = ROOT / ".build/reference/work/actor-work/sign"
DEST = ROOT / ".build/reference/art/hud"


def main():
    raw = source("pfeUI.swf")
    data, _ = tables(raw)
    part = data.find("part[@id='sign1']")
    if part.get("anim") != "1" or part.get("rliv") or part.get("frame"):
        raise ValueError("unexpected sign emitter timing")
    movie = Movie("pfeUI", raw)
    number = movie.symbols[part.attrib["vis"]]
    count = int(part.attrib["minliv"])
    if count != 20:
        raise ValueError("unexpected sign lifetime")
    STAGE.mkdir(parents=True, exist_ok=True)
    with (STAGE / "export.log").open("wb") as log:
        subprocess.run([
            "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar", ROOT / ".tool/ffdec/ffdec.jar",
            "-selectid", str(number), "-zoom", "2", "-format", "sprite:png",
            "-export", "sprite", STAGE, INPUT / "pfeUI.swf",
        ], stdout=log, stderr=log, check=True)

    # Part.initVis starts at frame 1, which is intentionally transparent.
    # Keep a one-pixel gutter to prevent bleed between adjacent atlas frames.
    folder, = STAGE.glob(f"DefineSprite_{number}_*")
    left, _, top, _ = movie.bounds(number)
    with Image.open(folder / "1.png") as original:
        width, height = original.width + 2, original.height + 2
    atlas = Image.new("RGBA", (5 * width, 4 * height))
    for i in range(count):
        with Image.open(folder / f"{i + 1}.png") as frame:
            if bool(frame.getbbox()) != (i > 0) or frame.size != (width - 2, height - 2):
                raise ValueError(f"unexpected tutorial marker frame {i + 1}")
            atlas.paste(frame, (i % 5 * width + 1, i // 5 * height + 1))
    DEST.mkdir(parents=True, exist_ok=True)
    atlas.save(DEST / "sign.png")
    with (DEST / "sign.csv").open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("id", "x", "y", "width", "height"))
        writer.writerow(("sign", left - 0.5, top - 0.5, width / 2, height / 2))
    print(f"sign1: {count} frames in 5x4, {width}x{height} pixels each")


if __name__ == "__main__":
    main()
