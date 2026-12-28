//! UnitAIRobot separates recognition, last known position and movement.
//! The facing used to aim need not agree with the direction of travel.
use super::*;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Stroll,
    Search,
    Advance,
    Hold,
    Recognize,
}

#[derive(Clone)]
pub(in crate::creature) struct Guard {
    phase: Phase,
    direction: i8,
    burst: u8,
    windup: u8,
    spent: u16,
}

impl Default for Guard {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            direction: 0,
            burst: 80,
            windup: 0,
            spent: 0,
        }
    }
}

impl Guard {
    pub(super) fn resting(&self) -> bool {
        matches!(self.phase, Phase::Idle | Phase::Stroll)
    }

    pub(in crate::creature) fn searching(&self) -> bool {
        self.phase == Phase::Search
    }

    pub(super) fn recognize(&mut self) -> u8 {
        self.phase = Phase::Recognize;
        fastrand::u8(20..50)
    }

    pub(in crate::creature) fn attacking(&self) -> bool {
        matches!(self.phase, Phase::Advance | Phase::Hold)
    }

    pub(in crate::creature) fn advancing(&self) -> bool {
        matches!(self.phase, Phase::Search | Phase::Advance)
    }

    pub(super) fn stun(&mut self) {
        self.phase = Phase::Idle;
    }

    pub(in crate::creature) fn heading(&self, facing: f32) -> f32 {
        if self.direction == 0 {
            facing
        } else {
            f32::from(self.direction)
        }
    }

    pub(in crate::creature) fn redirect(&mut self, facing: f32) {
        self.direction = facing as i8;
    }

    pub(in crate::creature) fn pace(&self, rig: Rig) -> f32 {
        match (self.phase, rig) {
            (Phase::Stroll, Rig::Eqd) => 0.35,
            (Phase::Stroll, Rig::Gutsy) => 0.8,
            _ => 1.,
        }
    }

    fn fire_window(&mut self) -> bool {
        if self.burst == 0 {
            self.burst = (80. + fastrand::f32() * 40.).round() as u8;
        }
        let active = self.burst > 25;
        self.burst -= 1;
        active
    }
}

impl Brain {
    fn guard_decide(&mut self, delta: Vec2) {
        if std::mem::take(&mut self.combat.alerted) && self.guard.resting() {
            // Only alarma interrupts the current patrol. A remembered
            // position alone does not bypass the next decision or scan.
            self.guard.phase = Phase::Advance;
        }
        if self.decision > 0 {
            self.decision -= 1;
            return;
        }
        if self.guard.phase == Phase::Recognize {
            self.guard.phase = if self.tracking {
                self.memory = MEMORY + 10;
                Phase::Advance
            } else {
                Phase::Stroll
            };
            return;
        }
        self.guard.phase = if self.memory == 0 {
            if self.quiet || fastrand::bool() {
                Phase::Idle
            } else {
                Phase::Stroll
            }
        } else if self.memory < MEMORY {
            Phase::Search
        } else if self.memory >= MEMORY + 2
            && delta.length_squared() < (1000. / TILE).powi(2)
            && fastrand::f32() >= 0.3
        {
            Phase::Hold
        } else {
            Phase::Advance
        };
        self.decision = match self.guard.phase {
            Phase::Idle | Phase::Stroll => fastrand::u8(40..90),
            Phase::Hold => fastrand::u8(10..20),
            _ => fastrand::u8(100..200),
        };
    }

    pub(super) fn guard_step(&mut self, stats: &Stats, body: &Body, view: &mut Perception) -> bool {
        let head = body.feet + Vec2::Y * body.size.y;
        self.guard_decide(self.target - head);
        if self.decision % 10 == 1 {
            let mut observer = body.observer(stats, self.facing, self.level, self.notice_delay);
            if !self.guard.resting() {
                observer.facing = None;
            }
            let (contact, loud) = self.scan_target(stats, body, observer, view);
            if self.tracking {
                if self.guard.resting() {
                    self.decision = self.guard.recognize();
                } else {
                    self.memory = MEMORY + 10;
                }
            } else {
                if contact == Detection::Heard {
                    self.target = heard_position(view.player);
                }
                self.guard_lost(body, loud);
            }
        }
        let delta = self.target - head;
        self.guard_move(stats, body, delta);
        self.guard.attacking()
            && matches!(stats.rig, Rig::Sentinel | Rig::Gutsy)
            && self.in_lunge_range(delta)
    }

    fn guard_lost(&mut self, body: &Body, loud: bool) {
        // findCel can report a loud sound before setCel supplies a position.
        // Conversely, a faint but localized sound does not renew aiSpok.
        if loud {
            self.memory = MEMORY - 1;
        } else if self.memory == 0 {
            self.target = body.feet + vec2(self.facing * 100. / TILE, body.size.y * 0.75);
        } else {
            if self.memory % 5 == 1 {
                let offset = || (fastrand::f32() * 80. - 40.) / TILE;
                self.target += vec2(offset(), offset());
            }
            self.memory -= 1;
        }
    }

    fn guard_move(&mut self, stats: &Stats, body: &Body, delta: Vec2) {
        let wall = self.wall.take();
        if self.guard.direction == 0 {
            self.guard.direction = self.facing as i8;
        }
        // UnitAIRobot keeps turning and aiming under telekinesis. Its
        // movement reduces to the same struggle force as other live targets.
        let steer = self.guard.advancing() && self.decision % 15 == 1;
        if steer {
            if delta.x.abs() > 100. / TILE && fastrand::bool() {
                self.guard.direction = delta.x.signum() as i8;
            }
            if delta.x.abs() > 1. {
                self.facing = delta.x.signum();
            }
        } else if self.guard.phase == Phase::Hold {
            self.facing = if delta.x > 0. { 1. } else { -1. };
        }
        if body.lifted {
            self.mode = Mode::Idle;
            self.through = false;
            return;
        }
        self.mode = match self.guard.phase {
            Phase::Search => Mode::Pursue,
            Phase::Advance | Phase::Stroll => Mode::Patrol,
            _ => Mode::Idle,
        };
        let mut jump = 0.;
        if self.guard.advancing() {
            if steer {
                if fastrand::f32() >= 0.9 {
                    self.through = false;
                } else if delta.y < -REACH {
                    self.through = true;
                }
            }
            if self.guard.searching()
                && delta.y > 1.
                && !matches!(self.mobility, Mobility::Blink { cooldown: 1.., .. })
            {
                jump = 1.;
            }
            if self.guard_edge(body.feet.x) && delta.y >= -1. && fastrand::bool() {
                jump = 0.5;
            }
            if let Some(side) = wall
                && self.guard_obstacle(side)
            {
                jump = 1.;
            }
        } else {
            self.through = false;
            if self.guard.phase == Phase::Stroll
                && self.ground.is_some()
                && (wall.is_some_and(|side| side.blocks(self.guard.heading(self.facing)))
                    || self.guard_edge(body.feet.x))
            {
                self.guard.direction = -self.guard.direction;
                self.facing = f32::from(self.guard.direction);
            }
        }
        if body.feet.y < REACH {
            self.through = false;
        }
        if jump > 0. {
            self.guard_jump(stats.rig, stats.jump * SPEED, jump);
        }
    }

    fn guard_edge(&self, x: f32) -> bool {
        self.at_edge_toward(x, self.guard.heading(self.facing))
    }

    fn guard_obstacle(&mut self, side: WallSide) -> bool {
        // A pursuit decision may already have steered away from this wall.
        // turnX names the exit direction, not a request to flip aiNapr.
        if !side.blocks(self.guard.heading(self.facing)) {
            return false;
        }
        let jump = self.roll_wall_hop();
        if self.turn_at_wall(side, jump, true) {
            self.guard.redirect(self.facing);
        }
        jump
    }

    fn guard_jump(&mut self, rig: Rig, speed: f32, fraction: f32) {
        if let Mobility::Hover { thrust } = &mut self.mobility {
            *thrust = if self.ground.is_some() {
                if rig == Rig::Protect && self.level.hero == 1 {
                    500
                } else {
                    90
                }
            } else {
                thrust.saturating_sub(1)
            };
            if *thrust == 0 {
                return;
            }
        } else if rig != Rig::Gutsy {
            if self.ground.is_some() {
                self.velocity.y = speed * fraction;
            }
            return;
        }
        if self.velocity.y < speed {
            self.velocity.y += speed * fraction * 0.25;
        }
    }

    pub(in crate::creature) fn guard_emit(
        &mut self,
        species: &Species,
        body: &Body,
        room: crate::room::RoomKey,
        commands: &mut Commands,
        primary: usize,
    ) {
        let rig = species.stats.rig;
        self.emission = self.emission.saturating_sub(1);
        self.guard.windup = self.guard.windup.saturating_sub(1);
        if self.stun > 0 || !self.guard.attacking() {
            return;
        }
        // UnitAIRobot continues aiming at the last position while searching
        // for a lost target. Only the sentinel's secondary needs fresh sight.
        let delta = (self.target - (body.feet + Vec2::Y * body.size.y)).abs() * TILE;
        let origin = if rig == Rig::Gutsy {
            self.mount_pose(species, body.feet).grip
        } else {
            rig.mount_origin(body.feet, body.size.y)
        };
        let dir = (self.target - origin).normalize_or_zero();
        let secondary = || {
            species
                .projectiles
                .iter()
                .enumerate()
                .find(|(_, s)| s.secondary != 0)
        };
        if rig == Rig::Sentinel {
            if self.tracking
                && self.emission == 0
                && (delta.x >= 160. || delta.y >= 80.)
                && let Some(extra) = secondary()
            {
                flight::cast(
                    commands,
                    room,
                    origin,
                    dir,
                    (extra.0, species),
                    (self.shooter(), &mut self.demask),
                    true,
                );
                self.emission = extra.1.delay.min(u16::from(u8::MAX)) as u8;
            }
        } else if rig == Rig::Gutsy {
            if delta.max_element() < 300. || self.guard.burst > 0 {
                if self.guard.fire_window()
                    && self.emission == 0
                    && let Some(extra) = secondary()
                {
                    // The flame sound shares the player's continuous stream.
                    // Renew the loop on each active frame, then let it expire.
                    flight::cast(
                        commands,
                        room,
                        origin,
                        dir,
                        (extra.0, species),
                        (self.shooter(), &mut self.demask),
                        true,
                    );
                    self.guard.spent = self.guard.spent.saturating_add(1);
                    let cooldown = if extra.1.capacity > 0 && self.guard.spent >= extra.1.capacity {
                        self.guard.spent = 0;
                        extra.1.reload
                    } else {
                        extra.1.delay
                    };
                    self.emission = cooldown.min(u16::from(u8::MAX)) as u8;
                }
                return;
            }
            if fastrand::f32() >= 0.1 {
                return;
            }
        } else if !self.guard.fire_window() {
            return;
        }
        let spec = &species.projectiles[primary];
        if spec.warmup > 0 && !spec.sound.is_empty() {
            commands.write_message(SpatialCue(Cue(spec.sound.clone(), 1.), origin));
        }
        self.guard.windup = self
            .guard
            .windup
            .saturating_add(2)
            .min(spec.warmup.saturating_add(10));
        if self.guard.windup >= spec.warmup && self.combat.recovery == 0 {
            flight::cast(
                commands,
                room,
                origin,
                dir,
                (primary, species),
                (self.shooter(), &mut self.demask),
                spec.warmup == 0,
            );
            self.combat.recovery = spec.delay;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires compiled creature data"]
    fn a_short_circuit_interrupts_a_guard_burst_but_shock_does_not() {
        let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
        let guard = &data.entries["protect"];
        let room = crate::creature::tests::arena();
        let body = Body {
            room: &room,
            feet: vec2(2., 1.),
            size: Vec2::ONE,
            wet: false,
            lifted: true,
        };
        let mut brain = Brain {
            shock: 33,
            facing: -1.,
            decision: 2,
            projectile: Some(0),
            ..default()
        };
        let player = Player::new(vec2(4., 1.));
        brain.alarm_guard(player.feet, false);
        brain.automate(
            guard,
            &body,
            &mut Perception {
                player: &player,
                bonuses: &default(),
                senses: &mut Senses::alerted(),
                journey: &mut default(),
            },
        );
        assert!(brain.tracking && brain.guard.attacking());
        assert_eq!(brain.facing, 1.);
        assert!(!brain.mode.moving());
        brain.accelerate(&guard.stats, &body, 1. / REFERENCE_HZ);
        assert!(brain.velocity.x < 0.);
        let mut world = World::new();
        world.init_resource::<Messages<SpatialCue>>();
        brain.secrete(guard, &body, [0; 3], &mut world.commands(), 1);
        let delay = guard.projectiles[0].delay;
        assert_eq!(brain.combat.recovery, delay);
        brain.short_circuit();
        brain.secrete(guard, &body, [0; 3], &mut world.commands(), 1);
        assert_eq!(brain.combat.recovery, delay - 1);
        brain.combat.recovery = 0;
        brain.secrete(guard, &body, [0; 3], &mut world.commands(), 1);
        assert_eq!(brain.combat.recovery, 0);
        world.flush();
        assert_eq!(world.resource::<Messages<SpatialCue>>().len(), 1);
    }

    #[test]
    fn guard_turns_away_from_a_blocked_jump_only_once() {
        let mut brain = Brain {
            facing: 1.,
            jump_blocked: true,
            turn: 10,
            ..default()
        };
        brain.guard.direction = 1;
        assert!(!brain.guard_obstacle(WallSide::Right));
        assert_eq!((brain.facing, brain.guard.direction), (-1., -1));
        let reset = brain.turn;
        assert!((5..25).contains(&reset));
        // Aim may return to a target on the right while travelling left.
        brain.facing = 1.;
        assert!(!brain.guard_obstacle(WallSide::Right));
        assert_eq!((brain.guard.direction, brain.turn), (-1, reset));
    }

    #[test]
    fn guard_distinguishes_noise_from_a_shared_alarm_without_locking_on() {
        let room = crate::creature::tests::arena();
        let body = Body {
            room: &room,
            feet: Vec2::ONE,
            size: Vec2::ONE,
            wet: false,
            lifted: false,
        };
        let mut brain = Brain {
            target: Vec2::X,
            decision: 5,
            ..default()
        };
        brain.guard_lost(&body, true);
        assert_eq!((brain.memory, brain.target), (MEMORY - 1, Vec2::X));
        brain.guard_lost(&body, false);
        assert_eq!(brain.memory, MEMORY - 2);
        brain.guard_decide(Vec2::ZERO);
        assert!(brain.guard.resting());
        brain.alert(Vec2::Y);
        brain.guard_decide(Vec2::ZERO);
        assert!(brain.guard.advancing());
        assert!(!brain.tracking);
        assert_eq!(brain.target, Vec2::Y);
    }

    #[test]
    fn quiet_sentinel_stays_put_then_confirms_a_visible_target_before_attacking() {
        let mut brain = Brain {
            quiet: true,
            ..default()
        };
        brain.guard_decide(Vec2::ZERO);
        assert_eq!(brain.guard.phase, Phase::Idle);
        brain.decision = brain.guard.recognize();
        assert!((20..50).contains(&brain.decision));
        brain.tracking = true;
        for _ in 0..brain.decision {
            brain.guard_decide(Vec2::X);
            assert!(!brain.guard.attacking());
        }
        let mut lost = brain.clone();
        lost.tracking = false;
        lost.guard_decide(Vec2::X);
        assert!(lost.guard.resting());
        assert_eq!(lost.memory, 0);
        brain.guard_decide(Vec2::X);
        assert!(brain.guard.attacking());
        assert_eq!(brain.memory, MEMORY + 10);
    }

    #[test]
    fn hover_spends_thrust_only_on_jump_commands_and_fire_has_a_rest_window() {
        let mut brain = Brain {
            mobility: Mobility::new(Rig::Sentinel, false),
            ground: Some(Vec2::X),
            ..default()
        };
        brain.guard_jump(Rig::Sentinel, 6., 1.);
        assert_eq!(brain.velocity.y, 1.5);
        brain.ground = None;
        for _ in 0..89 {
            brain.guard_jump(Rig::Sentinel, 6., 1.);
        }
        assert!(brain.mobility.rising());
        brain.velocity.y = 0.;
        brain.guard_jump(Rig::Sentinel, 6., 1.);
        assert_eq!(brain.velocity.y, 0.);
        assert!(!brain.mobility.rising());
        for index in 0..80 {
            assert_eq!(brain.guard.fire_window(), index < 55);
        }
        assert!(brain.guard.fire_window());
    }
}
