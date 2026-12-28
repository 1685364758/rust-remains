"""Export the S.A.T.S. overlays and live text boxes from 1.04 pfeUI.

Run python -B -m tools.export_sats after importing the supplied archives.
Positions are logical Flash pixels. World markers are relative to their center,
OD layers to GUI.resizeScreen's bottom-right pivot, top text to the viewport,
and unit fields to the enemy origin. The full-screen overlay is exported at
its authored size, before GUI.resizeScreen stretches it to the viewport.
"""
import subprocess

from PIL import Image, ImageChops

from .export_hud import children, find_child, shape_layer
from .export_pip import field, text_fields, write_table
from .export_room import INPUT, ROOT, Movie, source


OUT = ROOT / ".build/reference/art/sats"
REFERENCE = ROOT / ".build/reference/sats"
WORK = ROOT / ".build/reference/work/sats-art"
ZOOM = 4
HAIRLINES = ("satsCel", "satsUnCel")


def describe(movie, texts):
    gui = children(movie, movie.symbols["visualGUI"])
    layers = {}
    fields = {}
    for symbol in ("satsRadius", "satsCel", "satsUnCel"):
        layers[symbol] = shape_layer(movie, movie.symbols[symbol], ())

    # GUI.sats is rendered in HardLight blend mode underneath the other HUD
    # controls. Its color/alpha gradient must stay separate from the scene.
    overlay, _ = find_child(gui, "sats")
    layers["satsOverlay"] = shape_layer(movie, overlay, ())
    top, origin = find_child(gui, "toptext")
    panel = children(movie, top)
    background, at = find_child(panel, None)
    layers["satsTop"] = shape_layer(movie, background, (origin, at))
    text, at = find_child(panel, "txt")
    fields["satsTopText"] = field(texts[text], *origin.apply(at.x, at.y))

    od, _ = find_child(gui, "odBar")
    bar = children(movie, od)
    for name, key in (("bar", "satsOd"), ("bar2", "satsOd2"), ("maska", "satsMask")):
        child, at = find_child(bar, name)
        layers[key] = shape_layer(movie, child, (at,))
    if find_child(bar, "maska") != find_child(bar, "maska2"):
        raise ValueError("the AP bars require different masks")
    text, at = find_child(bar, "txt")
    fields["satsOdText"] = field(texts[text], at.x, at.y)

    # Sats.getUnits positions the name at y=3 before auto-sizing. The info
    # box moves above or below the target dynamically when analysis is active.
    unit = children(movie, movie.symbols["satsUnit"])
    text, at = find_child(unit, "txt")
    fields["satsUnit"] = field(texts[text], at.x, 3)
    text, at = find_child(unit, "info")
    fields["satsInfo"] = field(texts[text], at.x, at.y)
    return layers, fields


def extract(layers, zoom):
    stage = WORK / f"shape-{zoom}x"
    stage.mkdir(parents=True, exist_ok=True)
    selection = ",".join(str(layer.shape) for layer in layers.values())
    with (WORK / f"shape-{zoom}x.log").open("wb") as log:
        subprocess.run([
            "java", "-Djava.awt.headless=true", "-Xmx2g", "-jar",
            ROOT / ".tool/ffdec/ffdec.jar", "-selectid", selection,
            "-format", "shape:png", "-zoom", str(zoom), "-export", "shape",
            stage, INPUT / "pfeUI.swf",
        ], stdout=log, stderr=log, check=True)
    images = {}
    for name, layer in layers.items():
        with Image.open(stage / f"{layer.shape}.png") as image:
            image = image.convert("RGBA")
        if not image.getbbox():
            raise ValueError(f"empty S.A.T.S. shape {layer.shape} ({name})")
        images[name] = image
    return images


def masked_bar(fill, image, mask, stencil):
    """Apply GUI.setOd's fixed mask once. At runtime clip from the right.

    The authored gradient has no variation along the changing width, so
    clipping this result to fill.width * points / 50 reproduces both states.
    """
    if image != image.crop((0, 0, 1, image.height)).resize(image.size, Image.Resampling.NEAREST):
        raise ValueError("AP fill varies horizontally and cannot be pre-masked")
    right = round((fill.left + fill.width - mask.left) * ZOOM)
    top = round((fill.top - mask.top) * ZOOM)
    result = Image.new("RGBA", stencil.size)
    result.paste(image.resize((right, image.height), Image.Resampling.NEAREST), (0, top))
    result.putalpha(ImageChops.multiply(result.getchannel("A"), stencil.getchannel("A")))
    return result


def main():
    raw = source("pfeUI.swf")
    layers, fields = describe(Movie("pfeUI", raw), text_fields(raw))
    # SWF hairline strokes render one device pixel wide at any zoom. Export
    # those markers at 1x so downsampling does not erase the red target lines.
    images = extract({key: layer for key, layer in layers.items() if key not in HAIRLINES}, ZOOM)
    images.update(extract({key: layers[key] for key in HAIRLINES}, 1))
    mask = layers.pop("satsMask")
    stencil = images.pop("satsMask")
    for key, name in (("satsOd", "satsBar"), ("satsOd2", "satsBar2")):
        images[name] = masked_bar(layers.pop(key), images.pop(key), mask, stencil)
        layers[name] = mask
    OUT.mkdir(parents=True, exist_ok=True)
    layout = []
    for name, layer in layers.items():
        image = images[name]
        image.save(OUT / f"{name}.png")
        layout.append((name, layer.left, layer.top, layer.width, layer.height))
    write_table(OUT / "layout.csv", "id x y width height", layout)
    write_table(REFERENCE / "text.csv", "id x y width height size color align",
                ((name, *box) for name, box in fields.items()))
    print(f"S.A.T.S. {len(layers)} layers, {len(fields)} text fields")


if __name__ == "__main__":
    main()
