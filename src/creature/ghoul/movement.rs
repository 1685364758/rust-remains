//! UnitZombie and UnitHellhound commit to the same approach stride.
use super::*;

impl Brain {
    pub(in crate::creature) fn in_ghoul_range(&self, stats: &Stats, delta: Vec2) -> bool {
        let reach = if stats.ghoul_power == 7 { 400. } else { 200. };
        self.tracking && delta.x.abs() < reach / TILE && delta.y.abs() < REACH
    }

    pub(in crate::creature) fn move_hunter(&mut self, body: &Body, jump: f32, delta: Vec2) {
        if !self.mode.chasing() {
            self.through = false;
            if self.ground.is_some() && self.patrol(body, true) {
                self.jump_vertical(jump * 0.5);
            }
            return;
        }
        // UnitZombie checks overhead clearance in the current direction
        // before turning toward a sighting. Passing the player at close
        // range keeps the current stride and heading.
        let climb = delta.y > 40. / TILE
            && self.combat.jump_delay == 0
            && self.decision % 2 == 1
            && (self.ground.is_some() || body.wet)
            && self.jump_clear(body);
        if self.decision % 15 == 1 && delta.x.abs() > 100. / TILE && fastrand::f32() < 0.8 {
            self.facing = delta.x.signum();
        }
        self.through = delta.y < -REACH && body.feet.y >= REACH;

        // Ledges and impacts can prompt a separate hop during the cooldown.
        let mut lift = if climb { 1. } else { 0. };
        if self.at_edge(body.feet.x) {
            if delta.y >= -40. / TILE && fastrand::bool() {
                lift = 0.5;
            } else if self.velocity.x.abs() > 5. * SPEED {
                self.velocity.x *= 0.6;
            }
        }
        if let Some(wall) = self.wall.take().filter(|wall| wall.blocks(self.facing)) {
            // turnY > 0 suppresses the wall hop even if the four overhead
            // probes are clear again by the time control runs.
            let hop = self.roll_wall_hop() && fastrand::bool() && self.jump_clear(body);
            self.try_wall_hop(wall, hop, &mut lift);
        }
        if lift > 0. {
            if self.ground.is_some() {
                self.jump_vertical(jump * lift * if body.wet { 1.5 } else { 1. });
            } else if body.wet {
                self.velocity.y += 3. * SPEED;
            }
        }
    }
}

#[test]
fn ghoul_consumes_a_head_strike_and_keeps_its_turn_across_a_platform() {
    let room = crate::creature::tests::arena();
    let mut body = Body {
        room: &room,
        feet: vec2(3.5, 1.),
        size: vec2(1., 2.),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        mode: Mode::Pursue,
        facing: 1.,
        ground: Some(vec2(0., 8.)),
        decision: 1,
        turn: 10,
        wall: Some(WallSide::Right),
        jump_blocked: true,
        ..default()
    };
    assert!(brain.jump_clear(&body));
    let nearby = vec2(100., -81.) / TILE;
    brain.move_hunter(&body, 18., nearby);
    assert_eq!(brain.velocity.y, 0.);
    assert_eq!(brain.facing, -1.);
    assert!(brain.wall.is_none() && !brain.through);
    let reset = brain.turn;
    brain.jump_blocked = false;
    // A late contact against the old wall must not start another
    // detour when the target is still within one charge stride.
    brain.wall = Some(WallSide::Right);
    body.feet.y = 3.;
    brain.move_hunter(&body, 18., nearby);
    assert!(brain.through);
    assert_eq!((brain.facing, brain.turn), (-1., reset));
    brain.move_hunter(&body, 18., vec2(0., -80. / TILE));
    assert!(!brain.through);
}

#[test]
fn ghoul_jump_preserves_stride_and_a_low_ceiling_forces_a_turn() {
    let mut room = crate::creature::tests::arena();
    room.tiles[3 * 8 + 2].solid = true;
    let body = Body {
        room: &room,
        feet: vec2(3.5, 1.),
        size: vec2(1., 2.),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        mode: Mode::Pursue,
        decision: 3,
        facing: 1.,
        ground: Some(vec2(0., 8.)),
        velocity: Vec2::X * (2. * SPEED),
        ..default()
    };
    let high = Vec2::Y * 2.;
    brain.move_hunter(&body, 18., high);
    assert_eq!(brain.velocity, vec2(2., 18.) * SPEED);
    let delay = brain.combat.jump_delay;
    assert!((30..80).contains(&delay));
    brain.velocity.y = 0.;
    brain.advance_look();
    assert_eq!(brain.combat.jump_delay, delay - 1);
    brain.move_hunter(&body, 18., high);
    assert_eq!(brain.velocity.y, 0.);

    brain.combat.jump_delay = 0;
    brain.turn = 10;
    brain.facing = -1.;
    brain.wall = Some(WallSide::Left);
    brain.move_hunter(&body, 18., high);
    assert_eq!(brain.velocity.y, 0.);
    assert_eq!(brain.facing, 1.);
}
