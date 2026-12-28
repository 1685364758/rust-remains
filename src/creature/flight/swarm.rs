//! UnitNecros flies as a single swarm. It steers between sightings and
//! brakes near the target instead of committing to the insect dive.
use super::*;

impl Brain {
    pub(super) fn swarm(
        &mut self,
        flight: &mut Flight,
        stats: &Stats,
        body: &Body,
        view: &mut Perception,
    ) -> bool {
        let center = body.feet + Vec2::Y * (body.size.y * 0.5);
        self.stun = self.stun.saturating_sub(1);
        if body.lifted {
            flight.direction = Vec2::ZERO;
            return false;
        }
        let pursuing = self.mode == Mode::Pursue;
        let limit = self.walk * SPEED * if pursuing { 2. } else { 1. };
        if self.velocity.length_squared() > limit * limit
            || self.tracking && self.target.distance_squared(center) < (100. / TILE).powi(2)
        {
            self.velocity *= 0.8;
        }
        if !pursuing {
            self.velocity *= 0.8;
        }
        if self.decision == 0 {
            self.decision = fastrand::u8(100..200);
            if self.memory == 0 {
                self.mode = Mode::Idle;
                self.target = center;
                if !self.quiet && fastrand::bool() {
                    let sign = if fastrand::bool() { 1. } else { -1. };
                    self.target += vec2(
                        sign * (400. + fastrand::f32() * 300.),
                        (fastrand::f32() - 0.5) * 200.,
                    ) / TILE;
                    let bounds = vec2(body.room.columns as f32, body.room.rows as f32);
                    self.target = self.target.clamp(Vec2::ZERO, bounds);
                }
            } else if self.memory < MEMORY {
                self.mode = Mode::Patrol;
            }
        } else {
            self.decision -= 1;
        }
        if self.decision % 10 == 1 {
            if let Some(point) = self.locate(stats, body, view).center {
                self.target = point;
                self.memory = MEMORY + 10;
                self.mode = Mode::Pursue;
                self.facing = if self.target.x > center.x { 1. } else { -1. };
            } else {
                self.memory = self.memory.saturating_sub(1);
            }
            let scale = if self.mode == Mode::Idle { 0.5 } else { 1. };
            flight.direction = steer(self.target - center, stats.acceleration * SPEED * scale);
        }
        self.velocity += flight.direction;
        self.tracking && self.mode == Mode::Pursue
    }
}
