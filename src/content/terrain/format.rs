//! Shared postcard layout for imported room art and the terrain renderer.
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Copy, Hash, Serialize, Deserialize, PartialEq, Eq)]
pub struct Stamp {
    pub index: u32,
    pub width: usize,
    pub height: usize,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Object {
    pub kind: Kind,
    // Bit 0 is the authored frame, bits 1 and 2 select allon and alloff.
    pub states: u8,
    pub stamp: Stamp,
    pub x: i32,
    pub y: i32,
    pub mirror_x: Option<i32>,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum Kind {
    Back,
    Erase,
    Light,
    Near,
    Cutout,
    Lamp,
    CutoutOverlay,
    BackMultiply,
    Haze,
}

#[derive(Serialize, Deserialize)]
pub struct Detail {
    pub index: usize,
    pub rear: bool,
    pub stamp: Stamp,
    pub dx: i32,
    pub dy: i32,
}

#[derive(Serialize, Deserialize)]
pub struct Recipe {
    pub width: usize,
    pub height: usize,
    pub wallpaper: Stamp,
    pub form: u8,
    pub water: Stamp,
    pub darkness: u8,
    pub sky: bool,
    pub transparent: bool,
    pub tint: [f64; 3],
    pub cells: Vec<Cell>,
    pub materials: Vec<Material>,
    pub details: Vec<Detail>,
    pub objects: Vec<Object>,
}

pub const SOLID: u8 = 1;
pub const SHELF: u8 = 2;
pub const DOOR: u8 = 4;
pub const FRAME: u8 = 8;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Cell {
    // Material numbers start at one. A framed cell keeps its authored
    // backing and beam until the generated passages are known.
    pub front: u8,
    pub beam: u8,
    pub back: u8,
    /// Backing under the solid, including its joins to exposed walls.
    pub lining: u8,
    pub cut: u8,
    pub flags: u8,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Plane {
    Wall,
    Ground,
    Lining,
    Rear,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash)]
pub enum Part {
    Main,
    Border,
    Floor,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash)]
pub struct Fill {
    pub texture: Stamp,
    pub mask: u8,
    pub part: Part,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash)]
pub struct Material {
    pub plane: Plane,
    pub effect: Effect,
    pub layers: Vec<Fill>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Clip {
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Effect {
    None,
    Cont,
    ContMetal,
    ContTh,
    Potek,
    Dyrka,
    Cloud,
    Plitka,
}
