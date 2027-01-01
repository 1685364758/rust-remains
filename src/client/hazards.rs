//! Trap.addVisual and UnitTrap's MovieClip. The simulation owns detection
//! and contact. A restored object starts on its resting frame.
use super::*;
use crate::room::{DeviceKind, Frame, HazardArt, Object};

// vismtrap stops on source frames 1 and 4. UnitTrap.disarm restarts at 5
// and lets the end of the timeline wrap back to frame 1.
const READY: f32 = 1.;
const CLOSED: f32 = 4.;
const RESET: f32 = 5.;

// Queue the atlas and the small set of standalone floor sprites while the
// title is up. Keep them ready even after crossing rooms without traps.
pub(super) fn preload(server: Res<Artwork>, mut atlas: Local<Vec<Handle<Image>>>) {
    *atlas = server.room_art(&["mine-closed", "mine-open"]);
    atlas.push(server.load("hazards"));
}

#[derive(Component)]
pub(super) enum Hazard {
    Spikes(Frame, f32),
    Bonus(f32),
    Snare { closed: bool, frame: f32 },
    Device { frame: f32 },
    Gun(Vec2),
}

pub(super) fn spawn(
    commands: &mut Commands,
    server: &crate::vector::Artwork,
    art: &HazardArt,
    (catalog, data): (&Catalog, &crate::pip_data::PipData),
    source: Entity,
    obj: &Object,
) {
    let image = server.load("hazards");
    let atlas = || Sprite::from_image(image.clone());
    let mut layer = |hazard: Hazard, sprite: Sprite| {
        commands.spawn((
            View {
                source,
                shadow: false,
            },
            hazard,
            sprite,
            Visibility::Hidden,
        ));
    };
    if obj.kind == Kind::Bonus {
        if !obj.opened {
            layer(Hazard::Bonus(0.), atlas());
        }
    } else if obj.kind == Kind::Spikes {
        // The back and front independently choose a fixed variant. The latter
        // sits above the foreground tiles, below water and the exploration mask.
        let spikes = &art.spikes[&obj.id];
        for (frames, z) in [(&spikes.back, 1.5), (&spikes.front, FRONT_OBJECT_Z)] {
            layer(
                Hazard::Spikes(frames[fastrand::usize(..frames.len())], z),
                atlas(),
            );
        }
    } else if obj.device.is_some() {
        layer(Hazard::Device { frame: 0. }, atlas());
        if let Some(gear) = obj.actor.as_ref().and_then(|actor| actor.equipped.as_ref())
            && let Some((model, sprite)) = crate::held::weapon_sprite(server, catalog, data, gear)
        {
            layer(
                Hazard::Gun(crate::held::Registration::new(model, None).idle),
                sprite,
            );
        }
    } else {
        layer(
            Hazard::Snare {
                closed: obj.opened,
                frame: if obj.opened { CLOSED } else { READY },
            },
            atlas(),
        );
    }
}

pub(super) fn animate(
    mut commands: Commands,
    props: Query<(
        &Prop,
        &Position,
        Option<&PreviousPose>,
        Option<&crate::play::Depth>,
        Option<&crate::play::Falling>,
    )>,
    room: Res<Room>,
    journey: Res<Journey>,
    players: Query<&Focus>,
    art: Res<HazardArt>,
    time: Res<Time<Virtual>>,
    fixed: Res<Time<Fixed>>,
    mut views: Query<(
        Entity,
        &View,
        &mut Hazard,
        &mut Sprite,
        &mut Transform,
        &mut Visibility,
    )>,
) {
    let step = time.delta_secs() * REFERENCE_HZ;
    let grips = crate::play::Focus::held_entities(players);
    for (entity, view, mut hazard, mut sprite, mut pose, mut visible) in &mut views {
        let Ok((prop, position, previous, depth, falling)) = props.get(view.source) else {
            commands.entity(entity).despawn();
            continue;
        };
        let obj = &room.objects[prop.0];
        let carried = grips.contains(&view.source);
        let (layer, rank) = prop.draw_order(&room, depth);
        let mirror = obj.device.is_some() && obj.actor.as_ref().is_some_and(|a| a.facing < 0);
        let facing = if mirror { -1. } else { 1. };
        let at = PreviousPose::position(previous, position.0, fixed.overstep_fraction());
        let feet = if obj.kind == Kind::Bonus {
            at
        } else {
            at - Vec2::Y * obj.size[1] * 0.5
        };
        let mut place = |sample: Frame| {
            let frame = sample.placement(facing);
            frame.update(&mut sprite);
            feet + frame.offset
        };
        let (center, z) = match &mut *hazard {
            Hazard::Spikes(sample, layer) => (place(*sample), actor_layer(*layer, rank, 0)),
            Hazard::Bonus(frame) => {
                if obj.opened {
                    *frame = if *frame == 0. { 1. } else { *frame + step };
                }
                let Some(sample) = art.bonus.get(*frame as usize) else {
                    commands.entity(entity).despawn();
                    continue;
                };
                (place(*sample), actor_layer(FRONT_OBJECT_Z, rank, 0))
            }
            Hazard::Device { frame } => {
                let clip = &art.devices[&obj.id];
                let kind = obj.device.as_ref().expect("device layer").kind;
                // The beam animates in the ready state. The cans only
                // animate while occupied. The other two states are stills.
                let index = device_frame(kind, obj, clip.len(), frame, step);
                (place(clip[index]), prop_layer(layer, rank, false))
            }
            // Weapon keeps its own layer and a centered grip, independent
            // of the fixture registered at the feet.
            Hazard::Gun(offset) => (at + *offset * vec2(facing, 1.), actor_layer(3., rank, 1)),
            Hazard::Snare { closed, frame } => {
                if *closed != obj.opened {
                    *closed = obj.opened;
                    *frame = if *closed { READY } else { RESET };
                } else if *closed {
                    *frame = (*frame + step).min(CLOSED);
                } else if *frame >= RESET {
                    *frame += step;
                    if *frame >= art.snare.len() as f32 + 1. {
                        *frame = READY;
                    }
                }
                (
                    place(art.snare[*frame as usize - 1]),
                    actor_layer(3., rank, 0),
                )
            }
        };
        if !obj.enabled {
            visible.set_if_neq(Visibility::Hidden);
            continue;
        }
        if sprite.flip_x != mirror {
            sprite.flip_x = mirror;
        }
        let tint = if carried {
            Color::WHITE
        } else {
            journey.tint()
        };
        if sprite.color != tint {
            sprite.color = tint;
        }
        let at = center.extend(
            raised_prop_plane(carried, falling).map_or(z, |plane| actor_layer(plane, rank, 0)),
        );
        pose.set_if_neq(Transform::from_translation(at));
        visible.set_if_neq(Visibility::Inherited);
    }
}

type BonusSprite<'a> = (&'a mut Sprite, &'a mut Transform, &'a mut Visibility);

pub(super) fn heal_bonuses(
    mut commands: Commands,
    server: Res<Artwork>,
    art: Res<HazardArt>,
    journey: Res<Journey>,
    mut pickups: Query<(Entity, &crate::play::HealBonus, Option<BonusSprite>)>,
) {
    for (order, (entity, bonus, view)) in pickups.iter_mut().enumerate() {
        let Some(sample) = bonus.frame(&art) else {
            if let Some((_, _, mut visible)) = view {
                visible.set_if_neq(Visibility::Hidden);
            }
            continue;
        };
        let frame = sample.placement(1.);
        let z = ordered_layer(FRONT_OBJECT_Z + 0.125, order);
        let position = Transform::from_translation((bonus.center + frame.offset).extend(z));
        let tint = journey.tint();
        if let Some((mut sprite, mut pose, _)) = view {
            frame.update(&mut sprite);
            if sprite.color != tint {
                sprite.color = tint;
            }
            pose.set_if_neq(position);
        } else {
            let mut sprite = Sprite::from_image(server.load("hazards"));
            sprite.color = tint;
            frame.apply(&mut sprite);
            commands.entity(entity).insert((sprite, position));
        }
    }
}

fn device_frame(kind: DeviceKind, obj: &Object, count: usize, frame: &mut f32, step: f32) -> usize {
    if count == 1 {
        return 0;
    }
    let looping = match kind {
        DeviceKind::Beam | DeviceKind::ControlBeam if obj.interactive => Some(0),
        DeviceKind::Noise if obj.opened => Some(1),
        _ => None,
    };
    if let Some(first) = looping {
        let sample = first + *frame as usize;
        *frame = (*frame + step) % (count - 2) as f32;
        return sample;
    }
    *frame = 0.;
    if obj.interactive {
        0
    } else if obj.opened {
        count - 2
    } else {
        count - 1
    }
}

#[test]
#[ignore = "requires the compiled laser trial"]
fn lasers_draw_behind_the_moving_platform_even_when_placed_later() {
    let room = &crate::content::LIBRARIES["random_stable"]
        .templates
        .iter()
        .find(|t| t.name == "lasertag")
        .unwrap()
        .room;
    let objects = &room.objects;
    let deck = objects
        .iter()
        .position(|o| o.kind == Kind::Platform)
        .unwrap();
    let platform = &objects[deck];
    let laser = objects
        .iter()
        .rposition(|o| {
            o.id == "triglaser" && (o.center[0] - platform.center[0]).abs() < platform.size[0] * 0.5
        })
        .unwrap();
    let z = |i| {
        let (layer, rank) = Prop(i).draw_order(room, None);
        prop_layer(layer, rank, false)
    };
    assert!(laser > deck && z(laser) < z(deck));
}
