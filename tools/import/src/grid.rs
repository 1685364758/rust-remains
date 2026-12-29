//! The same editor tokens determine collision, opacity and terrain artwork.
use crate::{
    model::{TILE, Tile},
    room::Props,
    stage::Fields,
    swf::Movie,
    xml::Node,
};
use anyhow::{Context as _, Result, ensure};
use std::collections::{BTreeSet, HashMap};

pub const WIDTH: usize = 48;
pub const HEIGHT: usize = 25;

use crate::terrain::{self, DOOR, FRAME, Plane, SHELF, SOLID};

pub struct Forms<'a> {
    tokens: HashMap<String, Cell<'a>>,
    primary: HashMap<&'a str, &'a Node>,
    overlay: HashMap<&'a str, &'a Node>,
}

#[derive(Default, Clone)]
struct Cell<'a> {
    tile: Tile,
    indestructible: bool,
    ladder_frame: Option<usize>,
    front: &'a str,
    beam: &'a str,
    back: &'a str,
    lining: &'a str,
    flags: u8,
    cut: u8,
    details: Vec<(u16, bool)>,
}

pub(super) struct Grid<'a> {
    pub materials: Vec<(Plane, &'a Node)>,
    pub cells: Vec<terrain::Cell>,
    pub details: Vec<(usize, u16, bool)>,
}

fn frame_cell(room: &Node, x: usize, y: usize, solid: bool) -> bool {
    if x != 0 && x + 1 != WIDTH && y != 0 && y + 1 != HEIGHT {
        return false;
    }
    if solid {
        return true;
    }
    match room.attr("form") {
        "approach" => x + 1 == WIDTH,
        "surface" => y + 1 == HEIGHT,
        "pass" | "passroof" if x >= 11 && x + 11 < WIDTH => false,
        "roof" | "passroof" => y >= 16,
        _ => true,
    }
}

#[derive(Default)]
struct Patch {
    hp: Option<i32>,
    threshold: Option<f64>,
    opacity: Option<f32>,
    hidden: bool,
}
fn patches(data: &Node, room: &Node) -> Result<HashMap<(i32, i32), Patch>> {
    let mut patches = HashMap::new();
    for area in room
        .named("obj")
        .filter(|o| o.has("tileop") || o.has("tilehp") || o.has("tilethre"))
    {
        if data.def("obj", area.id())?.tip() != "area" {
            continue;
        }
        let x = area.int("x", 0)?;
        let y = area.int("y", 0)? + 1;
        for col in x..x + area.int("w", 2)? {
            for row in y - area.int("h", 2)?..y {
                let p = patches.entry((col, row)).or_insert_with(Patch::default);
                if area.has("tilehp") {
                    let hp = area.int("tilehp", 0)?;
                    p.hp = Some(hp);
                    // Area's concealment flag survives a later health edit.
                    p.hidden |= hp <= 1;
                }
                if area.has("tilethre") {
                    p.threshold = Some(area.num("tilethre", 0.)?);
                }
                if area.has("tileop") {
                    p.opacity = Some(area.attr("tileop").parse()?);
                }
            }
        }
    }
    Ok(patches)
}

impl<'a> Forms<'a> {
    pub fn new(data: &'a Node) -> Self {
        let (primary, overlay) = data
            .named("mat")
            .map(|m| (m.attr("id"), m))
            .partition(|(_, m)| m.attr("ed") == "1");
        Self {
            tokens: HashMap::new(),
            primary,
            overlay,
        }
    }

    // Materials and their order are fixed for a token. Water level, ladder
    // heads, perimeter walls and area overrides depend on the placement.
    fn token(&mut self, code: &str) -> Result<Cell<'a>> {
        if let Some(cell) = self.tokens.get(code) {
            return Ok(cell.clone());
        }
        let mut chars = code.chars();
        let first = chars.next().context("empty tile")?;
        let mut cell = Cell::default();
        let tile = &mut cell.tile;
        if first != '_' {
            let base = *self
                .primary
                .get(&*first.encode_utf8(&mut [0; 4]))
                .with_context(|| format!("unknown material {first}"))?;
            cell.front = base.id();
            cell.lining = base.attr("back");
            tile.mat = base.value("mat", 0)?;
            tile.cover = base.int("lurk", 0)? != 0;
            if base.int("phis", 0)? != 0 {
                cell.flags |= SOLID;
                tile.solid = true;
                tile.opacity = 1.;
                tile.hp = base.value("hp", 0.)?;
                tile.threshold = base.value("thre", 0.)?;
                cell.indestructible = base.has("indestruct");
            }
        }
        for ch in chars {
            if ch == '*' {
                tile.water = true;
                continue;
            }
            if let Some(i) = ",;:".find(ch) {
                tile.cut = (i + 1) as u8;
                tile.opacity = 0.;
                cell.cut = tile.cut * (TILE as u8 / 4);
                continue;
            }
            let form = *self
                .overlay
                .get(&*ch.encode_utf8(&mut [0; 4]))
                .with_context(|| format!("unknown overlay {ch}"))?;
            tile.opacity = u8::from(tile.solid) as f32;
            let mat = form.value("mat", 0)?;
            if mat != 0 {
                tile.mat = mat;
            }
            tile.cover |= form.int("lurk", 0)? != 0;
            tile.shelf |= form.attr("shelf") == "1";
            tile.slope = form.value("diagon", tile.slope)?;
            tile.ladder = form.value("stair", tile.ladder)?;
            if form.attr("ed") == "2" {
                cell.back = form.id();
            } else if let Some(frame) = form.get("vid") {
                if form.has("stair") {
                    cell.ladder_frame = Some(cell.details.len());
                }
                cell.details
                    .push((frame.parse()?, form.attr("rear") == "1"));
            } else if form.has("shelf") {
                cell.beam = form.id();
                cell.flags |= SHELF;
            } else {
                cell.front = form.id();
            }
        }
        // Tile.dec uses the intrinsic wall backing only on full-height
        // solids. Preserve the level designer's wall through missing corners.
        if tile.cut != 0 {
            cell.lining = "";
        }
        ensure!((-1..=1).contains(&tile.ladder), "invalid ladder in {code}");
        self.tokens.insert(code.to_owned(), cell.clone());
        Ok(cell)
    }

    fn decode(&mut self, room: &Node) -> Result<Vec<Cell<'a>>> {
        let mut cells = Vec::with_capacity(WIDTH * HEIGHT);
        let mut above = [0; WIDTH];
        let border = self.primary.get(room.attr("frame")).copied();
        let level = room.sub("options").int("wlevel", 100)?;
        for (y, row) in room.named("a").enumerate() {
            for (x, code) in row.text.split('.').enumerate() {
                ensure!(x < WIDTH, "room row {y} too long");
                let mut cell = self.token(code)?;
                let tile = &mut cell.tile;
                tile.water |= y as i32 >= level;
                if y != 0 && tile.ladder != 0 && !tile.solid && tile.ladder != above[x] {
                    tile.shelf = true;
                    if cell.flags & SHELF == 0
                        && let Some(i) = cell.ladder_frame
                    {
                        cell.flags |= SHELF;
                        cell.details[i].0 += 1;
                    }
                }
                above[x] = tile.ladder;
                if let Some(frame) = border
                    && frame_cell(room, x, y, tile.solid)
                {
                    cell.front = frame.id();
                    cell.lining = frame.attr("back");
                    cell.flags |= SOLID | FRAME;
                    tile.solid = true;
                    tile.opacity = 1.;
                    tile.mat = frame.value("mat", 0)?;
                    tile.cut = 0;
                    tile.slope = 0;
                    tile.cover = false;
                }
                cells.push(cell);
            }
            ensure!(cells.len() == (y + 1) * WIDTH, "room row {y} too short");
        }
        ensure!(cells.len() == WIDTH * HEIGHT, "invalid room height");
        Ok(cells)
    }

    pub fn tiles(&mut self, data: &Node, room: &Node, restricted: bool) -> Result<Vec<Tile>> {
        let changes = patches(data, room)?;
        let mut tiles = vec![Tile::default(); WIDTH * HEIGHT];
        for (i, cell) in self.decode(room)?.into_iter().enumerate() {
            let (x, y) = (i % WIDTH, i / WIDTH);
            let mut tile = cell.tile;
            let mut destructible =
                tile.hp > 0. && !cell.indestructible && (!restricted || tile.hp <= 500.);
            if let Some(p) = changes.get(&(x as i32, y as i32)) {
                destructible |= p.hp.is_some() || p.threshold.is_some();
                if let Some(hp) = p.hp {
                    tile.hp = hp as f32;
                    tile.threshold = tile.threshold.min(tile.hp);
                }
                if let Some(threshold) = p.threshold {
                    tile.threshold = threshold as f32;
                }
                if !tile.solid
                    && let Some(opacity) = p.opacity
                {
                    ensure!(
                        (0.0..=1.0).contains(&opacity),
                        "invalid opacity at ({x},{y})"
                    );
                    tile.opacity = opacity;
                }
                tile.fake = p.hidden;
            }
            if !destructible || cell.flags & FRAME != 0 {
                tile.hp = 0.;
            }
            tiles[(HEIGHT - 1 - y) * WIDTH + x] = tile;
        }
        Ok(tiles)
    }

    pub fn resolve(&mut self, room: &Node, scenery: &Movie, props: &Props) -> Result<Grid<'a>> {
        let mut cells = self.decode(room)?;
        for obj in room.named("obj") {
            let id = obj.attr("id");
            let Some(&spec) = props.get(id) else {
                continue;
            };
            let checkpoint = spec.attr("tip") == "checkpoint";
            let door = spec.get("door").is_some();
            if !checkpoint && !door {
                continue;
            }
            let x = obj.attr("x").parse::<usize>()?;
            let y = obj.attr("y").parse::<usize>()?;
            let size = spec.get("size").unwrap_or("1").parse::<usize>()?;
            let end = (x + size).min(WIDTH);
            ensure!(
                x <= end && y < HEIGHT,
                "invalid cell anchor for {id} at ({x},{y})"
            );
            if checkpoint && y + 1 < HEIGHT {
                let start = (y + 1) * WIDTH;
                for cell in &mut cells[start + x..start + end] {
                    cell.flags |= SHELF;
                }
            }
            if door {
                let n = scenery.symbols[&format!("vis{id}")];
                let [_, _, top, bottom] = scenery.bounds(n, true)?;
                let height =
                    (spec.value("scy", bottom - top)? / f64::from(TILE)).round_ties_even() as usize;
                let closed = obj.attr("open") != "1" && spec.get("phis").unwrap_or("1") == "1";
                for row in (y + 1).saturating_sub(height)..=y {
                    let start = row * WIDTH;
                    for cell in &mut cells[start + x..start + end] {
                        cell.front = "";
                        cell.lining = "";
                        cell.flags = (cell.flags & SHELF) | DOOR | u8::from(closed);
                    }
                }
            }
        }
        let mut keys = BTreeSet::new();
        for cell in &cells {
            keys.extend([
                (Plane::Ground, cell.front),
                (Plane::Rear, cell.beam),
                (Plane::Wall, cell.back),
                (Plane::Lining, cell.lining),
            ]);
        }
        let mut materials = Vec::new();
        let mut ids = HashMap::new();
        for (plane, key) in keys.into_iter().filter(|(_, id)| !id.is_empty()) {
            let forms = if plane == Plane::Ground {
                &self.primary
            } else {
                &self.overlay
            };
            let node = forms
                .get(key)
                .with_context(|| format!("unknown material {key}"))?;
            materials.push((plane, *node));
            ids.insert((plane, key), u8::try_from(materials.len())?);
        }
        let index = |plane, key: &str| {
            if key.is_empty() {
                0
            } else {
                ids[&(plane, key)]
            }
        };
        let mut details = Vec::new();
        // Detail overlays are painted column-first in Grafon.
        for x in 0..WIDTH {
            for i in (x..cells.len()).step_by(WIDTH) {
                for &(frame, rear) in &cells[i].details {
                    details.push((i, frame, rear));
                }
            }
        }
        let cells = cells
            .iter()
            .map(|c| terrain::Cell {
                front: index(Plane::Ground, c.front),
                beam: index(Plane::Rear, c.beam),
                back: index(Plane::Wall, c.back),
                lining: index(Plane::Lining, c.lining),
                cut: c.cut,
                flags: c.flags,
            })
            .collect();
        Ok(Grid {
            materials,
            cells,
            details,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ladder_head_and_cut_wall_keep_their_authored_layers() -> Result<()> {
        let data = crate::xml::parse(
            "<all><mat id='A' ed='1' phis='1' back='B'/><mat id='r' ed='2'/><mat id='l' vid='10' stair='1'/></all>",
        )?;
        let mut forms = Forms::new(&data);
        let mut room = Node::default();
        for y in 0..HEIGHT {
            let mut line = ["_"; WIDTH];
            line[0] = if y == 0 { "Ar" } else { "Ar;" };
            line[1] = if y == 0 { "_" } else { "_l" };
            room.children.push(Node {
                tag: "a".into(),
                text: line.join("."),
                ..Node::default()
            });
        }
        let grid = forms.decode(&room)?;
        assert_eq!((grid[0].back, grid[0].lining), ("r", "B"));
        assert_eq!(grid[WIDTH].lining, "");
        assert_eq!((grid[WIDTH].back, grid[WIDTH].cut), ("r", 20));
        assert_eq!(grid[WIDTH + 1].details, [(11, false)]);
        assert!(grid[WIDTH + 1].tile.shelf && !grid[2 * WIDTH + 1].tile.shelf);
        assert_eq!(grid[WIDTH].tile.cut, 2);
        assert_eq!(grid[2 * WIDTH + 1].details, [(10, false)]);
        Ok(())
    }
}
