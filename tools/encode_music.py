"""Compile original music once per input/encoding change. Never transcode a previous output."""
import csv
import hashlib
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

BUILD = Path(__file__).resolve().parents[1] / ".build"
OUTPUT = BUILD / "reference/music"
OPTIONS = ("-map", "0:a:0", "-map_metadata", "-1", "-c:a", "libopus", "-b:a", "128k",
           "-vbr", "on", "-ar", "48000", "-ac", "2", "-frame_duration", "20", "-f", "opus")


def encode(track):
    source = BUILD / "import/Music" / (track + ".mp3")
    target = OUTPUT / (track + ".opus")
    hasher = hashlib.sha256(repr(OPTIONS).encode())
    with source.open("rb") as stream:
        while block := stream.read(256 * 1024):
            hasher.update(block)
    digest = hasher.hexdigest()
    if target.is_file() and previous.get(track) == digest:
        return track, digest
    tmp = target.with_suffix(".tmp")
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", source, *OPTIONS, tmp],
                   check=True)
    tmp.replace(target)
    return track, digest


if __name__ == "__main__":
    OUTPUT.mkdir(parents=True, exist_ok=True)
    index = OUTPUT / "sources.csv"
    previous = {}
    if index.exists():
        with index.open(encoding="utf8", newline="") as f:
            previous = dict(csv.reader(f))
    with (BUILD / "reference/scene/tracks.csv").open(encoding="utf-8-sig") as f:
        tracks = [row["track"] for row in csv.DictReader(f)]
    with ThreadPoolExecutor(max_workers=3) as pool:
        records = list(pool.map(encode, tracks))
    with index.with_suffix(".tmp").open("w", encoding="utf8", newline="") as f:
        csv.writer(f).writerows(records)
    index.with_suffix(".tmp").replace(index)
    print(f"{len(records)} music tracks, Ogg Opus 128 kbps VBR")
