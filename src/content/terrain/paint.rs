//! Integer compositing in the source artwork's straight-alpha sRGB space.
use super::invalid;
use std::io;

pub(super) type Color = [u8; 4];

#[inline]
pub(super) fn mix(a: u8, b: u8, opacity: u8) -> u8 {
    let f = opacity as u32;
    ((a as u32 * (255 - f) + b as u32 * f + 127) / 255) as u8
}

#[inline]
pub(super) fn over(dst: &mut Color, src: Color) {
    if src[3] == 0 {
        return;
    }
    if src[3] == 255 || dst[3] == 0 {
        *dst = src;
    } else if dst[3] == 255 {
        for c in 0..3 {
            dst[c] = mix(dst[c], src[c], src[3]);
        }
    } else {
        // Retain the seven fractional bits used for overlapping translucent
        // edges by the offline mask and decoration compositor.
        let alpha = src[3] as u32;
        let total = alpha * 255 + dst[3] as u32 * (255 - alpha);
        let f = alpha * 255 * 255 * 128 / total;
        for c in 0..3 {
            let n = src[c] as u32 * f + dst[c] as u32 * (255 * 128 - f) + (128 << 7);
            dst[c] = ((n + (n >> 8)) >> 15) as u8;
        }
        dst[3] = ((total + 127) / 255) as u8;
    }
}

pub(super) struct Palette {
    channels: [[u8; 256]; 3],
    identity: bool,
}

impl Palette {
    pub fn new(table: &[u8]) -> io::Result<Self> {
        if table.len() != 768 {
            return Err(invalid("invalid room tint"));
        }
        let identity = table.iter().enumerate().all(|(i, &v)| i as u8 == v);
        Ok(Self {
            channels: std::array::from_fn(|c| table.as_chunks::<256>().0[c]),
            identity,
        })
    }

    #[inline]
    fn tint(&self, mut px: Color) -> Color {
        for (v, lut) in px.iter_mut().zip(&self.channels) {
            *v = lut[*v as usize];
        }
        px
    }

    pub fn apply(&self, pixels: &mut [Color]) {
        if !self.identity {
            for p in pixels {
                *p = self.tint(*p);
            }
        }
    }

    pub fn overlay(&self, back: &mut [Color], layer: &[Color], recovery: &mut [[u8; 3]]) {
        for ((d, light), &s) in back.iter_mut().zip(recovery).zip(layer) {
            if s[3] != 0 {
                over(d, self.tint(s));
                // These decorations are in front of the cast shadow.
                *light = light.map(|v| mix(v, 0, s[3]));
            }
        }
    }

    pub fn illuminate(&self, back: &mut [Color], light: &[Color], darkness: u8, sky: bool) {
        // Most pixels receive only the ambient light. Fold it into the tint.
        let mut ambient = Self {
            channels: self.channels,
            identity: false,
        };
        for v in ambient.channels.iter_mut().flatten() {
            *v = mix(*v, 0, darkness);
        }
        if light.is_empty() {
            for px in back {
                *px = ambient.tint(*px);
                if !sky && px[3] != 255 {
                    px[3] = mix(px[3], 255, darkness);
                }
            }
            return;
        }
        for (px, &lamp) in back.iter_mut().zip(light) {
            if lamp[3] == 0 || lamp == [0, 0, 0, darkness] {
                *px = ambient.tint(*px);
            } else {
                *px = self.tint(*px);
                for c in 0..3 {
                    let (base, shade) = (px[c] as u32, lamp[c] as u32);
                    let lit = if shade < 128 {
                        base * shade / 127
                    } else {
                        255 - (255 - base) * (255 - shade) / 127
                    };
                    px[c] = mix(px[c], lit as u8, lamp[3]);
                }
            }
            if !sky && px[3] != 255 {
                px[3] = mix(px[3], 255, lamp[3].max(darkness));
            }
        }
    }
}

// Keep the lit color per pixel. Blurring the cast shadow must not also
// blur the texture that becomes visible when the foreground disappears.
pub(super) fn cast_shadow(
    back: &mut [Color],
    shadow: &[u8],
    transparent: bool,
    recovery: &mut [[u8; 3]],
) {
    for ((dst, light), &a) in back.iter_mut().zip(recovery).zip(shadow) {
        if a == 0 {
            continue;
        }
        let [r, g, b, alpha] = *dst;
        if alpha == 255 {
            *light = [r, g, b];
            for c in &mut dst[..3] {
                *c = mix(*c, 0, a);
            }
        } else {
            *light = [r, g, b].map(|v| mix(0, v, alpha));
            over(dst, [0, 0, 0, a]);
            // Grafon restores the original alpha over the sky.
            if transparent {
                dst[3] = alpha;
            }
        }
    }
}
