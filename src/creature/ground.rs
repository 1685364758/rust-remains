//! UnitMonstrik and UnitAnt steer on the bearing sampled by setCel. Physical
//! contact tests still use the two bodies at the instant of the hit.
use super::*;

impl Body<'_> {
    pub(super) fn try_gap_jump(&self, heading: f32) -> bool {
        if fastrand::f32() >= 0.1 {
            return false;
        }
        let landing = (self.feet + vec2(heading * REACH, -10. / TILE))
            .floor()
            .as_ivec2();
        let tile = self.room.tile(landing.x, landing.y);
        tile.solid || tile.shelf
    }
}

impl Brain {
    pub(super) fn renew_ground_course(&mut self, stats: &Stats) -> bool {
        if self.decision > 0 {
            self.decision -= 1;
            return false;
        }
        self.mode = if stats.hunter() && (1..MEMORY).contains(&self.memory) {
            Mode::Search
        } else if self.memory > 0 {
            Mode::Pursue
        } else if stats.rig == Rig::Roller || self.quiet || fastrand::bool() {
            Mode::Idle
        } else {
            Mode::Patrol
        };
        self.decision = if stats.hunter() && self.mode.chasing() {
            fastrand::u8(100..200)
        } else {
            fastrand::u8(40..90)
        };
        true
    }

    /// Perception and locomotion share aiTCh. A confirmed player sighting
    /// can replace a patrol, but never interrupts an attack in progress.
    pub(super) fn plan_ground(
        &mut self,
        species: &Species,
        body: &Body,
        view: &mut Perception,
    ) -> (bool, bool) {
        let stats = &species.stats;
        let replan = self.renew_ground_course(stats);
        if species.punch().is_some() && self.try_strike(stats, body) {
            return (replan, false);
        }
        let scan = self.decision % 10 == 1;
        if scan {
            let mut observer = body.observer(stats, self.facing, self.level, self.notice_delay);
            observer.vision = match (stats.hunter(), self.memory > 0) {
                (true, true) => 1.,
                (true, false) => 0.7,
                (false, true) => 0.5,
                (false, false) => 0.25,
            };
            if stats.rig == Rig::Ant && self.combat.climbing() {
                observer.facing = None;
            }
            self.scan_ground(species, body, observer, view);
            if self.tracking
                && !self.aimed_at_pet
                && matches!(self.mode, Mode::Idle | Mode::Patrol | Mode::Search)
            {
                self.mode = Mode::Pursue;
                let dx = self.target.x - body.feet.x;
                if dx.abs() > body.size.x * 0.5 {
                    self.facing = dx.signum();
                }
            }
        }
        (replan, scan)
    }

    pub(super) fn ground_sighting(&mut self, body: &Body, scan: bool) -> Vec2 {
        let sighting = self.mobility.sighting();
        if scan {
            *sighting = None;
        }
        *sighting.get_or_insert_with(|| self.target - body.feet - Vec2::Y * body.size.y)
    }

    // Only choose a new route on a scan. Release the drop as soon as
    // the feet pass the waypoint so the destination shelf can catch us.
    pub(super) fn vertical_route(&mut self, body: &Body, delta: Vec2, scan: bool) -> bool {
        let change_level = scan && fastrand::f32() < 0.9;
        if scan {
            self.through = change_level && delta.y < -REACH;
        }
        self.through &= body.feet.y >= REACH && body.feet.y > self.target.y;
        change_level
    }

    pub(super) fn leap(&mut self, stats: &Stats, body: &Body, factor: f32) {
        self.jump(stats, factor, body.wet);
        if !body.wet && !body.lifted && (self.ground.is_some() || self.swimming > 0) {
            // AS applies gravity before control overwrites dy, so the first
            // displacement uses the full launch speed. Our semi-implicit
            // integrator subtracts gravity before even the first substep.
            // Match the two parabolas at reference-frame boundaries.
            let half_step = 0.5 * (REFERENCE_HZ.recip() + 1. / crate::SIMULATION_HZ as f32);
            self.velocity.y += GRAVITY * body.gravity_field() * half_step;
        }
    }

    /// UnitMonstrik checks the last sighting on each pursuit pulse, before
    /// updating perception. Starting the attack replaces the movement timer.
    fn try_strike(&mut self, stats: &Stats, body: &Body) -> bool {
        let Mobility::Standard {
            sighting: Some(delta),
        } = self.mobility
        else {
            return false;
        };
        if self.emission > 0
            || self.mode != Mode::Pursue
            || !self.tracking
            || delta.x.abs() >= REACH
            || delta.y <= -40. / TILE
            || delta.y >= REACH
            || fastrand::f32() >= 0.7
        {
            return false;
        }
        self.start_strike(delta.x, body.size.x);
        if delta.y > 40. / TILE {
            self.leap(stats, body, 1.);
            self.velocity.x = 0.;
        }
        true
    }

    fn start_strike(&mut self, dx: f32, width: f32) {
        // The running dead zone is wider than the weapon's reach. A
        // stationary target behind the attacker would otherwise cause an
        // endless series of swings the wrong way. Commit only at windup.
        if dx * self.facing < -width * 0.5 {
            self.facing = -self.facing;
        }
        self.through = false;
        self.decision = STRIKE_FRAMES;
        self.emission = STRIKE_FRAMES;
        self.mode = Mode::Strike;
    }

    pub(super) fn ground_step(&mut self, species: &Species, body: &Body, scan: bool) -> bool {
        let stats = &species.stats;
        let Body { feet, wet, .. } = *body;
        let delta = self.ground_sighting(body, scan);
        // The attack shares aiTCh with perception. Scans at 11 and 1
        // update the next decision without interrupting the current swing.
        if self.mode == Mode::Strike {
            return false;
        }
        let cliff = self.at_edge(feet.x);
        if wet && self.mode == Mode::Idle {
            self.mode = Mode::Patrol;
        }
        if self.mode != Mode::Pursue {
            self.through = false;
            // UnitMonstrik consumes turnX only when it can steer on
            // the ground or in water. Keep a midair brush until landing.
            if self.ground.is_none() && !wet {
                return false;
            }
            if self.mode == Mode::Patrol {
                if cliff || self.wall_ahead() {
                    if cliff && stats.agile != 0 && body.try_gap_jump(self.facing) {
                        self.leap(stats, body, 0.5);
                    } else {
                        self.facing = -self.facing;
                    }
                }
                if wet {
                    self.leap(stats, body, 1.);
                }
            }
            self.wall = None;
            return false;
        }
        let mut jump = 0.;
        if self.vertical_route(body, delta, scan)
            && stats.agile != 0
            && delta.y > 1.
            && fastrand::bool()
        {
            jump = 1.;
        }
        if scan && delta.x.abs() > REACH && fastrand::f32() < 0.7 {
            self.facing = delta.x.signum();
        }
        if wet && delta.y > 0. && fastrand::f32() < 0.7 {
            jump = 1.;
        }
        if stats.agile != 0 && cliff && delta.y >= -1. && fastrand::bool() {
            jump = 0.5;
        }
        if self.jump_at_wall(delta.x) {
            jump = 1.;
        }
        if jump > 0. {
            self.leap(stats, body, jump);
        }
        let attack = self.in_lunge_range(delta);
        // UnitMonstrik.attack tests shok only for attKorp. Its leap still
        // happens against either target, except for the WPunch animation.
        if attack && species.punch().is_none() {
            self.leap(stats, body, 0.5);
        }
        attack
    }
}

#[test]
fn a_drop_ends_at_the_destination_even_between_scans() {
    let room = super::tests::arena();
    let mut body = Body {
        room: &room,
        feet: vec2(4., 4.),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        through: true,
        target: vec2(3., 2.75),
        ..default()
    };
    let route = brain.ground_sighting(&body, true);
    brain.vertical_route(&body, route, false);
    assert!(brain.through);
    body.feet.y = 2.5;
    assert_eq!(brain.ground_sighting(&body, false), route);
    brain.vertical_route(&body, route, false);
    assert!(!brain.through);
    body.feet.y = 4.;
    brain.through = true;
    brain.vertical_route(&body, Vec2::ZERO, true);
    assert!(!brain.through);
}

#[test]
#[ignore = "requires the compiled ground creatures"]
fn crossing_a_sighting_does_not_reverse_a_chase_or_freeze_a_swing() {
    let data = crate::content::test_game()
        .decode::<CreatureData>("creatures")
        .unwrap();
    let room = super::tests::arena();
    let mut body = Body {
        room: &room,
        feet: vec2(3., 1.),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        mode: Mode::Pursue,
        facing: 1.,
        target: vec2(3.25, 2.),
        turn: 20,
        tracking: true,
        memory: MEMORY,
        ..default()
    };
    let rat = &data.entries["rat"];
    assert!(brain.ground_step(rat, &body, true));
    body.feet.x += 0.5;
    brain.wall = Some(WallSide::Right);
    brain.ground_step(rat, &body, false);
    assert_eq!(brain.facing, 1.);
    brain.wall = Some(WallSide::Right);
    brain.ground_step(rat, &body, true);
    assert_eq!(brain.facing, -1.);

    let scorpion = &data.entries["scorp1"];
    let mut grounded = Brain {
        ground: Some(vec2(0., 8.)),
        shock: 1,
        aimed_at_pet: true,
        ..brain.clone()
    };
    assert!(grounded.ground_step(scorpion, &body, true));
    assert_eq!(grounded.velocity.y, 0.);
    assert!(grounded.ground_step(rat, &body, true));
    assert!(grounded.velocity.y > 0.);
    assert!(!grounded.can_make_contact(&rat.stats));

    // UnitAnt forces patrol in water and gives a quarter-strength stroke.
    let ant = &data.entries["ant1"];
    let wet = Body { wet: true, ..body };
    let mut swimmer = brain.clone();
    assert!(!swimmer.ant_step(ant, &wet, false, true));
    assert!(swimmer.mode == Mode::Patrol);
    assert_eq!(swimmer.velocity.y, ant.stats.acceleration * SPEED * 0.25);

    let player = Player::new(vec2(7., 1.));
    let mut view = Perception {
        player: &player,
        bonuses: &default(),
        senses: &mut default(),
        journey: &mut default(),
    };
    brain.facing = 1.;
    brain.start_strike(-1., body.size.x);
    brain.target = player.feet;
    for frame in 2..=STRIKE_FRAMES {
        let hit = brain.decide(scorpion, &body, &mut view);
        assert!(!hit, "a swing is never an attack by body contact");
        assert_eq!(brain.facing, -1., "the windup commits the strike direction");
        assert_eq!(brain.emission == STRIKE_RELEASE, frame == 5);
    }
    assert!(!brain.tracking);
    assert_eq!(brain.decision, 1);
    assert_eq!(brain.memory, MEMORY - 2);

    let ghoul = data.entries.values().find(|unit| unit.stats.ghoul).unwrap();
    brain.memory = 1;
    brain.decision = 0;
    brain.decide(ghoul, &body, &mut view);
    assert!(brain.mode == Mode::Search);
    brain.ground = Some(vec2(0., 8.));
    brain.velocity.x = 2. * SPEED;
    brain.memory = MEMORY + 10;
    brain.animate(ghoul, false);
    assert_eq!(brain.clip, Clip::Trot);
    brain.decision = 0;
    brain.decide(ghoul, &body, &mut view);
    brain.animate(ghoul, false);
    assert_eq!(brain.clip, Clip::Run);
}
