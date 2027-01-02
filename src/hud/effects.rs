//! GUI.setEffects. Slot order and the timer's registration point come from
//! visualGUI. Replacing one meal changes the timer without moving the icons.
use super::{HudArt, PipDisplay, PlayerView, UiFont, ViewParts, Vitals, rect, spawn_readout};
use crate::{
    pip::FitLine,
    pip_data::{Align, PipData},
};
use bevy::{prelude::*, text::LineHeight};
use std::collections::BTreeMap;

#[derive(Resource)]
pub(super) struct Icons(BTreeMap<String, Rect>);

#[derive(Component)]
pub(super) struct Slot {
    index: usize,
    pub(super) timer: Entity,
    shown: Option<f32>,
    pub(super) bounds: Rect,
}

pub(super) fn load_icons(mut commands: Commands, art: Res<HudArt>) {
    let icons = art.0.iter().filter_map(|(key, &[x, y, w, h])| {
        let id = key.strip_prefix("effects/")?;
        Some((id.to_owned(), Rect::new(x, y, x + w, y + h)))
    });
    commands.insert_resource(Icons(icons.collect()));
}

pub(super) fn spawn_slots(
    commands: &mut Commands,
    camera: Entity,
    art: &HudArt,
    font: &UiFont,
    server: &crate::vector::Artwork,
) {
    let atlas = server.load("hud/effects");
    let strip_bottom = super::gauge_bounds(art, "xp").max.y + 1.;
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
        spawn_readout(
            commands,
            camera,
            (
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
            ),
        )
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
    hud: PipDisplay,
    data: Res<PipData>,
    icons: Res<Icons>,
    cameras: Query<(&PlayerView, &ViewParts)>,
    players: Query<&Vitals>,
    mut slots: Query<(&mut Slot, &mut Visibility, &mut ImageNode)>,
    mut timers: Query<&mut Text>,
) {
    for (view, parts) in &cameras {
        let Ok(stats) = players.get(view.owner) else {
            continue;
        };
        let show = hud.visible(view.seat, stats);
        let bleeding = stats.bleeding > 0.;
        let poisoned = stats.poison > 0.;
        let injuries = usize::from(bleeding) + usize::from(poisoned);
        let shield = stats.spells.shield > 0.;
        for part in parts.iter() {
            let Ok((mut slot, mut visible, mut image)) = slots.get_mut(part) else {
                continue;
            };
            let status = if !show {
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
            let Some((frame, value)) =
                status.and_then(|(key, n)| icons.0.get(key).map(|r| (*r, n)))
            else {
                visible.set_if_neq(Visibility::Hidden);
                continue;
            };
            visible.set_if_neq(Visibility::Inherited);
            let frame_changed = image.rect != Some(frame);
            if frame_changed {
                image.rect = Some(frame);
            }
            if frame_changed || slot.shown != value {
                // A new permanent effect still needs its infinity label.
                slot.shown = value;
                let mut text = timers.get_mut(slot.timer).expect("status timer");
                text.0 = value.map_or_else(|| "∞".into(), |n| n.to_string());
            }
        }
    }
}

#[test]
fn status_bar_and_timers_share_one_fade_only_for_visible_slots() {
    use super::{Gauge, Sightline, ViewOf, clear_sightline};

    let mut app = App::new();
    app.init_resource::<crate::pip::Menu>()
        .add_systems(Update, clear_sightline);
    let world = app.world_mut();
    let frame = Gauge {
        key: "frame",
        width: 180.,
        bounds: Rect::new(0., 0., 180., 40.),
        opacity: 1.,
        frames: default(),
        started: None,
    };
    let seat = |id| PlayerView {
        seat: crate::play::PlayerId(id),
        operator: Entity::PLACEHOLDER,
        owner: Entity::PLACEHOLDER,
    };
    let view = world.spawn(seat(0)).id();
    let bar = world
        .spawn((ViewOf(view), frame, ImageNode::default()))
        .id();
    let timer = world.spawn(TextColor::default()).id();
    let slot = |timer| Slot {
        index: 0,
        timer,
        shown: None,
        bounds: Rect::new(220., 0., 252., 50.),
    };
    let icon = world
        .spawn((ViewOf(view), slot(timer), ImageNode::default()))
        .id();
    let timer2 = world.spawn(TextColor::default()).id();
    let guest = world
        .spawn((
            seat(1),
            Sightline {
                cursor: Some(vec2(230., 25.)),
                step: 1.,
                ..default()
            },
        ))
        .id();
    world.spawn((ViewOf(guest), slot(timer2), ImageNode::default()));
    let mut point = |x, visible, body, expected: f32| {
        app.world_mut().entity_mut(icon).insert(visible);
        app.world_mut().entity_mut(view).insert(Sightline {
            cursor: Some(vec2(x, 25.)),
            body,
            step: 0.4,
            ..default()
        });
        app.update();
        let world = app.world();
        for id in [bar, icon] {
            assert!((world.get::<ImageNode>(id).unwrap().color.alpha() - expected).abs() < 1e-6);
        }
        assert!((world.get::<TextColor>(timer).unwrap().0.alpha() - expected).abs() < 1e-6);
        assert!((world.get::<TextColor>(timer2).unwrap().0.alpha() - 0.2).abs() < 1e-6);
    };
    point(230., Visibility::Hidden, None, 1.);
    point(230., Visibility::Inherited, None, 0.6);
    point(100., Visibility::Inherited, None, 0.2);
    point(200., Visibility::Inherited, None, 0.6);
    point(
        200.,
        Visibility::Inherited,
        Some(Rect::new(0., 0., 20., 50.)),
        0.2,
    );
}
