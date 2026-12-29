//! The archive schema mirrors src/vector/scene.rs. Keep double precision until
//! the final conversion so registration and stroke extrema use source coordinates.
use super::*;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(super) enum Segment<T = f64> {
    Move([T; 2]),
    Line([T; 2]),
    Quad([T; 2], [T; 2]),
    Close,
}

impl Segment {
    pub fn map<T>(self, f: impl Fn(Point) -> [T; 2]) -> Segment<T> {
        match self {
            Self::Move(p) => Segment::Move(f(p)),
            Self::Line(p) => Segment::Line(f(p)),
            Self::Quad(c, p) => Segment::Quad(f(c), f(p)),
            Self::Close => Segment::Close,
        }
    }
}

pub(super) type Rgba = [u8; 4];
pub(super) type Stops<T = f64> = Vec<(T, Rgba)>;
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) enum Paint<T = f64> {
    Solid(Rgba),
    Linear([T; 6], Stops<T>),
    Radial([T; 6], Stops<T>),
    Focal([T; 6], Stops<T>, T),
    MirrorLinear([T; 6], Stops<T>),
    MirrorRadial([T; 6], Stops<T>),
}

impl Paint {
    pub fn convert<T>(
        &self,
        f: impl Fn(f64) -> T + Copy,
        mut stops: impl FnMut(&Stops) -> Stops<T>,
    ) -> Paint<T> {
        match self {
            Self::Solid(rgba) => Paint::Solid(*rgba),
            Self::Linear(m, s) => Paint::Linear(m.map(f), stops(s)),
            Self::Radial(m, s) => Paint::Radial(m.map(f), stops(s)),
            Self::Focal(m, s, a) => Paint::Focal(m.map(f), stops(s), f(*a)),
            Self::MirrorLinear(m, s) => Paint::MirrorLinear(m.map(f), stops(s)),
            Self::MirrorRadial(m, s) => Paint::MirrorRadial(m.map(f), stops(s)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) enum Op<M = Matrix, W = f64> {
    Draw(Id, Id, W),
    Child(Id, M),
    Clip(Id, M),
    Pop,
    Image(Id, M),
    Screen(Id, M),
    Part(u8, Vec<Id>),
    Overlay(Id, M),
    HardLight(Id, M),
}
impl Op {
    fn encoded(&self, matrices: &mut IndexSet<[OrderedFloat<f64>; 6]>) -> Op<Id, f32> {
        let mut matrix = |m: Matrix| matrices.insert_full(m.map(OrderedFloat)).0;
        match *self {
            Self::Draw(i, p, w) => Op::Draw(i, p, w as f32),
            Self::Child(i, m) => Op::Child(i, matrix(m)),
            Self::Clip(i, m) => Op::Clip(i, matrix(m)),
            Self::Pop => Op::Pop,
            Self::Image(i, m) => Op::Image(i, matrix(m)),
            Self::Screen(i, m) => Op::Screen(i, matrix(m)),
            Self::Part(i, ref v) => Op::Part(i, v.clone()),
            Self::Overlay(i, m) => Op::Overlay(i, matrix(m)),
            Self::HardLight(i, m) => Op::HardLight(i, matrix(m)),
        }
    }
    pub fn image(&self) -> Result<(Id, Matrix)> {
        if let Self::Image(id, m) = *self {
            Ok((id, m))
        } else {
            bail!("expected bitmap")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Glow(pub Rgba, pub f64, pub f64);

/// Hash the exact SWF values, treating the two representations of zero alike.
/// Only finite numbers enter the archive. Identity still uses the complete value.
impl Eq for Segment {}
impl Eq for Paint {}
impl Eq for Op {}
impl std::hash::Hash for Segment {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        match *self {
            Segment::Move(p) | Segment::Line(p) | Segment::Quad(_, p) => {
                p.map(OrderedFloat).hash(h)
            }
            Segment::Close => {}
        }
    }
}
impl std::hash::Hash for Paint {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        match self {
            Paint::Solid(c) => c.hash(h),
            Paint::Linear(m, s)
            | Paint::Radial(m, s)
            | Paint::Focal(m, s, _)
            | Paint::MirrorLinear(m, s)
            | Paint::MirrorRadial(m, s) => {
                m.map(OrderedFloat).hash(h);
                for (_, c) in s {
                    c.hash(h);
                }
            }
        }
    }
}
impl std::hash::Hash for Op {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        match self {
            Self::Draw(p, c, w) => (*p, *c, OrderedFloat(*w)).hash(h),
            Self::Child(i, m)
            | Self::Clip(i, m)
            | Self::Image(i, m)
            | Self::Screen(i, m)
            | Self::Overlay(i, m)
            | Self::HardLight(i, m) => (*i, m.map(OrderedFloat)).hash(h),
            Self::Pop => (),
            Self::Part(i, p) => (i, p).hash(h),
        }
    }
}

#[derive(Default)]
pub(super) struct Pack {
    pub paths: IndexSet<Vec<Segment>>,
    pub paints: IndexSet<Paint>,
    // An independently animated filter must not modify other instances.
    nodes: IndexSet<(Vec<Op>, usize)>,
    pub images: IndexSet<(u32, u32, Vec<u8>)>,
    pub roots: BTreeMap<String, Id>,
    pub sizes: BTreeMap<String, (u32, u32)>,
    pub glows: BTreeMap<Id, Glow>,
    pub outfits: Vec<String>,
}
impl Pack {
    pub fn ops(&self, id: Id) -> &[Op] {
        &self.nodes[id].0
    }
    pub fn node(&mut self, ops: Vec<Op>) -> Id {
        self.nodes.insert_full((ops, 0)).0
    }
    pub fn independent(&mut self, ops: Vec<Op>) -> Id {
        self.nodes.insert_full((ops, self.nodes.len() + 1)).0
    }
    pub fn place(&mut self, child: Id, m: Matrix) -> Id {
        self.node(vec![Op::Child(child, m)])
    }
    pub fn path(&mut self, path: Vec<Segment>) -> Id {
        self.paths.insert_full(path).0
    }
    pub fn rect(&mut self, w: f64, h: f64, margin: f64) -> Id {
        use Segment::*;
        let top = 0. - margin;
        self.path(vec![
            Move([0., top]),
            Line([w, top]),
            Line([w, h + margin]),
            Line([0., h + margin]),
            Close,
        ])
    }
    pub fn paint(&mut self, p: Paint) -> Id {
        self.paints.insert_full(p).0
    }
    pub fn image(&mut self, im: RgbaImage) -> Id {
        self.images
            .insert_full((im.width(), im.height(), im.into_raw()))
            .0
    }
    pub fn pixels(&self, i: Id) -> RgbaImage {
        let (w, h, v) = &self.images[i];
        RgbaImage::from_raw(*w, *h, v.clone()).unwrap()
    }
    pub fn root(&mut self, key: impl Into<String>, id: Id) -> Result<()> {
        let key = key.into();
        ensure!(
            !self.roots.contains_key(&key),
            "duplicate vector root {key}"
        );
        self.roots.insert(key, id);
        Ok(())
    }
    pub fn canvas(&mut self, key: impl Into<String>, id: Id, size: (u32, u32)) -> Result<()> {
        let key = key.into();
        self.root(key.clone(), id)?;
        self.sizes.insert(key, size);
        Ok(())
    }
    pub fn sheet(&mut self, key: impl Into<String>, ops: Vec<Op>, size: (u32, u32)) -> Result<Id> {
        let id = self.node(ops);
        self.canvas(key, id, size)?;
        Ok(id)
    }
    pub fn write(&self, cx: &Context) -> Result<()> {
        let mut manifest = writer(cx.out.join("vector-assets.csv"), "path width height")?;
        for (key, size) in &self.sizes {
            manifest.serialize((key, size))?;
        }
        manifest.flush()?;
        let mut matrices = IndexSet::new();
        let nodes: Vec<_> = self
            .nodes
            .iter()
            .map(|(ops, _)| {
                ops.iter()
                    .map(|op| op.encoded(&mut matrices))
                    .collect::<Vec<_>>()
            })
            .collect();
        let paths: Vec<_> = self
            .paths
            .iter()
            .map(|path| {
                path.iter()
                    .map(|segment| segment.map(|p| p.map(|x| x as f32)))
                    .collect::<Vec<_>>()
            })
            .collect();
        let paints: Vec<_> = self
            .paints
            .iter()
            .map(|paint| {
                paint.convert(
                    |x| x as f32,
                    |s| s.iter().map(|&(t, c)| (t as f32, c)).collect(),
                )
            })
            .collect();
        let roots: Vec<_> = self
            .roots
            .iter()
            .map(|(key, id)| (key.trim_end_matches(".png"), id))
            .collect();
        let sizes: Vec<_> = self
            .sizes
            .iter()
            .map(|(key, size)| (key.trim_end_matches(".png"), size))
            .collect();
        let images: Vec<_> = self.images.iter().collect();
        let matrices: Vec<_> = matrices
            .into_iter()
            .map(|m| m.map(|v| v.0 as f32))
            .collect();
        let glows: Vec<_> = self
            .glows
            .iter()
            .map(|(&id, &Glow(c, r, s))| (id, c, r as f32, s as f32))
            .collect();
        let archive = (
            6u8,
            paths,
            paints,
            nodes,
            roots,
            sizes,
            images,
            matrices,
            glows,
            &self.outfits,
        );
        let bytes = postcard::to_allocvec(&archive)?;
        fs::write(cx.out.join("vector.bin"), &bytes)?;
        println!(
            "{} vector frames, {} nodes, {} paths, {} paints, {} bytes",
            self.roots.len(),
            self.nodes.len(),
            self.paths.len(),
            self.paints.len(),
            bytes.len()
        );
        Ok(())
    }

    pub fn visit(&self, root: Id, m: Matrix, emit: &mut impl FnMut(Point)) -> Result<()> {
        let [a, b, c, d, _, _] = m;
        for op in self.ops(root) {
            match *op {
                Op::Child(id, tr)
                | Op::Screen(id, tr)
                | Op::Overlay(id, tr)
                | Op::HardLight(id, tr) => self.visit(id, compose(m, tr), emit)?,
                Op::Image(id, tr) => {
                    let (w, h, _) = self.images[id];
                    let tr = compose(m, tr);
                    for x in [0., w as f64] {
                        for y in [0., h as f64] {
                            emit(apply(tr, [x, y]));
                        }
                    }
                }
                Op::Draw(path, _, width) => {
                    let dx = width * (a * a + c * c).sqrt() / 2.;
                    let dy = width * (b * b + d * d).sqrt() / 2.;
                    let mut include = |[x, y]: Point| {
                        emit([x - dx, y - dy]);
                        emit([x + dx, y + dy]);
                    };
                    let mut prev = [0., 0.];
                    for &segment in &self.paths[path] {
                        let end = match segment {
                            Segment::Move(p) | Segment::Line(p) => apply(m, p),
                            Segment::Quad(c, p) => {
                                let mid = apply(m, c);
                                let end = apply(m, p);
                                // A quadratic can turn independently on each axis.
                                for i in 0..2 {
                                    let t = (prev[i] - mid[i]) / (prev[i] - 2. * mid[i] + end[i]);
                                    if t > 0. && t < 1. {
                                        include(std::array::from_fn(|j| {
                                            (1. - t).powi(2) * prev[j]
                                                + 2. * t * (1. - t) * mid[j]
                                                + t * t * end[j]
                                        }));
                                    }
                                }
                                end
                            }
                            Segment::Close => continue,
                        };
                        include(end);
                        prev = end;
                    }
                }
                _ => bail!("cannot measure masked or selectable part {root}"),
            }
        }
        Ok(())
    }
    pub fn bounds(&self, id: Id, tr: Matrix) -> Result<Bounds> {
        let mut b = EMPTY;
        self.visit(id, tr, &mut |p| expand(&mut b, p))?;
        Ok(b)
    }
    pub fn extent(&self, nodes: impl IntoIterator<Item = Id>) -> Result<(u32, u32)> {
        let mut extent = (0, 0);
        for node in nodes {
            let [l, r, t, b] = self.bounds(node, ID)?;
            ensure!(l <= r, "empty drawing {node}");
            extent.0 = extent.0.max((-l).max(r).ceil() as u32 + 1);
            extent.1 = extent.1.max((-t).max(b).ceil() as u32 + 1);
        }
        Ok(extent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transformed_curve_bounds_include_stroke_and_interior_turn() -> Result<()> {
        let mut pack = Pack::default();
        let path = pack.path(vec![
            Segment::Move([0., 0.]),
            Segment::Quad([2., 4.], [4., 0.]),
        ]);
        let paint = pack.paint(Paint::Solid([255; 4]));
        let child = pack.node(vec![Op::Draw(path, paint, 2.)]);
        let parent = pack.place(child, [0., 2., -3., 0., 5., 6.]);
        assert_eq!(pack.bounds(parent, ID)?, [-4., 8., 4., 16.]);
        Ok(())
    }
}
