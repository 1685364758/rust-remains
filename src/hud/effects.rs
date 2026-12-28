//! GUI.setEffects. Slot order and the timer's registration point come from
//! visualGUI. Replacing one meal changes the timer without moving the icons.
use super::{HudArt, Sightline, StoryState, UiFont, Vitals, rect};
use crate::{
    pip::{FitLine, Menu},
    pip_data::{Align, PipData},
};
use bevy::{prelude::*, text::LineHeight};
use std::collections::BTreeMap;

#[derive(Resource)]
pub(super) struct Icons(BTreeMap<String, Rect>);

#[derive(Component)]
pub(super) struct Slot {
    index: usize,
    timer: Entity,
    shown: Option<f32>,
    bounds: Rect,
}

pub(super) fn setup(
    mut commands: Commands,
    art: Res<HudArt>,
    font: Res<UiFont>,
    server: Res<crate::vector::Artwork>,
) {
    let icons = art.0.iter().filter_map(|(key, &[x, y, w, h])| {
        let id = key.strip_prefix("effects/")?;
        Some((id.to_owned(), Rect::new(x, y, x + w, y + h)))
    });
    commands.insert_resource(Icons(icons.collect()));
    let atlas = server.load("hud/effects");
    let strip_bottom = super::gauge_bounds(&art, "xp").max.y + 1.;
    for (index, &[x, y, w, h]) in (0..)
        .map_while(|i| art.0.get(&format!("effect_slot/{i}")))
        .enumerate()
    {
        let y = y.max(strip_bottom);
        let counter = timer_bounds(w, art.0["effect_timer"]);
        let timer = commands
            .spawn((
                rect(
                    counter.min.x,
                    counter.min.y,
                    counter.width(),
                    counter.height(),
                ),
                Text::default(),
                TextLayout::default().with_no_wrap(),
                FitLine::new(Align::Center),
                font.text(12.),
                LineHeight::RelativeToFont(counter.height() / 12.),
                TextColor(Color::srgb_u8(0, 255, 153)),
            ))
            .id();
        commands
            .spawn((
                Slot {
                    index,
                    timer,
                    shown: None,
                    bounds: Rect::new(x, y, x + w, y + h.max(counter.max.y)),
                },
                rect(x, y, w, h),
                ZIndex(-1),
                Visibility::Hidden,
                ImageNode {
                    image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                    ..ImageNode::new(atlas.clone())
                },
            ))
            .add_child(timer);
    }
}

fn timer_bounds(slot_width: f32, [_, top, width, height]: [f32; 4]) -> Rect {
    // Flash includes a two-pixel gutter on all sides of the text field.
    // Keeping that padding below the baseline would cover the quick item.
    let width = (width - 4.).min(slot_width);
    let left = (slot_width - width) * 0.5;
    let top = (top + 2.).round();
    Rect::new(left, top, left + width, top + (height - 4.).floor())
}

pub(super) fn update(
    stats: Single<&Vitals>,
    data: Res<PipData>,
    story: Res<StoryState>,
    (menu, sight): (Res<Menu>, Res<Sightline>),
    icons: Res<Icons>,
    mut slots: Query<(&mut Slot, &mut Visibility, &mut ImageNode)>,
    mut timers: Query<(&mut Text, &mut TextColor)>,
) {
    let bleeding = stats.bleeding > 0.;
    let poisoned = stats.poison > 0.;
    let injuries = usize::from(bleeding) + usize::from(poisoned);
    let shield = stats.spells.shield > 0.;
    for (mut slot, mut visible, mut image) in &mut slots {
        let status = if !story.hud || stats.pip_off() || menu.covers_gameplay_hud() {
            None
        } else if bleeding && slot.index == 0 {
            Some(("cut", Some((stats.bleeding * 10.).round() / 10.)))
        } else if poisoned && slot.index == usize::from(bleeding) {
            Some(("poison", Some((stats.poison * 10.).round() / 10.)))
        } else if shield && slot.index == injuries {
            Some(("shit", Some(stats.spells.shield.ceil())))
        } else {
            stats
                .effects
                .get(slot.index - injuries - usize::from(shield))
                .map(|effect| {
                    let spec = &data.timed_effects[&effect.id];
                    let icon = if spec.meal {
                        "food"
                    } else {
                        effect.id.as_str()
                    };
                    // The simulation also suspends timers with authored
                    // permanence or an addiction override (zero duration).
                    let timed = !spec.persistent() && effect.seconds > 0.;
                    (icon, timed.then(|| effect.seconds.floor()))
                })
        };
        let Some((frame, value)) = status.and_then(|(key, n)| icons.0.get(key).map(|r| (*r, n)))
        else {
            visible.set_if_neq(Visibility::Hidden);
            continue;
        };
        visible.set_if_neq(Visibility::Inherited);
        let alpha = if menu.open {
            0.2
        } else {
            sight.opacity(slot.bounds, image.color.alpha(), 1.)
        };
        let frame_changed = image.rect != Some(frame);
        if frame_changed {
            image.rect = Some(frame);
        }
        if frame_changed || slot.shown != value || image.color.alpha() != alpha {
            let (mut text, mut color) = timers.get_mut(slot.timer).expect("status timer");
            if frame_changed || slot.shown != value {
                // GUI.setEffects labels permanent effects even in a fresh
                // slot whose cached numeric reading was already empty.
                text.0 = value.map_or_else(|| "∞".into(), |n| n.to_string());
                slot.shown = value;
            }
            if image.color.alpha() != alpha {
                image.color.set_alpha(alpha);
                color.0.set_alpha(alpha);
            }
        }
    }
}
