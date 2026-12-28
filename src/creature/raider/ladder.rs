//! The reference clock chooses where to climb. The fixed clock moves the
//! body, including ants that can use a solid wall in place of a ladder.
use super::*;
use crate::terrain::Ladder;

#[derive(Clone, Copy, PartialEq)]
enum AntRoute {
    Up,
    Down,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Grip {
    // UnitRaider.t_laz counts down while walking and up while attached.
    frames: i16,
    up: bool,
    walls: bool,
    // An ant may be approaching a wall before it can actually attach.
    ant: Option<AntRoute>,
    // UnitAnt keeps aiNapr while storona follows the ladder face.
    ant_heading: Option<i8>,
    x: f32,
}

impl Grip {
    pub(super) fn release(&mut self) {
        self.frames = self.frames.min(0);
        self.ant_heading = None;
    }
}

impl Combat {
    pub(in crate::creature) fn climbing(&self) -> bool {
        self.grip.frames > 0
    }

    #[cfg(any(feature = "client", test))]
    pub(in crate::creature) fn climbing_up(&self) -> bool {
        self.grip.up
    }
}

impl Stats {
    pub(in crate::creature) fn climb_speed(&self) -> f32 {
        // UnitAnt uses walking speed and the walking clip on a vertical wall.
        if self.rig == Rig::Ant {
            self.walk
        } else {
            self.climb
        }
    }

    pub(in crate::creature) fn grips_walls(&self) -> bool {
        matches!(self.rig, Rig::Ant | Rig::Hellhound)
    }
}

impl Brain {
    pub(super) fn seek_ladder(&mut self, body: &Body, speed: f32) -> bool {
        self.climb_to(body, speed, false)
    }

    pub(in crate::creature) fn seek_wall(&mut self, body: &Body, speed: f32) -> bool {
        self.climb_to(body, speed, true)
    }

    fn climb_to(&mut self, body: &Body, speed: f32, walls: bool) -> bool {
        let dy = self.target.y - (body.feet.y + body.size.y);
        let grip = &mut self.combat.grip;
        if grip.frames <= 0 {
            if grip.frames >= -30 {
                grip.frames -= 1;
                return false;
            }
            if dy.abs() <= 1. {
                return false;
            }
            grip.up = dy > 0.;
        } else if grip.up && self.target.y <= body.feet.y || !grip.up && dy >= -1. {
            grip.release();
            return false;
        }
        let down = !grip.up && grip.frames <= 0;
        let Some(anchor) = self.climb_anchor(body, down, walls) else {
            self.combat.grip.release();
            return false;
        };
        let dir = if self.combat.grip.up { 1. } else { -1. };
        self.attach(anchor, walls);
        self.through = true;
        self.mode = Mode::Idle;
        self.combat.windup = 0;
        let max = speed * SPEED;
        self.velocity = Vec2::Y * (self.velocity.y * dir + max / 3.).min(max) * dir;
        true
    }

    fn attach(&mut self, anchor: Ladder, walls: bool) {
        let grip = &mut self.combat.grip;
        grip.frames = grip.frames.max(0).saturating_add(1);
        grip.x = anchor.x;
        grip.walls = walls;
        self.facing = f32::from(anchor.facing);
        self.ground = None;
        self.slope = 0;
        self.wall = None;
    }

    pub(in crate::creature) fn detach(&mut self) {
        if let Some(heading) = self.combat.grip.ant_heading {
            self.facing = f32::from(heading);
        }
        self.combat.grip.release();
    }

    // Only entry from above calls checkStairs(2). Once attached, every
    // climber checks the occupied row. Ants and hellhounds also grip walls.
    fn climb_anchor(&self, body: &Body, down: bool, walls: bool) -> Option<Ladder> {
        let following = self.following().is_some();
        let anchor = body
            .room
            .ladder_for(body.feet, !down, following, self.facing as i8, body.size.x)
            .or_else(|| {
                if !walls {
                    return None;
                }
                let x = body.feet.x.floor() as i32;
                let y = (body.feet.y + if down { -2. / TILE } else { 1. / TILE })
                    .floor()
                    .max(0.) as i32;
                if body.room.tile(x, y).solid {
                    return None;
                }
                let facing = [self.facing, -self.facing]
                    .into_iter()
                    .take(if following { 2 } else { 1 })
                    .find(|&dir| {
                        let wall = x + dir as i32;
                        (0..body.room.columns).contains(&wall) && body.room.tile(wall, y).solid
                    })?;
                Some(Ladder {
                    x: x as f32 + 0.5 + facing * (1. - body.size.x) * 0.5,
                    facing: facing as i8,
                })
            })?;
        ((!following || (anchor.x - body.feet.x).abs() <= 0.5)
            && body.room.clear_for(vec2(anchor.x, body.feet.y), body.size))
        .then_some(anchor)
    }

    fn ant_climb(&mut self, body: &Body) -> bool {
        let Some(route) = self.combat.grip.ant else {
            self.detach();
            return false;
        };
        let up = route == AntRoute::Up;
        let Some(anchor) = self.climb_anchor(body, !up && !self.combat.climbing(), true) else {
            self.detach();
            return false;
        };
        self.combat
            .grip
            .ant_heading
            .get_or_insert(self.facing as i8);
        self.attach(anchor, true);
        self.combat.grip.up = up;
        self.velocity.x = 0.;
        if !self.mode.moving() {
            self.velocity.y = 0.;
        } else {
            let dir = if up { 1. } else { -1. };
            let max = self.walk * SPEED;
            if self.velocity.y * dir < max {
                self.velocity.y += dir * max * 0.5;
            }
        }
        true
    }

    pub(in crate::creature) fn ant_step(
        &mut self,
        species: &Species,
        body: &Body,
        replan: bool,
        scan: bool,
    ) -> bool {
        if body.lifted || self.thrown > 0 || body.wet {
            self.detach();
            self.combat.grip.ant = None;
            if body.lifted || self.thrown > 0 {
                return false;
            }
            // UnitAnt forces the swimming patrol even during pursuit.
            // It can still see its target while it paddles to the surface.
            self.mode = Mode::Patrol;
            return self.ground_step(species, body, scan);
        }
        let delta = self.ground_sighting(body, scan);
        if self.mode != Mode::Pursue {
            self.through = false;
            if !self.mode.moving() {
                if replan {
                    self.decision = fastrand::u8(10..30);
                }
                if self.combat.climbing() {
                    self.ant_climb(body);
                }
                return false;
            }
            if replan && fastrand::f32() < 0.2 {
                self.combat.grip.ant = match fastrand::i8(-1..=1) {
                    -1 => Some(AntRoute::Up),
                    1 => Some(AntRoute::Down),
                    _ => None,
                };
            }
            if self.ground.is_some()
                && (self.wall_ahead() || self.at_edge(body.feet.x) && fastrand::bool())
            {
                if fastrand::bool() {
                    self.combat.grip.ant = Some(AntRoute::Up);
                } else {
                    self.facing = -self.facing;
                }
                self.wall = None;
            }
            if !self.ant_climb(body) {
                self.combat.grip.ant = None;
            }
            return false;
        }

        // celDY is relative to the ant's head, positive down in Flash.
        self.vertical_route(body, delta, scan);
        if replan || scan {
            self.combat.grip.ant = if delta.x.abs() >= 200. / TILE {
                None
            } else if delta.y > 0. {
                Some(AntRoute::Up)
            } else if delta.y < -40. / TILE {
                Some(AntRoute::Down)
            } else {
                None
            };
            if scan && delta.x.abs() > REACH && fastrand::f32() < 0.7 {
                if let Some(heading) = &mut self.combat.grip.ant_heading {
                    *heading = delta.x.signum() as i8;
                } else {
                    self.facing = delta.x.signum();
                }
            }
        }
        let attack = self.tracking && delta.x.abs() < 100. / TILE && delta.y.abs() < 120. / TILE;
        if !self.ant_climb(body) {
            if self.jump_at_wall(delta.x) {
                self.leap(&species.stats, body, 1.);
            }
            if attack {
                self.leap(&species.stats, body, 0.5);
            }
        }
        attack
    }

    /// A cached route supplies vertical intent in place of the combat AI.
    /// Still require an actual reachable ladder and use the same motor.
    pub(in crate::creature) fn climb_route(
        &mut self,
        body: &Body,
        stats: &Stats,
        direction: i32,
        dt: f32,
    ) -> bool {
        let speed = stats.climb_speed() * SPEED;
        let walls = stats.grips_walls();
        if direction != 0
            && speed > 0.
            && let Some(anchor) =
                self.climb_anchor(body, direction < 0 && !self.combat.climbing(), walls)
        {
            self.attach(anchor, walls);
            self.combat.grip.up = direction > 0;
            self.through = true;
            self.velocity.y = self
                .velocity
                .y
                .move_towards(direction as f32 * speed, speed * dt * REFERENCE_HZ / 3.);
            return true;
        }
        if self.combat.climbing() {
            self.detach();
        }
        false
    }

    pub(in crate::creature) fn traverse_ladder(
        &mut self,
        body: &Body,
        dt: f32,
    ) -> Option<(Vec2, Contacts)> {
        let grip = self.combat.grip;
        if grip.frames <= 0 {
            return None;
        }
        if body.lifted || self.thrown > 0 || self.stun > 0 {
            self.detach();
            return None;
        }
        let mut start = *body;
        start.feet.x = grip.x;
        // A door may close between two control ticks. Never snap back
        // inside it, and suppress sideways integration while attached.
        if !body.room.clear_for(start.feet, body.size) {
            self.detach();
            return None;
        }
        self.velocity.x = 0.;
        let moving = self.velocity.y != 0.;
        let (mut center, contacts) = self.travel(&start, dt, 0.);
        if self.ground.is_some() || (self.velocity.y == 0. && (moving || grip.ant.is_none())) {
            self.detach();
            if grip.ant.is_some() {
                self.combat.grip.ant = if self.mode != Mode::Patrol {
                    None
                } else if grip.up {
                    Some(AntRoute::Down)
                } else if fastrand::bool() {
                    Some(AntRoute::Up)
                } else {
                    None
                };
            }
        }
        // A shelf halfway up a continuous ladder is not its exit. Let the
        // next checkStairs keep the grip instead of restarting t_laz here.
        let cap = (start.feet.y + 1. / TILE).floor() + 1.;
        let feet = vec2(grip.x, cap);
        if grip.up
            && center.y - body.size.y * 0.5 + 1. / TILE >= cap
            && body.room.tile(grip.x.floor() as i32, cap as i32 - 1).shelf
            && body.room.clear_for(feet, body.size)
            && self
                .climb_anchor(&Body { feet, ..start }, false, grip.walls)
                .is_none()
        {
            let contact = body.room.vertical_for(feet, body.size, -1. / TILE, false);
            if contact.support.is_some() {
                center.y = contact.y + body.size.y * 0.5;
                self.velocity = Vec2::ZERO;
                self.through = false;
                self.ground = Some(contact.span);
                self.ground_mat = contact.mat;
                self.detach();
            }
        }
        Some((center, contacts))
    }
}

#[test]
fn ant_grips_the_wall_immediately_and_can_rest_or_descend() {
    let mut room = crate::creature::tests::arena();
    room.tiles[8 + 4].solid = true;
    room.tiles[16 + 4].solid = true;
    room.tiles[16 + 3].ladder = -1;
    let mut body = Body {
        room: &room,
        feet: vec2(3.45, 1.),
        size: vec2(1., 19. / TILE),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        mode: Mode::Pursue,
        facing: 1.,
        walk: 4.,
        ..default()
    };
    brain.combat.grip.ant = Some(AntRoute::Up);
    assert!(brain.ant_climb(&body));
    assert_eq!(brain.velocity, Vec2::Y * (2. * SPEED));
    let dt = 1. / crate::SIMULATION_HZ as f32;
    let (center, _) = brain.traverse_ladder(&body, dt).unwrap();
    assert_eq!(center.x, 3.5);
    body.feet = vec2(3.5, 1.5);
    brain.mode = Mode::Idle;
    assert!(brain.ant_climb(&body));
    brain.traverse_ladder(&body, dt).unwrap();
    assert!(brain.combat.climbing() && brain.combat.climbing_up());
    assert_eq!(brain.velocity, Vec2::ZERO);

    // A ladder in the lower row takes precedence over the adjacent wall.
    brain.combat.grip.release();
    brain.mode = Mode::Pursue;
    body.feet.y = 3.;
    brain.combat.grip.ant = Some(AntRoute::Down);
    assert!(brain.ant_climb(&body));
    assert_eq!(brain.facing, -1.);
    assert!(!brain.combat.climbing_up());
    assert!(brain.velocity.y < 0.);
}

#[test]
fn ant_crosses_an_intermediate_shelf_then_resumes_its_approach_heading() {
    let mut room = crate::creature::tests::arena();
    for row in [1, 2] {
        let tile = &mut room.tiles[row * 8 + 3];
        tile.ladder = -1;
        tile.shelf = true;
    }
    let mut body = Body {
        room: &room,
        feet: vec2(3.5, 1.97),
        size: vec2(1., 19. / TILE),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        mode: Mode::Pursue,
        facing: 1.,
        walk: 4.,
        ..default()
    };
    brain.combat.grip.ant = Some(AntRoute::Up);
    let dt = 1. / crate::SIMULATION_HZ as f32;
    assert!(brain.ant_climb(&body));
    brain.traverse_ladder(&body, dt).unwrap();
    assert!(brain.combat.climbing());
    assert_eq!(brain.facing, -1.);
    body.feet.y = 2.97;
    assert!(brain.ant_climb(&body));
    let (finish, _) = brain.traverse_ladder(&body, dt).unwrap();
    assert_eq!(Brain::feet_at(finish, body.size).y, 3.);
    assert!(!brain.combat.climbing());
    assert_eq!(brain.facing, 1.);
}

#[test]
fn patrol_climbs_with_its_own_width_and_releases_at_the_lip() {
    let mut room = crate::creature::tests::arena();
    room.tiles[8 + 3].ladder = -1;
    room.tiles[16 + 3].ladder = -1;
    room.tiles[16 + 3].shelf = true;
    let mut body = Body {
        room: &room,
        feet: vec2(3.5, 1.),
        size: vec2(1.5, 1.75),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        target: vec2(3., 4.5),
        facing: 1.,
        ..default()
    };
    for _ in 0..31 {
        assert!(!brain.seek_ladder(&body, 4.4));
    }
    assert!(brain.seek_ladder(&body, 4.4));
    assert_eq!(brain.facing, -1.);
    assert!(brain.combat.climbing());
    brain.combat.look = Some(Look {
        facing: 1.,
        remaining: 30,
    });
    assert_eq!(brain.look_direction(), -1.);
    let dt = 1. / crate::SIMULATION_HZ as f32;
    let (center, _) = brain.traverse_ladder(&body, dt).unwrap();
    assert_eq!(center.x, 3.75);
    body.feet = vec2(center.x, 2.97);
    let (finish, _) = brain.traverse_ladder(&body, dt).unwrap();
    assert_eq!(Brain::feet_at(finish, body.size).y, 3.);
    assert!(brain.ground.is_some());
    assert!(!brain.combat.climbing());
}
