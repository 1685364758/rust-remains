"""Stage the two supplied 1.04 archives. Never launch any bundled programs."""
from argparse import ArgumentParser
import csv
from pathlib import Path
from zipfile import ZipFile

if __package__:
    from .audit_reference import INPUT, MANIFEST, TEXT_FILES, verified
else:  # Also support running tools/import_sources.py directly.
    from audit_reference import INPUT, MANIFEST, TEXT_FILES, verified


FILES = {
    'pfeUI.swf', 'lang.xml', *TEXT_FILES,
    'sprite.swf', 'sprite1.swf', 'texture.swf', 'texture1.swf',
    'sound.swf', 'sound_unit.swf', 'sound_weapon.swf',
}


def wanted(name):
    return (name in FILES or
            (name.startswith('Rooms/') and name.endswith('.xml')) or
            (name.startswith('Music/') and name.endswith('.mp3')))


def stage(path, manifest, seen):
    with ZipFile(path) as archive:
        for entry in archive.infolist():
            name = entry.filename
            if name not in manifest:
                continue
            if name in seen:
                raise ValueError(f'duplicate file {name}')
            row = manifest[name]
            if entry.file_size != int(row['bytes']):
                raise ValueError(f'unexpected size of {name}')
            data = verified(archive.read(entry), row)
            dest = INPUT / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            if not dest.exists() or dest.read_bytes() != data:
                dest.write_bytes(data)
            seen.add(name)


if __name__ == '__main__':
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('archives', type=Path, nargs='+')
    args = parser.parse_args()
    with MANIFEST.open(encoding='utf-8-sig', newline='') as f:
        manifest = {r['path'][4:]: r for r in csv.DictReader(f)
                    if r['path'].startswith('DLC/') and wanted(r['path'][4:])}
    seen = set()
    for path in args.archives:
        stage(path, manifest, seen)
    print(f'Verified {len(seen)} files ({sum(int(manifest[n]["bytes"]) for n in seen):,} bytes)')
    if missing := manifest.keys() - seen:
        parser.error('missing: ' + ', '.join(sorted(missing)))
