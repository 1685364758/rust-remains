//! Paint the live topology using the original two-times coverage samples.
//! An authored corner may extend outside its cell. Merge neighbouring
//! samples before downsampling so the joint cannot leave a dark seam.
use super::format::{Effect, Material, Part, Plane};
use super::{CELL, Color, Materials, Recipe, filter, invalid, layout, paint};
use std::{io, sync::Arc};

mod mask;
pub(super) use mask::Mask;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Tile {
    x: usize,
    y: usize,
    cut: usize,
    corners: [u8; 4],
}

// Leave space for paint extending past a cell, including the shadow of
// a raised tile. Bands share only filter input, never output pixels.
const PAD: usize = 18;
// Three rows balance independent work against the overlap of filter halos.
const BAND: usize = 3 * CELL;

/// All inputs to one strip of untinted paint, including neighbours
/// whose coverage reaches the strip through a filter.
#[derive(PartialEq, Eq, Hash)]
pub(super) struct Job {
    material: Arc<Material>,
    tiles: Box<[Tile]>,
    x: usize,
    width: usize,
    room_height: usize,
    mirrored_origin: Option<usize>,
    top: usize,
    bottom: usize,
}

/// Material commands grouped by destination. A band owns all writes to
/// its two surfaces. Rear strips are applied later, over the cast shadow.
pub(super) struct Plan {
    bands: Vec<Vec<Arc<Job>>>,
    rear: Vec<Arc<Job>>,
    joins: Vec<(usize, usize)>,
    pub(super) materials: Vec<Arc<Material>>,
    bytes: usize,
}

pub(super) fn plan(room: &mut Recipe, mirrored: bool) -> Plan {
    let cols = room.width / CELL;
    let rows = room.height / CELL;
    let mut joins = Vec::new();
    let mut grouped = vec![vec![]; room.materials.len()];
    // Sort by column so an empty span is cheap to split off below.
    for x in 0..cols {
        for y in 0..rows {
            let index = y * cols + x;
            let cell = room.cells[index];
            // A shelf can replace the front face, but never exposes the
            // backing of the solid it replaced.
            let face = cell.face();
            let lining = if face == cell.front { cell.lining } else { 0 };
            let mut face_corners = [1; 4];
            for id in [face, cell.back, lining] {
                if id == 0 {
                    continue;
                }
                let m = id as usize - 1;
                let front = room.materials[m].plane == Plane::Ground;
                let corners = layout::corners(&room.cells, cols, index, front, room.sky);
                if front {
                    face_corners = corners;
                } else if id == lining && cell.back == 0 && cell.cut == 0 {
                    // The back surface can meet a wall where the chipped front
                    // ends. Leave exterior corners and authored backdrops alone.
                    for (q, &frame) in corners.iter().enumerate() {
                        if frame == 1 && face_corners[q] != 1 {
                            joins.push((
                                x * CELL + q % 2 * (CELL / 2),
                                y * CELL + q / 2 * (CELL / 2),
                            ));
                        }
                    }
                }
                grouped[m].push(Tile {
                    x: x * CELL,
                    y: y * CELL,
                    cut: if front { cell.cut as usize } else { 0 },
                    corners,
                });
            }
        }
    }
    let mut plan = Plan {
        bands: vec![vec![]; room.height.div_ceil(BAND)],
        joins,
        rear: Vec::new(),
        materials: Vec::new(),
        bytes: 0,
    };
    let mut band = vec![];
    for (material, tiles) in room.materials.drain(..).zip(grouped) {
        if tiles.is_empty() {
            continue;
        }
        let material = Arc::new(material);
        plan.materials.push(material.clone());
        let reach = PAD + material.effect.halo();
        for top in (0..room.height).step_by(BAND) {
            let bottom = (top + BAND).min(room.height);
            band.clear();
            band.extend(
                tiles
                    .iter()
                    .copied()
                    .filter(|t| t.y + CELL + reach > top && t.y < bottom + reach),
            );
            for strip in band.chunk_by(|a, b| b.x <= a.x + CELL) {
                let start = strip
                    .iter()
                    .map(|t| t.y)
                    .min()
                    .unwrap()
                    .saturating_sub(PAD)
                    .max(top);
                let end = (strip.iter().map(|t| t.y).max().unwrap() + CELL + PAD).min(bottom);
                if start < end {
                    let x = strip[0].x.saturating_sub(PAD);
                    let width = (strip.last().unwrap().x + CELL + PAD).min(room.width) - x;
                    let job = Arc::new(Job {
                        material: material.clone(),
                        tiles: strip.into(),
                        x,
                        width,
                        top: start,
                        bottom: end,
                        room_height: room.height,
                        mirrored_origin: mirrored.then_some(room.width - x - width),
                    });
                    plan.bytes += job.area() * if job.stencil_only() { 1 } else { 4 };
                    if material.plane == Plane::Rear {
                        plan.rear.push(job);
                    } else {
                        plan.bands[top / BAND].push(job);
                    }
                }
            }
        }
    }
    for band in &mut plan.bands {
        band.sort_by_key(|job| job.material.plane);
    }
    plan
}

impl Plan {
    pub(super) async fn paint(
        &self,
        room: &Recipe,
        bank: &Materials,
        palette: &super::Palette,
        cache: &super::cache::Cache,
        budget: &mut super::Budget,
    ) -> io::Result<Surfaces> {
        let (w, h) = (room.width, room.height);
        let mut background = vec![[0; 4]; w * h];
        let mut foreground = vec![[0; 4]; w * h];
        let mut alpha = vec![0; w * h];

        // Avoid cycling the cache if a single room cannot fit. Keep the
        // entries that would otherwise repeat a filter or layered draw.
        let draw = |job: &Arc<Job>| {
            if self.bytes <= super::cache::BAND_BYTES
                || job.material.effect != Effect::None
                || job.material.layers.len() > 1
            {
                cache.paint(job, bank)
            } else {
                Ok(Arc::new(job.draw(bank)))
            }
        };
        let stride = w * BAND;
        let bands = background
            .chunks_mut(stride)
            .zip(foreground.chunks_mut(stride))
            .zip(alpha.chunks_mut(stride))
            .zip(&self.bands)
            .enumerate();
        budget
            .map(bands, |(i, (((wall, face), mask), jobs))| {
                let top = i * BAND;
                let band = super::Band {
                    top,
                    height: mask.len() / w,
                    ..bank.canvas
                };
                bank.backdrop(room, band, wall);
                bank.details(room, band, false, |at, src| {
                    paint::over_span(&mut face[at..], src)
                });
                let (surfaces, linings) =
                    jobs.split_at(jobs.partition_point(|job| job.material.plane < Plane::Lining));
                for job in surfaces {
                    let pixels = draw(job)?;
                    if job.stencil_only() {
                        job.paint_stencil(bank, &pixels, wall, None, band);
                    } else {
                        let dst = if job.material.plane == Plane::Ground {
                            &mut *face
                        } else {
                            &mut *wall
                        };
                        job.blit(&pixels, dst, w, top);
                    }
                }
                let silhouette = |dst: &mut [u8]| {
                    for (d, a) in dst.iter_mut().zip(filter::alphas(face)) {
                        *d = a;
                    }
                };
                silhouette(mask);
                // Use the backing's own contour at internal joins. The cast
                // shadow still follows the original front silhouette.
                let mut joined = false;
                for &(x, y) in &self.joins {
                    if !(top..top + band.height).contains(&y) {
                        continue;
                    }
                    for row in y..y + CELL / 2 {
                        let start = (row - top) * w + x;
                        for (a, pixel) in
                            mask[start..start + CELL / 2].iter_mut().zip(&wall[start..])
                        {
                            if pixel[3] == 0 {
                                *a = 255;
                            }
                        }
                    }
                    joined = true;
                }
                for job in linings {
                    let pixels = draw(job)?;
                    if job.stencil_only() {
                        job.paint_stencil(bank, &pixels, wall, Some(mask), band);
                    } else {
                        job.line_wall(&pixels, wall, mask, w, top);
                    }
                }
                if joined {
                    silhouette(mask);
                }
                palette.apply(face);
                bank.backdrop_objects(room, band, wall);
                Ok(())
            })
            .await?;
        let rear = budget
            .map(&self.rear, |job| {
                Ok(RearStrip {
                    job: job.clone(),
                    pixels: draw(job)?,
                })
            })
            .await?;
        Ok(Surfaces {
            background,
            foreground,
            alpha,
            rear,
        })
    }
}

pub(super) struct Surfaces {
    pub(super) background: Vec<Color>,
    pub(super) foreground: Vec<Color>,
    pub(super) alpha: Vec<u8>,
    pub(super) rear: Vec<RearStrip>,
}

pub(super) struct RearStrip {
    job: Arc<Job>,
    pixels: Arc<Vec<u8>>,
}

impl RearStrip {
    pub(super) fn blit(&self, target: &mut Vec<Color>, band: super::Band) {
        if self.job.top >= band.top + band.height || self.job.bottom <= band.top {
            return;
        }
        self.job
            .blit(&self.pixels, band.buffer(target), band.width, band.top);
    }
}

impl Job {
    // A flat wall consumes one byte of coverage per pixel. Sample its
    // texture directly on the destination. Filtered and layered material
    // must instead be completed in isolation and cached as RGBA.
    fn stencil_only(&self) -> bool {
        matches!(self.material.plane, Plane::Lining | Plane::Wall)
            && self.material.effect == Effect::None
            && self.material.layers.len() == 1
    }

    fn paint_stencil(
        &self,
        bank: &Materials,
        pixels: &[u8],
        wall: &mut [Color],
        clip: Option<&[u8]>,
        band: super::Band,
    ) {
        let stamp = self.material.layers[0].texture;
        let tex = bank.pages[&stamp].as_chunks::<4>().0;
        let mut masked = vec![0; if clip.is_some() { self.width } else { 0 }];
        for (j, alpha) in pixels.chunks_exact(self.width).enumerate() {
            let y = self.top + j;
            let pos = (y - band.top) * band.width + self.x;
            let row = &mut wall[pos..pos + self.width];
            let alpha = if let Some(clip) = clip {
                for ((a, &s), &p) in masked.iter_mut().zip(alpha).zip(&clip[pos..]) {
                    *a = if p == 255 { s } else { 0 };
                }
                &masked[..]
            } else {
                alpha
            };
            self.texture(
                row,
                alpha,
                &tex[(y % stamp.height) * stamp.width..][..stamp.width],
                false,
            );
        }
    }

    fn area(&self) -> usize {
        self.width * (self.bottom - self.top)
    }

    fn rows<'a>(
        &self,
        data: &'a [u8],
        stride: usize,
        top: usize,
    ) -> impl Iterator<Item = (usize, &'a [Color])> {
        let start = self.top.saturating_sub(top) * stride + self.x;
        data.as_chunks::<4>()
            .0
            .chunks_exact(self.width)
            .skip(top.saturating_sub(self.top))
            .enumerate()
            .map(move |(y, row)| (start + y * stride, row))
    }

    fn line_wall(&self, data: &[u8], wall: &mut [Color], clip: &[u8], stride: usize, top: usize) {
        for (i, src) in self.rows(data, stride, top) {
            for ((dst, &alpha), &color) in wall[i..].iter_mut().zip(&clip[i..]).zip(src) {
                if alpha == 255 {
                    paint::over(dst, color);
                }
            }
        }
    }

    fn blit(&self, data: &[u8], target: &mut [Color], stride: usize, top: usize) {
        let len = target.len();
        for (i, src) in self.rows(data, stride, top).take_while(|(i, _)| *i < len) {
            let dst = &mut target[i..i + self.width];
            let (src, tail) = src.as_chunks::<16>();
            let (dst, rest) = dst.as_chunks_mut::<16>();
            for (pixels, out) in src.iter().zip(dst) {
                // Whole-pixel reductions let the compiler test sixteen alpha
                // bytes without a gather or an architecture-specific load.
                let mut all = u32::MAX;
                let mut any = 0;
                for &p in pixels {
                    let c = u32::from_le_bytes(p);
                    all &= c;
                    any |= c;
                }
                if all >> 24 == 255 {
                    *out = *pixels;
                } else if any >> 24 != 0 {
                    paint::over_span(out, pixels);
                }
            }
            paint::over_span(rest, tail);
        }
    }

    fn texture(&self, row: &mut [Color], opacity: &[u8], source: &[Color], base: bool) {
        let width = self.width;
        let tw = source.len();
        let origin = self.mirrored_origin.unwrap_or(self.x);
        let mut start = 0;
        let mut offset = origin % tw;
        while start < width {
            let n = (tw - offset).min(width - start);
            let slice = &source[offset..offset + n];
            let left = if self.mirrored_origin.is_some() {
                width - start - n
            } else {
                start
            };
            let alpha = &opacity[left..left + n];
            let dst = &mut row[left..left + n];
            if !uniform(alpha, 0) {
                if self.mirrored_origin.is_some() {
                    apply(dst, alpha, slice.iter().rev(), base);
                } else if uniform(alpha, 255) && (base || paint::opaque(slice)) {
                    dst.copy_from_slice(slice);
                } else {
                    apply(dst, alpha, slice.iter(), base);
                }
            }
            offset = 0;
            start += n;
        }
    }

    pub(super) fn draw(&self, bank: &Materials) -> Vec<u8> {
        if self.stencil_only() {
            let layer = &self.material.layers[0];
            let mut buf = Vec::new();
            let mask = bank.masks[&layer.mask].rasterize(
                self,
                &layer.part,
                self.top,
                self.bottom - self.top,
                &mut buf,
            );
            if matches!(mask, mask::Coverage::Pixels(_)) {
                return buf;
            }
            let mut result = vec![0; self.area()];
            for (y, row) in result.chunks_exact_mut(self.width).enumerate() {
                mask.row(y, row);
            }
            return result;
        }

        let width = self.width;
        let reach = self.material.effect.halo();
        let y = self.top.saturating_sub(reach);
        let height = (self.bottom + reach).min(self.room_height) - y;
        let mut pixels = vec![[0; 4]; width * height];
        let mut coverage = Vec::new();
        let mut scratch = vec![0u8; width];
        for (level, layer) in self.material.layers.iter().enumerate() {
            let mask =
                bank.masks[&layer.mask].rasterize(self, &layer.part, y, height, &mut coverage);
            let tex = bank.pages[&layer.texture].as_chunks::<4>().0;
            let tw = layer.texture.width;
            let th = layer.texture.height;

            for (j, row) in pixels.chunks_exact_mut(width).enumerate() {
                let Some(opacity) = mask.row(j, &mut scratch) else {
                    continue;
                };
                let source = &tex[((y + j) % th) * tw..][..tw];
                self.texture(row, opacity, source, level == 0);
            }
        }
        drop(coverage);
        filter::material(&mut pixels, width, self.material.effect);
        let offset = (self.top - y) * width;
        let length = self.area();
        // Truncation would retain both filter halos in the material LRU.
        if pixels.len() == length {
            pixels.into_flattened()
        } else {
            pixels[offset..offset + length].as_flattened().to_vec()
        }
    }
}

// Large runs of wall and empty trim do not need per-pixel blending.
#[inline]
fn uniform(row: &[u8], value: u8) -> bool {
    let (blocks, tail) = row.as_chunks::<16>();
    blocks.iter().all(|block| *block == [value; 16]) && tail.iter().all(|&x| x == value)
}

// The first texture paints into transparent black. Preserve zero RGB
// at zero coverage without invoking a destination-dependent blend.
fn fill<'a>(dst: &mut [Color], alpha: &[u8], texture: impl Iterator<Item = &'a Color>) {
    for ((pixel, &a), &color) in dst.iter_mut().zip(alpha).zip(texture) {
        let c = u32::from_le_bytes(color);
        let opacity = (u32::from(a) * (c >> 24)) / 255;
        let packed = if opacity == 0 {
            0
        } else {
            (c & 0xffffff) | (opacity << 24)
        };
        *pixel = packed.to_le_bytes();
    }
}

fn apply<'a>(
    dst: &mut [Color],
    alpha: &[u8],
    texture: impl Iterator<Item = &'a Color>,
    base: bool,
) {
    if base {
        fill(dst, alpha, texture);
        return;
    }
    for ((pixel, &a), &[r, g, b, opacity]) in dst.iter_mut().zip(alpha).zip(texture) {
        if a != 0 {
            paint::over(
                pixel,
                [r, g, b, (u16::from(a) * u16::from(opacity) / 255) as u8],
            );
        }
    }
}
