//! Physical outlines of the unlit mine clips (frame 2, source pixels, Y up).
//! The warning flash extends far outside the metal and never supports a load.
use super::*;

pub struct Shell {
    pub size: Vec2,
    /// Vector registration point relative to the center of the physical bounds.
    pub origin: Vec2,
    points: &'static [[f32; 2]],
}

impl Shell {
    const fn new(points: &'static [[f32; 2]]) -> Self {
        let [mut x0, mut y0] = points[0];
        let [mut x1, mut y1] = points[0];
        let mut i = 1;
        while i < points.len() {
            let [x, y] = points[i];
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            i += 1;
        }
        Self {
            size: vec2((x1 - x0) / TILE, (y1 - y0) / TILE),
            origin: vec2(-(x0 + x1) / (2. * TILE), -(y0 + y1) / (2. * TILE)),
            points,
        }
    }

    pub fn vertices(&self) -> impl Iterator<Item = Vec2> {
        self.points
            .iter()
            .map(|&p| Vec2::from(p) / TILE + self.origin)
    }
}

// The first two points are the flat base. Keep the raised cap and shoulders
// so that offset stacks touch at their actual points of contact.
#[rustfmt::skip]
pub fn shell(id: &str) -> &'static Shell {
    const STANDARD: Shell = Shell::new(&[
        [-15., -4.625], [15., -4.625], [15., 5.425], [0.725, 9.075], [-15., 5.425],
    ]);
    const LOW: Shell = Shell::new(&[
        [-15., -4.625], [15., -4.625], [15., 5.425], [6.025, 7.875], [2.175, 7.875], [-15., 5.425],
    ]);
    const ENERGY: Shell = Shell::new(&[
        [-15., -4.625], [15., -4.625], [15., 5.425], [0.325, 9.025], [-15., 5.425],
    ]);
    const BALE: Shell = Shell::new(&[
        [-15., -4.625], [15., -4.625], [15., 5.425], [9.325, 9.375],
        [0.225, 12.275], [-8.925, 9.375], [-15., 5.425],
    ]);
    const REMOTE: Shell = Shell::new(&[
        [-14.175, 0.175], [13.275, 0.175], [13.275, 12.925],
        [7.825, 21.425], [7.025, 22.225], [-14.175, 12.975],
    ]);
    match id {
        "hmine" | "cryomine" => &LOW,
        "plamine" | "impmine" => &ENERGY,
        "balemine" => &BALE,
        "x37" => &REMOTE,
        _ => &STANDARD,
    }
}
