//! Obj.setHair and Obj.setEye change component frames within a pose. The
//! eyelid animation is independent of the eye shape behind it.
use crate::room::Appearance;
use serde::Deserialize;
use vello::peniko::Brush;

// Animation state is part of the rendered-pose cache key, never part of
// the character's saved appearance or its outfit preview.
#[derive(Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ActorStyle {
    pub appearance: Appearance,
    pub outfit: u8,
    pub wings: u8,
    pub face: u8,
    pub pitch: i8,
    pub iris_shift: [i8; 2],
    pub view: BodyView,
}

/// The collection stand traverses the portrait to find the clothing
/// layers, leaving the character and free-standing details invisible.
#[derive(Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
}

#[derive(Deserialize)]
pub(super) struct Part {
    slot: Slot,
    frames: Box<[u32]>,
}

impl Part {
    pub(super) fn nested(&self, style: &ActorStyle) -> ActorStyle {
        let mut next = *style;
        if style.view == BodyView::Stand && matches!(self.slot, Slot::Outfit) {
            next.view = BodyView::Garment;
        }
        next
    }

    pub(super) fn transform(&self, style: &ActorStyle, tr: super::Affine) -> super::Affine {
        if matches!(self.slot, Slot::Iris) {
            let [x, y] = style.iris_shift.map(f64::from);
            return tr * super::Affine::translate((x, y));
        }
        if style.pitch == 0 || !matches!(self.slot, Slot::Head | Slot::Magic) {
            return tr;
        }
        let rotation = super::Affine::rotate(f64::from(style.pitch).to_radians());
        match self.slot {
            Slot::Magic => {
                tr * super::Affine::translate((-0.1, 11.05))
                    * rotation
                    * super::Affine::translate((0.1, -11.05))
            }
            _ => tr * rotation,
        }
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
            Slot::Wings => style.wings,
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
fn stand_isolates_garments_without_changing_worn_previews() {
    let outfit = Part {
        slot: Slot::Outfit,
        frames: Box::new([1, 2]),
    };
    let fur = Part {
        slot: Slot::Fur,
        frames: Box::new([3]),
    };
    let worn = ActorStyle {
        outfit: 1,
        ..Default::default()
    };
    let stand = ActorStyle {
        view: BodyView::Stand,
        ..worn
    };
    assert_eq!(outfit.select(&stand), Some(2));
    assert!(outfit.nested(&stand).view == BodyView::Garment);
    assert_eq!(fur.select(&outfit.nested(&stand)), None);
    assert_eq!(fur.select(&outfit.nested(&worn)), Some(3));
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
    look.wings = 9;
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
