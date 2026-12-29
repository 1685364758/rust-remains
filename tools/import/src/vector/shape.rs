//! Decode DefineShape and stationary morphs. Directed edges remain integral
//! until both sides of every fill have been joined into contours.
use super::*;

#[derive(Debug, Clone)]
pub(super) enum Brush {
    Paint(Paint),
    Bitmap(u16, Matrix),
}
pub(super) type Drawing = (Vec<Segment>, Brush, f64);
type Palette = [Vec<(Brush, f64)>; 2];

pub(super) fn colorize(rgba: [f64; 4], (mul, add): Color) -> Rgba {
    std::array::from_fn(|i| (rgba[i] * mul[i] + add[i]).round_ties_even() as u8)
}

fn tint_stops(stops: &Stops, color: Color) -> Stops {
    // The source clamps after interpolation. Add a stop at every channel
    // crossing so a saturated endpoint cannot extend a fade into its gutter.
    let mut out = Vec::with_capacity(stops.len());
    for (i, &(right, rgba)) in stops.iter().enumerate() {
        let last = rgba.map(f64::from);
        if i > 0 && right > stops[i - 1].0 {
            let (left, rgba) = stops[i - 1];
            let first = rgba.map(f64::from);
            let mut cuts = Vec::new();
            for j in 0..4 {
                let start = first[j] * color.0[j] + color.1[j];
                let end = last[j] * color.0[j] + color.1[j];
                for limit in [0., 255.] {
                    if start.min(end) < limit && limit < start.max(end) {
                        cuts.push((limit - start) / (end - start));
                    }
                }
            }
            cuts.sort_by(f64::total_cmp);
            cuts.dedup();
            for t in cuts {
                let sample = std::array::from_fn(|j| first[j] + t * (last[j] - first[j]));
                out.push((left + t * (right - left), colorize(sample, color)));
            }
        }
        out.push((right, colorize(last, color)));
    }
    out
}

impl Paint {
    pub fn tinted(&self, color: Color) -> Self {
        if color == WHITE {
            return self.clone();
        }
        match self {
            Self::Solid(c) => Self::Solid(colorize(c.map(f64::from), color)),
            _ => self.convert(|x| x, |s| tint_stops(s, color)),
        }
    }
}

fn count(s: &mut Stream, version: u16) -> Result<usize> {
    let n = s.byte()?;
    Ok(if n == 255 && version > 1 {
        s.word()? as usize
    } else {
        n as usize
    })
}

fn bitmap(s: &mut Stream) -> Result<Brush> {
    let id = s.word()?;
    let mut m = s.matrix(false)?;
    for x in &mut m[..4] {
        *x /= 20.;
    }
    Ok(Brush::Bitmap(id, m))
}

fn fill(s: &mut Stream, v: u16, inserts: bool) -> Result<Brush> {
    let kind = s.byte()?;
    let p = match kind {
        0 => Paint::Solid(s.color(v >= 3)?),
        0x40..=0x43 => {
            if !inserts {
                return Err(Raster::Bitmap.into());
            }
            ensure!(matches!(kind, 0x41 | 0x43), "tiled gun texture");
            return bitmap(s);
        }
        16 | 18 | 19 => {
            let m = s.matrix(true)?;
            let flags = s.byte()?;
            let stops = (0..flags & 15)
                .map(|_| Ok((s.byte()? as f64 / 255., s.color(v >= 3)?)))
                .collect::<Result<_>>()?;
            match (kind, flags & 0xf0) {
                (16, 0) => Paint::Linear(m, stops),
                (18, 0) => Paint::Radial(m, stops),
                (19, 0) => Paint::Focal(m, stops, s.word()? as i16 as f64 / 256.),
                (16, 0x40) => Paint::MirrorLinear(m, stops),
                (18, 0x40) => Paint::MirrorRadial(m, stops),
                _ => bail!("unsupported gradient {kind}/{flags}"),
            }
        }
        _ => bail!("unsupported fill {kind:#x}"),
    };
    Ok(Brush::Paint(p))
}

fn styles(s: &mut Stream, v: u16, inserts: bool) -> Result<Palette> {
    let mut fills = Vec::new();
    for _ in 0..count(s, v)? {
        fills.push((fill(s, v, inserts)?, 0.));
    }
    let mut lines = Vec::new();
    for _ in 0..count(s, v)? {
        // A zero width in the renderer means fill. A Flash hairline is
        // encoded as a single twip to preserve its device-pixel minimum.
        let width = s.word()?.max(1) as f64 / 20.;
        let flags = if v == 4 { s.word()? } else { 0 };
        if flags & 0x30 == 0x20 {
            s.word()?;
        }
        let brush = if flags & 8 != 0 {
            fill(s, v, inserts)?
        } else {
            Brush::Paint(Paint::Solid(s.color(v >= 3)?))
        };
        lines.push((brush, width));
    }
    Ok([fills, lines])
}

type Twips = (i32, i32);
#[derive(Clone, Copy, PartialEq, Debug)]
struct Edge(Twips, Option<Twips>, Twips);
fn pixels((x, y): Twips) -> Point {
    [x as f64 / 20., y as f64 / 20.]
}

fn contours(edges: &[Edge], closed: bool) -> Vec<Segment> {
    let mut starts = HashMap::<_, Vec<_>>::new();
    for (i, edge) in edges.iter().enumerate().rev() {
        starts.entry(edge.0).or_default().push(i);
    }
    let mut used = vec![false; edges.len()];
    let mut path = Vec::with_capacity(edges.len() + 2);
    for (mut i, edge) in edges.iter().enumerate() {
        if used[i] {
            continue;
        }
        path.push(Segment::Move(pixels(edge.0)));
        loop {
            used[i] = true;
            let Edge(_, control, end) = edges[i];
            path.push(match control {
                Some(c) => Segment::Quad(pixels(c), pixels(end)),
                None => Segment::Line(pixels(end)),
            });
            if end == edge.0 {
                path.push(Segment::Close);
                break;
            }
            let next = starts.get_mut(&end).and_then(|v| {
                while v.last().is_some_and(|&j| used[j]) {
                    v.pop();
                }
                v.pop()
            });
            if let Some(j) = next {
                i = j
            } else {
                if closed {
                    path.push(Segment::Close);
                }
                break;
            }
        }
    }
    path
}

fn coord(s: &mut Stream) -> Result<Twips> {
    let n = s.read(5)?;
    s.pair(n as usize)
}
fn offset((x, y): Twips, (dx, dy): Twips) -> Twips {
    (x + dx, y + dy)
}
fn edge(s: &mut Stream, p: Twips) -> Result<Edge> {
    let straight = s.read(1)? != 0;
    let n = s.read(4)? as usize + 2;
    if !straight {
        let c = offset(p, s.pair(n)?);
        return Ok(Edge(p, Some(c), offset(c, s.pair(n)?)));
    }
    let delta = if s.read(1)? != 0 {
        s.pair(n)?
    } else if s.read(1)? != 0 {
        (0, s.signed(n)?)
    } else {
        (s.signed(n)?, 0)
    };
    Ok(Edge(p, None, offset(p, delta)))
}

fn outline(
    s: &mut Stream,
    v: u16,
    mut palette: Palette,
    inserts: bool,
    mut geometry: Option<&mut Vec<Edge>>,
) -> Result<Vec<Drawing>> {
    let mut drawings = Vec::new();
    let mut style = [0; 3];
    let mut p = (0, 0);
    loop {
        let nf = s.read(4)? as usize;
        let nl = s.read(4)? as usize;
        let mut segments: BTreeMap<(usize, u32), Vec<Edge>> = BTreeMap::new();
        let more = loop {
            if s.read(1)? == 0 {
                let flags = s.read(5)?;
                if flags == 0 {
                    break false;
                }
                if flags & 1 != 0 {
                    p = coord(s)?;
                }
                for (i, width) in [nf, nf, nl].into_iter().enumerate() {
                    if flags & (2 << i) != 0 {
                        style[i] = s.read(width)?;
                    }
                }
                if flags & 16 != 0 {
                    break true;
                }
                continue;
            }
            let e = edge(s, p)?;
            p = e.2;
            if let Some(g) = geometry.as_mut() {
                g.push(e);
            }
            let [left, right, line] = style;
            if left != right {
                if left != 0 {
                    segments
                        .entry((0, left))
                        .or_default()
                        .push(Edge(e.2, e.1, e.0));
                }
                if right != 0 {
                    segments.entry((0, right)).or_default().push(e);
                }
            }
            if line != 0 {
                segments.entry((1, line)).or_default().push(e);
            }
        };
        for ((kind, index), edges) in segments {
            let (brush, width) = palette[kind]
                .get(index as usize - 1)
                .context("missing shape style")?;
            drawings.push((contours(&edges, kind == 0), brush.clone(), *width));
        }
        s.align();
        if !more {
            return Ok(drawings);
        }
        ensure!(geometry.is_none(), "changing morph styles");
        palette = styles(s, v, inserts)?;
    }
}

fn morph(s: &mut Stream, ratio: u16) -> Result<Vec<Drawing>> {
    s.rect()?;
    s.rect()?;
    let offset = s.word()? as usize + ((s.word()? as usize) << 16);
    let end = s.bit / 8 + offset;
    let t = ratio as f64 / 65535.;
    let lerp = |a: f64, b: f64| a + (b - a) * t;
    let rgba = |s: &mut Stream| -> Result<Rgba> {
        let c = s.color(true)?;
        let d = s.color(true)?;
        Ok(std::array::from_fn(|i| {
            lerp(c[i] as f64, d[i] as f64).round_ties_even() as u8
        }))
    };
    let mut fills = Vec::new();
    for _ in 0..count(s, 3)? {
        let kind = s.byte()?;
        let paint = match kind {
            0 => Paint::Solid(rgba(s)?),
            16 | 18 => {
                let a = s.matrix(true)?;
                let b = s.matrix(true)?;
                let m = std::array::from_fn(|i| lerp(a[i], b[i]));
                let mut stops = Vec::new();
                for _ in 0..s.byte()? {
                    let left = s.byte()? as f64;
                    let c = s.color(true)?;
                    let right = s.byte()? as f64;
                    let d = s.color(true)?;
                    let color = std::array::from_fn(|i| {
                        lerp(c[i] as f64, d[i] as f64).round_ties_even() as u8
                    });
                    stops.push((lerp(left, right) / 255., color));
                }
                if kind == 16 {
                    Paint::Linear(m, stops)
                } else {
                    Paint::Radial(m, stops)
                }
            }
            _ => bail!("unsupported morph fill {kind:#x}"),
        };
        fills.push((Brush::Paint(paint), 0.));
    }
    let mut lines = Vec::new();
    for _ in 0..count(s, 3)? {
        let width = lerp(s.word()? as f64, s.word()? as f64).max(1.) / 20.;
        lines.push((Brush::Paint(Paint::Solid(rgba(s)?)), width));
    }
    let palette = [fills, lines];
    let (mut first, mut last) = (vec![], vec![]);
    let mut paths = outline(s, 3, palette.clone(), false, Some(&mut first))?;
    ensure!(s.bit / 8 == end, "morph edge offset mismatch");
    let end_paths = outline(s, 3, palette, false, Some(&mut last))?;
    ensure!(
        end_paths.is_empty() && first == last,
        "morph geometry changes"
    );
    paths.retain(|(_, b, w)| *w == 0. || !matches!(b, Brush::Paint(Paint::Solid([_, _, _, 0]))));
    Ok(paths)
}

fn header(s: &mut Stream, tag: u16) -> Result<u16> {
    s.rect()?;
    Ok(match tag {
        2 => 1,
        22 => 2,
        32 => 3,
        83 => {
            s.rect()?;
            s.byte()?;
            4
        }
        _ => bail!("expected shape, got tag {tag}"),
    })
}

pub(super) fn decode((tag, data): (u16, &[u8]), ratio: u16, inserts: bool) -> Result<Vec<Drawing>> {
    let mut s = Stream::new(data, 2);
    let drawings = if tag == 46 {
        morph(&mut s, ratio)?
    } else {
        let v = header(&mut s, tag)?;
        let palette = styles(&mut s, v, inserts)?;
        outline(&mut s, v, palette, inserts, None)?
    };
    ensure!(s.bit == data.len() * 8, "unconsumed shape bytes");
    Ok(drawings)
}

pub(crate) fn single_bitmap((tag, data): (u16, &[u8])) -> Result<(u16, Matrix)> {
    let mut s = Stream::new(data, 2);
    let v = header(&mut s, tag)?;
    let mut insert = None;
    for _ in 0..count(&mut s, v)? {
        ensure!(matches!(s.byte()?, 0x41 | 0x43), "unexpected bitmap style");
        if let Brush::Bitmap(n, m) = bitmap(&mut s)?
            && n != 0xffff
        {
            ensure!(insert.replace((n, m)).is_none(), "multiple bitmap fills");
        }
    }
    insert.context("missing bitmap fill")
}

pub(super) fn glyph(bytes: &[u8], color: Rgba, m: Matrix) -> Result<Vec<Drawing>> {
    let mut s = Stream::new(bytes, 0);
    let palette = [vec![(Brush::Paint(Paint::Solid(color)), 0.)], Vec::new()];
    let mut paths = outline(&mut s, 3, palette, false, None)?;
    for (path, _, _) in &mut paths {
        for p in path {
            *p = p.map(|xy| apply(m, xy));
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contours_join_out_of_order_edges_and_close_only_fills() {
        let edges = [
            Edge((0, 0), None, (20, 0)),
            Edge((40, 0), None, (60, 0)),
            Edge((20, 0), None, (40, 0)),
        ];
        let mut line = vec![
            Segment::Move([0., 0.]),
            Segment::Line([1., 0.]),
            Segment::Line([2., 0.]),
            Segment::Line([3., 0.]),
        ];
        assert_eq!(contours(&edges, false), line);
        line.push(Segment::Close);
        assert_eq!(contours(&edges, true), line);
    }
    #[test]
    fn gradient_clamps_after_interpolation() {
        let stops = vec![(0., [0; 4]), (1., [255; 4])];
        assert_eq!(
            tint_stops(&stops, ([2.; 4], [0.; 4])),
            [(0., [0; 4]), (0.5, [255; 4]), (1., [255; 4])]
        );
    }
}
