//! Perception runs at the actor cadence. Continuous terrain collision remains
//! in Brain::travel, including while a machine is airborne or being carried.
use super::*;
mod guard;
mod spider;
pub(super) use crate::play::creature_blast as explode;
pub(super) use guard::Guard;
pub(super) use spider::spider_mount;

// UnitDron and UnitVortex consume turnY after steering. Collision has
// already stopped the hull, so only fresh thrust can turn the rotor.
pub(super) fn vertical_turn(rig: Rig, contact: &mut Option<VerticalSide>, dy: &mut f32) {
    match (rig, contact.take()) {
        (Rig::Dron | Rig::Dront, Some(VerticalSide::Floor)) => *dy = 6. * SPEED,
        // A scan may have chosen a clear course since the impact. Only
        // reflect thrust that would push the rotor back into that surface.
        (Rig::Vortex, Some(side)) if VerticalSide::from_motion(*dy) == side => *dy *= -0.5,
        _ => {}
    }
}

impl Brain {
    /// UnitAIRobot tries nearby landings first when searching. Escaping water
    /// without a known target starts directly with room-wide candidates.
    pub(super) fn blink(&mut self, body: &Body, player: &Player) -> Option<Vec2> {
        // UnitAlicorn.actPort uses the same landing sequence, on its own spell timer.
        let warp = matches!(self.mobility, Mobility::Warp);
        if warp {
            self.mobility = Mobility::default();
        } else if let Mobility::Blink { cooldown, left } = &mut self.mobility {
            if self.guard.resting() {
                *left = 5;
            }
            *cooldown = cooldown.saturating_sub(1);
            let searching = self.guard.searching() && !self.tracking && *left > 0;
            if *cooldown > 0 || body.lifted || self.stun > 0 || !(body.wet || searching) {
                return None;
            }
        } else {
            return None;
        }
        let escape = !warp && body.wet && !self.tracking;
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        self.relocate(body.room, player, center, body.size, escape)
    }

    /// UnitAlicorn.actPort(true) and a robot escaping water both skip
    /// the near-player probes and spend all twenty attempts room-wide.
    pub(super) fn relocate(
        &mut self,
        room: &Room,
        player: &Player,
        source: Vec2,
        size: Vec2,
        escape: bool,
    ) -> Option<Vec2> {
        let limit = vec2(room.columns as f32, room.rows as f32);
        let minimum = vec2(size.x, 1.);
        let maximum = limit - vec2(size.x, size.y + 1.);
        if !minimum.cmple(maximum).all() {
            return None;
        }
        for attempt in 1..=20 {
            let point = if !escape && attempt < 10 {
                let near = attempt < 5;
                let behind = if near { 0.7 } else { 0.5 };
                let side =
                    f32::from(player.facing) * if fastrand::f32() < behind { -1. } else { 1. };
                let x = side * (200. + fastrand::f32() * if near { 300. } else { 800. });
                let y = if near {
                    0.
                } else {
                    fastrand::f32() * 160. - 80.
                };
                player.feet + vec2(x, y) / TILE
            } else {
                vec2(fastrand::f32(), fastrand::f32()) * limit
            };
            let feet = vec2(point.x.round(), point.y.floor() + 1. / TILE).clamp(minimum, maximum);
            if !room.clear_for(feet, size) {
                continue;
            }
            let center = feet + Vec2::Y * size.y * 0.5;
            self.move_with_weapon(source, center);
            self.velocity = Vec2::ZERO;
            self.decision = 0;
            self.mode = Mode::Idle;
            let target = player.feet + Vec2::Y * player.height(room) * 0.5;
            let facing = self.facing;
            self.tracking = room.line_open(center, target);
            if self.tracking {
                self.target = target;
                self.memory = 0;
                self.facing = if target.x > center.x { 1. } else { -1. };
            }
            if facing != self.facing
                && let Some(grip) = &mut self.combat.floating_grip
            {
                grip.x = center.x - (grip.x - center.x);
            }
            if let Mobility::Blink { cooldown, left } = &mut self.mobility {
                if self.tracking {
                    self.decision = self.guard.recognize();
                    *cooldown = fastrand::u8(150..240);
                } else {
                    *cooldown = fastrand::u8(30..120);
                }
                *left = left.saturating_sub(1);
            }
            return Some(center);
        }
        None
    }

    pub(super) fn automate(
        &mut self,
        species: &Species,
        body: &Body,
        view: &mut Perception,
    ) -> bool {
        let stats = &species.stats;
        let rig = stats.rig;
        self.swimming = u8::from(body.wet);
        if matches!(rig, Rig::Spritebot | Rig::Vortex) {
            return self.fly_machine(stats, body, view);
        }
        if rig.robot_guard() && self.stun == 0 {
            return self.guard_step(stats, body, view);
        }
        if rig == Rig::Roller {
            // UnitRoller.animate keeps the last angular velocity in flight.
            if self.ground.is_some() {
                self.roll_rate = -(self.velocity.x / SPEED * 1.5).to_radians();
            }
            self.rotation += self.roll_rate;
        }
        // UnitRoller keeps rolling through a short circuit. Its
        // attack is gated by shok, independently of stun.
        if body.lifted || (rig != Rig::Roller && self.stun > 0) {
            if rig.robot_guard() {
                self.guard.stun();
                // UnitAIRobot sets aiTCh to 3, then ticks it in control().
                // Its first frame back will therefore scan at 1.
                self.decision = 2;
            } else {
                self.shock = 15;
                self.decision = 0;
            }
            self.pause_control();
            if rig == Rig::Msp {
                if body.lifted {
                    self.anchor = None;
                }
                self.awake = body.lifted;
                self.emission = 0;
            }
            if self.flight.is_some() && !body.lifted {
                self.velocity *= 0.8;
            }
            return false;
        }
        if rig == Rig::Msp {
            self.spider_step(stats, body, view);
            return false;
        }
        if rig == Rig::Roller {
            return self.roll(species, body, view);
        }
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        if self.decision == 0 {
            self.decision = 10;
            let sight = self.locate(stats, body, view);
            if let Some(point) = sight.center {
                self.target = point;
                self.memory = MEMORY;
            } else {
                self.search(sight.contact, false, view.player, center);
            }
        }
        self.decision = self.decision.saturating_sub(1);
        let delta = self.target - center;
        let distance = delta.length() * TILE;
        if self.memory > 0 && delta.x.abs() > 0.1 {
            self.facing = delta.x.signum();
        }
        let chasing = self.memory > 0 && distance > 500.;
        self.mode = if chasing {
            Mode::Pursue
        } else if self.memory == 0 && !self.quiet {
            Mode::Patrol
        } else {
            Mode::Idle
        };
        self.through = chasing && delta.y < -REACH;
        let obstacle = self.wall_ahead() || self.at_edge(body.feet.x);
        if obstacle {
            if chasing && stats.jump > 0. {
                self.jump(stats, 1., body.wet);
            } else {
                self.facing = -self.facing;
            }
            self.wall = None;
        }
        false
    }

    fn fly_machine(&mut self, stats: &Stats, body: &Body, view: &mut Perception) -> bool {
        let sprite = stats.rig == Rig::Spritebot;
        // Unit.forces uses the previous course's speed. Stun suspends
        // control without erasing the route, target or alert state.
        if !body.lifted {
            let cap = if self.mode == Mode::Idle {
                stats.walk
            } else {
                stats.run
            };
            if sprite || self.velocity.length_squared() > (cap * SPEED).powi(2) {
                self.velocity *= 0.95;
            }
            if !sprite && body.wet {
                self.velocity *= 0.9;
            }
        }
        if self.stun > 0 || body.lifted {
            return false;
        }

        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        if sprite {
            self.spritebot_course(body.feet);
        } else {
            self.rotor_course(body.feet, center);
        }
        // Both machines sample after selecting a course, on aiTCh % 10 == 1.
        if self.decision % 10 == 1 {
            let mut observer = body.observer(stats, self.facing, self.level, self.notice_delay);
            if sprite && self.awake {
                observer.vision = 1.;
            }
            let (contact, detected) = self.scan_target(stats, body, observer, view);
            if contact == Detection::Heard {
                self.target = heard_position(view.player);
            }
            if detected {
                self.facing = if self.target.x > center.x { 1. } else { -1. };
            }
            if sprite {
                // UnitSpriteBot.zlo persists until setNull(true), including
                // after a loud sound that supplies no unit to shoot at.
                self.awake |= detected;
                if self.tracking {
                    // Unit.setCel measures from the top of the hull. Keep
                    // this reading as the craft drifts between scans.
                    self.flight.as_mut().unwrap().direction =
                        self.target - (body.feet + Vec2::Y * body.size.y);
                }
            } else {
                self.rotor_thrust(center, stats.acceleration, detected);
            }
        }
        self.flight_turn();
        vertical_turn(stats.rig, &mut self.vertical_wall, &mut self.velocity.y);
        if sprite {
            return false; // Weapon only, no attKorp.
        }
        let tilt = -(self.velocity.x / SPEED * 2.5).to_radians();
        self.rotation += (tilt - self.rotation) * 0.25;
        self.mode == Mode::Pursue && self.tracking && self.shock == 0
    }

    fn rotor_thrust(&mut self, center: Vec2, acceleration: f32, detected: bool) {
        if detected {
            self.memory = MEMORY + 10;
            self.mode = Mode::Pursue;
        } else {
            self.memory = self.memory.saturating_sub(1);
        }
        let thrust = if self.mode == Mode::Idle { 0.5 } else { 1. };
        self.velocity += flight::steer(self.target - center, acceleration * SPEED * thrust);
    }

    // UnitVortex and UnitDron sample aiSpok only on a new route.
    // A rebound may reset aiTCh while a target is still remembered.
    pub(super) fn renew_flight_course(&mut self) -> bool {
        if self.decision > 0 {
            self.decision -= 1;
            return false;
        }
        self.decision = fastrand::u8(100..200);
        self.mode = match self.memory {
            0 => Mode::Idle,
            MEMORY.. => Mode::Pursue,
            _ => Mode::Patrol,
        };
        true
    }

    fn rotor_course(&mut self, feet: Vec2, center: Vec2) {
        if !self.renew_flight_course() || self.mode != Mode::Idle {
            return;
        }
        self.target = center;
        if fastrand::bool() {
            let sign = if fastrand::bool() { -1. } else { 1. };
            self.target = feet
                + vec2(
                    sign * (400. + fastrand::f32() * 300.),
                    fastrand::f32() * 200. - 100.,
                ) / TILE;
        }
    }

    fn spritebot_course(&mut self, feet: Vec2) {
        if self.decision > 0 {
            self.decision -= 1;
            return;
        }
        let speed = if self.tracking {
            self.decision = fastrand::u8(20..70);
            self.walk * 1.5 * (0.7 + fastrand::f32() * 0.6)
        } else {
            self.target = feet + self.velocity * (10. / REFERENCE_HZ);
            self.decision = fastrand::u8(30..180);
            self.walk * (0.5 + fastrand::f32())
        };
        let delta = self.flight.as_ref().unwrap().direction;
        let direction = if self.tracking && delta.length_squared() > (500. / TILE).powi(2) {
            delta.normalize_or_zero()
        } else {
            Vec2::from_angle(fastrand::f32() * std::f32::consts::TAU)
        };
        self.velocity = direction * speed * SPEED;
        let heading = if self.tracking { delta.x } else { direction.x };
        self.facing = if heading > 0. { 1. } else { -1. };
    }

    pub(super) fn roller_landing(&mut self, falling: f32) {
        if self.ground.is_some() && falling > 3. && self.velocity.y == 0. {
            self.velocity.y = 0.5 * falling * SPEED;
            self.roll_rate = -(self.velocity.x / SPEED * 1.5).to_radians();
        }
    }

    fn roll(&mut self, species: &Species, body: &Body, view: &mut Perception) -> bool {
        let stats = &species.stats;
        // UnitRoller remembers the target but finishes its idle interval.
        self.renew_ground_course(stats);
        let scan = self.decision % 10 == 1;
        if scan {
            let observer = body.observer(stats, self.facing, self.level, self.notice_delay);
            self.scan_ground(species, body, observer, view);
        }
        let delta = self.ground_sighting(body, scan);
        if self.mode != Mode::Pursue {
            self.awake = false;
            self.through = false;
            self.wall = None;
            return false;
        }
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        let player_center = view.player.feet + Vec2::Y * view.player.height(body.room) * 0.75;
        let distance = center.distance_squared(player_center);
        self.awake =
            distance < (200. / TILE).powi(2) || self.awake && distance <= (600. / TILE).powi(2);
        self.crawler_step(stats, body, delta)
    }

    fn crawler_step(&mut self, stats: &Stats, body: &Body, delta: Vec2) -> bool {
        let decision = (self.decision % 15 == 1).then(|| fastrand::f32() < 0.9);
        self.crawler_route(body, delta, stats.rig, stats.jump, decision)
    }

    // A spider steers towards its current target, a roller towards its
    // last sighting. Both keep a chosen drop until a new order or the rim.
    fn crawler_route(
        &mut self,
        body: &Body,
        delta: Vec2,
        rig: Rig,
        jump: f32,
        decision: Option<bool>,
    ) -> bool {
        let roller = rig == Rig::Roller;
        let mut lift = 0.;
        if let Some(commit) = decision {
            if !commit {
                self.through = false;
            } else if delta.y < -REACH {
                self.through = true;
            } else if delta.y > 1. {
                lift = match rig {
                    Rig::Roller if fastrand::bool() => 0.5 + fastrand::f32() * 0.5,
                    Rig::Msp if fastrand::f32() < 0.2 => 1.,
                    _ => 0.,
                };
            }
            let turn_distance = if roller { 100. / TILE } else { 1. };
            if delta.x.abs() > turn_distance {
                self.facing = delta.x.signum();
            }
        }
        if body.feet.y < REACH {
            self.through = false;
        }
        if self.at_edge(body.feet.x) && delta.y >= -1. && fastrand::bool() {
            lift = 0.5;
        }
        if let Some(wall) = self.wall.take().filter(|side| side.blocks(self.facing)) {
            let hop = self.roll_wall_hop();
            self.turn_at_wall(wall, hop, true);
            if hop {
                lift = 1.;
            }
        }
        let attack = roller && self.in_lunge_range(delta);
        if attack {
            lift = 0.3;
        }
        // Neither hop injects a horizontal impulse.
        if self.ground.is_some() && lift > 0. {
            self.velocity.y = if roller {
                lift * jump * SPEED
            } else {
                jump * SPEED * lift
            };
        }
        attack && self.shock == 0
    }
}

#[test]
fn flight_turn_consumes_only_real_vertical_impacts_once_after_steering() {
    let mut room = super::tests::arena();
    room.tiles[3 * 8 + 3].solid = true;
    let mut body = Body {
        room: &room,
        feet: vec2(3.5, 1.01),
        size: Vec2::splat(0.5),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        flight: Some(flight::Flight::new(1., false)),
        velocity: Vec2::NEG_Y * (12. * SPEED),
        ..default()
    };
    let dt = 1. / crate::SIMULATION_HZ as f32;
    let (center, _) = brain.travel(&body, dt, 0.);
    body.feet = Brain::feet_at(center, body.size);
    brain.travel(&body, dt, 0.);
    assert_eq!(brain.velocity.y, 0.);
    vertical_turn(Rig::Dron, &mut brain.vertical_wall, &mut brain.velocity.y);
    assert_eq!(brain.velocity.y, 6. * SPEED);
    brain.velocity.y = 0.;
    brain.travel(&body, dt, 0.);
    vertical_turn(Rig::Dron, &mut brain.vertical_wall, &mut brain.velocity.y);
    assert_eq!(brain.velocity.y, 0.);

    body.feet.y = 2.49;
    brain.velocity.y = 12. * SPEED;
    brain.travel(&body, dt, 0.);
    let mut rotor = brain.clone();
    let mut escaping = brain.clone();
    vertical_turn(Rig::Dront, &mut brain.vertical_wall, &mut brain.velocity.y);
    assert_eq!(brain.velocity.y, 0.);
    rotor.velocity.y += SPEED;
    vertical_turn(Rig::Vortex, &mut rotor.vertical_wall, &mut rotor.velocity.y);
    assert_eq!(rotor.velocity.y, -0.5 * SPEED);
    escaping.velocity.y = -SPEED;
    vertical_turn(
        Rig::Vortex,
        &mut escaping.vertical_wall,
        &mut escaping.velocity.y,
    );
    assert_eq!(escaping.velocity.y, -SPEED);
    assert!(escaping.vertical_wall.is_none());
}

#[test]
fn spritebot_drifts_until_its_course_expires_even_at_a_wall() {
    let mut flight = flight::Flight::new(1., false);
    flight.direction = Vec2::X * (600. / TILE);
    let mut brain = Brain {
        walk: 8.,
        facing: 1.,
        flight: Some(flight),
        wall: Some(WallSide::Right),
        awake: true,
        tracking: true,
        decision: 1,
        ..default()
    };
    brain.spritebot_course(Vec2::ZERO);
    brain.flight_turn();
    assert_eq!((brain.facing, brain.velocity), (-1., Vec2::ZERO));
    brain.spritebot_course(Vec2::ZERO);
    brain.flight_turn();
    assert!((20..70).contains(&brain.decision));
    assert!(brain.velocity.x > 0. && brain.velocity.y == 0.);
    assert_eq!(brain.facing, 1.);
}

#[test]
#[ignore = "requires compiled creature data"]
fn spritebot_keeps_alert_vision_after_losing_sight() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let sprite = &data.entries["spritebot"];
    let mut room = super::tests::arena();
    room.sight.range = 0.08;
    let mut brain = Brain {
        flight: Some(flight::Flight::new(1., false)),
        facing: 1.,
        ..default()
    };
    let mut senses = Senses::alerted();
    let mut scan = |brain: &mut Brain, room: &Room, x| {
        let body = Body {
            room,
            feet: Vec2::ONE,
            size: Vec2::ONE,
            wet: false,
            lifted: false,
        };
        brain.decision = 2;
        brain.automate(
            sprite,
            &body,
            &mut Perception {
                player: &Player::new(vec2(x, 1.)),
                bonuses: &default(),
                senses: &mut senses,
                journey: &mut default(),
            },
        );
        brain.tracking
    };
    // In this room the far end is outside the passive sensor's range.
    assert!(!scan(&mut brain, &room, 6.));
    assert!(scan(&mut brain, &room, 2.));
    assert!(brain.awake);
    room.tiles[2 * 8 + 3].solid = true;
    room.tiles[8 + 3].solid = true;
    assert!(!scan(&mut brain, &room, 6.));
    assert!(brain.awake);
    room.tiles[2 * 8 + 3].solid = false;
    room.tiles[8 + 3].solid = false;
    assert!(scan(&mut brain, &room, 6.));
}

#[test]
fn rotor_keeps_course_until_replanning_after_losing_sight() {
    let mut brain = Brain {
        decision: 2,
        target: Vec2::X * (400. / TILE),
        mode: Mode::Pursue,
        memory: 1,
        ..default()
    };
    brain.rotor_course(Vec2::ZERO, Vec2::Y);
    brain.rotor_thrust(Vec2::ZERO, 1., false);
    assert_eq!(brain.memory, 0);
    assert!(brain.velocity.abs_diff_eq(Vec2::X * SPEED, f32::EPSILON));
    assert_eq!(brain.decision, 1);
    brain.rotor_course(Vec2::ZERO, Vec2::Y);
    assert!(brain.mode == Mode::Pursue);
    brain.rotor_course(Vec2::ZERO, Vec2::Y);
    assert!(brain.mode == Mode::Idle);
}

#[test]
#[ignore = "requires compiled creature data"]
fn roller_remembers_the_scan_until_it_can_start_rolling() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let room = super::tests::arena();
    let body = Body {
        room: &room,
        feet: Vec2::ONE,
        size: Vec2::splat(30. / TILE),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        facing: 1.,
        decision: 2,
        ..default()
    };
    let mut senses = Senses::alerted();
    let mut step = |brain: &mut Brain| {
        brain.automate(
            &data.entries["roller"],
            &body,
            &mut Perception {
                player: &Player::new(vec2(1.5, 1.)),
                bonuses: &default(),
                senses: &mut senses,
                journey: &mut default(),
            },
        )
    };
    assert!(!step(&mut brain));
    assert!(brain.tracking && brain.mode == Mode::Idle);
    assert!(!step(&mut brain));
    assert!(step(&mut brain));
    assert!(brain.awake && brain.mode == Mode::Pursue);
    assert!((40..90).contains(&brain.decision));
}

#[test]
fn roller_rebounds_at_the_room_edge_but_settles_after_a_short_drop() {
    let room = super::tests::arena();
    let body = Body {
        room: &room,
        feet: vec2(7.5, 1.125),
        size: Vec2::splat(30. / TILE),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain::default();
    let incoming = vec2(8., -10.) * SPEED;
    brain.velocity = incoming;
    let (center, _) = brain.travel_over(&body, REFERENCE_HZ.recip(), 0., 0., 0.8);
    brain.roller_landing(-incoming.y / SPEED);
    assert_eq!(brain.velocity, vec2(-0.8 * incoming.x, -0.5 * incoming.y));
    let next = Body {
        feet: Brain::feet_at(center, body.size),
        ..body
    };
    brain.travel_over(&next, 1. / crate::SIMULATION_HZ as f32, 0., 0., 0.8);
    assert_eq!(brain.wall, Some(WallSide::Right));
    brain.velocity = Vec2::ZERO;
    brain.ground = Some(vec2(7., 8.));
    brain.roller_landing(3.);
    assert_eq!(brain.velocity, Vec2::ZERO);
}

#[test]
fn a_nearby_target_turns_a_spider_but_only_triggers_a_rollers_short_hop() {
    let body = Body {
        room: &super::tests::arena(),
        feet: vec2(4., 1.),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    let mut roller = Brain {
        tracking: true,
        facing: 1.,
        ground: Some(vec2(0., 8.)),
        ..default()
    };
    let mut spider = roller.clone();
    let behind = vec2(-1.5, 0.);
    assert!(roller.crawler_route(&body, behind, Rig::Roller, 19., Some(true)));
    assert!(!spider.crawler_route(&body, behind, Rig::Msp, 19., Some(true)));
    assert_eq!((roller.facing, spider.facing), (1., -1.));
    assert_eq!(roller.velocity, Vec2::Y * (0.3 * 19. * SPEED));
    assert_eq!(spider.velocity, Vec2::ZERO);
}

#[test]
fn roller_descent_crosses_beams_and_edges_but_not_a_solid_floor() {
    let dt = 1. / crate::SIMULATION_HZ as f32;
    for (diameter, jump) in [(30., 19.), (35., 21.)] {
        for solid in [false, true] {
            let mut room = super::tests::arena();
            let ledge = &mut room.tiles[8 * 3 + 3];
            ledge.shelf = !solid;
            ledge.solid = solid;
            let mut body = Body {
                room: &room,
                size: Vec2::splat(diameter / TILE),
                feet: vec2(4.1, 4.),
                wet: false,
                lifted: false,
            };
            let mut brain = Brain {
                ground: Some(vec2(3., 4.)),
                facing: 1.,
                // Less than two tiles below the center, more than two
                // below the top. Half a tile to the left is not a turn.
                target: vec2(3.6, 2.6),
                tracking: true,
                ..default()
            };
            assert!(brain.at_edge(body.feet.x));
            let delta = brain.ground_sighting(&body, true);
            assert!(!brain.crawler_route(&body, delta, Rig::Roller, jump, Some(true)));
            assert!(brain.through);
            assert_eq!(brain.velocity, Vec2::ZERO);
            assert_eq!(brain.facing, 1.);
            brain.velocity.y = -GRAVITY * dt;
            let (pos, _) = brain.travel(&body, dt, 0.);
            let next = Brain::feet_at(pos, body.size);
            assert_eq!(next.y < body.feet.y, !solid);
            assert_eq!(brain.ground.is_some(), solid);
            body.feet.y = 1.;
            brain.crawler_route(&body, delta, Rig::Roller, jump, None);
            assert!(!brain.through);
        }
    }
}
