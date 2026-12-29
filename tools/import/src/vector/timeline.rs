//! Resolve placement updates into immutable, depth-ordered display lists.
//! Child clocks advance only where a particular game clip calls for them.
use super::*;

#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub(super) enum Effect {
    #[default]
    Normal,
    Blend(u8),
    Filter,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Placement {
    pub depth: u16,
    pub number: u16,
    pub matrix: Matrix,
    pub color: Color,
    pub ratio: u16,
    pub end: u16,
    pub start: u16,
    pub name: String,
    pub effect: Effect,
    pub blur: Option<(f64, f64, u8)>,
}
impl Placement {
    pub fn simple(&self, id: Id) -> Op {
        if self.effect == Effect::Blend(4) {
            Op::Screen(id, self.matrix)
        } else {
            Op::Child(id, self.matrix)
        }
    }
    pub fn plain(number: u16) -> Self {
        Self {
            depth: 0,
            number,
            matrix: ID,
            color: WHITE,
            ratio: 0,
            end: 0,
            start: 1,
            name: String::new(),
            effect: Effect::Normal,
            blur: None,
        }
    }
}

fn string(s: &mut Stream) -> Result<String> {
    let start = s.bit / 8;
    let rest = s.data.get(start..).context("truncated string")?;
    let text = &rest[..rest
        .iter()
        .position(|&b| b == 0)
        .context("unterminated string")?];
    s.bit += (text.len() + 1) * 8;
    Ok(std::str::from_utf8(text)?.to_owned())
}

pub(super) fn timeline(data: &[u8]) -> Result<Vec<Vec<Placement>>> {
    let count = swf::u16(data.get(2..4).context("truncated sprite header")?) as usize;
    let mut frames = Vec::with_capacity(count);
    let mut layers: BTreeMap<u16, Placement> = BTreeMap::new();
    for (kind, b) in swf::tags(data, 4)? {
        match kind {
            1 => {
                frames.push(layers.values().cloned().collect());
            }
            28 => {
                layers.remove(&swf::u16(b));
            }
            26 | 70 => {
                let (depth, number, start) = swf::placement_header(kind, b)?;
                let (flags, extras) = (b[0], if kind == 70 { b[1] } else { 0 });
                let mut s = Stream::new(b, start);
                let mut p = if flags & 1 != 0 {
                    layers.remove(&depth)
                } else {
                    None
                }
                .unwrap_or_else(|| Placement::plain(0));
                p.depth = depth;
                if let Some(number) = number {
                    p.number = number;
                    p.start = frames.len() as u16 + 1;
                }
                if flags & 4 != 0 {
                    p.matrix = s.matrix(false)?;
                }
                if flags & 8 != 0 {
                    p.color = s.cx()?;
                }
                if flags & 16 != 0 {
                    p.ratio = s.word()?;
                }
                if flags & 32 != 0 {
                    p.name = string(&mut s)?;
                }
                if flags & 64 != 0 {
                    p.end = s.word()?;
                }
                let filters = if extras & 1 != 0 { s.byte()? } else { 0 };
                if filters != 0 {
                    p.effect = Effect::Filter;
                    p.blur = if filters == 1 && s.byte()? == 1 {
                        Some((fixed(&mut s)?, fixed(&mut s)?, s.byte()? >> 3))
                    } else {
                        None
                    };
                } else if extras & 2 != 0 {
                    p.effect = match s.byte()? {
                        0 | 1 => Effect::Normal,
                        n => Effect::Blend(n),
                    };
                    p.blur = None;
                }
                layers.insert(depth, p);
            }
            _ => {}
        }
    }
    ensure!(
        frames.len() == count,
        "expected {count} sprite frames, found {}",
        frames.len()
    );
    Ok(frames)
}

pub(super) fn fixed(s: &mut Stream) -> Result<f64> {
    let lo = s.word()? as u32;
    let hi = s.word()? as u32;
    Ok((lo | (hi << 16)) as f64 / 65536.)
}

pub(super) fn glow(raw: &[u8], expected: Option<u8>) -> Result<Glow> {
    let mut s = Stream::new(raw, 0);
    ensure!(s.byte()? == 1 && s.byte()? == 2, "expected one glow");
    let rgba = s.color(true)?;
    let (x, y) = (fixed(&mut s)?, fixed(&mut s)?);
    let strength = s.word()? as f64 / 256.;
    let flags = s.byte()?;
    ensure!(
        x == y && flags & 0xe0 == 0x20 && expected.is_none_or(|f| flags == f),
        "unexpected glow filter"
    );
    Ok(Glow(rgba, x * f64::from(flags & 31).sqrt(), strength))
}

#[derive(PartialEq, Hash, Eq, Clone, Copy)]
pub(super) struct Key(u16, u16, u16, [OrderedFloat<f64>; 8]);
pub(super) fn key(id: u16, frame: u16, ratio: u16, (mul, add): Color) -> Key {
    Key(
        id,
        frame,
        ratio,
        std::array::from_fn(|i| OrderedFloat(if i < 4 { mul[i] } else { add[i - 4] })),
    )
}

pub struct Movie<'a> {
    pub(super) ui: &'a swf::Movie,
    pub(super) pack: Pack,
    records: HashMap<u16, (u16, &'a [u8])>,
    pub(super) shapes: HashMap<(u16, u16), std::rc::Rc<Vec<shape::Drawing>>>,
    frames: HashMap<u16, Vec<Vec<Placement>>>,
    pub(super) cache: HashMap<Key, Id>,
    images: HashMap<u16, Id>,
    active: HashSet<u16>,
}
impl<'a> Movie<'a> {
    pub fn new(ui: &'a swf::Movie) -> Result<Self> {
        let mut records = HashMap::new();
        for (k, b) in swf::movie_tags(&ui.raw)? {
            if matches!(
                k,
                2 | 11 | 20 | 21 | 22 | 32 | 34 | 35 | 36 | 37 | 39 | 46 | 75 | 83 | 84
            ) {
                ensure!(b.len() >= 2, "missing SWF symbol id");
                records.insert(swf::u16(b), (k, b));
            }
        }
        Ok(Self {
            ui,
            records,
            pack: Pack::default(),
            shapes: HashMap::new(),
            frames: HashMap::new(),
            cache: HashMap::new(),
            images: HashMap::new(),
            active: HashSet::new(),
        })
    }
    pub(super) fn record(&self, id: u16) -> Result<(u16, &'a [u8])> {
        self.records
            .get(&id)
            .copied()
            .with_context(|| format!("missing SWF symbol {id}"))
    }
    pub(super) fn count(&self, id: u16) -> u16 {
        match self.records.get(&id) {
            Some((39, b)) => swf::u16(&b[2..]),
            _ => 1,
        }
    }
    pub(super) fn labels(&self, id: u16) -> Result<IndexMap<String, u16>> {
        swf::labels(self.record(id)?.1)
    }
    pub(super) fn layers(&mut self, id: u16, frame: u16) -> Result<Vec<Placement>> {
        if !self.frames.contains_key(&id) {
            let frames = timeline(self.record(id)?.1)?;
            self.frames.insert(id, frames);
        }
        self.frames[&id]
            .get(frame.checked_sub(1).context("frame indices start at one")? as usize)
            .cloned()
            .with_context(|| format!("missing frame {frame} in {id}"))
    }
    pub(crate) fn child_clip(&mut self, id: u16, frame: u16) -> Result<u16> {
        Ok(self.one(id, frame)?.number)
    }
    pub(super) fn one(&mut self, id: u16, frame: u16) -> Result<Placement> {
        let mut layers = self.layers(id, frame)?;
        ensure!(layers.len() == 1, "expected one layer in {id}/{frame}");
        Ok(layers.pop().unwrap())
    }
    pub(super) fn paths(
        &mut self,
        id: u16,
        ratio: u16,
    ) -> Result<std::rc::Rc<Vec<shape::Drawing>>> {
        if let Some(paths) = self.shapes.get(&(id, ratio)) {
            return Ok(paths.clone());
        }
        let paths = std::rc::Rc::new(
            shape::decode(self.record(id)?, ratio, false).with_context(|| format!("shape {id}"))?,
        );
        self.shapes.insert((id, ratio), paths.clone());
        Ok(paths)
    }
    fn mask(&mut self, p: &Placement) -> Result<Op> {
        let paths = self.paths(p.number, p.ratio)?;
        let segments: Vec<_> = paths
            .iter()
            .filter(|(_, _, w)| *w == 0.)
            .flat_map(|(s, _, _)| s.iter().copied())
            .collect();
        ensure!(!segments.is_empty(), "empty clip {}", p.number);
        Ok(Op::Clip(self.pack.path(segments), p.matrix))
    }
    pub(super) fn group(&mut self, layers: &[Placement], color: Color) -> Result<Vec<Op>> {
        self.group_with(layers, color, |m, p, c| m.draw(p.number, 1, p.ratio, c))
    }
    pub(super) fn group_with(
        &mut self,
        layers: &[Placement],
        color: Color,
        mut resolve: impl FnMut(&mut Self, &Placement, Color) -> Result<Id>,
    ) -> Result<Vec<Op>> {
        let mut ops = Vec::new();
        let mut clips = Vec::new();
        for p in layers {
            let op = match p.effect {
                Effect::Normal => Op::Child,
                Effect::Blend(4) => Op::Screen,
                Effect::Blend(13) => Op::Overlay,
                Effect::Blend(14) => Op::HardLight,
                Effect::Filter
                    if p.end == 0
                        && self.record(p.number)?.0 == 39
                        && self.layers(p.number, 1)?.is_empty() =>
                {
                    continue;
                }
                _ => return Err(Raster::Effect.into()),
            };
            while clips.last().is_some_and(|&end| end < p.depth) {
                clips.pop();
                ops.push(Op::Pop);
            }
            if p.end > 0 {
                ensure!(
                    clips.last().is_none_or(|&end| end >= p.end),
                    "intersecting masks"
                );
                clips.push(p.end);
                ops.push(self.mask(p)?);
            } else {
                let child = resolve(self, p, tint(color, p.color))?;
                if !self.pack.ops(child).is_empty() {
                    ops.push(op(child, p.matrix));
                }
            }
        }
        ops.extend(clips.iter().map(|_| Op::Pop));
        Ok(ops)
    }
    pub(super) fn grouped(&mut self, layers: &[Placement]) -> Result<Id> {
        let ops = self.group(layers, WHITE)?;
        Ok(self.pack.node(ops))
    }
    pub(super) fn node(&mut self, id: u16, frame: u16) -> Result<Id> {
        self.draw(id, frame, 0, WHITE)
    }
    pub(super) fn child(&mut self, p: &Placement, frame: u16) -> Result<Id> {
        self.draw(p.number, frame, p.ratio, p.color)
    }
    pub(super) fn draw(&mut self, id: u16, frame: u16, ratio: u16, color: Color) -> Result<Id> {
        let k = key(id, frame, ratio, color);
        if let Some(&node) = self.cache.get(&k) {
            return Ok(node);
        }
        ensure!(self.active.insert(id), "recursive sprite {id}");
        let result = self.build(id, frame, ratio, color);
        self.active.remove(&id);
        let node = result?;
        self.cache.insert(k, node);
        Ok(node)
    }
    fn build(&mut self, id: u16, frame: u16, ratio: u16, color: Color) -> Result<Id> {
        let ops = if self.record(id)?.0 == 39 {
            let layers = self.layers(id, frame)?;
            self.group(&layers, color)?
        } else {
            let paths = self.paths(id, ratio)?;
            let mut ops = Vec::new();
            for (path, brush, w) in paths.iter() {
                let shape::Brush::Paint(p) = brush else {
                    bail!("bitmap in vector path")
                };
                ops.push(Op::Draw(
                    self.pack.path(path.clone()),
                    self.pack.paint(p.tinted(color)),
                    *w,
                ));
            }
            ops
        };
        Ok(self.pack.node(ops))
    }
    pub fn bounds(&mut self, root: u16, frame: u16) -> Result<Bounds> {
        let node = self.node(root, frame)?;
        self.pack.bounds(node, ID)
    }
    pub(super) fn image(&mut self, id: u16) -> Result<Id> {
        if let Some(&index) = self.images.get(&id) {
            return Ok(index);
        }
        let (tag, block) = self.record(id)?;
        let image = match tag {
            20 | 36 => swf::lossless(block, tag == 36)?,
            21 => image::load_from_memory(&block[2..])?.into_rgba8(),
            35 => swf::bitmap(block)?,
            _ => bail!("expected bitmap {id}"),
        };
        let index = self.pack.image(image);
        self.images.insert(id, index);
        Ok(index)
    }
    pub(super) fn bitmap(&mut self, p: &Placement) -> Result<Op> {
        let (image, matrix) = shape::single_bitmap(self.record(p.number)?)?;
        Ok(Op::Image(self.image(image)?, compose(p.matrix, matrix)))
    }
    pub(super) fn register(
        &mut self,
        key: impl Into<String>,
        number: u16,
        frame: u16,
        m: Matrix,
        size: (u32, u32),
    ) -> Result<()> {
        let node = self.node(number, frame)?;
        let node = if m == ID {
            node
        } else {
            self.pack.place(node, m)
        };
        self.pack.canvas(key, node, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_keep_the_child_clock_and_replacements_restart_it() -> Result<()> {
        // Place at depth 2, hold through an update, replace and finally remove it.
        let mut sprite = vec![7, 0, 4, 0];
        for (tag, body) in [
            (26, &[2 | 16 | 32, 2, 0, 5, 0, 30, 0, b'x', 0][..]),
            (26, &[1 | 16, 2, 0, 42, 0]),
            (26, &[1 | 2, 2, 0, 6, 0]),
            (28, &[2, 0]),
        ] {
            sprite.extend(swf::tag(tag, body));
            sprite.extend(swf::tag(1, &[]));
        }
        sprite.extend([0, 0]);
        let frames = timeline(&sprite)?;
        assert_eq!(frames[1][0].start, 1);
        assert_eq!(frames[1][0].ratio, 42);
        let replacement = &frames[2][0];
        assert_eq!((replacement.number, replacement.start), (6, 3));
        assert_eq!((&*replacement.name, replacement.ratio), ("x", 42));
        assert!(frames[3].is_empty());
        Ok(())
    }
}
