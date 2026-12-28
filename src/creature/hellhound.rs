//! UnitHellhound senses nearby prey by scent, crawls under low ceilings
//! and can grip solid walls as well as marked ladders.
use super::*;

impl Brain {
    pub(super) fn hound_force(&self, obj: &crate::room::Object) -> f32 {
        if self.last_hp <= obj.full_health() * 0.3 {
            5000.
        } else {
            1000.
        }
    }

    pub(super) fn hound(
        &mut self,
        species: &Species,
        body: &Body,
        ctx: &mut raider::Context,
        obj: &crate::room::Object,
    ) -> bool {
        let stats = &species.stats;
        if body.lifted {
            self.shock = 15;
            self.mode = Mode::Pursue;
        }
        if self.stun > 0 {
            self.mode = Mode::Idle;
            self.decision = 2;
            self.through = false;
            self.detach();
            return false;
        }
        let mut low = *body;
        low.size.y = stats.sit_y / TILE;
        let (_, scan) = self.plan_ground(
            species,
            if self.combat.crouched { &low } else { body },
            &mut ctx.perception(),
        );
        if scan && body.room.clear_for(body.feet, body.size) {
            self.combat.crouched = false;
        }
        let chasing = self.mode.chasing();
        if !chasing || body.lifted {
            self.detach();
        }
        let delta = self.target
            - body.feet
            - Vec2::Y
                * if self.combat.crouched {
                    low.size.y
                } else {
                    body.size.y
                };
        let contact = chasing && self.in_lunge_range(delta);
        if body.lifted {
            return contact;
        }
        if chasing {
            let order = self.mode;
            if self.seek_wall(&low, stats.climb) {
                // Climbing stops horizontal steering without discarding the
                // order. UnitHellhound keeps aiState throughout the climb.
                self.mode = order;
                self.combat.crouched = true;
                return contact;
            }
        }
        if self.mode.moving() && self.ground.is_some() && self.wall_ahead() {
            let ahead = body.feet + Vec2::X * self.facing * (2. / TILE);
            if !body.room.clear_for(ahead, body.size) && body.room.clear_for(ahead, low.size) {
                self.combat.crouched = true;
                self.wall = None;
            } else if chasing && delta.y.abs() < REACH {
                let x =
                    (body.feet.x + self.facing * (body.size.x * 0.5 + 1. / TILE)).floor() as i32;
                let row = body.feet.y.floor() as i32;
                for y in row..(body.feet.y + body.size.y).ceil() as i32 {
                    let tile = body.room.tile(x, y);
                    // Doors take one strike at the actual contact, not one
                    // hit per occupied row on every steering pulse.
                    if tile.solid && tile.hp > 0. && tile.door.is_none() {
                        ctx.commands.write_message(crate::breakable::WallHit {
                            impulse: bevy::prelude::Vec2::ZERO,
                            decal: 4,
                            audible: true,
                            cell: ivec2(x, y),
                            point: None,
                            damage: self.hound_force(obj),
                        });
                        // Resolve the break before choosing a wall detour.
                        self.wall = None;
                    }
                }
            }
        }
        let pose = if self.combat.crouched { &low } else { body };
        self.move_hunter(pose, stats.jump, delta);
        contact
    }
}
