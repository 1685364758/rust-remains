//! The spell refreshes a timer on each nearby unit. Its motor owns the
//! remaining drag, including after the unit has left the field.
use super::*;
use crate::play::Falling;
use avian2d::prelude::LinearVelocity;

pub(super) fn actor_tick(time: &Time<Fixed>) -> bool {
    let hz = f64::from(REFERENCE_HZ);
    (time.elapsed_secs_f64() * hz).fract() < time.delta_secs_f64() * hz
}

pub(super) struct Field {
    origin: Vec2,
    radius_squared: f32,
    tick: bool,
}

impl Field {
    pub(super) fn new(room: &Room, player: &Player, stats: &Vitals, tick: bool) -> Self {
        let radius = stats.inhibitor_range();
        Self {
            // Obj.getRasst2 uses the player's upper body and the target centre.
            origin: player.feet + Vec2::Y * (player.height(room) * 0.75),
            radius_squared: radius * radius,
            tick,
        }
    }

    /// Returns whether Unit.actions would emit a particle for a visible body.
    pub(super) fn slow(&self, faction: i32, center: Vec2, left: &mut u8, speed: &mut Vec2) -> bool {
        // Effect.secEffect can fire on a single fixed step between actor ticks.
        // A faction change prevents refresh without clearing the old timer.
        if self.radius_squared > 0.
            && faction != 100
            && center.distance_squared(self.origin) < self.radius_squared
        {
            *left = 40;
        }
        if !self.tick || *left == 0 {
            return false;
        }
        *speed *= 0.75;
        *left -= 1;
        left.is_multiple_of(10) && (speed.x.abs() > 3. * SPEED || speed.y.abs() > 5. * SPEED)
    }
}

#[cfg(feature = "client")]
impl view::StatusParticle {
    pub(super) fn slow(source: Entity, center: Vec2, height: f32) -> Self {
        Self {
            source,
            position: center - Vec2::Y * (height * 0.25),
            name: "slow",
        }
    }
}

pub(super) fn loose_units(
    #[cfg(feature = "client")] mut particles: MessageWriter<view::StatusParticle>,
    time: Res<Time<Fixed>>,
    room: Res<Room>,
    player: Single<(&Player, &Vitals)>,
    mut units: Query<(
        Entity,
        &Prop,
        &Position,
        &Health,
        &mut Falling,
        &mut LinearVelocity,
    )>,
) {
    let (player, stats) = *player;
    let field = Field::new(&room, player, stats, actor_tick(&time));
    if !field.tick && field.radius_squared == 0. {
        return;
    }
    for (_entity, prop, pos, hp, mut fall, mut velocity) in &mut units {
        if field.radius_squared == 0. && fall.slow_frames == 0 {
            continue;
        }
        let obj = &room.objects[prop.0];
        let Some((faction, _)) = obj.movable_unit() else {
            continue;
        };
        if !obj.enabled || obj.broken || !hp.alive() {
            continue;
        }
        // A stationary mine must not wake up just because its timer changed.
        let mut speed = velocity.0;
        if field.slow(faction, pos.0, &mut fall.slow_frames, &mut speed)
            && (obj.revealed || obj.kind == Kind::Training)
        {
            #[cfg(feature = "client")]
            particles.write(view::StatusParticle::slow(_entity, pos.0, obj.size[1]));
        }
        if velocity.0 != speed {
            velocity.0 = speed;
        }
    }
}

#[test]
fn a_short_pulse_survives_reprogramming_without_refreshing() {
    let mut field = Field {
        origin: Vec2::ZERO,
        radius_squared: 1.,
        tick: false,
    };
    let mut speed = vec2(4., -8.);
    let mut left = 0;
    field.slow(4, Vec2::ZERO, &mut left, &mut speed);
    field.tick = true;
    field.slow(100, Vec2::ZERO, &mut left, &mut speed);
    field.slow(100, Vec2::ZERO, &mut left, &mut speed);
    field.slow(4, Vec2::X, &mut left, &mut speed);
    assert_eq!((left, speed), (37, vec2(1.6875, -3.375)));
}
