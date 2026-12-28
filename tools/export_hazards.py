"""Export spike layers, UnitTrap and the state clips of hidden devices."""
import csv
import struct
from functools import cache

from .audit_reference import ROOT
from .export_details import (HEIGHT, LEFT, TOP, WIDTH, ZOOM, crop, export_frames,
                             graphics, place, tag)
from .export_room import Movie, placements, source, tags, u16
from .export_pulse import pack_cells


WORK = ROOT / ".build/reference/work/hazards"
OUT = ROOT / ".build/reference/art"
ANIMATED_STATE = {"vistrigcans": 2, "vistriglaser": 1}
HEAL_FADE_START = 22


def main():
    raw = source("pfeUI.swf")
    movie = Movie("pfeUI", raw)
    definitions, freeze, _, _ = graphics(raw, movie)
    origin = LEFT + WIDTH // 2, TOP + HEIGHT // 2
    timeline, samples = [], []
    # Trap.addVisual puts the two clips on opposite sides of the actor.
    # UnitTrap uses the unit id mtrap when the room's trap has no cid.
    spikes = [f"vistrap{kind}{layer}" for kind in ("spikes", "fspikes") for layer in ("", "2")]
    @cache
    def include(child):
        nested = movie.sprites.get(child)
        if nested is None or u16(nested[2:]) == 1:
            freeze(child)
            return
        for part, _ in placements(nested):
            include(part)
        definitions.append(tag(39, nested))

    for name in (*spikes, "vismtrap", "vistrigcans", "vistrigridge", "vistriglaser",
                 "vistrigplate", "visdamgren", "visdamshot", "visualBonus", "visualHealBonus"):
        number = movie.symbols[name]
        clip = movie.sprites[number]
        count = u16(clip[2:])
        for child, _ in placements(clip):
            include(child)
        if name in ("visualBonus", "visualHealBonus"):
            # The final frame removes the last child. The client hides the layer.
            count -= 1
        if name in ANIMATED_STATE:
            # gotoAndStop on the parent leaves its nested animation running.
            child, = [n for n, _ in placements(clip)
                      if n in movie.sprites and u16(movie.sprites[n][2:]) > 1]
            extra = u16(movie.sprites[child][2:]) - 1
            count += extra
            timeline_tags = [tag(code, body) for code, body in tags(clip, 4)]
            shows = [i for i, t in enumerate(timeline_tags) if t == tag(1)]
            hold = shows[ANIMATED_STATE[name] - 1]
            timeline_tags[hold] += tag(1) * extra
            clip = struct.pack("<HH", number, count) + b"".join(timeline_tags) + tag(0)
        definitions.append(tag(39, clip))
        if timeline:
            timeline.append(tag(28, struct.pack("<H", 1)))
        timeline.extend((place(number, *origin, 1, b"\0"), tag(1) * count))
        samples.extend((name, i + 1) for i in range(count))
    export_frames(WORK, definitions, timeline, len(samples))

    # Capture the moving silhouettes against one fixed registration point.
    # One transparent texel on every edge keeps adjacent frames out of the UVs.
    frames = []
    for i, (name, index) in enumerate(samples, 1):
        if name == "visualHealBonus" and index >= 20:
            # 20 clears the pickup burst. Bonus.step jumps directly to
            # 22 when the lifetime expires, skipping the reset frame 21.
            if index < HEAL_FADE_START:
                continue
            name, index = "visualHealBonusFade", index - HEAL_FADE_START + 1
        image, left, top = crop(WORK, i, name)
        ax, ay = round((origin[0] - left) * ZOOM), round((origin[1] - top) * ZOOM)
        frames.append((name, index, image, ax, ay, 1 / ZOOM, False))
    sheet, rows, count = pack_cells(frames)
    OUT.mkdir(parents=True, exist_ok=True)
    with (OUT / "hazards.csv").open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("clip", "frame", "x", "y", "width", "height", "ax", "ay", "scale"))
        writer.writerows(row[:-1] for row in rows)
    sheet.save(OUT / "hazards.png")
    print(f"Exported {len(frames)} hazard frames, {count} unique in {sheet.width}x{sheet.height}")


if __name__ == "__main__":
    main()
