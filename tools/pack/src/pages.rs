//! Lay related blocks together in the native packs. A browser page is a
//! contiguous byte range of one of those packs, including the original index.
use super::{Pack, Result, content};
use content::terrain::format::Recipe;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Group {
    Boot,
    Ui,
    Props,
    Creatures,
    Scene,
    Story,
    Terrain,
    Sounds,
    Music,
}

pub(super) fn group(key: &str) -> Group {
    match key.split('/').next().unwrap() {
        "title" if key == "title/prologue.rgba" => Group::Story,
        "vector" | "title" | "cursors" | "rooms" => Group::Boot,
        "terrain" if key.starts_with("terrain/mask/") => Group::Boot,
        "terrain" => Group::Terrain,
        "hud" | "pip" | "sats" => Group::Ui,
        "creatures" => Group::Creatures,
        "details" | "skies" => Group::Scene,
        "story" => Group::Story,
        "music" => Group::Music,
        "sounds"
            if [
                "footstep",
                "metalstep",
                "lazstep",
                "fall_water",
                "button",
                "pip3",
            ]
            .iter()
            .any(|name| key[7..].starts_with(name)) =>
        {
            Group::Boot
        }
        "sounds" => Group::Sounds,
        _ => Group::Props,
    }
}

// Group stamps by first use in map order, with each region's entrance first.
#[derive(Default)]
pub(super) struct StampOrder(BTreeMap<String, (bool, usize)>);

impl StampOrder {
    pub(super) fn record(&mut self, rank: (bool, usize), bytes: &[u8]) -> Result<()> {
        let room: Recipe = postcard::from_bytes(bytes)?;
        for stamp in [room.wallpaper, room.water]
            .into_iter()
            .chain(room.details.iter().map(|d| d.stamp))
            .chain(room.objects.iter().map(|o| o.stamp))
            .chain(
                room.materials
                    .iter()
                    .flat_map(|m| m.layers.iter().map(|l| l.texture)),
            )
        {
            self.0
                .entry(format!("terrain/stamp/{}", stamp.index))
                .and_modify(|first| *first = (*first).min(rank))
                .or_insert(rank);
        }
        Ok(())
    }

    pub(super) fn order(&self, key: &str) -> (Group, Option<(bool, usize)>) {
        (group(key), self.0.get(key).copied())
    }
}

#[derive(serde::Serialize)]
struct Page {
    start: u64,
    size: usize,
    url: String,
    group: Group,
}

fn split(input: &Path, root: &Path) -> Result<Vec<Page>> {
    let pack = Pack::open(input)?;
    let bytes = fs::read(input)?;
    let mut blocks = BTreeMap::new();
    for (key, range) in pack.ranges() {
        let class = blocks.entry(range.start).or_insert((group(key), range.end));
        class.0 = class.0.min(group(key));
    }
    let stem = input.file_stem().unwrap().to_str().unwrap();
    let mut pages = vec![];
    let mut ranges: Vec<(Group, std::ops::Range<u64>)> = vec![];
    for (start, (class, end)) in blocks {
        let limit = match class {
            Group::Props | Group::Creatures | Group::Story => 256 * 1024,
            Group::Terrain | Group::Sounds => 512 * 1024,
            _ => 1024 * 1024,
        };
        if let Some((last, range)) = ranges.last_mut()
            && *last == class
            && class != Group::Music
            && end - range.start <= limit
        {
            range.end = end;
        } else {
            ranges.push((class, start..end));
        }
    }
    // Keep the directory and footer permanently available to Pack::open.
    let directory = ranges.last().unwrap().1.end;
    ranges.push((Group::Boot, directory..bytes.len() as u64));
    for (class, range) in ranges {
        let data = &bytes[range.start as usize..range.end as usize];
        let url = format!(
            "data/pages/{stem}-{}-{:08x}.rrpart",
            pages.len(),
            crc32fast::hash(data)
        );
        fs::write(root.join(&url), data)?;
        pages.push(Page {
            start: range.start,
            size: data.len(),
            url,
            group: class,
        });
    }
    println!(
        "{stem}: {} pages, {} of {} bytes at startup",
        pages.len(),
        pages
            .iter()
            .filter(|p| p.group == Group::Boot)
            .map(|p| p.size)
            .sum::<usize>(),
        bytes.len()
    );
    Ok(pages)
}

pub(super) fn export(input: &Path, site: &Path) -> Result<()> {
    fs::create_dir_all(site.join("data/pages"))?;
    let mut packs = BTreeMap::new();
    for name in [content::GRAPHICS, content::AUDIO, content::TERRAIN] {
        packs.insert(format!("data/{name}"), split(&input.join(name), site)?);
    }
    fs::write(
        site.join("pages.js"),
        format!("export default {};\n", serde_json::to_string(&packs)?),
    )?;
    Ok(())
}
