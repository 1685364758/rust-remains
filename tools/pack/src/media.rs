//! Compile shared terrain, native bitmaps and audio into independently indexed packs.
use rust_remains::content::{self, Writer, bitmap};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Cursor, Read},
    path::Path,
};

use super::{Build, Result};

fn bitmaps(root: &Path, dir: &Path, keys: &mut BTreeSet<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            // Actor poses and terrain have their own asset pipelines.
            if dir != root || !matches!(entry.file_name().to_str(), Some("actor" | "rooms")) {
                bitmaps(root, &path, keys)?;
            }
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "png") {
            let key = path
                .strip_prefix(root)?
                .to_str()
                .ok_or("non-UTF-8 texture path")?;
            keys.insert(key.replace('\\', "/"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Location {
    start: u8,
    art_path: String,
    art_variants: String,
}

type Originals<'a> = BTreeMap<&'a str, (u32, &'a [u8])>;

fn texture(
    pack: &mut Writer,
    originals: &Originals,
    key: &str,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> Result<()> {
    let Some(&(crc, jpeg)) = originals.get(key) else {
        return Ok(pack.bitmap(key, width, height, pixels)?);
    };
    if crc32fast::hash(pixels) != crc {
        return Err(format!("stale JPEG {key}").into());
    }
    let encoded = bitmap::encode_jpeg(width, height, jpeg, pixels)?;
    Ok(pack.store(key, &encoded)?)
}

fn rooms(reference: &Path, pack: &mut Writer, originals: &Originals) -> Result<()> {
    let mut stamps = super::pages::StampOrder::default();
    let mut expected = BTreeMap::new();
    let mut table = csv::Reader::from_path(reference.join("scene/region.csv"))?;
    for (index, row) in table.deserialize::<Location>().enumerate() {
        let Location {
            start,
            art_path,
            art_variants,
        } = row?;
        let variants = art_variants
            .split_terminator('|')
            .map(|s| format!("rooms/{art_path}@{s}.room"));
        for key in std::iter::once(format!("rooms/{art_path}.room")).chain(variants) {
            if expected.insert(key, (start == 0, index)).is_some() {
                return Err(format!("duplicate room in scene/region.csv: {art_path}").into());
            }
        }
    }
    if expected.is_empty() {
        return Err("empty room list in scene/region.csv".into());
    }
    let count = expected.len();
    let mut input = BufReader::new(fs::File::open(reference.join("terrain.bin"))?);
    let before = pack.stored_bytes();
    let (mut shared, mut raw) = (0, 0u64);
    let mut data = Vec::new();
    let mut magic = [0; 4];
    input.read_exact(&mut magic)?;
    if &magic != b"TRN4" {
        return Err("invalid terrain.bin, repeat the full import".into());
    }
    loop {
        let mut header = [0; 6];
        input.read_exact(&mut header)?;
        if header == [0; 6] {
            if !input.fill_buf()?.is_empty() {
                return Err("trailing data after terrain terminator".into());
            }
            break;
        }
        let name_len = u16::from_le_bytes(header[..2].try_into()?) as usize;
        let data_len = u32::from_le_bytes(header[2..].try_into()?) as usize;
        if name_len == 0 || data_len > 256 * 1024 * 1024 {
            return Err("invalid terrain record length".into());
        }
        let mut key = vec![0; name_len];
        input.read_exact(&mut key)?;
        let key = std::str::from_utf8(&key)?;
        raw += data_len as u64;
        data.resize(data_len, 0);
        input.read_exact(&mut data)?;
        if let Some(rank) = expected.remove(key) {
            stamps.record(rank, &data)?;
            pack.add(key, &data)?;
            continue;
        }
        shared += 1;
        if key.starts_with("terrain/stamp/") {
            let (size, pixels) = data
                .split_first_chunk::<8>()
                .ok_or("missing texture size")?;
            let (width, height) = size.split_at(4);
            texture(
                pack,
                originals,
                key,
                u32::from_le_bytes(width.try_into()?),
                u32::from_le_bytes(height.try_into()?),
                pixels,
            )?;
        } else if key.starts_with("terrain/mask/") {
            pack.add(key, &data)?;
        } else {
            return Err(format!("unexpected terrain entry {key}").into());
        }
    }
    if let Some((name, _)) = expected.first_key_value() {
        return Err(format!("missing terrain entry {name}").into());
    }
    pack.arrange(|name| stamps.order(name))?;
    let stored = pack.stored_bytes() - before;
    println!(
        "{count} room recipes, {shared} shared terrain entries, bytes: raw={raw}, stored={stored}"
    );
    Ok(())
}

fn audio(reference: &Path, pack: &mut Writer) -> Result<()> {
    let folder = reference.join("audio");
    let clips = fs::read_to_string(folder.join("sounds.txt"))?;
    for name in clips.lines() {
        let key = format!("sounds/{name}");
        pack.add(&key, &fs::read(folder.join(&key))?)?;
    }
    for row in csv::Reader::from_path(reference.join("scene/tracks.csv"))?.deserialize::<String>() {
        let name = format!("{}.opus", row?);
        pack.store(
            &format!("music/{name}"),
            &fs::read(reference.join("music").join(name))?,
        )?;
    }
    Ok(())
}

fn textures(
    art: &Path,
    keys: &BTreeSet<String>,
    pack: &mut Writer,
    originals: &Originals,
) -> Result<()> {
    let (mut total, mut raw) = (0u64, 0u64);
    let before = pack.stored_bytes();
    for key in keys {
        let file = fs::read(art.join(key))?;
        total += file.len() as u64;
        let mut reader =
            image::ImageReader::with_format(Cursor::new(file), image::ImageFormat::Png);
        reader.no_limits();
        let source = reader.decode()?.into_rgba8();
        let (width, height) = source.dimensions();
        let name = key.strip_suffix(".png").ok_or("invalid source path")?;
        let entry = format!("{name}.rgba");
        texture(pack, originals, &entry, width, height, &source)?;
        raw += source.len() as u64;
    }
    let stored = pack.stored_bytes() - before;
    println!(
        "{} bitmaps, bytes: source PNG={total}, stored={stored}, RGBA={raw}",
        keys.len()
    );
    Ok(())
}

pub fn compile(build: &Build) -> Result<()> {
    let root = &build.play;
    let reference = &build.reference;
    let art = reference.join("art");
    let mut keys = BTreeSet::new();
    bitmaps(&art, &art, &mut keys)?;
    for asset in csv::Reader::from_path(reference.join("vector-assets.csv"))?
        .deserialize::<(String, u32, u32)>()
    {
        // Artwork::load always prefers the vector canvas. Pure vector entries
        // omit the PNG suffix, even when a previous export left a sheet behind.
        let (key, ..) = asset?;
        keys.remove(&format!("{}.png", key.trim_end_matches(".png")));
    }
    if keys.is_empty() {
        return Err("no bitmap textures".into());
    }
    fs::create_dir_all(root)?;
    let bytes = fs::read(reference.join("source-jpeg.bin"))?;
    let originals: Originals = postcard::from_bytes(&bytes)?;
    let mut terrain = Writer::create(root.join(content::TERRAIN))?;
    rooms(reference, &mut terrain, &originals)?;
    terrain.finish()?;
    let mut graphics = Writer::create(root.join(content::GRAPHICS))?;
    graphics.add("vector", &fs::read(reference.join("vector.bin"))?)?;
    textures(&art, &keys, &mut graphics, &originals)?;
    graphics.arrange(super::pages::group)?;
    graphics.finish()?;
    let mut sound = Writer::create(root.join(content::AUDIO))?;
    audio(reference, &mut sound)?;
    sound.arrange(super::pages::group)?;
    sound.finish()?;
    Ok(())
}
