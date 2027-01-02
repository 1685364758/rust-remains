//! Obj.setHair and Obj.setEye change component frames within a pose. The
//! eyelid animation is independent of the eye shape behind it.
use crate::room::Appearance;
use serde::Deserialize;
use vello::peniko::Brush;

// Animation state is part of the rendered-pose cache key, never part of
// the character's saved appearance or its outfit preview.
#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ActorStyle {
    pub appearance: Appearance,
    pub outfit: u8,
    pub wings: (u8, u8), // one-based drawing and quarter of the flap
    pub face: u8,
    pub pitch: i8,
    pub iris_shift: [i8; 2],
    pub view: BodyView,
}

/// The collection stand traverses the portrait to find the clothing
/// layers, leaving the character and free-standing details invisible.
#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BodyView {
    #[default]
    Character,
    Stand,
    Garment,
}

#[derive(Deserialize, Clone, Copy)]
enum Slot {
    Fur,
    Hair,
    Streak,
    Iris,
    Magic,
    EyeShape,
    Wings,
    Face,
    Outfit,
    Head,
    CharacterDetail,
}

#[derive(Deserialize)]
pub(super) struct Part {
    slot: Slot,
    frames: Box<[u32]>,
}

impl Part {
    pub(super) fn placement(
        &self,
        lib: &super::Library,
        look: &ActorStyle,
        tr: super::Affine,
    ) -> Option<(u32, super::Affine)> {
        use super::Affine;
        let node = self.select(look)?;
        let (frame, quarter) = look.wings;
        if !matches!(self.slot, Slot::Wings) || quarter == 0 {
            return Some((node, self.transform(look, tr)));
        }
        // The feathers are separate drawings, pivoted at the shoulder. The
        // far wing sweeps vertically, the near wing also extends backwards.
        let far = lib.nodes[self.frames[0] as usize].is_empty();
        let tip = |n| {
            let r = lib.bounds(n, Affine::IDENTITY, look)?;
            let y = if -r.y0 > r.y1 { r.y0 } else { r.y1 };
            Some(vello::kurbo::Vec2::new(if far { 0. } else { r.x0 }, y))
        };
        let next = self.frames[1 + (frame as usize - 1) % 8];
        let (a, b) = (tip(node)?, tip(next)?);
        let t = f64::from(quarter) * 0.25;
        let target = a * (1. - t) + b * t;
        let (source, base) = if t < 0.5 { (node, a) } else { (next, b) };
        let transform = if far {
            Affine::scale_non_uniform(1., target.y / base.y)
        } else {
            Affine::rotate(target.atan2() - base.atan2())
                * Affine::scale(target.hypot() / base.hypot())
        };
        Some((source, tr * transform))
    }

    pub(super) fn nested(&self, style: &ActorStyle) -> ActorStyle {
        let mut next = *style;
        if style.view == BodyView::Stand && matches!(self.slot, Slot::Outfit) {
            next.view = BodyView::Garment;
        }
        next
    }

    pub(super) fn pivot(&self) -> Option<vello::kurbo::Point> {
        match self.slot {
            Slot::Magic => Some(super::HORN_PIVOT),
            Slot::Head => Some(vello::kurbo::Point::ORIGIN),
            _ => None,
        }
    }

    fn transform(&self, style: &ActorStyle, tr: super::Affine) -> super::Affine {
        if matches!(self.slot, Slot::Iris) {
            let [x, y] = style.iris_shift.map(f64::from);
            return tr * super::Affine::translate((x, y));
        }
        if style.pitch != 0
            && let Some(pivot) = self.pivot()
        {
            return tr * super::Affine::rotate_about(f64::from(style.pitch).to_radians(), pivot);
        }
        tr
    }

    pub(super) fn depth(&self, depths: &[usize], outfits: usize) -> Option<usize> {
        let expected = match self.slot {
            Slot::Hair | Slot::Streak => usize::from(Appearance::HAIR_STYLES),
            Slot::EyeShape => usize::from(Appearance::EYE_STYLES),
            Slot::Outfit => outfits,
            Slot::Face => 3,
            Slot::Wings => 50, // nine feather poses and armored wings at 0..=40 px per frame
            _ => 1,
        };
        if self.frames.len() != expected {
            return None;
        }
        self.frames
            .iter()
            .try_fold(0, |max, &node| Some(max.max(*depths.get(node as usize)?)))
    }

    pub(super) fn select(&self, style: &ActorStyle) -> Option<u32> {
        if style.view != BodyView::Character && !matches!(self.slot, Slot::Outfit | Slot::Head) {
            return None;
        }
        let look = &style.appearance;
        let frame = match self.slot {
            Slot::Streak if !look.streak => return None,
            Slot::Hair | Slot::Streak => look.hair,
            Slot::EyeShape => look.eyes,
            Slot::Wings => style.wings.0,
            Slot::Face => style.face.max(1),
            Slot::Outfit => return self.frames.get(usize::from(style.outfit)).copied(),
            _ => 1,
        };
        self.frames.get(usize::from(frame).checked_sub(1)?).copied()
    }

    pub(super) fn tint(&self, style: &ActorStyle) -> Option<Tint> {
        // The eye outline stays at its authored color. A nested Iris part
        // supplies its own tint for every eye shape.
        let channel = match self.slot {
            Slot::Face => Slot::Fur,
            slot => slot,
        };
        style
            .appearance
            .colors
            .get(channel as usize)
            .copied()
            .map(Tint::new)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Tint([f32; 3]);

impl Tint {
    fn new(rgb: u32) -> Self {
        Self(Appearance::multipliers(rgb))
    }

    pub(super) fn apply(self, source: &Brush) -> Brush {
        let multiply = |components: &mut [f32; 4]| {
            for (channel, factor) in components.iter_mut().zip(self.0) {
                *channel = (*channel * factor).min(1.);
            }
        };
        let mut brush = source.clone();
        match &mut brush {
            Brush::Solid(color) => multiply(&mut color.components),
            Brush::Gradient(g) => {
                for stop in g.stops.iter_mut() {
                    multiply(&mut stop.color.components);
                }
            }
            Brush::Image(_) => {}
        }
        brush
    }
}

#[test]
#[ignore = "requires the compiled player drawings"]
fn both_wings_keep_their_shoulders_fixed_across_the_full_flap() {
    use super::{Affine, Op};
    let lib = &crate::content::VECTOR;
    let mut wings = 0;
    for op in lib.nodes.iter().flatten() {
        let Op::Part(part) = op else { continue };
        if !matches!(part.slot, Slot::Wings) {
            continue;
        }
        wings += 1;
        for step in 0..32 {
            let look = ActorStyle {
                wings: (2 + step / 4, step % 4),
                ..Default::default()
            };
            let (node, tr) = part.placement(lib, &look, Affine::IDENTITY).unwrap();
            assert_eq!(tr.translation(), vello::kurbo::Vec2::ZERO);
            let bounds = lib.bounds(node, tr, &look).unwrap();
            assert!(bounds.is_finite() && bounds.width() > 0. && bounds.height() > 0.);
        }
    }
    assert_eq!(wings, 2);
}

#[test]
#[ignore = "requires the compiled player drawings"]
fn stand_isolates_garments_without_changing_worn_previews() {
    let lib = &crate::content::VECTOR;
    let portrait = lib.roots["portrait"];
    let visible = |view, name| {
        let style = ActorStyle {
            view,
            outfit: lib.outfit(name),
            ..Default::default()
        };
        lib.bounds(portrait, super::Affine::IDENTITY, &style)
            .is_some()
    };
    assert!(!visible(BodyView::Stand, None));
    assert!(visible(BodyView::Character, None));
    for armor in ["metal", "antirad"] {
        assert!(visible(BodyView::Stand, Some(armor)));
    }
}

#[test]
fn appearance_selects_independent_frames_and_preserves_alpha() {
    let part = |slot, n| Part {
        slot,
        frames: (1..=n).collect(),
    };
    let (hair, streak, eyes) = (
        part(Slot::Hair, 5),
        part(Slot::Streak, 5),
        part(Slot::EyeShape, 6),
    );
    let mut look = ActorStyle {
        appearance: Appearance {
            hair: 5,
            eyes: 6,
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        (hair.select(&look), streak.select(&look), eyes.select(&look)),
        (Some(5), None, Some(6))
    );
    look.appearance.streak = true;
    assert_eq!(streak.select(&look), Some(5));
    assert!(eyes.tint(&look).is_none());
    let face = part(Slot::Face, 3);
    assert_eq!(face.select(&look), Some(1));
    look.face = 3;
    assert_eq!(face.select(&look), Some(3));
    assert_eq!(
        face.tint(&look).unwrap().0,
        part(Slot::Fur, 1).tint(&look).unwrap().0
    );
    let wings = part(Slot::Wings, 50);
    assert_eq!(wings.select(&look), None);
    look.wings = (9, 0);
    assert_eq!(wings.select(&look), Some(9));
    assert!(wings.tint(&look).is_none());
    let source = super::color([255, 255, 255, 100]);
    let Brush::Solid(result) = Tint::new(0xff0000).apply(&Brush::Solid(source)) else {
        panic!()
    };
    assert_eq!(
        result.components,
        [1., 35. / 255., 35. / 255., source.components[3]]
    );
}
