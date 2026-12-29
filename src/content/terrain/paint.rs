//! Integer compositing in the source artwork's straight-alpha sRGB space.

pub(super) use super::alpha::{Color, mix, over};

const BLOCK: usize = 32;

#[inline]
pub(super) fn over_span(target: &mut [Color], source: &[Color]) {
    for (dst, &src) in target.iter_mut().zip(source) {
        over(dst, src);
    }
}

#[inline]
pub(super) fn opaque(pixels: &[Color]) -> bool {
    pixels
        .iter()
        .fold(u32::MAX, |a, &c| a & u32::from_le_bytes(c))
        >> 24
        == 255
}

fn hard_light(base: u8, light: u8) -> u8 {
    let (base, light) = (u16::from(base), u16::from(light));
    if light < 128 {
        (base * light / 127) as u8
    } else {
        (255 - (255 - base) * (255 - light) / 127) as u8
    }
}

pub(super) fn overlay(base: u8, src: u8) -> u8 {
    hard_light(src, base)
}

pub(super) fn multiply(base: u8, src: u8) -> u8 {
    mix(0, base, src)
}

#[inline]
pub(super) fn blend(dst: &mut Color, mut src: Color, channel: impl Fn(u8, u8) -> u8) {
    if src[3] == 0 {
        return;
    }
    for c in 0..3 {
        let color = channel(dst[c], src[c]);
        src[c] = if dst[3] == 255 {
            color
        } else {
            mix(src[c], color, dst[3])
        };
    }
    over(dst, src);
}

// Decorations in front of the cast shadow also mask its later removal.
pub(super) fn cover(back: &mut [Color], layer: &[Color], recovery: &mut [[u8; 3]]) {
    for ((pixels, lights), block) in back
        .chunks_mut(BLOCK)
        .zip(recovery.chunks_mut(BLOCK))
        .zip(layer.chunks(BLOCK))
    {
        if block == [[0; 4]; BLOCK] {
            continue;
        }
        for ((dst, gain), &src) in pixels.iter_mut().zip(lights).zip(block) {
            if src[3] != 0 {
                over(dst, src);
                *gain = gain.map(|v| mix(v, 0, src[3]));
            }
        }
    }
}

pub(super) struct Palette {
    channels: [[u8; 256]; 3],
    identity: bool,
}

impl Palette {
    pub fn new(rgb: [f64; 3], gain: f64) -> Self {
        let channels =
            rgb.map(|c| std::array::from_fn(|i| (i as f64 * (c * gain)).round_ties_even() as u8));
        Self {
            channels,
            identity: rgb == [1.; 3] && gain == 1.,
        }
    }

    #[inline]
    fn tint(&self, mut px: Color) -> Color {
        for (v, lut) in px.iter_mut().zip(&self.channels) {
            *v = lut[*v as usize];
        }
        px
    }

    pub fn apply(&self, pixels: &mut [Color]) {
        if self.identity {
            return;
        }
        for block in pixels.chunks_mut(BLOCK) {
            if block == [[0; 4]; BLOCK] {
                continue;
            }
            for p in block {
                *p = self.tint(*p);
            }
        }
    }

    pub fn illuminate(
        &self,
        back: &mut [Color],
        lamps: &[Color],
        darkness: u8,
        shadow: &[u8],
        transparent: bool,
        recovery: &mut [[u8; 3]],
    ) {
        // Most pixels receive only the ambient light. Fold it into the tint.
        let mut ambient = Self {
            channels: self.channels,
            identity: false,
        };
        for v in ambient.channels.iter_mut().flatten() {
            *v = mix(*v, 0, darkness);
        }
        let shade = [0, 0, 0, darkness];
        for (i, ((colors, mask), gains)) in back
            .chunks_mut(BLOCK)
            .zip(shadow.chunks(BLOCK))
            .zip(recovery.chunks_mut(BLOCK))
            .enumerate()
        {
            // A light plane is either absent or exactly this band's size.
            let lights = if lamps.is_empty() {
                &[][..]
            } else {
                &lamps[i * BLOCK..][..colors.len()]
            };
            // The room's opaque, unlit spans use a single tint lookup.
            // No light needs to be recovered where the shadow is empty.
            if colors.len() == BLOCK
                && (lights.is_empty() || lights == [[0; 4]; BLOCK])
                && opaque(colors)
            {
                for px in colors.iter_mut() {
                    *px = ambient.tint(*px);
                }
                if mask == [0; BLOCK] {
                    continue;
                }
                for ((d, &a), gain) in colors.iter_mut().zip(mask).zip(gains) {
                    if a != 0 {
                        let [r, g, b, _] = *d;
                        *gain = [r, g, b];
                        *d = [mix(r, 0, a), mix(g, 0, a), mix(b, 0, a), 255];
                    }
                }
                continue;
            }
            for (i, ((px, &a), gain)) in colors.iter_mut().zip(mask).zip(gains).enumerate() {
                // Grafon.drawLoc saves the cutout alpha once. Both lighting
                // operations run on the same bitmap before it is restored.
                let alpha = px[3];
                if let Some(&lamp) = lights.get(i).filter(|p| p[3] != 0) {
                    *px = self.tint(*px);
                    blend(px, lamp, hard_light);
                } else if alpha == 255 {
                    *px = ambient.tint(*px);
                } else {
                    *px = self.tint(*px);
                    over(px, shade);
                }
                if a != 0 {
                    let [r, g, b, lit_alpha] = *px;
                    over(px, [0, 0, 0, a]);
                    // A damage patch removes part of this shadow. On translucent
                    // glass the straight-color loss is scaled by the output alpha.
                    *gain = if lit_alpha == 255 {
                        [r, g, b]
                    } else {
                        let out = u32::from(px[3]);
                        [r, g, b].map(|v| ((u32::from(v) * 255 + out / 2) / out).min(255) as u8)
                    };
                }
                if transparent {
                    px[3] = alpha;
                }
            }
        }
    }
}

#[test]
fn indoor_shade_does_not_reveal_rgb_from_erased_pixels() {
    let palette = Palette::new([1.; 3], 1.);
    let mut pixels = [[150, 160, 180, 0], [255, 255, 255, 255]];
    palette.illuminate(&mut pixels, &[], 100, &[0; 2], false, &mut [[0; 3]; 2]);
    assert_eq!(pixels, [[0, 0, 0, 100], [155, 155, 155, 255]]);
    blend(&mut pixels[1], [255, 0, 0, 255], multiply);
    assert_eq!(pixels[1], [155, 0, 0, 255]);
}

#[test]
fn decoration_at_the_end_of_a_sparse_layer_dampens_shadow_recovery() {
    let mut pixels = [[200, 100, 40, 255]; BLOCK + 1];
    let mut recovery = [[0; 3]; BLOCK + 1];
    let mut shadow = [0; BLOCK + 1];
    shadow[BLOCK] = 128;
    Palette::new([1.; 3], 1.).illuminate(&mut pixels, &[], 0, &shadow, false, &mut recovery);
    let mut layer = [[0; 4]; BLOCK + 1];
    layer[BLOCK] = [0, 0, 0, 128];
    cover(&mut pixels, &layer, &mut recovery);
    assert_eq!(pixels[BLOCK], [50, 25, 10, 255]);
    assert_eq!(recovery[BLOCK], [100, 50, 20]);
    assert_eq!(pixels[BLOCK - 1], [200, 100, 40, 255]);
    assert_eq!(recovery[BLOCK - 1], [0; 3]);
}

#[test]
fn glass_preserves_coverage_after_both_light_and_shadow() {
    let mut pixels = [[200, 100, 40, 128]; 2];
    let mut gain = [[0; 3]; 2];
    Palette::new([1.; 3], 1.).illuminate(&mut pixels, &[], 128, &[0, 128], true, &mut gain);
    let [lit, shaded] = pixels;
    assert_eq!(shaded[3], 128);
    assert_eq!(shaded[0], 28);
    assert!(lit[0].abs_diff(shaded[0] + mix(0, gain[1][0], 128)) <= 1);
}
