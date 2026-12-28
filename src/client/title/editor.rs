//! Appear is shared by the title and the camp mirror. Both edit a draft.
//! Only the confirmation button can change the character in a campaign.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    Color(usize),
    Preset(u32),
    Channel(usize),
    Streak,
    Style(bool, i8),
    Reset,
    Confirm,
    Cancel,
}

#[derive(Default)]
pub(crate) struct Editor {
    pub(crate) draft: Appearance,
    pub(super) swatch: usize,
    // Logical coordinates from the actual drawing, including its host offset.
    pub(super) sliders: [Rect; 3],
    pub(super) hits: Vec<(Rect, Control)>,
}

impl Editor {
    pub(crate) fn new(draft: Appearance) -> Self {
        Self { draft, ..default() }
    }

    pub(crate) fn hit(&self, point: Vec2) -> Option<Control> {
        self.hits
            .iter()
            .rev()
            .find_map(|(rect, button)| rect.contains(point).then_some(*button))
    }

    pub(crate) fn slide(&mut self, channel: usize, x: f32) -> bool {
        let rail = self.sliders[channel];
        if rail.width() <= 0. {
            return false;
        }
        let fraction = ((x - rail.min.x) / rail.width()).clamp(0., 1.);
        let shift = (2 - channel) * 8;
        let rgb = &mut self.draft.colors[self.swatch];
        let next = (*rgb & !(255 << shift)) | (((fraction * 255.).round() as u32) << shift);
        let changed = *rgb != next;
        *rgb = next;
        changed
    }

    /// True means the host should close the page.
    pub(crate) fn press(&mut self, control: Control, current: &mut Appearance) -> bool {
        match control {
            Control::Confirm => {
                *current = self.draft;
                return true;
            }
            Control::Cancel => return true,
            Control::Color(i) => self.swatch = i,
            Control::Preset(rgb) => self.draft.colors[self.swatch] = rgb,
            Control::Reset => self.draft = default(),
            Control::Streak => self.draft.streak = !self.draft.streak,
            Control::Style(hair, step) => {
                let (value, limit) = if hair {
                    (&mut self.draft.hair, Appearance::HAIR_STYLES)
                } else {
                    (&mut self.draft.eyes, Appearance::EYE_STYLES)
                };
                *value = ((*value as i8 - 1 + step).rem_euclid(limit as i8) + 1) as u8;
            }
            Control::Channel(_) => {}
        }
        false
    }
}

#[test]
fn palette_edits_only_the_selected_channel_and_waits_for_confirmation() {
    let mut current = Appearance::default();
    let mut editor = Editor::new(current);
    editor.press(Control::Color(4), &mut current);
    editor.press(Control::Preset(0xff8050), &mut current);
    assert_eq!(current, Appearance::default());
    assert_eq!(&editor.draft.colors[..4], &current.colors[..4]);
    assert_eq!(editor.draft.colors[4], 0xff8050);
    assert!(editor.press(Control::Confirm, &mut current));
    assert_eq!(current.colors[4], 0xff8050);
}
