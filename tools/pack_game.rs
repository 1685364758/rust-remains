//! Compile one set of verified source tables into the shared game pack
//! and a separate pack for each language. No loose runtime tables are staged.
use rust_remains::{
    content::{self, Pack, Writer},
    pip_data::PipData,
    room::TILE,
    story::data::Programs,
};
use serde::de::DeserializeOwned;
use std::{error::Error, fs, io::Read, path::Path};

#[path = "pack_game/bestiary.rs"]
mod bestiary;
#[path = "pack_game/consumables.rs"]
mod consumables;
#[path = "pack_game/creature.rs"]
mod creature;
#[path = "pack_game/inventory.rs"]
mod inventory;
#[path = "pack_game/pip.rs"]
mod pip;
#[path = "pack_game/presentation.rs"]
mod presentation;
#[path = "pack_game/pulse.rs"]
mod pulse;
#[path = "pack_game/quests.rs"]
mod quests;
#[path = "pack_game/scene.rs"]
mod scene;
#[path = "pack_game/story.rs"]
mod story;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

// A standalone edition owns every line. The original tables still describe
// bindings, portraits, text styles and the order of dialogue.
enum Wording {
    Staged,
    Chinese(std::collections::BTreeMap<String, String>),
}

impl Wording {
    fn load(code: &str, draft: Option<&Path>) -> Result<Self> {
        if code != "zh" {
            if draft.is_some() {
                return Err("drafts require --lang zh".into());
            }
            return Ok(Self::Staged);
        }
        let published = Path::new(env!("CARGO_MANIFEST_DIR")).join("content/lang/zh.csv");
        let mut lines = std::collections::BTreeMap::new();
        for (kind, id, text) in read::<(String, String, String)>(draft.unwrap_or(&published))? {
            let key = format!("{kind}/{id}");
            if lines.insert(key.clone(), text).is_some() {
                return Err(format!("duplicate Chinese translation: {key}").into());
            }
        }
        Ok(Self::Chinese(lines))
    }

    fn optional(&mut self, key: &str, staged: Option<String>) -> Option<String> {
        match self {
            Self::Staged => staged,
            Self::Chinese(lines) => lines.remove(key),
        }
    }

    fn line(&mut self, key: &str, staged: String) -> Result<String> {
        self.optional(key, Some(staged))
            .ok_or_else(|| format!("missing Chinese translation: {key}").into())
    }
}

fn read<T: DeserializeOwned>(file: &Path) -> Result<Vec<T>> {
    let mut reader =
        csv::Reader::from_path(file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(reader.deserialize().collect::<csv::Result<_>>()?)
}

// Only the PNG header is needed to check sprite bounds.
fn dimensions(file: &Path) -> Result<[u32; 2]> {
    let mut bytes = [0; 24];
    fs::File::open(file)
        .and_then(|mut stream| stream.read_exact(&mut bytes))
        .map_err(|e| format!("{}: {e}", file.display()))?;
    if &bytes[..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return Err(format!("invalid image: {}", file.display()).into());
    }
    Ok([16, 20].map(|i| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap())))
}

// A pickup's screen glow may extend well outside its physical outline.
// All sources of the same drop must agree on the size, including saves.
#[derive(Default)]
struct PickupSizes(std::collections::BTreeMap<String, [f32; 2]>);

impl PickupSizes {
    fn get(&self, id: &str) -> Result<[f32; 2]> {
        self.0
            .get(id)
            .copied()
            .ok_or_else(|| format!("missing pickup dimensions for {id}").into())
    }
}

fn write_language(
    source: &Path,
    output: &Path,
    code: &str,
    programs: &Programs,
    pip: &PipData,
    draft: Option<&Path>,
) -> Result<()> {
    let mut wording = Wording::load(code, draft)?;
    let ui = presentation::language(&source.join("scene"), code, &pip.quick_items, &mut wording)?;
    let texts = story::language(
        &source.join(format!("story/{code}.csv")),
        programs,
        &mut wording,
    )?;
    if let Wording::Chinese(lines) = wording
        && let Some(key) = lines.keys().next()
    {
        return Err(format!("unknown Chinese translation: {key}").into());
    }
    fs::create_dir_all(output.join("lang"))?;
    let mut language = Writer::create(output.join(content::language_path(code)))?;
    language.add("ui", &postcard::to_allocvec(&ui)?)?;
    language.add("story", &postcard::to_allocvec(&texts)?)?;
    language.finish()?;
    println!(
        "{code}: {} tutorial strings and conversations",
        texts.lines.len()
    );
    Ok(())
}

fn main() -> Result<()> {
    let build = Path::new(env!("CARGO_MANIFEST_DIR")).join(".build");
    let source = build.join("reference");
    let output = build.join("play");
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [flag, code, rest @ ..] if flag == "--lang" && rest.len() <= 1 => {
            let code = content::language_code(code).ok_or("unsupported language")?;
            let game = Pack::game(&output)?;
            return write_language(
                &source,
                &output,
                code,
                &game.decode("story")?,
                &game.decode("pip")?,
                rest.first().map(Path::new),
            );
        }
        _ => return Err("usage: pack_game [--lang CODE [CATALOG.csv]]".into()),
    }

    let scene = source.join("scene");
    let art = source.join("art");
    let sounds = source.join("audio/sounds");
    let quick = read::<String>(&scene.join("quick.csv"))?;
    fs::create_dir_all(&output)?;

    let mut game = Writer::create(output.join(content::GAMEPLAY))?;
    let catalog = inventory::compile(&source, &mut game)?;
    let (mut pip, pickups) = pip::compile(&scene, &art, &sounds, &catalog, &quick)?;
    let programs = story::compile(&source, &sounds, &pip)?;
    game.add(
        "title",
        &postcard::to_allocvec(&presentation::title(&art.join("title"))?)?,
    )?;
    game.add("story", &postcard::to_allocvec(&programs)?)?;
    game.add(
        "creatures",
        &creature::compile(&scene, &art, &sounds, &pip)?,
    )?;
    game.add("pulse", &pulse::compile(&source.join("pulse"), &art)?)?;
    game.add(
        "hud",
        &postcard::to_allocvec(&presentation::layout(&art, &quick)?)?,
    )?;
    game.add(
        "hazards",
        &postcard::to_allocvec(&presentation::hazards(&art)?)?,
    )?;
    scene::compile(&scene, &art, &pickups, &mut pip, &mut game)?;
    pip.pickup_sizes = pickups.0;
    game.add("pip", &postcard::to_allocvec(&pip)?)?;
    game.finish()?;

    for code in content::LANGUAGES {
        write_language(&source, &output, code, &programs, &pip, None)?;
    }
    #[cfg(feature = "client")]
    rust_remains::play::save::write_debug_save(&output, &catalog, &pip)?;
    Ok(())
}
