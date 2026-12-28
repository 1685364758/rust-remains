//! Compile shared terrain, native bitmaps and audio into independently indexed packs.
use rust_remains::content::{self, Writer, bitmap};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom},
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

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
    art_path: String,
    art_variants: String,
}

fn rooms(reference: &Path, pack: &mut Writer) -> Result<()> {
    let mut expected = BTreeSet::new();
    let mut table = csv::Reader::from_path(reference.join("scene/region.csv"))?;
    for row in table.deserialize::<Location>() {
        let Location {
            art_path,
            art_variants,
        } = row?;
        let variants = art_variants
            .split_terminator('|')
            .map(|s| format!("rooms/{art_path}@{s}.room"));
        for key in std::iter::once(format!("rooms/{art_path}.room")).chain(variants) {
            if !expected.insert(key) {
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
    let mut compiler = content::terrain::Compiler::default();
    // A page can precede its first room. Read recipes first, then encode
    // the pages in file order without holding the full bank in RAM.
    let mut pages = Vec::new();
    loop {
        // Python writes <HI followed by the UTF-8 key and one raw payload.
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
        if key.starts_with("terrain/") {
            shared += 1;
            pages.push((key.to_owned(), input.stream_position()?, data_len));
            input.seek_relative(data_len as i64)?;
            continue;
        } else if !expected.remove(key) {
            return Err(format!("unexpected terrain entry {key}").into());
        }
        data.resize(data_len, 0);
        input.read_exact(&mut data)?;
        pack.add(key, &compiler.recipe(&data)?)?;
    }
    for (key, offset, len) in pages {
        if input.stream_position()? != offset {
            input.seek(SeekFrom::Start(offset))?;
        }
        data.resize(len, 0);
        input.read_exact(&mut data)?;
        compiler.page(pack, &key, &data)?;
    }
    compiler.finish(pack)?;
    if let Some(name) = expected.first() {
        return Err(format!("missing terrain entry {name}").into());
    }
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

fn source_sheets(path: &Path) -> Result<BTreeMap<String, (u32, Vec<u8>)>> {
    let bytes = fs::read(path)?;
    let mut input = bytes.as_slice();
    let mut sources = BTreeMap::new();
    while !input.is_empty() {
        let mut header = [0; 10];
        input.read_exact(&mut header)?;
        let name = u16::from_le_bytes(header[..2].try_into()?) as usize;
        let crc = u32::from_le_bytes(header[2..6].try_into()?);
        let size = u32::from_le_bytes(header[6..].try_into()?) as usize;
        let key = std::str::from_utf8(input.split_off(..name).ok_or("invalid sheet key")?)?;
        let jpeg = input.split_off(..size).ok_or("invalid sheet length")?;
        sources.insert(key.to_owned(), (crc, jpeg.to_vec()));
    }
    Ok(sources)
}

fn compile(art: &Path, keys: &BTreeSet<String>, pack: &mut Writer) -> Result<()> {
    let mut sheets = source_sheets(&art.parent().unwrap().join("creature-jpeg.bin"))?;
    let (mut changed, mut samples, mut worst, mut error) = (0u64, 0u64, 0u8, 0u64);
    let (mut total, mut raw, mut stored) = (0u64, 0u64, 0u64);
    for key in keys {
        let file = fs::read(art.join(key))?;
        total += file.len() as u64;
        let mut reader =
            image::ImageReader::with_format(Cursor::new(file), image::ImageFormat::Png);
        reader.no_limits();
        let source = reader.decode()?.into_rgba8();
        let (width, height) = source.dimensions();
        let jpeg = sheets.remove(key);
        let encoded = if let Some((crc, jpeg)) = &jpeg {
            if *crc != crc32fast::hash(&source) {
                return Err(format!("stale JPEG {key}").into());
            }
            bitmap::encode_jpeg(width, height, jpeg, &source)?
        } else {
            bitmap::encode(width, height, &source)?
        };
        let (w, h, rgba) = bitmap::decode(&encoded)?;
        if (width, height) != (w, h) || jpeg.is_none() && source.as_raw() != &rgba {
            return Err(format!("bitmap round trip changed {key}").into());
        }
        if jpeg.is_some() {
            let pixels = source.as_raw().as_chunks::<4>().0;
            for (a, b) in pixels.iter().zip(rgba.as_chunks::<4>().0) {
                if a[3] != b[3] {
                    return Err(format!("alpha changed {key}").into());
                }
                if a[3] == 0 {
                    continue;
                }
                for c in 0..3 {
                    let diff = a[c].abs_diff(b[c]);
                    samples += 1;
                    changed += u64::from(diff > 0);
                    worst = worst.max(diff);
                    error += u64::from(diff);
                }
            }
        }
        raw += rgba.len() as u64;
        stored += encoded.len() as u64;
        let name = key.strip_suffix(".png").ok_or("invalid source path")?;
        pack.store(&format!("{name}.rgba"), &encoded)?;
    }
    println!("JPEG visible channels: {changed}/{samples} changed, max {worst}, sum {error}");
    println!(
        "{} verified bitmaps, bytes: source PNG={total}, stored={stored}, RGBA={raw}",
        keys.len()
    );
    Ok(())
}

// Time decoding independently from pack I/O, with one warm-up pass.
fn main() -> Result<()> {
    let build = Path::new(env!("CARGO_MANIFEST_DIR")).join(".build");
    let reference = build.join("reference");
    let root = build.join("play");
    let output = root.join(content::TERRAIN);
    if std::env::args_os().len() != 1 {
        return Err("usage: pack_media".into());
    }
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
    fs::create_dir_all(output.parent().unwrap())?;
    let mut terrain = Writer::create(output)?;
    rooms(&reference, &mut terrain)?;
    terrain.finish()?;
    let mut graphics = Writer::create(root.join(content::GRAPHICS))?;
    graphics.add("vector", &fs::read(reference.join("vector.bin"))?)?;
    compile(&art, &keys, &mut graphics)?;
    graphics.finish()?;
    let mut sound = Writer::create(root.join(content::AUDIO))?;
    audio(&reference, &mut sound)?;
    sound.finish()?;
    Ok(())
}
