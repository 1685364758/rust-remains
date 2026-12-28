//! Build compact room commands, shared coverage masks and lossless texture pages.
//! A room references at most 32 quadrants per page. Pixel coordinates are
//! delta-coded within each batch without changing paint order.
use super::{PATCH, PATCH_BYTES, Recipe, invalid};
use crate::content::{Writer, bitmap};
use serde::{Deserialize, Serialize, Serializer};
use std::{collections::HashMap, io};

const AREA: usize = PATCH * PATCH;

#[derive(Deserialize, Serialize)]
struct SourceBatch {
    page: u32,
    #[serde(serialize_with = "commands")]
    patches: Vec<(usize, u8, bool)>,
}

fn commands<S: Serializer>(patches: &[(usize, u8, bool)], out: S) -> Result<S::Ok, S::Error> {
    use serde::ser::Error;
    let mut prev = 0;
    let mut bytes = Vec::with_capacity(patches.len() * 2);
    for &(cell, slot, opaque) in patches {
        if slot >= 32 || cell < prev || cell > u32::MAX as usize {
            return Err(S::Error::custom("invalid material page placement"));
        }
        let delta = cell - prev;
        prev = cell;
        let code = slot | (u8::from(opaque) << 5);
        if (1..=3).contains(&delta) {
            bytes.push(code | ((delta as u8) << 6));
        } else {
            bytes.push(code);
            let mut varint = [0; 5];
            bytes.extend_from_slice(
                postcard::to_slice(&(delta as u32), &mut varint).map_err(S::Error::custom)?,
            );
        }
    }
    out.serialize_bytes(&bytes)
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Stamp,
    Shadow,
    Tiles,
}

#[derive(Default)]
pub struct Compiler {
    stamps: HashMap<u32, (u32, u32)>,
    shadows: std::collections::HashSet<u32>,
    masks: Vec<u8>,
    ids: HashMap<[u8; AREA], u16>,
}

impl Compiler {
    pub fn recipe(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        let room: Recipe<SourceBatch> =
            postcard::from_bytes(data).map_err(|e| invalid(e.to_string()))?;
        for stamp in std::iter::once(&room.wallpaper).chain(room.objects.iter().map(|o| &o.stamp)) {
            if stamp.index != 0 {
                self.stamps
                    .insert(stamp.index, (stamp.width as u32, stamp.height as u32));
            }
        }
        self.shadows.extend(room.shadow.iter().map(|b| b.page));
        postcard::to_allocvec(&room).map_err(|e| invalid(e.to_string()))
    }

    pub fn page(&mut self, pack: &mut Writer, key: &str, data: &[u8]) -> io::Result<()> {
        let index = key
            .strip_prefix("terrain/")
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(|| invalid("invalid terrain key"))?;
        if let Some(&(w, h)) = self.stamps.get(&index) {
            let bytes = bitmap::encode(w, h, data)?;
            if bitmap::decode(&bytes)?.2 != data {
                return Err(invalid("stamp changed"));
            }
            return pack.store(key, &bytes);
        }
        if self.shadows.contains(&index) {
            return pack.add(key, data);
        }
        let bytes = self.encode(data)?;
        if decode(&mut bytes.clone(), &self.masks)? != data {
            return Err(invalid("material changed"));
        }
        pack.add(key, &bytes)
    }
    pub fn finish(self, pack: &mut Writer) -> io::Result<()> {
        pack.add("terrain/coverage", &self.masks)
    }

    fn encode(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        let (tiles, remainder) = data.as_chunks::<PATCH_BYTES>();
        if !remainder.is_empty() || !(1..=32).contains(&tiles.len()) {
            return Err(invalid("bad material page size"));
        }
        let count = tiles.len();
        let n = count * AREA;
        let mut buf = vec![0; count * 2 + n * 3];
        let (index, planes) = buf.split_at_mut(count * 2);
        for (t, tile) in tiles.iter().enumerate() {
            let a: [u8; AREA] = std::array::from_fn(|i| tile[i * 4 + 3]);
            let id = if let Some(&id) = self.ids.get(&a) {
                id
            } else {
                let id =
                    u16::try_from(self.ids.len()).map_err(|_| invalid("too many terrain masks"))?;
                self.masks.extend_from_slice(&a);
                self.ids.insert(a, id);
                id
            };
            index[t * 2..t * 2 + 2].copy_from_slice(&id.to_le_bytes());
        }
        for (i, &[r, g, b, _]) in data.as_chunks::<4>().0.iter().enumerate() {
            planes[i] = r.wrapping_sub(g);
            planes[n + i] = g;
            planes[2 * n + i] = b.wrapping_sub(g);
        }
        for p in planes.chunks_exact_mut(n) {
            for i in (PATCH..n).rev() {
                p[i] = p[i].wrapping_sub(p[i - PATCH]);
            }
        }
        Ok(buf)
    }
}

pub(super) fn decode(data: &mut [u8], masks: &[u8]) -> io::Result<Vec<u8>> {
    const BYTES: usize = 2 + 3 * AREA;
    let count = data.len() / BYTES;
    if count == 0 || count > 32 || data.len() != count * BYTES {
        return Err(invalid("invalid material page"));
    }
    let (index, planes) = data.split_at_mut(count * 2);
    let n = count * AREA;
    for plane in planes.chunks_exact_mut(n) {
        let mut rows = plane.as_chunks_mut::<PATCH>().0.iter_mut();
        let mut above = rows.next().unwrap();
        for row in rows {
            for i in 0..PATCH {
                row[i] = row[i].wrapping_add(above[i]);
            }
            above = row;
        }
    }
    let masks = masks.as_chunks::<AREA>().0;
    let mut pixels = Vec::with_capacity(n);
    for (i, &id) in index.as_chunks::<2>().0.iter().enumerate() {
        let alpha = masks
            .get(usize::from(u16::from_le_bytes(id)))
            .ok_or_else(|| invalid("unknown terrain mask"))?;
        let start = i * AREA;
        let r = &planes[start..][..AREA];
        let g = &planes[n + start..][..AREA];
        let b = &planes[2 * n + start..][..AREA];
        pixels.extend((0..AREA).map(|i| {
            [
                r[i].wrapping_add(g[i]),
                g[i],
                b[i].wrapping_add(g[i]),
                alpha[i],
            ]
        }));
    }
    Ok(pixels.into_flattened())
}
