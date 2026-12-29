//! Straight-alpha sRGB compositing shared by the importer and the renderer.
pub(crate) type Color = [u8; 4];

/// SWF bitmap channels are premultiplied. Store and sample straight sRGB.
#[inline]
pub(crate) fn straight(p: &mut Color) {
    let a = u32::from(p[3]);
    if a > 0 && a < 255 {
        for c in &mut p[..3] {
            *c = (u32::from(*c) * 255 / a).min(255) as u8;
        }
    }
}

#[inline]
pub(crate) fn mix(a: u8, b: u8, opacity: u8) -> u8 {
    let f = opacity as u32;
    ((a as u32 * (255 - f) + b as u32 * f + 127) / 255) as u8
}

#[inline]
pub(crate) fn over(dst: &mut Color, src: Color) {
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
        // Keep seven fractional bits until the last step. Rounding alpha
        // before color normalization changes translucent edges.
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
