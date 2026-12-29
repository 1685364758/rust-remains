//! Extract the common gameplay, room and dialogue tables from the DLC.
use crate::{
    Context,
    xml::{self, Node},
};
use anyhow::{Context as _, Result, bail, ensure};
use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::Path,
    sync::LazyLock,
};

pub(crate) type Row = Vec<String>;
macro_rules! row {
    ($($val:expr),* $(,)?) => {vec![$(($val).to_string()),*]};
}

pub(crate) use row;

pub(crate) fn write(
    dir: &Path,
    name: &str,
    header: &str,
    rows: impl IntoIterator<Item = Row>,
) -> Result<()> {
    let file = dir.join(format!("{name}.csv"));
    let mut writer = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_path(&file)
        .with_context(|| file.display().to_string())?;
    writer.write_record(header.split_whitespace())?;
    for row in rows {
        writer
            .write_record(row)
            .with_context(|| file.display().to_string())?
    }
    writer.flush()?;
    Ok(())
}
pub(crate) fn flag(value: bool) -> u8 {
    u8::from(value)
}
// A floating-point column can also contain integer sentinels. Preserve the
// distinction when the source explicitly converts a number to floating point.
pub(crate) fn real(value: f64) -> String {
    format!("{value:?}")
}
pub(crate) fn has_alternate(n: &Node) -> bool {
    n.tag == "weapon" && n.tip() != "0" && n.named("char").nth(1).is_some()
}
fn base_id(name: &str) -> &str {
    name.split_once('^').map_or(name, |t| t.0)
}
fn split_id(name: &str) -> Result<(&str, usize)> {
    match name.split_once('^') {
        Some((id, tier)) => Ok((
            id,
            tier.parse()
                .with_context(|| format!("invalid variant {name}"))?,
        )),
        None => Ok((name, 0)),
    }
}
fn words(items: &str) -> impl Iterator<Item = &str> {
    items.split_whitespace()
}
fn one_of(value: &str, options: &str) -> bool {
    words(options).any(|v| v == value)
}

static EMPTY: LazyLock<Node> = LazyLock::new(Node::default);
/// Typed access to optional XML fields. The zero and one defaults remain
/// strings so authored spellings (for example "1.0") survive CSV export.
pub(crate) trait Fields {
    fn has(&self, k: &str) -> bool;
    fn id(&self) -> &str;
    fn tip(&self) -> &str;
    fn or<'a>(&'a self, k: &str, default: &'a str) -> &'a str;
    fn z(&self, k: &str) -> &str;
    fn one(&self, k: &str) -> &str;
    fn num(&self, k: &str, default: f64) -> Result<f64>;
    fn int(&self, k: &str, default: i32) -> Result<i32>;
    fn sub(&self, tag: &str) -> &Node;
    fn find(&self, tag: &str, id: &str) -> Option<&Node>;
    fn def(&self, tag: &str, id: &str) -> Result<&Node>;
    fn text(&self, tag: &str) -> &str;
    fn set(&mut self, k: &str, v: impl ToString);
    fn has_only(&self, keys: &str) -> bool;
}
impl Fields for Node {
    fn has(&self, k: &str) -> bool {
        self.attrs.contains_key(k)
    }
    fn id(&self) -> &str {
        self.attr("id")
    }
    fn tip(&self) -> &str {
        self.attr("tip")
    }
    fn or<'a>(&'a self, k: &str, default: &'a str) -> &'a str {
        self.get(k).unwrap_or(default)
    }
    fn z(&self, k: &str) -> &str {
        self.or(k, "0")
    }
    fn one(&self, k: &str) -> &str {
        self.or(k, "1")
    }
    fn num(&self, k: &str, default: f64) -> Result<f64> {
        self.value(k, default)
    }
    fn int(&self, k: &str, default: i32) -> Result<i32> {
        self.value(k, default)
    }
    fn sub(&self, tag: &str) -> &Node {
        self.child(tag).unwrap_or(&EMPTY)
    }
    fn find(&self, tag: &str, id: &str) -> Option<&Node> {
        self.children.iter().find(|n| n.tag == tag && n.id() == id)
    }
    fn def(&self, tag: &str, id: &str) -> Result<&Node> {
        self.find(tag, id)
            .with_context(|| format!("missing {tag} {id}"))
    }
    fn text(&self, tag: &str) -> &str {
        &self.sub(tag).text
    }
    fn set(&mut self, k: &str, v: impl ToString) {
        self.attrs.insert(k.to_owned(), v.to_string());
    }
    fn has_only(&self, keys: &str) -> bool {
        self.attrs.keys().all(|k| one_of(k, keys))
    }
}
pub(crate) fn overlay<'a>(rows: impl IntoIterator<Item = &'a Node>) -> Node {
    let mut merged = Node::default();
    for row in rows {
        merged.attrs.extend(row.attrs.clone());
    }
    merged
}
type Key = (String, String);
type Keys = HashSet<Key>;
type Entries = BTreeMap<Key, (String, String)>;
fn key(kind: &str, id: impl ToString) -> Key {
    (kind.to_owned(), id.to_string())
}
fn add(keys: &mut Keys, kind: &str, names: &str) {
    keys.extend(words(names).map(|s| key(kind, s)))
}
fn put(entries: &mut Entries, kind: &str, id: impl ToString, text: impl ToString) {
    entries.insert(key(kind, id), (text.to_string(), String::new()));
}

mod inventory;
mod language;
mod loot;
mod population;
mod progress;
mod props;
mod quests;
mod rooms;
mod story;
mod terrain;
mod weapons;

pub use inventory::{droppable, quick_items};
pub use loot::{COMMANDER_GEAR, loot_art_ids};
pub use population::{
    ALICORNS, BLOAT_KING, COMMANDERS, CREATURES, ENCLAVE, MERCENARIES, SLIMES, SPECIES, placement,
    unit_layers,
};
pub use terrain::{Room, art_variants, open_air, selection, sky_for, trial_nodes};
pub use weapons::{direct_weapons, variants};

const LANGUAGES: [&str; 3] = ["zh", "en", "ru"];

struct World<'a> {
    data: &'a Node,
    game: &'a Node,
    rooms: Vec<Room<'a>>,
    lands: IndexMap<&'a str, &'a Node>,
    variants: HashMap<&'a str, &'a str>,
    catalogs: IndexMap<&'static str, language::Catalog>,
    language_names: Node,
}
impl<'a> World<'a> {
    fn load(cx: &Context, data: &'a Node, game: &'a Node) -> Result<Self> {
        let mut rooms = selection(cx, data, game)?;
        quests::bind_trials(game, &mut rooms);
        let mut lands: IndexMap<_, _> = rooms.iter().map(|r| (r.land.id(), r.land)).collect();
        let mut variants = HashMap::new();
        // Several missions can reuse one set of room templates.
        for base in lands
            .values()
            .copied()
            .filter(|l| l.has("rnd"))
            .collect::<Vec<_>>()
        {
            for land in game
                .named("land")
                .filter(|n| n.has("rnd") && n.attr("file") == base.attr("file"))
            {
                if !lands.contains_key(land.id()) {
                    lands.insert(land.id(), land);
                    variants.insert(land.id(), base.id());
                }
            }
        }
        Ok(Self {
            data,
            game,
            rooms,
            lands,
            variants,
            catalogs: LANGUAGES
                .into_iter()
                .map(|lang| Ok((lang, language::Catalog::load(cx, lang)?)))
                .collect::<Result<_>>()?,
            language_names: xml::read(cx.input.join("lang.xml"))?,
        })
    }
    fn trials(&self) -> Result<Vec<&'a Node>> {
        let mut trials: Vec<_> = self.lands.values().flat_map(|l| trial_nodes(l)).collect();
        for id in self.rooms.iter().filter_map(|r| r.room.get("fixed_trial")) {
            trials.push(
                self.game
                    .named("land")
                    .find_map(|l| l.find("prob", id))
                    .with_context(|| format!("unknown trial {id}"))?,
            );
        }
        Ok(trials)
    }
}

pub type Residents = BTreeSet<(String, bool)>;

pub fn run<'a>(cx: &Context, assets: &'a crate::Assets) -> Result<(Vec<Room<'a>>, Residents)> {
    let crate::Assets { ui, data, game } = assets;
    let world = World::load(cx, data, game)?;
    let out = cx.out.join("scene");
    fs::create_dir_all(&out)?;
    inventory::audit(&cx.out, data, ui)?;
    let mut keys = Keys::new();
    let en = &world.catalogs["en"].root;
    let pools = language::elite_names(en, &mut Entries::new())?;
    let guide = progress::stage(&out, data, &mut keys)?;
    inventory::stage(&out, &world, &mut keys)?;
    weapons::stage(&out, data, game)?;
    loot::stage(&out, &world, &mut keys)?;
    let quests = quests::stage(&out, &world, &mut keys)?;
    let (encounters, residents) = rooms::stage(cx, &out, &world, &pools, en, &mut keys)?;
    language::stage(&out, &world, keys, &guide, &quests, &encounters, &pools)?;
    story::stage(cx, &world, &quests, en, ui)?;
    Ok((world.rooms, residents))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encounter_templates_keep_mine_species_and_defer_experience() -> Result<()> {
        let data = xml::parse(
            "<all><obj id='mine' cl='Mine' tip='unit'/><weapon id='hmine'><char expl='3'/></weapon><obj id='check' tip='checkpoint'/></all>",
        )?;
        let room = xml::parse("<room><obj id='mine' code='a'/><obj id='check' code='b'/></room>")?;
        let places = loot::placements(&data, &room)?;
        let land = xml::parse("<land id='camp'><options xp='40'/></land>")?;
        for (source, reward) in [(&*EMPTY, 0), (&land, 120)] {
            let scene = props::Placements {
                data: &data,
                land: source,
                room: &room,
                pools: &props::NamePools::new(),
                object_names: &HashSet::new(),
            };
            let props = scene.compile(&places)?;
            assert_eq!(props[0].species, "hmine");
            assert_eq!(props[1].xp, reward);
        }
        Ok(())
    }

    #[test]
    fn trial_discovery_rebinds_only_an_unambiguous_foreign_group() -> Result<()> {
        let game = xml::parse(
            "<game><quest id='x' empl='npc'><q collect='a'/></quest><quest id='y' empl='npc'><q collect='b'/></quest></game>",
        )?;
        let mut rooms = vec![];
        for group in ["a", "b", "c"] {
            let room = xml::parse(&format!(
                "<room><obj qid='{group}'><scr><s act='quest' val='x'/><s act='stage' val='y'/></scr></obj></room>"
            ))?;
            rooms.push(Room {
                land: &EMPTY,
                room,
                key: group.into(),
            });
        }
        quests::bind_trials(&game, &mut rooms);
        let accepted: Vec<_> = rooms
            .iter()
            .map(|r| r.room.sub("obj").sub("scr").sub("s").attr("val"))
            .collect();
        assert_eq!(accepted, ["x", "y", "x"]);
        Ok(())
    }

    #[test]
    fn repeated_weapon_sections_overlay_only_the_requested_tier() -> Result<()> {
        let w = xml::parse(
            "<weapon><vis id='base' scale='1'/><vis id='alt'/><vis scale='2'/></weapon>",
        )?;
        let first = variants(&w, "vis", 1);
        let second = variants(&w, "vis", 2);
        assert_eq!((first.id(), first.attr("scale")), ("alt", "1"));
        assert_eq!((second.id(), second.attr("scale")), ("base", "2"));
        Ok(())
    }
}
