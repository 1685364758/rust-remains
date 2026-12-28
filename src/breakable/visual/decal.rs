//! Grafon.dyrka and Grafon.tileDie use independent erase and ink layers.
//! Atlas indices follow write_debris. Only the selected frames and inverse
//! transform survive the contact, so revisits never reroll the damage art.
use super::*;

// Atlas ranges are exclusive. The original projectile's nominal damage
// type alone cannot distinguish the three plasma marks or two laser sizes.
const HOLE: u8 = 0;
const FRACTURE: std::ops::Range<u8> = 1..4;
const PUNCH: std::ops::Range<u8> = 4..8;
pub(super) const BURN: u8 = 8;
const MELT_MASK: u8 = 9;
pub(super) const MELT_RIM: u8 = 10;
const METAL: u8 = 11;
const DENT: std::ops::Range<u8> = 12..15;
const PUNCTURE: u8 = 15;
const BULLET: std::ops::Range<u8> = 16..21;
const EXPLOSION: std::ops::Range<u8> = 21..26;
const WOOD: std::ops::Range<u8> = 26..29;
const SOOT: u8 = 29;
const LASER: u8 = 30;
const SURFACE_PLASMA: std::ops::Range<u8> = 31..34;
const ETCH: u8 = 34;
const PLASMA: u8 = 35;
const BLUE: u8 = 36;
const PINK: u8 = 37;
const CRYO: u8 = 38;
const PLASMA_BLAST: std::ops::Range<u8> = 39..44;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Stamp {
    pub ink: u8,
    pub erase: Option<u8>,
    pub hard_light: bool,
    // Complex multiplication maps a destination pixel to the source.
    inverse: Vec2,
}

/// The atlas reserves the same square for every frame, including pinholes.
/// Cache the opaque extent once, at first use, for cropping and relighting.
pub(super) struct Bounds([i32; 44]);

pub(super) fn atlas(frame: u8) -> IVec2 {
    ivec2(i32::from(frame % 4), i32::from(frame / 4)) * DECAL
}

impl Bounds {
    pub fn scan(masks: &Pixels) -> Self {
        Self(std::array::from_fn(|frame| {
            let origin = atlas(frame as u8);
            let mut radius = 0;
            for y in 0..DECAL {
                for x in 0..DECAL {
                    if masks.pixel(origin + ivec2(x, y))[3] != 0 {
                        // Include both edges of the outermost opaque texel.
                        let edge = x.min(y).min(DECAL - 1 - x).min(DECAL - 1 - y);
                        radius = radius.max(DECAL / 2 - edge);
                    }
                }
            }
            radius
        }))
    }

    pub fn radius(&self, mark: &Mark, pad: i32) -> i32 {
        if mark.opening {
            return CELL / 2 + pad;
        }
        let stamp = mark.stamp;
        let radius = |frame| stamp.radius(self.0[usize::from(frame)]);
        let ink = radius(stamp.ink);
        stamp.erase.map_or(ink, |mask| ink.max(radius(mask) + pad))
    }
}

impl Stamp {
    pub fn opening() -> Self {
        Self {
            ink: HOLE,
            erase: Some(HOLE),
            hard_light: false,
            inverse: Vec2::X,
        }
    }

    pub fn same_print(self, other: Self) -> bool {
        self.erase == other.erase && self.ink == other.ink && self.hard_light == other.hard_light
    }

    pub fn hole(tile: Tile, flash: Option<Flash>) -> Self {
        let (ink, erase) = match flash {
            Some(Flash::Melt) => (MELT_RIM, MELT_MASK),
            Some(Flash::Burn) => (BURN, HOLE),
            _ if tile.fake => (BURN, HOLE),
            _ => (fastrand::u8(FRACTURE), HOLE),
        };
        Self {
            ink,
            erase: Some(erase),
            hard_light: true,
            inverse: Vec2::X,
        }
    }

    fn contact(material: u8, tip: u8, soft: bool, ratio: f32) -> Option<Self> {
        let mut scale = 0.5 + fastrand::f32() * 0.5;
        let mut angle = std::f32::consts::TAU * fastrand::f32();
        let mut erase = None;
        let mut hard_light = false;
        let ink = match (material, tip) {
            (0, _) | (_, 0) => return None,
            (1, 1..=6) => METAL,
            (1, 9) if !soft && fastrand::f32() * 0.5 < ratio => fastrand::u8(DENT),
            (2 | 3 | 4 | 6, 1..=3) => {
                scale += f32::from(tip - 1) * 0.5;
                if material == 3 {
                    erase = Some(PUNCTURE);
                    angle = 0.;
                    fastrand::u8(WOOD)
                } else {
                    if tip > 1 && fastrand::bool() {
                        erase = Some(PUNCTURE);
                    }
                    fastrand::u8(BULLET)
                }
            }
            (2 | 3 | 4 | 6, 4..=6) if !soft => {
                scale += f32::from(tip - 4) * 0.5;
                fastrand::u8(PUNCH)
            }
            (2 | 3 | 4 | 6, 9) if !soft && fastrand::f32() * 0.5 < ratio => fastrand::u8(EXPLOSION),
            (_, 11) if fastrand::f32() < 0.1 => SOOT,
            (_, 12 | 13) => {
                hard_light = true;
                if tip == 13 {
                    scale *= 0.6;
                }
                if soft && fastrand::f32() * 0.2 > ratio {
                    SOOT
                } else {
                    LASER
                }
            }
            (_, 15..=17) => {
                hard_light = true;
                if !soft {
                    erase = Some(ETCH);
                    match tip {
                        15 => PLASMA,
                        16 => BLUE,
                        _ => PINK,
                    }
                } else if tip == 15 {
                    fastrand::u8(SURFACE_PLASMA)
                } else {
                    SOOT
                }
            }
            (_, 18) => {
                hard_light = true;
                CRYO
            }
            (_, 19) if !soft && fastrand::f32() * 0.5 < ratio => fastrand::u8(PLASMA_BLAST),
            _ => return None,
        };
        Some(Self {
            ink,
            erase,
            hard_light,
            inverse: Vec2::from_angle(-angle) / scale,
        })
    }

    pub fn source(self, offset: IVec2) -> Option<IVec2> {
        let half = IVec2::splat(DECAL / 2);
        if self.inverse == Vec2::X {
            return Some(offset + half);
        }
        let center = (DECAL as f32 - 1.) * 0.5;
        let p = (self.inverse.rotate(offset.as_vec2() + 0.5) + center)
            .round()
            .as_ivec2();
        (p.min_element() >= 0 && p.max_element() < DECAL).then_some(p)
    }

    fn radius(self, extent: i32) -> i32 {
        if self.inverse == Vec2::X {
            return extent;
        }
        // The atlas cells are square. Account for both scaling and rotation.
        let v = self.inverse.abs();
        (extent as f32 * (v.x + v.y) / v.length_squared()).ceil() as i32
    }
}

impl Impact {
    pub(super) fn stamp(&self) -> Option<Stamp> {
        if self.tile.door.is_some() {
            return None;
        }
        if self.tile.broken {
            Some(Stamp::hole(self.tile, self.flash_kind()))
        } else {
            Stamp::contact(self.tile.mat, self.decal, self.soft, self.ratio)
        }
    }
}

#[test]
fn surface_marks_keep_their_own_masks_and_materials() {
    let wood = Stamp::contact(3, 1, false, 1.).unwrap();
    assert!(WOOD.contains(&wood.ink));
    assert_eq!(wood.erase, Some(PUNCTURE));
    assert_eq!(wood.inverse.y, 0.);
    let metal = Stamp::contact(1, 5, true, 0.).unwrap();
    assert_eq!((metal.ink, metal.erase), (METAL, None));
    assert!(Stamp::contact(2, 4, true, 0.).is_none());
    assert_eq!(Stamp::contact(2, 12, false, 1.).unwrap().ink, LASER);
    for (tip, ink) in [(15, PLASMA), (16, BLUE), (17, PINK)] {
        let mark = Stamp::contact(2, tip, false, 1.).unwrap();
        assert_eq!((mark.ink, mark.erase), (ink, Some(ETCH)));
        assert_eq!(Stamp::contact(2, tip, true, 0.).unwrap().erase, None);
        assert!(mark.source(IVec2::ZERO).is_some());
        assert!(mark.source(IVec2::splat(DECAL)).is_none());
    }
}
