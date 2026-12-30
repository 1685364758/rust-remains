//! Interpolate placements inside one authored action. Keep the source paths,
//! layer order and appearance slots, including the masks worn by NPCs.
use super::{ActorStyle, Affine, BodyView, Fill, Library, Mix, Op, Rect, Scene};
use std::f64::consts::TAU;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PoseSample {
    from: u32,
    to: u32,
    quarter: u8,
}

impl From<u32> for PoseSample {
    fn from(node: u32) -> Self {
        Self {
            from: node,
            to: node,
            quarter: 0,
        }
    }
}

impl PoseSample {
    pub(crate) fn new(from: u32, to: u32, fraction: f32) -> Self {
        let quarter = (fraction * 4.).round() as u8;
        if from == to || quarter == 0 {
            from.into()
        } else if quarter >= 4 {
            to.into()
        } else {
            Self { from, to, quarter }
        }
    }
}

// Each miss carries its placements from crop calculation through GPU submission.
// Static images don't allocate a list, and cached images retain only the texture.
pub(crate) struct Pose {
    pub(crate) root: u32,
    parts: Vec<Placement>,
}

enum Placement {
    Child(u32, Affine),
    Layer(u32, Affine, Mix),
    Image(u32, Affine),
    Clip(u32, Affine),
    Pop,
}

impl From<u32> for Pose {
    fn from(root: u32) -> Self {
        Self {
            root,
            parts: Vec::new(),
        }
    }
}

impl Pose {
    pub(crate) fn bounds(&self, lib: &Library, tr: Affine, style: &ActorStyle) -> Option<Rect> {
        if self.parts.is_empty() {
            return lib.bounds(self.root, tr, style);
        }
        self.parts
            .iter()
            .filter_map(|part| match *part {
                Placement::Child(n, m) | Placement::Layer(n, m, _) => lib.bounds(n, tr * m, style),
                Placement::Image(i, m) if style.view != BodyView::Stand => {
                    Some((tr * m).transform_rect_bbox(lib.image_rect(i)))
                }
                _ => None,
            })
            .reduce(|a, b| a.union(b))
    }

    pub(crate) fn draw(&self, lib: &Library, scene: &mut Scene, tr: Affine, style: &ActorStyle) {
        if self.parts.is_empty() {
            lib.draw_styled(scene, self.root, tr, style);
        }
        for part in &self.parts {
            match *part {
                Placement::Child(n, m) => lib.draw_styled(scene, n, tr * m, style),
                Placement::Layer(n, m, blend) => {
                    lib.draw_layer(scene, n, tr * m, style, None, blend)
                }
                Placement::Image(i, m) => {
                    if style.view != BodyView::Stand {
                        scene.draw_image(&lib.images[i as usize], tr * m);
                    }
                }
                Placement::Clip(p, m) => {
                    scene.push_clip_layer(Fill::EvenOdd, tr * m, &lib.paths[p as usize].path)
                }
                Placement::Pop => scene.pop_layer(),
            }
        }
    }
}

impl Library {
    // Non-player rigs use one midpoint per 30 Hz interval. A blink alone keeps
    // its authored timing and needs no extra texture.
    pub(crate) fn cycle_sample(&self, a: u32, b: u32, t: f32) -> PoseSample {
        if t < 0.25 || !self.moves(a, b) {
            a.into()
        } else if t < 0.75 {
            PoseSample::new(a, b, 0.5)
        } else {
            b.into()
        }
    }

    pub(in crate::vector) fn moves(&self, a: u32, b: u32) -> bool {
        a != b
            && self.paired(a, b)
            && self.nodes[a as usize]
                .iter()
                .zip(&self.nodes[b as usize])
                .any(|pair| match pair {
                    (&Op::Child(i, m), &Op::Child(j, n)) => m != n || self.moves(i, j),
                    (&Op::Clip(_, m), &Op::Clip(_, n))
                    | (&Op::Screen(_, m), &Op::Screen(_, n))
                    | (&Op::HardLight(_, m), &Op::HardLight(_, n))
                    | (&Op::Overlay(_, m), &Op::Overlay(_, n))
                    | (&Op::Image(_, m), &Op::Image(_, n)) => m != n,
                    _ => false,
                })
    }

    // Only align like-ordered display lists. Nested shape swaps (eyes, hooves)
    // take the nearer drawing intact. An extra contact flash above the same
    // joints must not freeze the whole skeleton.
    fn paired(&self, a: u32, b: u32) -> bool {
        let (l, r) = (&self.nodes[a as usize], &self.nodes[b as usize]);
        if l.len() != r.len() {
            let (short, long) = if l.len() < r.len() { (l, r) } else { (r, l) };
            return matches!(&long[short.len()..], [Op::Child(..)])
                && !short.is_empty()
                && short
                    .iter()
                    .zip(long)
                    .all(|pair| matches!(pair, (Op::Child(i, _), Op::Child(j, _)) if i == j));
        }
        l.iter().zip(r).all(|pair| match pair {
            (Op::Child(..), Op::Child(..))
            | (Op::Screen(..), Op::Screen(..))
            | (Op::HardLight(..), Op::HardLight(..))
            | (Op::Overlay(..), Op::Overlay(..))
            | (Op::Pop, Op::Pop) => true,
            (Op::Image(i, _), Op::Image(j, _)) => i == j,
            (Op::Clip(p, _), Op::Clip(q, _)) => p == q,
            _ => false,
        })
    }

    pub(crate) fn pose(&self, sample: PoseSample) -> Pose {
        let PoseSample { from, to, quarter } = sample;
        let mut pose = Pose::from(from);
        if quarter != 0 && self.paired(from, to) {
            pose.parts.reserve(self.nodes[from as usize].len());
            self.place(
                &mut pose.parts,
                from,
                to,
                Affine::IDENTITY,
                f64::from(quarter) * 0.25,
            );
        }
        pose
    }

    // The head has an extra registration transform inside the joint. The
    // horn light exposes the same pivot directly in the drawing.
    fn joint_pivot(&self, node: u32) -> Option<vello::kurbo::Point> {
        match self.nodes[node as usize][..] {
            [Op::Part(ref part)] => part.pivot(),
            [Op::Child(n, m)] => match self.nodes[n as usize][..] {
                [Op::Part(ref part)] => Some(self.matrices[m as usize] * part.pivot()?),
                _ => None,
            },
            _ => None,
        }
    }

    fn place(&self, out: &mut Vec<Placement>, a: u32, b: u32, parent: Affine, t: f64) {
        let matrix = |m: u32, n: u32| {
            parent * between(self.matrices[m as usize], self.matrices[n as usize], t)
        };
        // The head and its light must describe the same arc during a roll.
        // A rotating bitmap similarly pivots about its centre, not its corner.
        let around = |m: u32, n: u32, pivot: vello::kurbo::Vec2| {
            let at = |k: u32| self.matrices[k as usize] * Affine::translate(pivot);
            parent * between(at(m), at(n), t) * Affine::translate(-pivot)
        };
        let (left, right) = (&self.nodes[a as usize], &self.nodes[b as usize]);
        for pair in left.iter().zip(right) {
            match pair {
                (&Op::Child(i, m), &Op::Child(j, n)) => {
                    let tr = if let Some(pivot) = self.joint_pivot(i) {
                        around(m, n, pivot.to_vec2())
                    } else {
                        matrix(m, n)
                    };
                    if i != j && self.paired(i, j) {
                        self.place(out, i, j, tr, t);
                    } else {
                        out.push(Placement::Child(if t < 0.5 { i } else { j }, tr));
                    }
                }
                (&Op::Clip(p, m), &Op::Clip(_, n)) => {
                    out.push(Placement::Clip(p, matrix(m, n)));
                }
                (&Op::Screen(i, m), &Op::Screen(_, n)) => {
                    out.push(Placement::Layer(i, matrix(m, n), Mix::Screen));
                }
                (&Op::HardLight(i, m), &Op::HardLight(_, n)) => {
                    out.push(Placement::Layer(i, matrix(m, n), Mix::HardLight));
                }
                (&Op::Overlay(i, m), &Op::Overlay(_, n)) => {
                    out.push(Placement::Layer(i, matrix(m, n), Mix::Overlay));
                }
                (&Op::Image(i, m), &Op::Image(_, n)) => {
                    let center = self.image_rect(i).center().to_vec2();
                    out.push(Placement::Image(i, around(m, n, center)));
                }
                (Op::Pop, Op::Pop) => out.push(Placement::Pop),
                _ => unreachable!(),
            }
        }
        if let Some(&Op::Child(i, m)) = left.get(right.len()) {
            out.push(Placement::Child(i, parent * self.matrices[m as usize]));
        }
    }
}

#[test]
#[ignore = "requires the compiled creature drawings"]
fn layered_flights_and_landings_keep_their_registration() {
    use crate::creature::Clip;
    let lib = &crate::content::VECTOR;
    for (id, clip) in [
        ("bloodwing", Clip::Fly),
        ("bossencl1", Clip::Fly),
        ("sentinel", Clip::Jump),
        ("bossraider", Clip::Run),
    ] {
        let track = &crate::content::CREATURES.entries[id].clips[&clip];
        let nodes: Vec<_> = track
            .frames
            .iter()
            .map(|frame| {
                let [x, y, ..] = frame.rect;
                lib.roots[&format!("motion/{id}/{x}/{y}")]
            })
            .collect();
        let mut tweened = false;
        for pair in nodes.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            let mid = lib.cycle_sample(a, b, 0.5);
            if mid == a.into() {
                continue;
            }
            tweened = true;
            let bounds = |key| {
                lib.pose(key)
                    .bounds(lib, Affine::IDENTITY, &ActorStyle::default())
                    .unwrap()
            };
            let area = bounds(mid);
            assert!(
                area.area() > 0.
                    && area
                        .intersect(bounds(a.into()).union(bounds(b.into())))
                        .area()
                        > 0.,
                "{id}"
            );
        }
        assert!(tweened, "{id}");
    }
}

#[test]
#[ignore = "requires the compiled player drawings"]
fn strike_contact_keeps_the_flash_on_its_key_and_the_joints_moving() {
    let lib = &crate::content::VECTOR;
    for (clip, contact) in [("punch", 6), ("kick", 6), ("crouch_punch", 7)] {
        for side in 0..=1 {
            let key = |n| lib.roots[&format!("actor/{clip}/{side}/{n}/1")];
            for (start, layers) in [(contact - 1, 18), (contact + 2, 19)] {
                let (a, b) = (key(start), key(start + 1));
                assert!(lib.moves(a, b), "{clip}/{side}/{start}");
                for t in [0.25, 0.5, 0.75] {
                    let pose = lib.pose(PoseSample::new(a, b, t));
                    assert_eq!(pose.parts.len(), layers, "{clip}/{side}/{start}");
                }
            }
        }
    }
}

#[test]
#[ignore = "requires the compiled player drawings"]
fn roll_keeps_the_light_on_the_head_through_the_fastest_turn() {
    let lib = &crate::content::VECTOR;
    for t in [0.25, 0.5, 0.75] {
        let pivot = |a: &str, b: &str| {
            let pose = lib.pose(PoseSample::new(lib.roots[a], lib.roots[b], t));
            pose.parts
                .iter()
                .find_map(|part| match *part {
                    Placement::Child(n, m) => Some(m * lib.joint_pivot(n)?),
                    _ => None,
                })
                .unwrap()
        };
        let head = pivot("actor/roll/0/12/1", "actor/roll/0/13/1");
        let light = pivot("horn/roll/12", "horn/roll/13");
        assert!(head.distance(light) < 0.01, "{head:?} {light:?}");
    }
}

#[test]
fn swinging_through_half_turn_keeps_the_limb_and_its_shear() {
    let limb = Affine::new([2., 0., 0.3, -1., 0., 0.]);
    let key =
        |degrees: f64, x| Affine::translate((x, 4.)) * Affine::rotate(degrees.to_radians()) * limb;
    let half = between(key(160., 0.), key(-160., 6.), 0.5);
    for (v, expected) in half.as_coeffs().into_iter().zip(key(180., 3.).as_coeffs()) {
        assert!((v - expected).abs() < 1e-9);
    }
}

// Remove rotation before blending scale and shear so a swinging limb
// keeps its length even across the -pi / pi seam.
fn between(a: Affine, b: Affine, t: f64) -> Affine {
    if a == b {
        return a;
    }
    let angle = |m: Affine| {
        let [x, y, ..] = m.as_coeffs();
        y.atan2(x)
    };
    let (x, y) = (angle(a), angle(b));
    let delta = y - x;
    let turn = x + (delta - TAU * (delta / TAU).round()) * t;
    let l = (Affine::rotate(-x) * a).as_coeffs();
    let r = (Affine::rotate(-y) * b).as_coeffs();
    let m = Affine::new(std::array::from_fn(|i| l[i] + (r[i] - l[i]) * t));
    (Affine::rotate(turn) * m).with_translation(a.translation() * (1. - t) + b.translation() * t)
}
