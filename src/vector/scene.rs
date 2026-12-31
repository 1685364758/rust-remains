//! Shared vector library. Paths and paints are interned independently of motion.
//! Display lists reference earlier nodes, never a SWF dictionary or a Bevy entity.
use serde::Deserialize;
use std::collections::BTreeMap;
use vello::{
    Scene,
    kurbo::{Affine, BezPath, Cap, Join, Rect, Shape, Stroke},
    peniko::{
        Blob, Brush, Color, Extend, Fill, Gradient, ImageAlphaType, ImageData, ImageFormat, Mix,
    },
};

mod crouch_punch;
mod style;
mod tween;
pub(crate) use crouch_punch::pitch as crouch_pitch;
pub(crate) use style::{ActorStyle, BodyView};
use style::{Part, Tint};
pub(super) use tween::Pose;
pub(crate) use tween::PoseSample;

type Matrix = [f32; 6];
type Stops = Vec<(f32, [u8; 4])>;

// Head pivot in the horn light's local coordinates, in source pixels.
pub(super) const HORN_PIVOT: vello::kurbo::Point = vello::kurbo::Point::new(-0.1, 11.05);

#[derive(Deserialize)]
enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Close,
}

// Convert each path as it is decoded. Motion and palette changes
// reuse the same geometry and the same local bounds.
#[derive(Deserialize)]
#[serde(from = "Vec<Segment>")]
struct Geometry {
    path: BezPath,
    bounds: Rect,
}

impl From<Vec<Segment>> for Geometry {
    fn from(segments: Vec<Segment>) -> Self {
        let mut path = BezPath::with_capacity(segments.len());
        for segment in segments {
            match segment {
                Segment::Move(x, y) => path.move_to((x as f64, y as f64)),
                Segment::Line(x, y) => path.line_to((x as f64, y as f64)),
                Segment::Quad(x, y, u, v) => {
                    path.quad_to((x as f64, y as f64), (u as f64, v as f64))
                }
                Segment::Close => path.close_path(),
            }
        }
        Self {
            bounds: path.bounding_box(),
            path,
        }
    }
}

#[derive(Deserialize)]
enum Paint {
    Solid([u8; 4]),
    Linear(Matrix, Stops),
    Radial(Matrix, Stops),
    Focal(Matrix, Stops, f32),
    MirrorLinear(Matrix, Stops),
    MirrorRadial(Matrix, Stops),
}

#[derive(Deserialize)]
enum Op {
    Draw(u32, u32, f32),
    Child(u32, u32),
    Clip(u32, u32),
    Pop,
    Image(u32, u32),
    Screen(u32, u32),
    Part(Box<Part>),
    Overlay(u32, u32),
    HardLight(u32, u32),
}

#[derive(Deserialize)]
struct Pack<'a> {
    version: u8,
    paths: Vec<Geometry>,
    paints: Vec<Paint>,
    nodes: Vec<Vec<Op>>,
    roots: BTreeMap<String, u32>,
    sizes: BTreeMap<String, [u32; 2]>,
    // Postcard can lend the whole RGBA span. Decode dimensions and validate
    // the length before allocating the copy retained by the renderer.
    #[serde(borrow)]
    images: Vec<(u32, u32, &'a [u8])>,
    matrices: Vec<Matrix>,
    glows: BTreeMap<u32, Glow>,
    outfits: Vec<String>,
}

fn affine(matrix: Matrix) -> Affine {
    Affine::new(matrix.map(f64::from))
}

fn color([r, g, b, a]: [u8; 4]) -> Color {
    Color::from_rgba8(r, g, b, a)
}

impl Paint {
    fn brush(self) -> (Brush, Option<Affine>) {
        let mirror = matches!(self, Self::MirrorLinear(..) | Self::MirrorRadial(..));
        let (transform, stops, mut gradient) = match self {
            Self::Solid(value) => return (Brush::Solid(color(value)), None),
            Self::Linear(m, s) | Self::MirrorLinear(m, s) => {
                (m, s, Gradient::new_linear((-1., 0.), (1., 0.)))
            }
            Self::Radial(m, s) | Self::MirrorRadial(m, s) => {
                (m, s, Gradient::new_radial((0., 0.), 1.))
            }
            Self::Focal(m, s, f) => (
                m,
                s,
                Gradient::new_two_point_radial((f64::from(f), 0.), 0., (0., 0.), 1.),
            ),
        };
        if mirror {
            gradient.extend = Extend::Reflect;
        }
        for (offset, rgba) in stops {
            gradient.stops.push((offset, color(rgba)).into());
        }
        (Brush::Gradient(gradient), Some(affine(transform)))
    }
}

#[derive(Deserialize, Clone, Copy)]
pub(super) struct Glow {
    pub rgba: [u8; 4],
    pub blur: f32,
    pub strength: f32,
}

pub struct Library {
    pub(super) glows: BTreeMap<u32, Glow>,
    outfits: Vec<String>,
    paths: Vec<Geometry>,
    images: Vec<ImageData>,
    matrices: Vec<Affine>,
    paints: Vec<(Brush, Option<Affine>)>,
    nodes: Vec<Vec<Op>>,
    pub roots: BTreeMap<String, u32>,
    pub sizes: BTreeMap<String, [u32; 2]>,
}

impl Library {
    pub(super) fn outfit(&self, name: Option<&str>) -> u8 {
        let Some(name) = name else { return 0 };
        self.outfits
            .binary_search_by(|id| id.as_str().cmp(name))
            .unwrap_or(0) as u8
    }

    pub(super) fn child(&self, node: u32) -> Option<(u32, Affine)> {
        let [Op::Child(child, matrix)] = self.nodes[node as usize].as_slice() else {
            return None;
        };
        Some((*child, self.matrices[*matrix as usize]))
    }

    pub(super) fn placement(&self, node: u32) -> Option<Affine> {
        self.child(node).map(|(_, matrix)| matrix)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let (pack, tail) = postcard::take_from_bytes::<Pack>(bytes).map_err(|e| e.to_string())?;
        if pack.version != 6 || !tail.is_empty() {
            return Err("unsupported vector content".into());
        }
        if pack.outfits.len() > 256
            || pack.outfits.first().is_none_or(|s| !s.is_empty())
            || !pack.outfits.windows(2).all(|pair| pair[0] < pair[1])
        {
            return Err("invalid vector outfit index".into());
        }
        if !pack.matrices.iter().flatten().all(|n| n.is_finite()) {
            return Err("invalid vector matrix".into());
        }
        if pack.glows.iter().any(|(&node, fx)| {
            node as usize >= pack.nodes.len()
                || !fx.blur.is_finite()
                || fx.blur <= 0.
                || !fx.strength.is_finite()
                || fx.strength < 0.
        }) {
            return Err("invalid vector glow".into());
        }
        let mut images = Vec::with_capacity(pack.images.len());
        for (width, height, rgba) in pack.images {
            if width == 0
                || height == 0
                || width
                    .checked_mul(height)
                    .and_then(|n| n.checked_mul(4))
                    .map(|n| n as usize)
                    != Some(rgba.len())
            {
                return Err("invalid embedded artwork".into());
            }
            images.push(ImageData {
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::Alpha,
                width,
                height,
                data: Blob::new(std::sync::Arc::new(rgba.to_vec())),
            });
        }
        let mut depths = Vec::<usize>::new();
        for (index, ops) in pack.nodes.iter().enumerate() {
            let mut depth = 1;
            let mut clips = 0;
            for op in ops {
                match *op {
                    Op::Draw(p, b, w)
                        if (p as usize) < pack.paths.len()
                            && (b as usize) < pack.paints.len()
                            && w >= 0.
                            && w.is_finite() => {}
                    Op::Child(n, m)
                    | Op::Screen(n, m)
                    | Op::Overlay(n, m)
                    | Op::HardLight(n, m)
                        if (n as usize) < index && (m as usize) < pack.matrices.len() =>
                    {
                        depth = depth.max(1 + depths[n as usize])
                    }
                    Op::Clip(p, m)
                        if (p as usize) < pack.paths.len()
                            && (m as usize) < pack.matrices.len() =>
                    {
                        clips += 1
                    }
                    Op::Image(i, m)
                        if (i as usize) < images.len() && (m as usize) < pack.matrices.len() => {}
                    Op::Part(ref part) => {
                        let child = part
                            .depth(&depths, pack.outfits.len())
                            .ok_or_else(|| format!("invalid appearance at node {index}"))?;
                        depth = depth.max(1 + child);
                    }
                    Op::Pop if clips > 0 => clips -= 1,
                    _ => return Err(format!("invalid vector command at node {index}")),
                }
            }
            if clips != 0 || depth > 128 {
                return Err(format!("unbalanced vector tree at {index}"));
            }
            depths.push(depth);
        }
        if pack.roots.values().any(|&n| n as usize >= pack.nodes.len())
            || pack
                .sizes
                .iter()
                .any(|(key, size)| !pack.roots.contains_key(key) || size.contains(&0))
        {
            return Err("invalid vector root".into());
        }
        let mut library = Self {
            paths: pack.paths,
            images,
            matrices: pack.matrices.into_iter().map(affine).collect(),
            paints: pack.paints.into_iter().map(Paint::brush).collect(),
            nodes: pack.nodes,
            outfits: pack.outfits,
            glows: pack.glows,
            roots: pack.roots,
            sizes: pack.sizes,
        };
        library.add_crouch_punch()?;
        Ok(library)
    }

    // Conservative crop in target pixels. Never discard geometry outside the
    // nominal registration rectangle (e.g. hooves reaching for a ladder).
    pub(super) fn bounds(&self, node: u32, tr: Affine, look: &ActorStyle) -> Option<Rect> {
        self.nodes[node as usize]
            .iter()
            .filter_map(|op| match *op {
                Op::Draw(..) | Op::Image(..) if look.view == BodyView::Stand => None,
                Op::Draw(p, _, width) => {
                    let r = width as f64 * 0.5;
                    Some(tr.transform_rect_bbox(self.paths[p as usize].bounds.inflate(r, r)))
                }
                Op::Child(n, m) | Op::Screen(n, m) | Op::Overlay(n, m) | Op::HardLight(n, m) => {
                    self.bounds(n, tr * self.matrices[m as usize], look)
                }
                Op::Part(ref part) => {
                    let (n, matrix) = part.placement(self, look, tr)?;
                    self.bounds(n, matrix, &part.nested(look))
                }
                Op::Image(i, m) => {
                    Some((tr * self.matrices[m as usize]).transform_rect_bbox(self.image_rect(i)))
                }
                Op::Clip(..) | Op::Pop => None,
            })
            .reduce(|a, b| a.union(b))
    }

    pub fn draw(&self, scene: &mut Scene, node: u32, tr: Affine) {
        self.draw_styled(scene, node, tr, &ActorStyle::default());
    }

    fn image_rect(&self, i: u32) -> Rect {
        let image = &self.images[i as usize];
        Rect::new(0., 0., image.width as f64, image.height as f64)
    }

    fn draw_layer(
        &self,
        scene: &mut Scene,
        n: u32,
        matrix: Affine,
        look: &ActorStyle,
        tint: Option<Tint>,
        mix: Mix,
    ) {
        if let Some(rect) = self.bounds(n, matrix, look) {
            scene.push_layer(Fill::NonZero, mix, 1., Affine::IDENTITY, &rect.expand());
            self.draw_node(scene, n, matrix, look, tint);
            scene.pop_layer();
        }
    }

    pub(super) fn draw_styled(&self, scene: &mut Scene, node: u32, tr: Affine, look: &ActorStyle) {
        self.draw_node(scene, node, tr, look, None);
    }

    fn draw_node(
        &self,
        scene: &mut Scene,
        node: u32,
        tr: Affine,
        look: &ActorStyle,
        tint: Option<Tint>,
    ) {
        for op in &self.nodes[node as usize] {
            match *op {
                Op::Draw(..) | Op::Image(..) if look.view == BodyView::Stand => continue,
                Op::Draw(p, b, width) => {
                    let path = &self.paths[p as usize].path;
                    let (brush, m) = &self.paints[b as usize];
                    let custom = tint.map(|t| t.apply(brush));
                    let brush = custom.as_ref().unwrap_or(brush);
                    if width == 0. {
                        scene.fill(Fill::EvenOdd, tr, brush, *m, path);
                    } else {
                        // Authoring hairlines (often a single twip) need one
                        // output pixel. Stroke their transformed path so that
                        // stretching a tab cannot fatten its horizontal edges.
                        let stroke =
                            |w| Stroke::new(w).with_join(Join::Round).with_caps(Cap::Round);
                        let [a, b, c, d, _, _] = tr.as_coeffs();
                        let max_scale = ((a + d).hypot(b - c) + (a - d).hypot(b + c)) * 0.5;
                        if f64::from(width) * max_scale < 1. {
                            scene.stroke(
                                &stroke(1.),
                                Affine::IDENTITY,
                                brush,
                                m.map(|p| tr * p),
                                &(tr * path),
                            );
                        } else {
                            scene.stroke(&stroke(width as f64), tr, brush, *m, path);
                        }
                    }
                }
                Op::Part(ref part) => {
                    if let Some((n, matrix)) = part.placement(self, look, tr) {
                        self.draw_node(scene, n, matrix, &part.nested(look), part.tint(look));
                    }
                }
                Op::Child(n, m) => {
                    self.draw_node(scene, n, tr * self.matrices[m as usize], look, tint)
                }
                Op::Screen(n, m) | Op::Overlay(n, m) | Op::HardLight(n, m) => {
                    let mix = match op {
                        Op::Screen(..) => Mix::Screen,
                        Op::Overlay(..) => Mix::Overlay,
                        _ => Mix::HardLight,
                    };
                    self.draw_layer(scene, n, tr * self.matrices[m as usize], look, tint, mix);
                }
                Op::Clip(p, m) => scene.push_clip_layer(
                    Fill::EvenOdd,
                    tr * self.matrices[m as usize],
                    &self.paths[p as usize].path,
                ),
                Op::Pop => scene.pop_layer(),
                Op::Image(i, m) => {
                    scene.draw_image(&self.images[i as usize], tr * self.matrices[m as usize])
                }
            }
        }
    }
}
