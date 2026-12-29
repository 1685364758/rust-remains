//! Material.fils and Grafon's cast shadow. Only coverage is blurred.
//! A material includes ten blank pixels around the actual paint, clipped at
//! the room edge. Offsets sample transparent black outside, blurs clamp.
use super::format::Effect;
use super::{Color, paint};

impl Effect {
    /// Uncropped input needed above and below one output band. Include
    /// all three box passes and any vertical offset used by the bevel.
    pub(super) fn halo(self) -> usize {
        match self {
            Self::None => 0,
            Self::Plitka | Self::ContTh => 9,
            Self::Cloud => 17,
            Self::Cont | Self::ContMetal | Self::Dyrka | Self::Potek => 25,
        }
    }
}

pub(super) fn material(pixels: &mut [Color], width: usize, effect: Effect) {
    match effect {
        Effect::None => (),
        Effect::Cont => glow(pixels, width, &[(7.5, 1)]),
        Effect::ContMetal => glow(pixels, width, &[(1., 2), (7.5, 1)]),
        Effect::ContTh => glow(pixels, width, &[(2.5, 1), (1., 2)]),
        Effect::Potek => {
            let alpha = coverage(pixels);
            let mut inside = alpha.clone();
            for (value, &below) in inside.iter_mut().zip(alpha.iter().skip(10 * width)) {
                *value = value.saturating_sub(below);
            }
            let inside = blur(&inside, width, 0.5, 5.);
            // Combine both masks as the amount of light left after tinting.
            let mut light = blur(&alpha, width, 1., 1.);
            for (a, b) in light.iter_mut().zip(inside) {
                *a = 255 - half(b).saturating_add((255 - *a).saturating_mul(4));
            }
            darken(pixels, &alpha, &light, 1);
        }
        Effect::Dyrka | Effect::Cloud => {
            let (dx, dy, sx, sy, color) = if effect == Effect::Cloud {
                (0, 5, 2.5, 3.5, [0x37, 0x57, 0x74])
            } else {
                (3, 9, 5., 5., [0; 3])
            };
            let alpha = coverage(pixels);
            let mut inset = vec![0; alpha.len()];
            if width > dx {
                for (out, row) in inset
                    .chunks_exact_mut(width)
                    .skip(dy)
                    .zip(alpha.chunks_exact(width))
                {
                    out[dx..].copy_from_slice(&row[..width - dx]);
                }
            }
            let shadow = blur(&inset, width, sx, sy);
            let soft = blur(&alpha, width, 1.5, 1.5);
            bevel(pixels, &soft, &shadow, width, Some(color));
        }
        Effect::Plitka => {
            // The outer shadow follows the original outline. The raised
            // bevel also paints into antialiased pixels, changing coverage.
            let alpha = coverage(pixels);
            let shade = blur(&alpha, width, 2.5, 2.5);
            bevel(pixels, &alpha, &shade, width, None);
        }
    }
}

pub(super) fn alphas(pixels: &[Color]) -> impl Iterator<Item = u8> {
    // Loading whole pixels lets LLVM extract several alphas per SIMD instruction.
    pixels.iter().map(|&p| (u32::from_le_bytes(p) >> 24) as u8)
}

pub(super) fn coverage(pixels: &[Color]) -> Vec<u8> {
    alphas(pixels).collect()
}

fn glow(pixels: &mut [Color], width: usize, passes: &[(f32, u8)]) {
    let alpha = coverage(pixels);
    for &(sigma, strength) in passes {
        let soft = blur(&alpha, width, sigma, sigma);
        darken(pixels, &alpha, &soft, strength);
    }
}

// A transparent source or a fully covered blur needs no tint.
fn darken(pixels: &mut [Color], alpha: &[u8], soft: &[u8], strength: u8) {
    for ((chunk, input), mask) in pixels
        .chunks_mut(16)
        .zip(alpha.chunks(16))
        .zip(soft.chunks(16))
    {
        if input == [0; 16] || mask == [255; 16] {
            continue;
        }
        for (p, &a) in chunk.iter_mut().zip(mask) {
            tint(p, [0; 3], (255 - a).saturating_mul(strength));
        }
    }
}

#[inline]
fn tint(p: &mut Color, color: [u8; 3], a: u8) {
    if a != 0 && p[3] != 0 {
        for k in 0..3 {
            p[k] = paint::mix(p[k], color[k], a);
        }
    }
}

// Strengths use round-to-even, including the two 50% bevel passes.
#[inline]
fn half(x: u8) -> u8 {
    (x >> 1) + u8::from(x & 3 == 3)
}

fn bevel(pixels: &mut [Color], alpha: &[u8], shadow: &[u8], width: usize, inner: Option<[u8; 3]>) {
    let raised = inner.is_none();
    // A recess reverses the lighting and keeps its original coverage.
    let bevel_pixel = |p: &mut Color, center: u8, shade: u8, prev: u8, next: u8| {
        if p[3] == 0 {
            if raised {
                *p = [0, 0, 0, half(shade)];
            }
            return;
        }
        if let Some(color) = inner {
            tint(p, color, 255 - shade);
        }
        let (lit, dark) = if raised { (prev, next) } else { (next, prev) };
        for (e, color) in [(lit, [255; 3]), (dark, [0; 3])] {
            let edge = center.saturating_sub(e);
            if edge != 0 {
                let a = if raised {
                    half(edge)
                } else {
                    (f64::from(edge) * 0.7).round_ties_even() as u8
                };
                tint(p, color, a);
                if raised {
                    p[3] = paint::mix(p[3], 255, a);
                }
            }
        }
        if raised && p[3] != 255 {
            let mut under = [0, 0, 0, half(shade)];
            paint::over(&mut under, *p);
            *p = under;
        }
    };
    // The bevel samples a pixel to either side and two rows away. Shift
    // whole rows once, leaving transparent black at every image edge.
    let mut above = vec![0; width];
    let mut below = vec![0; width];
    // Flat spans need no lighting. For a recess its shadow must also
    // leave the base color untouched before we can skip a span.
    let opaque = if raised { alpha } else { shadow };
    for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
        if y >= 2 {
            let start = (y - 2) * width;
            above[1..].copy_from_slice(&alpha[start..start + width - 1]);
        }
        if (y + 3) * width <= alpha.len() {
            let start = (y + 2) * width;
            below[..width - 1].copy_from_slice(&alpha[start + 1..start + width]);
        } else {
            below.fill(0);
        }
        for (block, chunk) in row.chunks_mut(16).enumerate() {
            let x = block * 16;
            let i = y * width + x;
            let span = i..i + chunk.len();
            let prev = &above[x..x + chunk.len()];
            let next = &below[x..x + chunk.len()];
            if raised && alpha[span.clone()] == [0; 16] && shadow[span.clone()] == [0; 16] {
                chunk.fill([0; 4]);
                continue;
            }
            if opaque[span] == [255; 16] && prev == [255; 16] && next == [255; 16] {
                continue;
            }
            for (j, p) in chunk.iter_mut().enumerate() {
                bevel_pixel(p, alpha[i + j], shadow[i + j], prev[j], next[j]);
            }
        }
    }
}

pub(crate) const SHADOW_OFFSET: i32 = 7;
// Each of the three sigma-8 box passes samples seven whole pixels and
// one fractional pixel on either side. Damage patches need that full halo.
pub(crate) const SHADOW_RADIUS: i32 = 3 * (7 + 1);

#[cfg(any(test, feature = "client"))]
pub(crate) fn shadow(mut coverage: Vec<u8>, width: usize) -> Vec<u8> {
    let soft = blur(&coverage, width, 8., 8.);
    let start = (SHADOW_OFFSET as usize * width).min(coverage.len());
    coverage[..start].fill(0);
    project(&mut coverage[start..], &soft);
    coverage
}

// Each worker reads one halo beyond its output. A horizontal split keeps
// every destination contiguous and the three vertical passes seam-free.
pub(super) async fn room_shadow(
    coverage: Vec<u8>,
    width: usize,
    budget: &mut super::Budget,
) -> Vec<u8> {
    let mut shadow = vec![0; coverage.len()];
    let start = (SHADOW_OFFSET as usize * width).min(shadow.len());
    let dst = &mut shadow[start..];
    let pool = super::AsyncComputeTaskPool::get();
    if pool.thread_num() == 1 {
        {
            let mut draw = strip_filter(&coverage, dst, width, 8., 8.);
            for left in (0..width).step_by(STRIP) {
                draw(left);
                budget.checkpoint().await;
            }
        }
        for d in dst {
            *d = projected(*d);
        }
    } else {
        let band = width * 128;
        let extent = SHADOW_RADIUS as usize * width;
        pool.scope(|scope| {
            for (i, out) in dst.chunks_mut(band).enumerate() {
                let offset = i * band;
                let a = offset.saturating_sub(extent);
                let b = (offset + out.len() + extent).min(coverage.len());
                let src = &coverage[a..b];
                scope.spawn(async move {
                    let soft = blur(src, width, 8., 8.);
                    project(out, &soft[offset - a..]);
                });
            }
        });
    }
    shadow
}

#[inline]
fn projected(a: u8) -> u8 {
    // 75% opacity, rounded to even.
    let triple = 3 * u16::from(a);
    ((triple + 1 + ((triple >> 2) & 1)) >> 2) as u8
}

fn project(dst: &mut [u8], soft: &[u8]) {
    for (d, &a) in dst.iter_mut().zip(soft) {
        *d = projected(a);
    }
}

// Match the 1.04 exporter's Gaussian blur. Each of three extended boxes
// per axis contributes a third of the variance. In each box, the two end
// samples have fractional weight. Round the 24-bit sum after every pass.
struct Kernel {
    radius: usize,
    weight: u32,
    edge: u32,
}

impl Kernel {
    fn new(sigma: f32) -> Self {
        let variance = sigma * sigma / 3.;
        let r = (((12. * variance + 1.).sqrt() - 1.) / 2.).floor();
        let fraction = (2. * r + 1.) * (r * (r + 1.) - 3. * variance)
            / (6. * (variance - (r + 1.) * (r + 1.)));
        let weight = ((1 << 24) as f32 / (2. * (r + fraction) + 1.)) as u32;
        let radius = r as usize;
        let edge = ((1 << 24) - (2 * radius as u32 + 1) * weight) / 2;
        Self {
            radius,
            weight,
            edge,
        }
    }

    #[inline]
    fn sample(&self, sum: u32, left: u8, right: u8) -> u8 {
        ((sum * self.weight + (left as u32 + right as u32) * self.edge + (1 << 23)) >> 24) as u8
    }

    fn pass(&self, row: &[u8], out: &mut [u8], padded: &mut [u8]) {
        let side = self.radius + 1;
        let end = side + row.len();
        padded[..side].fill(row[0]);
        padded[side..end].copy_from_slice(row);
        padded[end..end + side].fill(row[row.len() - 1]);
        // With just the center and two weighted edges each output is
        // independent. Keep the rolling sum out of this SIMD loop.
        if self.radius == 0 {
            for (d, &[left, center, right]) in out.iter_mut().zip(padded.array_windows::<3>()) {
                *d = self.sample(center as u32, left, right);
            }
            return;
        }
        let mut sum = padded[1..2 * side].iter().map(|&a| a as u32).sum::<u32>();
        let taps = padded.iter().zip(&padded[1..]).zip(&padded[2 * side..]);
        for (d, ((&left, &remove), &right)) in out.iter_mut().zip(taps) {
            *d = self.sample(sum, left, right);
            sum = sum + right as u32 - remove as u32;
        }
    }

    fn columns(
        &self,
        src: &[u8],
        dst: &mut [u8],
        stride: usize,
        sums: &mut [u32],
        runs: &[usize],
        pass: usize,
    ) {
        let r = self.radius;
        let width = sums.len();
        let last = src.len() / width - 1;
        let row = |y: usize| &src[y * width..(y + 1) * width];
        sums.fill(0);
        for y in 0..=r * 2 {
            for (s, &a) in sums.iter_mut().zip(row(y.saturating_sub(r).min(last))) {
                *s += a as u32;
            }
        }
        let reach = pass * (r + 1);
        for (y, d) in dst.chunks_mut(stride).enumerate() {
            let d = &mut d[..width];
            // When the whole footprint is within one run of identical
            // input rows, the rolling sums do not change either.
            if runs[(y + reach).min(last)] <= y.saturating_sub(reach) {
                d.copy_from_slice(row(y));
                continue;
            }
            let left = row(y.saturating_sub(r + 1));
            let remove = row(y.saturating_sub(r));
            let right = row((y + r + 1).min(last));
            for x in 0..width {
                d[x] = self.sample(sums[x], left[x], right[x]);
                sums[x] = sums[x] + right[x] as u32 - remove[x] as u32;
            }
        }
    }
}

// Each strip includes the full horizontal footprint, so work can stop
// between strips without introducing new edges.
const STRIP: usize = 192;

// WebAssembly's scalar memcmp is expensive on long runs of identical rows.
// Fixed-size comparisons let LLVM use SIMD for the bulk of each row.
fn row_matches(row: &[u8], prev: &[u8]) -> bool {
    if !cfg!(all(target_arch = "wasm32", target_feature = "simd128")) {
        return row == prev;
    }
    if row.len() != prev.len() {
        return false;
    }
    let (a, ta) = row.as_chunks::<16>();
    let (b, tb) = prev.as_chunks::<16>();
    a.iter().zip(b).all(|(x, y)| x == y) && ta == tb
}

fn blur(src: &[u8], width: usize, x: f32, y: f32) -> Vec<u8> {
    let mut out = vec![0; src.len()];
    (0..width)
        .step_by(STRIP)
        .for_each(strip_filter(src, &mut out, width, x, y));
    out
}

// Keep the kernels and scratch rows for the whole image, including across
// browser yields. Each strip overwrites its working area before reading it.
fn strip_filter<'a>(
    src: &'a [u8],
    out: &'a mut [u8],
    width: usize,
    x: f32,
    y: f32,
) -> impl FnMut(usize) + 'a {
    let height = src.len() / width;
    let mut first = vec![0; STRIP.min(width) * height];
    let mut second = vec![0; first.len()];
    let horizontal = Kernel::new(x);
    let vertical = Kernel::new(y);
    let halo = 3 * (horizontal.radius + 1);
    let mut runs = vec![0usize; height]; // First identical row in this run.
    let mut a = vec![0u8; STRIP + 2 * halo];
    let mut b = a.clone();
    let mut padded = vec![0u8; a.len() + 2 * horizontal.radius + 2];
    move |left| {
        let right = (left + STRIP).min(width);
        let start = left.saturating_sub(halo);
        let end = (right + halo).min(width);
        let size = right - left;
        let first = &mut first[..size * height];
        let second = &mut second[..size * height];
        let a = &mut a[..end - start];
        let b = &mut b[..end - start];
        let mut prev: &[u8] = &[];
        for (y, (row, d)) in src
            .chunks_exact(width)
            .zip(first.chunks_exact_mut(size))
            .enumerate()
        {
            let row = &row[start..end];
            if row_matches(row, prev) {
                runs[y] = runs[y - 1];
            } else {
                runs[y] = y;
                if row.iter().all(|&x| x == row[0]) {
                    a.fill(row[0]);
                } else {
                    horizontal.pass(row, a, &mut padded);
                    horizontal.pass(a, b, &mut padded);
                    horizontal.pass(b, a, &mut padded);
                }
            }
            d.copy_from_slice(&a[left - start..right - start]);
            prev = row;
        }
        let sums = &mut [0u32; STRIP][..size];
        vertical.columns(first, second, size, sums, &runs, 1);
        vertical.columns(second, first, size, sums, &runs, 2);
        vertical.columns(first, &mut out[left..], width, sums, &runs, 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_raised_tiles_extend_past_the_antialiased_rim() {
        // Samples from the 1.04 exporter along a rounded concrete edge.
        let mut row = [[255; 4]; 24];
        row[..7].fill([0; 4]);
        for (p, a) in row[7..].iter_mut().zip([6, 84, 209, 234]) {
            p[3] = a;
        }
        for (effect, gray) in [
            (Effect::Cont, 148),
            (Effect::ContMetal, 112),
            (Effect::ContTh, 139),
            (Effect::Potek, 86),
        ] {
            let mut pixels = row.repeat(24);
            material(&mut pixels, 24, effect);
            assert_eq!(pixels[12 * 24 + 10], [gray, gray, gray, 234]);
            assert_eq!(pixels[12 * 24 + 5], [0; 4]);
        }
        let mut tiles = row.repeat(24);
        material(&mut tiles, 24, Effect::Plitka);
        assert_eq!(tiles[12 * 24 + 5], [0, 0, 0, 13]);
        assert_eq!(tiles[12 * 24 + 10], [247, 247, 247, 242]);
    }

    #[test]
    fn bevels_do_not_wrap_at_room_edges() {
        for (effect, top_left, bottom_right) in [
            (Effect::Plitka, [160; 3], 32),
            (Effect::Dyrka, [1; 3], 197),
            (Effect::Cloud, [17, 25, 33], 197),
        ] {
            let mut pixels = [[64, 64, 64, 255]; 24 * 24];
            material(&mut pixels, 24, effect);
            assert_eq!(pixels[0][..3], top_left);
            assert_eq!(pixels[24 * 24 - 1][..3], [bottom_right; 3]);
        }
    }

    #[test]
    fn bevel_sees_cuts_across_block_boundaries() {
        let mut pixels = [[64, 64, 64, 255]; 49 * 9];
        pixels[2 * 49 + 15] = [0; 4];
        pixels[6 * 49 + 32] = [0; 4];
        material(&mut pixels, 49, Effect::Plitka);
        assert_eq!(pixels[4 * 49 + 16], [160, 160, 160, 255]);
        assert_eq!(pixels[4 * 49 + 31], [32, 32, 32, 255]);
    }

    #[test]
    fn cast_shadow_crosses_strips_and_shifts_down_seven_pixels() {
        let mut alpha = vec![0; 389 * 289];
        for row in alpha.as_chunks_mut::<389>().0.iter_mut().skip(40) {
            row[192..].fill(255);
        }
        // Run across both parallel splits, including the vertical filter halo.
        for y in 111..273 {
            alpha[y * 389 + 17..y * 389 + 117].fill((y * 31) as u8);
        }
        let mask = shadow(alpha.clone(), 389);
        bevy::app::TaskPoolOptions::default().create_default_pools();
        let room = bevy::tasks::block_on(room_shadow(alpha, 389, &mut Default::default()));
        assert_eq!(room, mask);
        let at = |x: usize, y: usize| mask[y * 389 + x];
        assert_eq!([at(191, 46), at(192, 46)], [44, 47]);
        assert_eq!([at(191, 47), at(192, 47)], [48, 52]);
        assert_eq!(at(388, 79), 191);
    }
}
