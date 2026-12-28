"""Compile all named 1.04 DefineSound clips to WAV. Run as python -m tools.export_sounds."""
import io
import re
import struct
import subprocess
import wave

from .audit_inventory import graphics, tags, unpack_swf
from .audit_reference import OUT as REFERENCE, source


OUT = REFERENCE / "audio" / "sounds"
BANKS = ("sound.swf", "sound_unit.swf", "sound_weapon.swf")


def clips(raw):
    if raw[:3] != b"CWS":
        raise ValueError("expected a zlib-compressed sound bank")
    swf = unpack_swf(raw, "sound bank")
    symbols, _ = graphics(swf)
    sounds = {}
    for tag, body in tags(swf):
        if tag == 14:  # DefineSound
            ident, = struct.unpack_from("<H", body)
            if ident in sounds:
                raise ValueError(f"duplicate sound ID {ident}")
            sounds[ident] = body
    for name, ident in symbols.items():
        if ident in sounds:
            yield name, sounds.pop(ident)
    if sounds:
        raise ValueError(f"unmapped sound IDs {sorted(sounds)}")


def wav_bytes(name, body):
    _, flags, frames = struct.unpack_from("<HBI", body)
    codec = flags >> 4
    rate = (5512, 11025, 22050, 44100)[(flags >> 2) & 3]
    width = 2 if flags & 2 else 1
    channels = 1 + (flags & 1)
    stride = width * channels
    size = frames * stride
    pcm = body[7:]
    if codec == 2:  # SWF MP3 starts with the signed decoder delay in samples.
        seek, = struct.unpack_from("<h", pcm)
        decoded = subprocess.run(
            ["ffmpeg", "-nostdin", "-v", "error", "-f", "mp3", "-i", "pipe:0",
             "-ac", str(channels), "-ar", str(rate), "-f", "s16le", "pipe:1"],
            input=pcm[2:], stdout=subprocess.PIPE, check=True,
        ).stdout
        if width != 2 or seek < 0 or len(decoded) < seek * stride + size:
            raise ValueError(f"{name}: invalid MP3 length or delay")
        pcm = decoded[seek * stride:seek * stride + size]
    elif codec == 3 or (codec == 0 and width == 1):
        # Three verified 1.04 headers overstate the payload by 1–3 samples.
        # Preserve every complete frame and report the difference.
        if not pcm or len(pcm) % stride:
            raise ValueError(f"{name}: inconsistent PCM length")
        if len(pcm) != size:
            print(f"{name}: keeping {len(pcm) // stride} PCM frames, source declares {frames}")
    else:
        raise ValueError(f"{name}: unsupported SWF sound encoding {flags:#x}")
    stream = io.BytesIO()
    with wave.open(stream, "wb") as out:
        out.setparams((channels, width, rate, 0, "NONE", "not compressed"))
        out.writeframes(pcm)
    return stream.getvalue()


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    seen = {}
    for bank in BANKS:
        for name, body in clips(source(bank)):
            if not re.fullmatch(r"[A-Za-z0-9_]+", name) or name.casefold() in seen:
                raise ValueError(f"invalid or duplicate sound name {name}")
            seen[name.casefold()] = name
            path = OUT / f"{name}.wav"
            wav = wav_bytes(name, body)
            if not path.is_file() or path.read_bytes() != wav:
                path.write_bytes(wav)
    (OUT.parent / "sounds.txt").write_text(
        "".join(f"{s}.wav\n" for s in sorted(seen.values())), encoding="utf8")
    print(f"Exported {len(seen)} named sounds to {OUT}")


if __name__ == "__main__":
    main()
