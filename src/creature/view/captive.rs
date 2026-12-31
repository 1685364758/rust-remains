//! The door, blinking resident and release glow have independent clocks.
//! A room restored after a rescue starts directly on the empty cage pose.
use super::*;
use crate::{
    play::{Freed, Journey},
    vector::Artwork,
};

#[derive(Clone, Copy)]
enum Part {
    Back,
    Resident,
    Glow,
    Door,
}

#[derive(Component)]
pub(super) struct Layer {
    source: Entity,
    part: Part,
    born: f64,
    freed: Option<f64>,
}

pub(super) fn spawn(
    mut commands: Commands,
    art: Res<Artwork>,
    room: Res<Room>,
    clock: Res<Time<Fixed>>,
    props: Query<(Entity, &Prop), Added<Prop>>,
) {
    for (source, prop) in &props {
        let obj = &room.objects[prop.0];
        if obj.kind != Kind::Captive {
            continue;
        }
        let actor = obj.actor.as_ref().unwrap();
        let turn = actor.facing;
        let flip_x = turn < 0 || (turn == 0 && fastrand::bool());
        for part in [Part::Back, Part::Resident, Part::Glow, Part::Door] {
            if obj.opened && matches!(part, Part::Resident | Part::Glow) {
                continue;
            }
            // Prepare the actual filtered sprite while the cage is
            // visible. Its first bright frame must not wait on an asset
            // request after the ordinary portrait has already faded.
            let image = if matches!(part, Part::Glow) {
                let variant = actor.captive.as_ref().unwrap().variant;
                art.load(format!("creatures/captive-glow-{variant}"))
            } else {
                art.load("creatures/captive")
            };
            commands.spawn((
                Layer {
                    source,
                    part,
                    born: clock.elapsed_secs_f64(),
                    freed: None,
                },
                Sprite {
                    image,
                    flip_x,
                    ..default()
                },
            ));
        }
    }
}

pub(super) fn draw(
    mut commands: Commands,
    mut freed: MessageReader<Freed>,
    clock: Res<Time<Fixed>>,
    (room, journey, data): (Res<Room>, Res<Journey>, Res<CreatureData>),
    props: Query<(&Prop, &Position)>,
    mut layers: Query<(Entity, &mut Layer, &mut Sprite, &mut Transform)>,
) {
    let now = clock.elapsed_secs_f64() + clock.overstep().as_secs_f64();
    let ticks = |start: f64| (now - start) * f64::from(REFERENCE_HZ);
    let sheet = &data.captive;
    for Freed(source) in freed.read() {
        for (_, mut layer, _, _) in &mut layers {
            if layer.source == *source {
                layer.freed = Some(now);
            }
        }
    }
    for (entity, layer, mut sprite, mut transform) in &mut layers {
        let Ok((prop, position)) = props.get(layer.source) else {
            commands.entity(entity).despawn();
            continue;
        };
        let obj = &room.objects[prop.0];
        let actor = obj.actor.as_ref().unwrap();
        let person = actor.captive.as_ref().unwrap();
        let last = sheet.opening.len() - 1;
        let frame = match layer.freed {
            Some(start) => (1. + ticks(start)).min(last as f64),
            None if obj.opened => last as f64,
            None => 0.,
        };
        let (door, opacity, glow) = sheet.opening[frame as usize];
        let (_, next_opacity, next_glow) = sheet.opening[frame.ceil() as usize];
        let phase = frame.fract() as f32;
        let opacity = opacity.lerp(next_opacity, phase);
        let glow = glow.lerp(next_glow, phase);
        let poses = &sheet.portraits[usize::from(person.variant - 1)];
        let (frame, alpha) = match layer.part {
            Part::Back => (sheet.rear[usize::from(person.cage)], 1.),
            Part::Door => (door, 1.),
            _ if opacity == 0. => {
                commands.entity(entity).despawn();
                continue;
            }
            Part::Resident => {
                let tick = ticks(layer.born) as usize % usize::from(poses.last().unwrap().0);
                let i = poses.partition_point(|&(end, _)| usize::from(end) <= tick);
                // The filtered layer contains the body too. Keep an opaque
                // base beneath its growing halo until the crossfade ends.
                (poses[i].1, if glow == 1. { 0. } else { opacity })
            }
            Part::Glow => {
                let mut frame = poses[0].1;
                frame.rect[..2].fill(0);
                (frame, opacity * glow)
            }
        };
        let frame = frame.placement(if sprite.flip_x { -1. } else { 1. });
        let feet = position.0 - Vec2::Y * (obj.size[1] * 0.5);
        let depth = crate::client::actor_layer(2.125, prop.0, layer.part as usize);
        let at = (feet + frame.offset).extend(depth);
        if transform.translation != at {
            transform.translation = at;
        }
        frame.update(&mut sprite);
        let tint = journey.tint().with_alpha(alpha);
        if sprite.color != tint {
            sprite.color = tint;
        }
    }
}
