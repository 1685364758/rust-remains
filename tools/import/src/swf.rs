//! Only the tags used by the asset pipeline. Timeline coordinates are in author pixels.
use crate::Context;
use anyhow::{Context as _, Result, bail, ensure};
use image::RgbaImage;
use indexmap::IndexMap;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::PathBuf,
};

pub fn u16(data: &[u8]) -> u16 {
    u16::from_le_bytes([data[0], data[1]])
}
fn u32(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().unwrap())
}

pub fn inflate(data: &[u8]) -> Result<Vec<u8>> {
    let mut result = Vec::new();
    flate2::read::ZlibDecoder::new(data).read_to_end(&mut result)?;
    Ok(result)
}

pub fn unpack(mut raw: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(raw.len() > 8, "truncated SWF");
    match &raw[..3] {
        b"CWS" => {
            let data = inflate(&raw[8..])?;
            raw.truncate(8);
            raw[0] = b'F';
            raw.extend(data);
        }
        b"FWS" => {}
        _ => bail!("invalid SWF header"),
    }
    ensure!(u32(&raw[4..]) as usize == raw.len(), "SWF length mismatch");
    Ok(raw)
}

pub fn tags(data: &[u8], offset: usize) -> Result<Vec<(u16, &[u8])>> {
    let mut result = Vec::new();
    let mut buf = data.get(offset..).context("missing SWF timeline")?;
    while let Some((header, rest)) = buf.split_first_chunk::<2>() {
        let value = u16(header);
        let code = value >> 6;
        let mut len = (value & 63) as usize;
        buf = rest;
        if len == 63 {
            let (n, rest) = buf
                .split_first_chunk::<4>()
                .context("truncated SWF tag size")?;
            len = u32(n) as usize;
            buf = rest;
        }
        if code == 0 {
            return Ok(result);
        }
        let (body, rest) = buf.split_at_checked(len).context("truncated SWF tag")?;
        result.push((code, body));
        buf = rest;
    }
    bail!("missing SWF End tag")
}

pub fn rect_size(first: u8) -> usize {
    (5 + 4 * (first >> 3) as usize).div_ceil(8)
}
pub fn movie_tags(data: &[u8]) -> Result<Vec<(u16, &[u8])>> {
    tags(data, 12 + rect_size(data[8]))
}

pub fn tag(code: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + body.len());
    out.extend((code << 6 | 63).to_le_bytes());
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}
pub fn bits(fields: &[(usize, i32)]) -> Vec<u8> {
    let mut out = vec![0; fields.iter().map(|f| f.0).sum::<usize>().div_ceil(8)];
    let mut i = 0;
    for &(size, value) in fields {
        for n in (0..size).rev() {
            out[i / 8] |= (((value >> n) & 1) as u8) << (7 - i % 8);
            i += 1;
        }
    }
    out
}

pub struct Stream<'a> {
    pub data: &'a [u8],
    pub bit: usize,
}
impl<'a> Stream<'a> {
    pub fn new(data: &'a [u8], start: usize) -> Self {
        Self {
            data,
            bit: start * 8,
        }
    }
    pub fn align(&mut self) {
        self.bit = self.bit.next_multiple_of(8)
    }
    pub fn read(&mut self, n: usize) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        let start = self.bit / 8;
        self.bit += n;
        let word = self
            .data
            .get(start..self.bit.div_ceil(8))
            .context("truncated SWF field")?
            .iter()
            .fold(0u64, |a, &b| (a << 8) | u64::from(b));
        Ok(((word >> ((8 - self.bit % 8) % 8)) & ((1u64 << n) - 1)) as u32)
    }
    pub fn signed(&mut self, n: usize) -> Result<i32> {
        if n == 0 {
            return Ok(0);
        }
        let shift = 32 - n;
        Ok(((self.read(n)? << shift) as i32) >> shift)
    }
    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.read(8)? as u8)
    }
    pub fn word(&mut self) -> Result<u16> {
        Ok((self.read(16)? as u16).swap_bytes())
    }
    pub fn pair(&mut self, n: usize) -> Result<(i32, i32)> {
        Ok((self.signed(n)?, self.signed(n)?))
    }
    pub fn rect(&mut self) -> Result<[i32; 4]> {
        let n = self.read(5)? as usize;
        let (l, r) = self.pair(n)?;
        let (t, b) = self.pair(n)?;
        self.align();
        Ok([l, r, t, b])
    }
    fn xy(&mut self) -> Result<(i32, i32)> {
        let n = self.read(5)? as usize;
        self.pair(n)
    }
    pub fn matrix(&mut self, gradient: bool) -> Result<[f64; 6]> {
        let (a, d) = if self.read(1)? != 0 {
            self.xy()?
        } else {
            (65536, 65536)
        };
        let (b, c) = if self.read(1)? != 0 {
            self.xy()?
        } else {
            (0, 0)
        };
        let (x, y) = self.xy()?;
        self.align();
        let k = if gradient { 1. / 80. } else { 1. / 65536. };
        Ok([
            a as f64 * k,
            b as f64 * k,
            c as f64 * k,
            d as f64 * k,
            x as f64 / 20.,
            y as f64 / 20.,
        ])
    }
    pub fn color(&mut self, alpha: bool) -> Result<[u8; 4]> {
        Ok([
            self.byte()?,
            self.byte()?,
            self.byte()?,
            if alpha { self.byte()? } else { 255 },
        ])
    }
    pub fn cx(&mut self) -> Result<([f64; 4], [f64; 4])> {
        let add = self.read(1)? != 0;
        let mult = self.read(1)? != 0;
        let n = self.read(4)? as usize;
        let mut m = [1.; 4];
        let mut a = [0.; 4];
        if mult {
            for v in &mut m {
                *v = self.signed(n)? as f64 / 256.;
            }
        }
        if add {
            for v in &mut a {
                *v = self.signed(n)? as f64;
            }
        }
        self.align();
        Ok((m, a))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix {
    pub sx: f64,
    pub sy: f64,
    pub skew_x: f64,
    pub skew_y: f64,
    pub x: f64,
    pub y: f64,
}
impl From<[f64; 6]> for Matrix {
    fn from([sx, skew_y, skew_x, sy, x, y]: [f64; 6]) -> Self {
        Self {
            sx,
            skew_y,
            skew_x,
            sy,
            x,
            y,
        }
    }
}
impl Default for Matrix {
    fn default() -> Self {
        [1., 0., 0., 1., 0., 0.].into()
    }
}
impl Matrix {
    pub fn array(self) -> [f64; 6] {
        [self.sx, self.skew_y, self.skew_x, self.sy, self.x, self.y]
    }
    pub fn apply(self, x: f64, y: f64) -> (f64, f64) {
        (
            self.x + x * self.sx + y * self.skew_x,
            self.y + x * self.skew_y + y * self.sy,
        )
    }
}
pub fn transform(data: &[u8]) -> Result<Matrix> {
    Ok(Stream::new(data, 0).matrix(false)?.into())
}
pub fn rect(data: &[u8]) -> Result<[f64; 4]> {
    Ok(Stream::new(data, 0).rect()?.map(|x| x as f64 / 20.))
}
fn string(data: &[u8]) -> Result<&str> {
    let end = data
        .iter()
        .position(|&b| b == 0)
        .context("unterminated SWF string")?;
    Ok(std::str::from_utf8(&data[..end])?)
}
pub fn labels(sprite: &[u8]) -> Result<IndexMap<String, u16>> {
    let mut result = IndexMap::new();
    let mut frame = 1;
    for (kind, body) in tags(sprite, 4)? {
        match kind {
            1 => frame += 1,
            43 => {
                result.insert(string(body)?.to_owned(), frame);
            }
            _ => {}
        }
    }
    Ok(result)
}
pub fn placement_header(tag: u16, body: &[u8]) -> Result<(u16, Option<u16>, usize)> {
    let mut cursor = Stream::new(body, 0);
    let flags = cursor.byte()?;
    let extra = if tag == 70 { cursor.byte()? } else { 0 };
    let depth = cursor.word()?;
    if extra & 8 != 0 || extra & 16 != 0 && flags & 2 != 0 {
        cursor.bit += (string(&body[cursor.bit / 8..])?.len() + 1) * 8;
    }
    let number = if flags & 2 != 0 {
        Some(cursor.word()?)
    } else {
        None
    };
    Ok((depth, number, cursor.bit / 8))
}
pub fn instance_name(tag: u16, body: &[u8]) -> Result<Option<&str>> {
    if body[0] & 32 == 0 {
        return Ok(None);
    }
    let (_, _, at) = placement_header(tag, body)?;
    let mut s = Stream::new(body, at);
    if body[0] & 4 != 0 {
        s.matrix(false)?;
    }
    if body[0] & 8 != 0 {
        s.cx()?;
    }
    if body[0] & 16 != 0 {
        s.word()?;
    }
    Ok(Some(string(&body[s.bit / 8..])?))
}

pub type Child = (Option<String>, u16, Matrix);
fn instances(sprite: &[u8], first_only: bool) -> Result<Vec<Child>> {
    let mut states = BTreeMap::new();
    let mut result = Vec::new();
    for (tag, body) in tags(sprite, 4)? {
        match tag {
            1 if first_only => break,
            28 => {
                states.remove(&u16(body));
            }
            26 | 70 => {
                let (depth, number, at) = placement_header(tag, body)?;
                let m = states.entry(depth).or_default();
                if body[0] & 4 != 0 {
                    *m = transform(&body[at..])?;
                } else if body[0] & 1 == 0 {
                    *m = Matrix::default();
                }
                if let Some(n) = number {
                    result.push((instance_name(tag, body)?.map(str::to_owned), n, *m));
                }
            }
            _ => {}
        }
    }
    Ok(result)
}
pub fn placements(sprite: &[u8], first_only: bool) -> Result<Vec<(u16, Matrix)>> {
    Ok(instances(sprite, first_only)?
        .into_iter()
        .map(|(_, n, m)| (n, m))
        .collect())
}

pub fn lossless(body: &[u8], alpha: bool) -> Result<RgbaImage> {
    ensure!(body.len() >= 7 && body[2] == 5, "expected XRGB or ARGB");
    let (w, h) = (u16(&body[3..]) as u32, u16(&body[5..]) as u32);
    let mut buf = inflate(&body[7..])?;
    ensure!(
        buf.len() == w as usize * h as usize * 4,
        "invalid lossless pixel count"
    );
    for p in buf.as_chunks_mut::<4>().0 {
        p.rotate_left(1);
        if !alpha {
            p[3] = 255;
        }
        crate::alpha::straight(p);
    }
    RgbaImage::from_raw(w, h, buf).context("incomplete lossless image")
}

pub fn bitmap(body: &[u8]) -> Result<RgbaImage> {
    let end = 6 + u32(&body[2..]) as usize;
    let (jpeg, alpha) = body.split_at_checked(end).context("truncated JPEG3")?;
    let mut image =
        image::load_from_memory_with_format(&jpeg[6..], image::ImageFormat::Jpeg)?.into_rgba8();
    let alpha = inflate(alpha)?;
    ensure!(alpha.len() == image.len() / 4, "JPEG3 alpha plane size");
    for (p, a) in image.pixels_mut().zip(alpha) {
        p[3] = a;
        crate::alpha::straight(&mut p.0);
    }
    Ok(image)
}

// Keep the original DCT stream only for uncropped images. The checksum binds it
// to the staged RGBA pixels, whose alpha plane is always preserved losslessly.
pub type Originals = BTreeMap<String, (u32, Vec<u8>)>;

pub struct Bitmap {
    tag: u16,
    bytes: Vec<u8>,
}

impl Bitmap {
    pub fn decode(&self) -> Result<RgbaImage> {
        match self.tag {
            20 | 36 => lossless(&self.bytes, self.tag == 36),
            35 => bitmap(&self.bytes),
            _ => Ok(image::load_from_memory(&self.bytes[2..])?.into_rgba8()),
        }
    }

    pub fn retain_jpeg(&self, key: String, pixels: &[u8], originals: &mut Originals) {
        let jpeg = match self.tag {
            6 | 21 => &self.bytes[2..],
            35 => &self.bytes[6..6 + u32(&self.bytes[2..]) as usize],
            _ => return,
        };
        if jpeg.starts_with(&[0xff, 0xd8]) {
            originals.insert(key, (crc32fast::hash(pixels), jpeg.to_vec()));
        }
    }
}

pub struct Movie {
    pub raw: Vec<u8>,
    pub symbols: BTreeMap<String, u16>,
    pub sprites: BTreeMap<u16, Vec<u8>>,
    pub shapes: BTreeMap<u16, [f64; 4]>,
    pub texts: BTreeMap<u16, Vec<u8>>,
    stage: PathBuf,
    path: PathBuf,
    jar: PathBuf,
}

impl Movie {
    pub fn open(cx: &Context, name: &str) -> Result<Self> {
        let path = cx.input.join(format!("{name}.swf"));
        let raw = unpack(fs::read(&path).with_context(|| path.display().to_string())?)?;
        let mut symbols = BTreeMap::new();
        let mut sprites = BTreeMap::new();
        let mut shapes = BTreeMap::new();
        let mut texts = BTreeMap::new();
        for (tag, b) in movie_tags(&raw)? {
            match tag {
                39 => {
                    sprites.insert(u16(b), b.to_vec());
                }
                2 | 22 | 32 | 83 => {
                    shapes.insert(u16(b), rect(&b[2..])?);
                }
                37 => {
                    texts.insert(u16(b), b[2..].to_vec());
                }
                76 => {
                    let mut p = 2;
                    for _ in 0..u16(b) {
                        let n = u16(&b[p..]);
                        let key = string(&b[p + 2..])?;
                        symbols.insert(key.to_owned(), n);
                        p += 3 + key.len();
                    }
                }
                _ => {}
            }
        }
        Ok(Self {
            raw,
            symbols,
            sprites,
            shapes,
            texts,
            path,
            stage: cx.out.join("work/room-art").join(name),
            jar: cx.root.join(".tool/ffdec/ffdec.jar"),
        })
    }

    pub fn bitmaps(&self) -> Result<BTreeMap<u16, Bitmap>> {
        Ok(movie_tags(&self.raw)?
            .into_iter()
            .filter(|(tag, _)| matches!(tag, 6 | 20 | 21 | 35 | 36))
            .map(|(tag, data)| {
                (
                    u16(data),
                    Bitmap {
                        tag,
                        bytes: data.to_vec(),
                    },
                )
            })
            .collect())
    }

    pub fn children(&self, id: u16) -> Result<Vec<Child>> {
        instances(&self.sprites[&id], true)
    }
    pub fn child(&self, id: u16, name: &str) -> Result<(u16, Matrix)> {
        self.children(id)?
            .into_iter()
            .find(|c| c.0.as_deref().unwrap_or("") == name)
            .map(|(_, n, m)| (n, m))
            .with_context(|| format!("missing child {name} of sprite {id}"))
    }
    pub fn bounds(&self, id: u16, first_only: bool) -> Result<[f64; 4]> {
        if let Some(&bounds) = self.shapes.get(&id) {
            return Ok(bounds);
        }
        let sprite = self
            .sprites
            .get(&id)
            .with_context(|| format!("unknown sprite {id}"))?;
        self.sprite_bounds(sprite, first_only)
            .with_context(|| format!("bounds of {id}"))
    }
    pub fn sprite_bounds(&self, sprite: &[u8], first_only: bool) -> Result<[f64; 4]> {
        let (mut l, mut r, mut t, mut b) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for (n, m) in placements(sprite, first_only)? {
            let [x0, x1, y0, y1] = self.bounds(n, first_only)?;
            for x in [x0, x1] {
                for y in [y0, y1] {
                    let (x, y) = m.apply(x, y);
                    l = l.min(x);
                    r = r.max(x);
                    t = t.min(y);
                    b = b.max(y);
                }
            }
        }
        // Empty attachment markers register a point at the local origin.
        if !l.is_finite() {
            return Ok([0.; 4]);
        }
        Ok([l, r, t, b])
    }

    pub fn single_shape(&self, id: u16, mut frame: u16) -> Result<Option<u16>> {
        let mut layers = BTreeMap::new();
        for (tag, body) in tags(&self.sprites[&id], 4)? {
            match tag {
                1 => {
                    frame -= 1;
                    if frame == 0 {
                        break;
                    }
                }
                28 => {
                    layers.remove(&u16(body));
                }
                26 | 70 => {
                    let (depth, n, at) = placement_header(tag, body)?;
                    let plain = tag == 26
                        && match body[0] {
                            6 => transform(&body[at..])? == Matrix::default(),
                            3 => layers.get(&depth).is_some_and(Option::is_some),
                            _ => false,
                        };
                    layers.insert(depth, if plain { n } else { None });
                }
                _ => {}
            }
        }
        if layers.len() == 1
            && let Some(Some(n)) = layers.into_values().next()
            && let Some([left, right, _, bottom]) = self.shapes.get(&n)
            && ((left + right) * 20.).round().abs() <= 1.
            && *bottom == 0.
        {
            return Ok(Some(n));
        }
        Ok(None)
    }

    pub fn folder(&self, id: u16) -> Option<PathBuf> {
        let bare = self.stage.join(format!("DefineSprite_{id}"));
        if bare.is_dir() {
            return Some(bare);
        }
        let prefix = format!("DefineSprite_{id}_");
        fs::read_dir(&self.stage)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .map(|e| e.path())
    }
    pub fn prepare(&self, numbers: impl IntoIterator<Item = u16>) -> Result<()> {
        let all: BTreeSet<_> = numbers.into_iter().collect();
        let mut missing = Vec::new();
        for id in all {
            if let Some(folder) = self.folder(id)
                && (1..=u16(&self.sprites[&id][2..]))
                    .all(|n| folder.join(format!("{n}.png")).is_file())
            {
                continue;
            }
            missing.push(id.to_string());
        }
        if !missing.is_empty() {
            fs::create_dir_all(&self.stage)?;
            crate::ffdec(
                &self.jar,
                [
                    "-selectid",
                    &missing.join(","),
                    "-zoom",
                    "2",
                    "-export",
                    "sprite",
                    self.stage.to_str().unwrap(),
                    self.path.to_str().unwrap(),
                ],
                &self.stage.with_extension("log"),
            )?;
        }
        Ok(())
    }
    pub fn image(&self, id: u16, frame: u16) -> Result<RgbaImage> {
        let path = || self.folder(id).map(|dir| dir.join(format!("{frame}.png")));
        let file = match path() {
            Some(path) if path.is_file() => path,
            _ => {
                self.prepare([id])?;
                path().with_context(|| format!("missing sprite {id}"))?
            }
        };
        Ok(image::open(&file)
            .with_context(|| file.display().to_string())?
            .into_rgba8())
    }
}

#[test]
fn opaque_and_premultiplied_bitmap_planes_are_distinct() -> Result<()> {
    use std::io::Write;
    let bitmap = |bytes: &[u8]| -> Result<Vec<u8>> {
        let mut e =
            flate2::write::ZlibEncoder::new(vec![0, 0, 5, 1, 0, 1, 0], flate2::Compression::fast());
        e.write_all(bytes)?;
        Ok(e.finish()?)
    };
    let cell = bitmap(&[85, 40, 10, 1])?;
    assert_eq!(lossless(&cell, true)?[(0, 0)].0, [120, 30, 3, 85]);
    assert_eq!(lossless(&cell, false)?[(0, 0)].0, [40, 10, 1, 255]);
    assert!(lossless(&bitmap(&[85, 40, 10, 1, 0])?, true).is_err());
    Ok(())
}
