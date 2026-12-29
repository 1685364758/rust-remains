//! The importer's raster operations work in straight sRGB. Resampling in
//! premultiplied alpha prevents color from leaking into the transparent edges.
use image::{GrayImage, Rgba, RgbaImage};
use std::f64::consts::PI;

pub fn bbox(image: &RgbaImage) -> Option<[u32; 4]> {
    let (mut left, mut top) = image.dimensions();
    let (mut right, mut bottom) = (0, 0);
    for (x, y, p) in image.enumerate_pixels() {
        if p[3] != 0 {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = y + 1;
        }
    }
    (left < right).then_some([left, top, right, bottom])
}

pub fn premultiply(p: &mut Rgba<u8>) {
    let a = p[3];
    for c in &mut p.0[..3] {
        *c = crate::alpha::mix(0, *c, a);
    }
}

pub fn straight(p: &mut Rgba<u8>) {
    crate::alpha::straight(&mut p.0);
}

pub fn composite(dst: &mut RgbaImage, src: &RgbaImage, x: i64, y: i64) {
    let (w, h) = dst.dimensions();
    for (i, j, p) in src.enumerate_pixels() {
        let (u, v) = (i64::from(i) + x, i64::from(j) + y);
        if p[3] == 0 || u < 0 || v < 0 || u >= i64::from(w) || v >= i64::from(h) {
            continue;
        }
        crate::alpha::over(&mut dst.get_pixel_mut(u as u32, v as u32).0, p.0);
    }
}

#[derive(Clone, Copy)]
enum Filter {
    Lanczos,
    Linear,
}

impl Filter {
    fn weight(self, x: f64) -> f64 {
        match self {
            Self::Linear => (1.0 - x.abs()).max(0.0),
            Self::Lanczos if x == 0.0 => 1.0,
            Self::Lanczos if x.abs() >= 3.0 => 0.0,
            Self::Lanczos => {
                let sinc = |v: f64| (PI * v).sin() / (PI * v);
                sinc(x) * sinc(x / 3.0)
            }
        }
    }
}

// Quantize once per output coordinate. Two separable passes preserve the
// byte-rounded coverage at each intermediate pixel of the original assets.
const BITS: u32 = 22;
struct Kernel {
    start: u32,
    weights: Vec<i32>,
}
impl Kernel {
    fn new(input: u32, output: u32, filter: Filter) -> Vec<Self> {
        let scale = f64::from(input) / f64::from(output);
        let stride = scale.max(1.0);
        let radius = stride
            * match filter {
                Filter::Linear => 1.0,
                Filter::Lanczos => 3.0,
            };
        (0..output)
            .map(|i| {
                let center = (f64::from(i) + 0.5) * scale;
                let start = (center - radius + 0.5) as u32;
                let end = ((center + radius + 0.5) as u32).min(input);
                let taps: Vec<_> = (start..end)
                    .map(|j| filter.weight((f64::from(j) - center + 0.5) / stride))
                    .collect();
                let sum: f64 = taps.iter().sum();
                let weights = taps
                    .iter()
                    .map(|w| (w / sum * f64::from(1 << BITS)).round() as i32)
                    .collect();
                Self { start, weights }
            })
            .collect()
    }
    fn sample<'a>(&self, read: impl Fn(u32) -> &'a Rgba<u8>) -> Rgba<u8> {
        let mut sum = [1 << (BITS - 1); 4];
        for (i, &k) in self.weights.iter().enumerate() {
            let raw = read(self.start + i as u32);
            for c in 0..4 {
                sum[c] += i32::from(raw[c]) * k;
            }
        }
        Rgba(sum.map(|v| (v >> BITS).clamp(0, 255) as u8))
    }
}

fn filtered(source: &RgbaImage, width: u32, height: u32, filter: Filter) -> RgbaImage {
    let mut img = source.clone();
    if img.dimensions() == (width, height) {
        return img;
    }
    img.pixels_mut().for_each(premultiply);
    if width != img.width() {
        let k = Kernel::new(img.width(), width, filter);
        img = RgbaImage::from_fn(width, img.height(), |x, y| {
            k[x as usize].sample(|u| img.get_pixel(u, y))
        });
    }
    if height != img.height() {
        let k = Kernel::new(img.height(), height, filter);
        img = RgbaImage::from_fn(img.width(), height, |x, y| {
            k[y as usize].sample(|v| img.get_pixel(x, v))
        });
    }
    img.pixels_mut().for_each(straight);
    img
}

pub fn resize(img: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    filtered(img, width, height, Filter::Lanczos)
}

pub fn linear(img: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    filtered(img, width, height, Filter::Linear)
}

// Three box filters per axis approximate a Gaussian. Split the kernel's
// outer texels to attain the requested variance with noninteger radii.
fn gaussian_radius(radius: f64) -> f64 {
    if radius == 0.0 {
        return 0.;
    }
    let variance = radius * radius / 3.0;
    let r = ((12.0 * variance + 1.0).sqrt() - 1.0) * 0.5;
    let r = r.floor();
    let fraction =
        (2.0 * r + 1.0) * (r * (r + 1.0) - 3.0 * variance) / (6.0 * (variance - (r + 1.0).powi(2)));
    r + fraction
}

fn boxes(img: &mut GrayImage, radius: f64, passes: u32) {
    if radius == 0.0 {
        return;
    }
    let r = radius.floor();
    let weight = ((1 << 24) as f64 / (2.0 * radius + 1.0)) as u32;
    let r = r as usize;
    let edge = ((1 << 24) - (2 * r as u32 + 1) * weight) / 2;
    let w = img.width() as usize;
    let mut src = vec![0u8; w];
    for row in img.chunks_exact_mut(w) {
        for _ in 0..passes {
            src.copy_from_slice(row);
            let at = |i: usize| u32::from(src[i.min(w - 1)]);
            let mut sum = (0..=r).map(at).sum::<u32>() + at(0) * r as u32;
            for (i, p) in row.iter_mut().enumerate() {
                let right = at(i + r + 1);
                let ends = right + at(i.saturating_sub(r + 1));
                *p = ((weight * sum + edge * ends + (1 << 23)) >> 24) as u8;
                sum = sum + right - at(i.saturating_sub(r));
            }
        }
    }
}

fn plane(source: &GrayImage, rx: f64, ry: f64, passes: u32) -> GrayImage {
    let mut img = source.clone();
    boxes(&mut img, rx, passes);
    let mut col = image::imageops::rotate90(&img);
    boxes(&mut col, ry, passes);
    image::imageops::rotate270(&col)
}

pub fn blur(source: &GrayImage, rx: f64, ry: f64) -> GrayImage {
    plane(source, gaussian_radius(rx), gaussian_radius(ry), 3)
}

/// One pass on premultiplied channels, retaining the premultiplication.
pub fn box_blur(img: &RgbaImage, rx: f64, ry: f64) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut out = RgbaImage::new(w, h);
    for c in 0..4 {
        let channel = GrayImage::from_fn(w, h, |x, y| image::Luma([img.get_pixel(x, y)[c]]));
        let filtered = plane(&channel, rx, ry, 1);
        for (p, &v) in out.pixels_mut().zip(filtered.as_raw()) {
            p[c] = v;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_rgb_does_not_bleed_into_a_translucent_outline() {
        let src = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgba([255, 0, 0, 0])
            } else {
                Rgba([0, 255, 0, 255])
            }
        });
        let icon = resize(&src, 3, 1);
        assert_eq!(icon.get_pixel(1, 0).0, [0, 255, 0, 128]);
    }

    #[test]
    fn blur_clamps_the_outer_samples_at_an_image_boundary() {
        let img = RgbaImage::from_fn(3, 1, |x, _| Rgba([if x == 0 { 255 } else { 0 }; 4]));
        let blurred = box_blur(&img, 1., 0.);
        assert_eq!(
            blurred.pixels().map(|p| p[0]).collect::<Vec<_>>(),
            [170, 85, 0]
        );
    }
}
