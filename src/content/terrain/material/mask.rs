//! Compile independent quadrants at mask load. Overhangs and trimmed
//! faces must merge at the original sample resolution before filtering.
use super::super::format::Clip;
use super::{CELL, Job, Part, invalid, paint, uniform};
use std::io;

const SCALE: usize = 2;
const SIDE: usize = CELL * SCALE;

struct Frames(Vec<Vec<Clip>>);

pub(in crate::content::terrain) struct Mask {
    raw: Frames,
    resolved: Option<[Frames; 2]>,
}

impl Clip {
    fn reduced(&self, x: usize, y: usize, side: usize, hard: bool) -> Option<Self> {
        let width = self.width as usize;
        if width == 0 {
            return Some(Self::default());
        }
        let height = self.pixels.len() / width;
        let dx = usize::try_from(self.x).ok()?.checked_sub(x)?;
        let dy = usize::try_from(self.y).ok()?.checked_sub(y)?;
        if dx + width > side || dy + height > side {
            return None;
        }
        let mut samples = vec![0; side * side];
        for (row, src) in samples
            .chunks_mut(side)
            .skip(dy)
            .zip(self.pixels.chunks_exact(width))
        {
            row[dx..dx + width].copy_from_slice(src);
        }
        let mut pixels = vec![0; side * side / 4];
        for (dst, pair) in pixels.chunks_mut(side / 2).zip(samples.chunks(side * 2)) {
            resolve(dst, &pair[..side], &pair[side..], hard);
        }
        Some(Self {
            x: (x / 2) as i16,
            y: (y / 2) as i16,
            width: (side / 2) as u16,
            pixels,
        })
    }
}

impl Frames {
    fn reduced(&self, hard: bool) -> Option<Self> {
        let side = match self.0.len() {
            1 => SIDE,
            4 => SIDE / 2,
            _ => return None,
        };
        self.0
            .iter()
            .enumerate()
            .map(|(i, clips)| {
                clips
                    .iter()
                    .map(|c| c.reduced(i % 2 * side, i / 2 * side, side, hard))
                    .collect()
            })
            .collect::<Option<_>>()
            .map(Self)
    }
}

impl Mask {
    pub(in crate::content::terrain) fn decode(bytes: &[u8]) -> io::Result<Self> {
        let clips: Vec<Vec<Clip>> =
            postcard::from_bytes(bytes).map_err(|e| invalid(e.to_string()))?;
        let frames = if clips.len() == 1 { 1 } else { 5 };
        if !matches!(clips.len(), 1 | 2 | 4)
            || clips.iter().any(|clip| {
                clip.len() != frames
                    || clip.iter().any(|frame| {
                        let w = frame.width as usize;
                        w == 0 && !frame.pixels.is_empty()
                            || w > 0
                                && (!frame.pixels.len().is_multiple_of(w)
                                    || w > 2 * SIDE
                                    || frame.pixels.len() / w > 2 * SIDE)
                    })
            })
        {
            return Err(invalid("invalid terrain mask"));
        }
        let raw = Frames(clips);
        let resolved = raw
            .reduced(false)
            .zip(raw.reduced(true))
            .map(|(soft, hard)| [soft, hard]);
        Ok(Self { raw, resolved })
    }

    pub(super) fn rasterize<'a>(
        &self,
        job: &Job,
        part: &Part,
        y: usize,
        height: usize,
        coverage: &'a mut Vec<u8>,
    ) -> Coverage<'a> {
        let (x, width) = (job.x, job.width);
        coverage.clear();
        let hard = matches!(part, Part::Main);
        // The plan is column-major. Repeated cells must accumulate their
        // coverage before thresholding, just like neighbouring overhangs.
        let resolved = self.resolved.as_ref().filter(|_| {
            job.tiles.iter().all(|t| t.cut == 0)
                && job.tiles.windows(2).all(|pair| pair[0] != pair[1])
        });
        let pitch = width * SCALE;
        if let Some(frames) = resolved {
            coverage.resize(width * height, 0);
            for tile in &job.tiles {
                frames[hard as usize].stamp::<false>(
                    coverage,
                    width,
                    tile.x - x,
                    tile.y as isize - y as isize,
                    tile.corners,
                );
            }
            return Coverage::Pixels(coverage);
        }
        coverage.resize(width * height * 4, 0);
        for tile in &job.tiles {
            let left = (tile.x - x) * SCALE;
            let top = ((tile.y + tile.cut) as isize - y as isize) * SCALE as isize;
            if tile.cut == 0 || matches!(part, Part::Floor) {
                self.raw
                    .stamp::<true>(coverage, pitch, left, top, tile.corners);
            } else {
                // Scale the assembled mask around a common origin. The
                // trim uses the same cut, the floor only moves down.
                let mut tile_mask = [0; SIDE * SIDE];
                self.raw
                    .stamp::<true>(&mut tile_mask, SIDE, 0, 0, tile.corners);
                let rows = SIDE - tile.cut * SCALE;
                let mut start = 0;
                for j in 0..rows {
                    let end = ((j + 1) * SIDE + rows / 2) / rows;
                    let row = (top + j as isize) as usize;
                    if row >= height * SCALE {
                        start = end;
                        continue;
                    }
                    let dst = &mut coverage[row * pitch + left..][..SIDE];
                    let count = (end - start) as u32;
                    for (i, p) in dst.iter_mut().enumerate() {
                        let sum: u32 = (start..end)
                            .map(|row| tile_mask[row * SIDE + i] as u32)
                            .sum();
                        *p = paint::mix(*p, 255, ((sum + count / 2) / count) as u8);
                    }
                    start = end;
                }
            }
        }
        Coverage::Samples {
            data: coverage,
            hard,
        }
    }
}

impl Frames {
    fn stamp<const MERGE: bool>(
        &self,
        dst: &mut [u8],
        pitch: usize,
        x: usize,
        y: isize,
        corners: [u8; 4],
    ) {
        for (group, k) in self.0.iter().zip(corners) {
            let clip = &group[if group.len() == 1 { 0 } else { k as usize - 1 }];
            if clip.width == 0 {
                continue;
            }
            let left = x as isize + clip.x as isize;
            let top = y + clip.y as isize;
            let dx = left.max(0) as usize;
            let sx = (-left).max(0) as usize;
            let width = pitch
                .saturating_sub(dx)
                .min((clip.width as usize).saturating_sub(sx));
            if width == 0 {
                continue;
            }
            let rows = clip
                .pixels
                .chunks_exact(clip.width as usize)
                .skip((-top).max(0) as usize);
            let out = dst.chunks_exact_mut(pitch).skip(top.max(0) as usize);
            for (row, source) in out.zip(rows) {
                let dest = &mut row[dx..dx + width];
                let source = &source[sx..sx + width];
                if !MERGE {
                    dest.copy_from_slice(source);
                    continue;
                }
                if uniform(source, 255) || uniform(dest, 0) {
                    dest.copy_from_slice(source);
                    continue;
                }
                for (p, &a) in dest.iter_mut().zip(source) {
                    *p = paint::mix(*p, 255, a);
                }
            }
        }
    }
}

pub(super) enum Coverage<'a> {
    Pixels(&'a [u8]),
    Samples { data: &'a [u8], hard: bool },
}

impl Coverage<'_> {
    pub(super) fn row<'a>(&'a self, y: usize, scratch: &'a mut [u8]) -> Option<&'a [u8]> {
        let width = scratch.len();
        match *self {
            Self::Pixels(data) => Some(&data[y * width..][..width]),
            Self::Samples { data, hard } => {
                let pitch = width * SCALE;
                let pair = &data[y * 2 * pitch..][..2 * pitch];
                if uniform(pair, 0) {
                    return None;
                }
                let (upper, lower) = pair.split_at(pitch);
                resolve(scratch, upper, lower, hard);
                Some(scratch)
            }
        }
    }
}

// BOX rounds once per axis. Solid silhouettes threshold each sample
// before resolving a pixel, never the result. Keep this integer loop
// independent from the texture blend so LLVM can vectorize it.
fn resolve(dst: &mut [u8], upper: &[u8], lower: &[u8], hard: bool) {
    // Rounding up after each axis maps 0..=4 hard samples to
    // [0, 64, 128, 192, 255]. Keep the two taps together in one lane.
    let pairs = dst
        .iter_mut()
        .zip(upper.as_chunks::<2>().0)
        .zip(lower.as_chunks::<2>().0);
    if hard {
        for ((d, &ab), &cd) in pairs {
            let count = |pair| {
                let v = u16::from_le_bytes(pair);
                ((v >> 7) & 1) + (v >> 15)
            };
            *d = ((count(ab) + count(cd)) << 6).min(255) as u8;
        }
    } else {
        for ((d, &ab), &cd) in pairs {
            let avg = |pair| {
                let v = u16::from_le_bytes(pair);
                ((v & 255) + (v >> 8) + 1) >> 1
            };
            *d = ((avg(ab) + avg(cd) + 1) >> 1) as u8;
        }
    }
}

#[test]
fn hard_edges_count_individual_taps_and_soft_edges_round_twice() {
    let mut out = [0; 5];
    let upper = [127, 127, 128, 0, 128, 128, 255, 0, 255, 255];
    let lower = [0, 0, 0, 0, 0, 0, 128, 255, 128, 128];
    resolve(&mut out, &upper, &lower, true);
    assert_eq!(out, [0, 64, 128, 192, 255]);
    resolve(&mut out, &upper, &lower, false);
    assert_eq!(out, [64, 32, 64, 160, 192]);
}

#[test]
fn odd_sample_offsets_keep_box_rounding_and_overhangs_stay_at_double_resolution() {
    let mut clip = Clip {
        x: 1,
        y: 1,
        width: 2,
        pixels: vec![127, 128, 253, 255],
    };
    assert_eq!(
        clip.reduced(0, 0, 4, false).unwrap().pixels,
        [32, 32, 64, 64]
    );
    assert_eq!(clip.reduced(0, 0, 4, true).unwrap().pixels, [0, 64, 64, 64]);
    clip.x = 3;
    assert!(clip.reduced(0, 0, 4, false).is_none());
}
