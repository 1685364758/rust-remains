//! Location.earthQuake keeps the strongest remaining shake. Grounded
//! actors receive the impulse independently of the camera shake option.
use super::*;

#[derive(Component)]
#[cfg_attr(feature = "client", require(crate::play::Transient))]
pub(crate) struct Quake {
    room: crate::room::RoomKey,
    left: f32,
    next: f32,
}

impl Quake {
    // Control checks the remaining duration even between the 30 Hz kicks.
    // Camera-only Script.trus does not affect ladders or one-way platforms.
    pub(crate) fn unseats(&self, at: crate::room::RoomKey) -> bool {
        self.room == at && self.left > 5.
    }
}

pub(super) fn start(commands: &mut Commands, room: crate::room::RoomKey, at: Vec2, frames: f32) {
    commands.write_message(crate::pulse::PulseFx::Quake(at));
    commands.spawn(Quake {
        room,
        left: frames,
        next: 0.,
    });
}

fn impulse(velocity: &mut Vec2, mass: f32, frames: f32) {
    if mass <= 2. {
        let power = ((1. + (2. - mass) * 0.5) * frames).min(10.) * SPEED;
        velocity.y = fastrand::f32() * power;
        velocity.x += (fastrand::f32() * 2. - 1.) * power;
    }
}

pub(super) fn step(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    (journey, room, data): (Res<crate::play::Journey>, Res<Room>, Res<CreatureData>),
    mut quakes: Query<(Entity, &mut Quake)>,
    mut players: Query<&mut Player>,
    mut actors: Query<(&Prop, &mut Brain, &Health)>,
) {
    let dt = time.delta_secs() * REFERENCE_HZ;
    let mut frames = 0_f32;
    for (entity, mut quake) in &mut quakes {
        if quake.room != journey.scene.at || quake.left <= 0. {
            commands.entity(entity).despawn();
            continue;
        }
        if quake.next <= 0. {
            frames = frames.max(quake.left.round());
            quake.next += 1.;
        }
        quake.left -= dt;
        quake.next -= dt;
    }
    if frames <= 0. {
        return;
    }
    for mut player in &mut players {
        if player.support.is_some() && !player.swimming && player.ladder == 0 {
            impulse(&mut player.velocity, Player::MASS, frames);
            player.support = None;
            player.riding = None;
        }
    }
    for (prop, mut brain, health) in &mut actors {
        if health.alive() && brain.ground.is_some() && !brain.immersed() {
            let stats = &data.entries[&room.objects[prop.0].id].stats;
            if !stats.fixed {
                impulse(&mut brain.velocity, stats.mass / 50., frames);
            }
        }
    }
}
