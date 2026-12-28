//! UnitDron and UnitBossDron share their authored electrical arcs, but
//! only the small models depend on sight, steering scans and wall contact.
use super::{barrel::Barrel, *};
#[cfg(feature = "client")]
use std::f32::consts::TAU;

const REACH_SQUARED: f32 = (250. / TILE) * (250. / TILE);
pub(super) const FLEET_LIMIT: u8 = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Model {
    Laser,
    Plasma,
    Spark,
    Interceptor(usize),
}

#[derive(Clone)]
struct Scout {
    model: Model,
    phase: f32,
    retreating: bool,
    /// Unit.setCel measures from the top of the hull. Changing a patrol
    /// waypoint alone does not overwrite that measurement.
    range_squared: Option<f32>,
    bumps: u8,
    dodge: u8,
    weapon: Barrel,
}

#[derive(Clone)]
struct Carrier {
    age: u32,
    previous_target: Vec2,
    attack: u16,
    rocket: u16,
    salvo: u8,
    reload: u16,
    launch: u16,
}

#[derive(Clone)]
enum Pilot {
    Scout(Scout),
    Carrier(Carrier),
}

#[derive(Clone)]
pub(super) struct Drone {
    pilot: Pilot,
    #[cfg(feature = "client")]
    pub(super) flash: Flash,
}

#[cfg(feature = "client")]
#[derive(Default, Clone)]
pub(super) struct Flash {
    pub(super) index: usize,
    pub(super) angle: f32,
    pub(super) alpha: f32,
}

impl Drone {
    #[cfg(feature = "client")]
    pub(super) fn barrel(&self) -> Option<Vec2> {
        match &self.pilot {
            Pilot::Scout(scout) => Some(scout.weapon.aim),
            Pilot::Carrier(_) => None,
        }
    }

    pub(super) fn spawn(stats: &Stats) -> Option<Box<Self>> {
        let pilot = match stats.rig {
            Rig::Dron | Rig::Dront => Pilot::Scout(Scout::new(match stats.id.as_str() {
                "dron1" => Model::Laser,
                "dron2" => Model::Plasma,
                "dron3" => Model::Spark,
                "dront" => Model::Interceptor(fastrand::usize(..6)),
                _ => unreachable!("unregistered drone model"),
            })),
            Rig::Bossdron => Pilot::Carrier(Carrier {
                age: 80,
                previous_target: Vec2::ZERO,
                attack: 100,
                rocket: 0,
                salvo: 0,
                reload: 0,
                launch: 120,
            }),
            _ => return None,
        };
        Some(Box::new(Self {
            pilot,
            #[cfg(feature = "client")]
            flash: default(),
        }))
    }

    pub(super) fn deployed(&mut self) {
        if let Pilot::Carrier(carrier) = &mut self.pilot {
            carrier.launch = 500;
        }
    }

    #[cfg(feature = "client")]
    pub(super) fn discharge(&mut self, tracking: bool, remaining: u8, frames: usize) {
        let flash = &mut self.flash;
        match self.pilot {
            Pilot::Carrier(_) => {
                // dronDis2_886 has a script at frames 1, 10, 19 and 28.
                if flash.alpha > 0. {
                    flash.index = (flash.index + 1) % frames;
                }
                if flash.index.is_multiple_of(9) {
                    flash.angle = fastrand::f32() * TAU;
                }
                flash.alpha = 1.;
            }
            Pilot::Scout(_) => {
                if tracking && remaining % 15 == 1 {
                    flash.index = fastrand::usize(0..4).min(frames - 1);
                    flash.alpha = 1.;
                    flash.angle = fastrand::f32() * TAU;
                }
                flash.alpha = (flash.alpha - 0.2).max(0.);
            }
        }
    }
}

impl Scout {
    fn new(model: Model) -> Self {
        Self {
            model,
            phase: fastrand::f32(),
            retreating: false,
            range_squared: None,
            bumps: 0,
            dodge: 0,
            weapon: Barrel::new(),
        }
    }

    fn detour(&mut self, top: Vec2, target: Vec2, heading: f32) -> Option<Vec2> {
        self.bumps = self.bumps.saturating_add(1);
        if self.bumps <= 5 {
            return None;
        }
        let point = target
            + vec2(
                heading * (40. + 80. * fastrand::f32()),
                40. - 80. * fastrand::f32(),
            ) / TILE;
        self.range_squared = Some(point.distance_squared(top));
        Some(point)
    }

    fn thrust(&mut self, delta: Vec2, mode: Mode, acceleration: f32) -> Vec2 {
        let accel = acceleration * SPEED;
        let limit = if mode == Mode::Idle {
            accel * 0.5
        } else {
            accel
        };
        let force = flight::steer(delta, limit);
        if self.retreating {
            -force
        } else if matches!(self.model, Model::Plasma | Model::Interceptor(_))
            || self.range_squared.is_none_or(|d| d < REACH_SQUARED)
            || mode == Mode::Patrol
        {
            force
        } else {
            self.phase += 0.97;
            vec2(self.phase.sin(), -self.phase.cos()) * accel
        }
    }

    fn cycle(&mut self, spec: &Secretion, recovery: &mut u16, trigger: bool, delta: Vec2) -> bool {
        let burst = !matches!(self.model, Model::Interceptor(_));
        self.weapon.cycle(spec, recovery, trigger, delta, burst, 1.)
    }

    fn fire(
        &mut self,
        species: &Species,
        recovery: &mut u16,
        ready: bool,
        (origin, target): (Vec2, Vec2),
        context: &mut raider::Context,
        (shooter, demask): (flight::Shooter, &mut Demask),
    ) {
        let variant = match self.model {
            Model::Interceptor(weapon) => weapon,
            _ => 0,
        };
        let spec = &species.projectiles[variant];
        let trigger = ready && self.range_squared.is_some_and(|d| d > REACH_SQUARED);
        let held = self.weapon.held;
        let shot = self.cycle(spec, recovery, trigger, target - origin);
        if !held && self.weapon.held && spec.warmup > 0 && !spec.sound.is_empty() {
            context
                .commands
                .write_message(SpatialCue(Cue(spec.sound.clone(), 1.), origin));
        }
        if shot {
            flight::Volley::mounted(species, shooter, variant).launch(
                demask,
                context.commands,
                context.journey.at,
                origin,
                self.weapon.aim,
                spec.warmup == 0,
            );
        }
    }
}

impl Brain {
    pub(super) fn mega_drone(&self) -> bool {
        matches!(
            self.drone.as_deref().map(|state| &state.pilot),
            Some(Pilot::Carrier(_))
        )
    }
}

impl Drone {
    pub(super) fn step(
        &mut self,
        brain: &mut Brain,
        species: &Species,
        body: &Body,
        context: &mut raider::Context,
        hp: f32,
        pacified: bool,
    ) -> bool {
        let attacking = match &mut self.pilot {
            // The carrier has a scripted player lock. Scouts can still
            // pursue other factions while the player is neutral.
            Pilot::Carrier(_) if pacified || body.lifted => return false,
            Pilot::Carrier(carrier) => {
                brain.carrier_step(carrier, species, body, context, hp);
                true
            }
            Pilot::Scout(scout) => brain.scout_step(scout, species, body, context),
        };
        #[cfg(feature = "client")]
        if let Some(signal) = species.clips.get(&Clip::Signal) {
            self.discharge(brain.tracking, brain.decision, signal.frames.len());
        }
        attacking
    }
}

impl Brain {
    fn scout_step(
        &mut self,
        scout: &mut Scout,
        species: &Species,
        body: &Body,
        context: &mut raider::Context,
    ) -> bool {
        let stats = &species.stats;
        // Unit.forces precedes control, including when stunned. The speed
        // cap belongs to the previous tick's mode, before a new search.
        let cap = if self.mode == Mode::Idle {
            stats.walk
        } else {
            stats.run
        };
        if !body.lifted && self.thrown == 0 {
            self.velocity = self.velocity.clamp_length_max(cap * SPEED);
        }
        if !body.lifted && body.wet {
            self.velocity *= 0.9;
        }
        let observer = body.observer(stats, self.facing, self.level, self.notice_delay);
        let active = self.stun == 0 && !body.lifted;
        if active {
            self.steer_scout(scout, stats, body, context, observer);
        }
        let shooter = self.shooter();
        self.rotation += (-(self.velocity.x * 1.5 / SPEED).to_radians() - self.rotation) * 0.25;
        let attacking = active
            && self.mode == Mode::Pursue
            && self.tracking
            && self.shock == 0
            && !scout.retreating;
        let origin = if let Model::Interceptor(weapon) = scout.model {
            self.projectile = Some(weapon);
            observer.center - Vec2::Y * (40. / TILE)
        } else {
            observer.center
        };
        scout.fire(
            species,
            &mut self.combat.recovery,
            attacking,
            (origin, self.target),
            context,
            (shooter, &mut self.demask),
        );
        attacking
    }

    fn steer_scout(
        &mut self,
        scout: &mut Scout,
        stats: &Stats,
        body: &Body,
        context: &mut raider::Context,
        observer: Observer,
    ) {
        let replan = self.renew_flight_course();
        let top = body.feet + Vec2::Y * body.size.y;
        if scout.range_squared.is_none() {
            // Unit.setPos initially aims at its own center. A spawn alarm
            // may already have supplied a search point before control runs.
            if self.mode == Mode::Idle {
                self.target = observer.center;
            }
            scout.range_squared = Some(self.target.distance_squared(top));
        }
        scout.dodge = scout.dodge.saturating_sub(1);
        if replan {
            scout.retreating = false;
            if self.mode == Mode::Idle {
                let side = if fastrand::bool() { 1. } else { -1. };
                self.target =
                    observer.center + Vec2::X * side * (400. + 300. * fastrand::f32()) / TILE;
            }
        }
        let facing = |target: Vec2| if target.x > body.feet.x { 1. } else { -1. };
        if self.decision % 10 == 1 {
            let was_tracking = self.tracking;
            let (contact, alarm) =
                self.scan_target(stats, body, observer, &mut context.perception());
            let mut located = contact != Detection::None;
            if contact == Detection::Heard {
                self.target = heard_position(context.actor);
            }
            if !was_tracking && self.tracking && self.rival.is_none() {
                context.commands.write_message(Alarm::robot_from(
                    body.feet,
                    500.,
                    self.target,
                    stats.current_group(self.allegiance),
                ));
            }
            if alarm {
                // Loud sounds may start pursuit without a visible target.
                // A new burst requires findCel to set celUnit.
                scout.bumps = 0;
                self.memory = MEMORY + 10;
                self.mode = Mode::Pursue;
                self.facing = facing(self.target);
            } else if self.memory > 0 {
                self.memory -= 1;
                if self.memory % 10 == 1 {
                    self.target +=
                        vec2(fastrand::f32() - 0.5, fastrand::f32() - 0.5) * (80. / TILE);
                    located = true;
                }
            }
            if located {
                scout.range_squared = Some(self.target.distance_squared(top));
            }
            self.velocity +=
                scout.thrust(self.target - observer.center, self.mode, stats.acceleration);
        }
        if scout.model == Model::Laser {
            self.facing = facing(self.target);
        }
        // UnitDron resolves turnX after sight and aim, once per control tick.
        if let Some(side) = self.wall.take() {
            self.facing = side.away();
            if self.mode == Mode::Idle {
                self.target.x = body.feet.x + self.facing * (400. / TILE);
            }
            if let Some(point) = scout.detour(top, self.target, self.facing) {
                // setCel(null, ...) clears the lock. A committed burst
                // finishes at the search point without acquiring a new unit.
                self.tracking = false;
                self.target = point;
            }
        }
        machine::vertical_turn(stats.rig, &mut self.vertical_wall, &mut self.velocity.y);
    }

    pub(super) fn break_away(&mut self) {
        if let Some(Pilot::Scout(scout)) = self.drone.as_deref_mut().map(|d| &mut d.pilot) {
            self.target.y -= 20. / TILE;
            self.decision = fastrand::u8(20..40);
            scout.retreating = true;
        }
    }

    fn carrier_step(
        &mut self,
        state: &mut Carrier,
        species: &Species,
        body: &Body,
        context: &mut raider::Context,
        hp: f32,
    ) {
        let shooter = self.shooter();
        let stats = &species.stats;
        let obj = &body.room.objects[context.source];
        state.age = state.age.wrapping_add(1);
        if state.age % 10 == 1 {
            self.tracking = true;
            (self.target, self.aimed_at_pet) = context.boss_target(body.room, stats, 0.2);
        }
        self.facing = (self.target.x - body.feet.x).signum();
        let distance = state.previous_target.distance_squared(body.feet) * TILE * TILE;
        state.previous_target = context.actor.feet;
        let force = stats.acceleration * (distance / 1000.).min(1.) * SPEED;
        self.velocity += flight::steer(state.previous_target - body.feet, force);
        let limit = stats.walk
            * (2. - hp / obj.full_health())
            * (1. - (state.age as f32 / 12.).sin() * 0.3)
            * if context.actor.flying() { 1.6 } else { 1. };
        self.velocity = self.velocity.clamp_length_max(limit * SPEED);
        if distance < 1000. {
            self.velocity *= 0.8;
        }
        let origin = body.feet + Vec2::Y * body.size.y * 0.5;
        state.rocket = state.rocket.saturating_sub(1);
        state.reload = state.reload.saturating_sub(1);
        state.attack = state.attack.saturating_sub(1);
        if state.attack == 0 {
            state.attack = fastrand::u16(40..100);
            if !fastrand::bool() {
                state.salvo = 3;
            } else if state.rocket == 0 {
                let spec = &species.projectiles[0];
                flight::Volley::primary(species, shooter).launch(
                    &mut self.demask,
                    context.commands,
                    context.journey.at,
                    origin,
                    (self.target - origin).normalize_or_zero(),
                    true,
                );
                state.rocket = spec.delay;
            }
        }
        if state.salvo > 0 && state.reload == 0 {
            let spec = &species.projectiles[1];
            // The type-zero primary receives the level bonus instead of
            // raising owner.weaponSkill for the secondary WThrow action.
            flight::throw_sticky(
                context.commands,
                context.journey.at,
                [origin, self.target],
                (1, spec),
                (stats.skill, self.level.value),
                0.,
                self.level.primary(),
            );
            state.reload = spec.delay;
            state.salvo -= 1;
        }
        state.launch = state.launch.saturating_sub(1);
        if state.launch == 0 {
            context.commands.write_message(nest::Hatch::Escort(
                context.source,
                origin,
                stats.faction_for(obj),
            ));
        }
    }

    /// UnitDron.udarBullet shares a 45-frame sidestep cooldown across
    /// contact swings and incoming projectiles.
    pub(crate) fn evade(&mut self, stats: &Stats, direction: Vec2, attack: Incoming) -> bool {
        let Some(Pilot::Scout(scout)) = self.drone.as_deref_mut().map(|d| &mut d.pilot) else {
            return false;
        };
        if scout.model != Model::Spark || scout.dodge > 0 || !attack.dodgeable(fastrand::f32()) {
            return false;
        }
        let cap = if self.mode == Mode::Idle {
            stats.walk
        } else {
            stats.run
        };
        let side = if fastrand::bool() { 1. } else { -1. };
        // Obj.norma caps the perpendicular bullet velocity. A slow
        // projectile cannot give the scout a full-speed dodge impulse.
        let impulse = match attack {
            Incoming::Flight { speed } => speed.min(cap * 3.),
            _ => cap * 3.,
        };
        self.velocity += direction.perp() * (side * impulse * SPEED);
        scout.dodge = 45;
        true
    }
}

pub(crate) enum Incoming {
    Locked,
    Flight { speed: f32 },
    Swing { rapid: f32 },
}

impl Incoming {
    fn dodgeable(&self, roll: f32) -> bool {
        match self {
            Self::Locked => false,
            // Speed in source pixels/frame. WClub checks the base motion
            // period here, before stance and skill adjust animation speed.
            Self::Flight { speed } => roll >= speed / 300.,
            Self::Swing { rapid } => roll >= 6. / rapid,
        }
    }
}

#[test]
#[ignore = "requires compiled creature data"]
fn committed_scout_bursts_finish_after_losing_sight() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    for (id, model, shots) in [
        ("dron2", Model::Plasma, &[0, 5, 10][..]),
        ("dron3", Model::Spark, &[0, 5, 10][..]),
        ("dront", Model::Interceptor(0), &[0][..]),
    ] {
        let spec = &data.entries[id].projectiles[0];
        let mut scout = Scout::new(model);
        let mut recovery = 0;
        let fired: Vec<_> = (0..20)
            .filter(|&frame| scout.cycle(spec, &mut recovery, frame == 0, Vec2::X))
            .collect();
        assert_eq!(fired, shots);
    }
    let laser = &data.entries["dron1"].projectiles[0];
    let mut scout = Scout::new(Model::Laser);
    let mut recovery = 0;
    for frame in 1..=24 {
        let shot = scout.cycle(laser, &mut recovery, frame <= 9, Vec2::Y);
        assert_eq!(shot, (9..=23).contains(&frame));
        assert!((scout.weapon.aim.to_angle().to_degrees() - frame as f32).abs() < 0.001);
    }
}

#[test]
fn scouts_distinguish_patrol_waypoints_from_measured_detours() {
    let waypoint = Vec2::X * (400. / TILE);
    let near = Vec2::X * (0.5 / TILE);
    for model in [
        Model::Laser,
        Model::Plasma,
        Model::Spark,
        Model::Interceptor(0),
    ] {
        let mut scout = Scout::new(model);
        scout.range_squared = Some(0.);
        assert_eq!(scout.thrust(near, Mode::Idle, 2.), near * REFERENCE_HZ);
        let phase = scout.phase;
        for _ in 0..5 {
            assert!(scout.detour(Vec2::ZERO, waypoint, -1.).is_none());
        }
        assert!(scout.thrust(waypoint, Mode::Idle, 2.).x > 0.);
        assert_eq!(scout.phase, phase);
        let next = scout.detour(Vec2::ZERO, waypoint, -1.).unwrap();
        assert!(next.x < waypoint.x && next.length_squared() > REACH_SQUARED);
        let _ = scout.thrust(next, Mode::Pursue, 2.);
        assert_eq!(
            scout.phase != phase,
            matches!(model, Model::Laser | Model::Spark)
        );
    }
}

#[test]
fn spark_scout_dodges_slow_unlocked_attacks_only() {
    assert!(!Incoming::Locked.dodgeable(0.99));
    assert!(!Incoming::Flight { speed: 300. }.dodgeable(0.99));
    assert!(Incoming::Flight { speed: 150. }.dodgeable(0.5));
    assert!(!Incoming::Swing { rapid: 6. }.dodgeable(0.99));
    assert!(Incoming::Swing { rapid: 12. }.dodgeable(0.5));
}
