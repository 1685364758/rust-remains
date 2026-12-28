//! The core guardian's independent movement, telegraphs and half-health phase.
//! These timers run once per actor update, never once per rendered frame.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Travel,
    Warn,
    Attack,
}

#[derive(Clone, Copy, PartialEq)]
enum Pattern {
    Sweep,
    Stream,
    Shower,
    Mist,
}

impl Pattern {
    fn model(self, enhanced: bool) -> &'static str {
        match self {
            Self::Sweep => "robomlau2",
            Self::Stream if enhanced => "robogatp2",
            Self::Stream => "robogatp",
            Self::Shower => "roboplagr",
            Self::Mist => "robogas",
        }
    }
}

#[derive(Clone)]
pub(super) struct Ultra {
    phase: Phase,
    ticks: u16,
    pattern: Pattern,
    cooldown: [u16; 4],
    waypoint: usize,
    turn: u8,
    pub(super) stream_aim: Vec2,
    enhanced: bool,
    threshold: f32,
    capacity: f32,
    active_capacity: f32,
    recharge: u16,
    campaign: i8,
    shower_angle: f32,
    field: f32,
    pub(super) field_frame: u8,
}

impl Ultra {
    pub(super) fn attacking(&self) -> bool {
        self.phase == Phase::Attack
    }

    // The boss navigates by five scripted waypoints in the arena, in the
    // source's top-down tile coordinates. Tile collision still applies.
    const PATH: [(f32, f32); 5] = [(10., 7.), (37., 7.), (24., 13.), (7., 18.), (40., 18.)];

    fn capacity(level: level::Level) -> f32 {
        500. * (1. + 0.12 * level.value) * level.boss_factor()
    }

    pub(super) fn new(obj: &crate::room::Object) -> Self {
        let actor = obj.actor.as_ref();
        let level = level::Level::for_object(obj);
        let threshold = obj.full_health() * 0.5;
        Self {
            phase: Phase::Idle,
            ticks: 80,
            pattern: Pattern::Sweep,
            cooldown: [0; 4],
            waypoint: 3,
            turn: 15,
            stream_aim: Vec2::X,
            // Re-entering below half health must not grant the one-time
            // transition shield on every visit.
            enhanced: obj.hp < threshold,
            threshold,
            capacity: Self::capacity(level),
            active_capacity: 0.,
            recharge: 300,
            campaign: actor.map_or(0, |a| a.campaign),
            shower_angle: 0.,
            field: 0.,
            field_frame: 0,
        }
    }

    #[cfg(feature = "client")]
    pub(super) fn rescale(&mut self, obj: &crate::room::Object, level: level::Level) {
        let capacity = Self::capacity(level);
        let ratio = capacity / self.capacity;
        self.active_capacity *= ratio;
        self.field *= ratio;
        self.capacity = capacity;
        self.threshold = obj.full_health() * 0.5;
        self.campaign = obj.actor.as_ref().map_or(0, |a| a.campaign);
    }

    pub(super) fn reenter(&mut self, health: f32) {
        self.phase = Phase::Idle;
        if health > self.threshold {
            self.enhanced = false;
        }
    }

    fn raise_field(&mut self, enhanced: bool) {
        self.active_capacity = self.capacity * if enhanced { 4. } else { 1. };
        self.field = self.active_capacity;
        self.recharge = if enhanced { 2000 } else { 1000 };
    }

    /// The two guns track together, but the second gun starts ready.
    /// UnitBossUltra checks half health after its attack for this frame.
    fn upgrade(&mut self, hp: f32) -> bool {
        if self.enhanced || hp >= self.threshold {
            return false;
        }
        self.enhanced = true;
        self.raise_field(true);
        self.cooldown[Pattern::Stream as usize] = 0;
        true
    }

    fn transition(&mut self, body: &Body, target: Vec2, hp: f32) {
        self.recharge = self.recharge.saturating_sub(1);
        if self.ticks > 0 {
            self.ticks -= 1;
            return;
        }
        if self.phase == Phase::Idle || self.phase == Phase::Attack && self.pattern != Pattern::Mist
        {
            let point = fastrand::usize(..Self::PATH.len());
            self.waypoint = (point + usize::from(point == self.waypoint)) % Self::PATH.len();
            self.phase = Phase::Travel;
            self.ticks = 60;
            if self.field <= 0.
                && self.recharge == 0
                && (self.campaign == 2 || self.campaign == 1 && hp < self.threshold)
            {
                self.raise_field(false);
            }
        } else if self.phase == Phase::Warn {
            self.phase = Phase::Attack;
            self.ticks = match self.pattern {
                Pattern::Sweep => 80,
                Pattern::Stream => fastrand::u16(150..250),
                Pattern::Shower => 120,
                Pattern::Mist => 60,
            };
        } else {
            self.phase = Phase::Warn;
            let rows = body.room.rows as f32;
            self.pattern =
                if body.feet.y > rows - 17. && target.y < rows - 16. && fastrand::f32() < 0.33 {
                    Pattern::Shower
                } else if self.pattern != Pattern::Mist && fastrand::f32() < 0.33 {
                    Pattern::Mist
                } else if fastrand::bool() {
                    Pattern::Sweep
                } else {
                    Pattern::Stream
                };
            self.ticks = match self.pattern {
                Pattern::Shower => 5,
                Pattern::Mist => 15,
                _ => 30,
            };
        }
    }

    #[cfg(feature = "client")]
    fn warn(&self, source: Entity, target: Vec2, commands: &mut Commands) {
        if self.ticks % 5 != 1 {
            return;
        }
        let (name, width, height) = match self.pattern {
            Pattern::Sweep => ("laser", 100., 50.),
            Pattern::Stream => ("plasma", 50., 20.),
            Pattern::Mist => ("spark", 100., 50.),
            Pattern::Shower => return,
        };
        let offset = vec2((fastrand::f32() - 0.5) * width, fastrand::f32() * height);
        commands.write_message(view::StatusParticle {
            source,
            position: target + offset / TILE,
            name,
        });
    }
}

impl Brain {
    #[cfg(feature = "client")]
    pub(crate) fn field_health(&self) -> Option<(f32, f32)> {
        if let Some(state) = &self.ultra {
            (state.field > 0.).then_some((state.field, state.active_capacity))
        } else {
            self.wings.as_ref()?.field_health(self.level.value)
        }
    }

    /// The field loses the full incoming value. Its rating then stacks
    /// with body armor before a single penetration check.
    pub(super) fn shield(&mut self, amount: f32, kind: u8, periodic: bool) -> (f32, f32) {
        let Some(guard) = self.ultra.as_mut().filter(|g| g.field > 0.) else {
            return (amount, 0.);
        };
        let incoming = if kind == 8 { amount * 0.2 } else { amount };
        if !periodic {
            guard.field = (guard.field - incoming).max(0.);
        }
        (incoming, 15.)
    }

    pub(super) fn ultra_step(
        &mut self,
        body: &Body,
        species: &Species,
        (_source, hp): (Entity, f32),
        target: Vec2,
        journey: &mut crate::play::Journey,
        commands: &mut Commands,
    ) -> bool {
        let stream = |enhanced| {
            species
                .projectiles
                .iter()
                .position(|p| p.model == Pattern::Stream.model(enhanced))
        };
        if self.projectile.is_none() {
            self.projectile = stream(self.ultra.as_ref().unwrap().enhanced);
        }
        let contact = self.ultra_action(body, species, (_source, hp), target, journey, commands);
        let state = self.ultra.as_mut().unwrap();
        if state.upgrade(hp) {
            self.projectile = stream(true);
            self.combat.recovery = 0;
        }
        if state.field > 0. {
            state.field_frame = state.field_frame.saturating_add(1);
        } else if state.field_frame > 0 {
            state.field_frame = 0;
            #[cfg(feature = "client")]
            for _ in 0..12 {
                let offset = vec2(fastrand::f32() * 2. - 1., fastrand::f32() * 2. - 0.5);
                commands.write_message(view::StatusParticle {
                    source: _source,
                    position: body.feet + offset * (100. / TILE),
                    name: "pole",
                });
            }
        }
        contact
    }

    fn ultra_action(
        &mut self,
        body: &Body,
        species: &Species,
        (_source, hp): (Entity, f32),
        target: Vec2,
        journey: &mut crate::play::Journey,
        commands: &mut Commands,
    ) -> bool {
        let shooter = self.shooter();
        let state = self.ultra.as_mut().unwrap();
        self.combat.recovery = self.combat.recovery.saturating_sub(1);
        for ticks in &mut state.cooldown {
            *ticks = ticks.saturating_sub(1);
        }
        if body.lifted {
            return false;
        }
        if !body.wet && self.thrown == 0 {
            flight::air_drag(&mut self.velocity, species.stats.walk, species.stats.brake);
        }
        state.transition(body, self.target, hp);
        if state.phase == Phase::Idle {
            self.target = target;
            return false;
        }
        self.tracking = true;
        if (state.phase == Phase::Travel || state.pattern == Pattern::Stream)
            && state.ticks % 10 == 1
            || state.phase == Phase::Warn && state.pattern == Pattern::Sweep && state.ticks == 30
        {
            self.target = target;
            journey.spotted(species.stats.combat_track.as_ref());
        }
        if state.phase == Phase::Travel {
            let (x, y) = Ultra::PATH[state.waypoint];
            let delta = vec2(x + 0.5, body.room.rows as f32 - y - 1.) - body.feet;
            let distance2 = delta.length_squared() * TILE * TILE;
            let speed = species.stats.acceleration * SPEED * (distance2 / 10000.).min(1.);
            self.velocity += flight::steer(delta, speed);
            if distance2 < 1000. {
                self.velocity *= 0.8;
            }
        } else {
            self.velocity *= 0.7;
        }
        if state.phase != Phase::Attack || state.pattern != Pattern::Shower {
            let direction = (self.target.x - body.feet.x).signum();
            if direction != self.facing {
                state.turn -= 1;
                if state.turn == 0 {
                    self.facing = direction;
                    state.turn = 15;
                }
            } else {
                state.turn = 15;
            }
        }
        #[cfg(feature = "client")]
        if state.phase == Phase::Warn {
            state.warn(_source, self.target, commands);
        }
        let origin = species.stats.rig.mount_origin(body.feet, body.size.y);
        // A fixed weapon aims into the current facing hemisphere. Crossing
        // behind the guardian costs it a body turn, then a barrel sweep.
        let mut delta = self.target - origin;
        delta.x = delta.x.abs() * self.facing;
        if let Some(index) = self.projectile {
            state.stream_aim =
                barrel::rotate(state.stream_aim, delta, species.projectiles[index].turn);
        }
        if state.phase == Phase::Attack {
            // UnitBossUltra increments forceRot on all shower frames, even
            // during cooldown. The successive releases sweep a full circle.
            if state.pattern == Pattern::Shower {
                state.shower_angle += 0.1;
            }
            let cooldown = &mut state.cooldown[state.pattern as usize];
            let streaming = state.pattern == Pattern::Stream;
            if (streaming || *cooldown == 0)
                && let Some(variant) = species
                    .projectiles
                    .iter()
                    .position(|p| p.model == state.pattern.model(state.enhanced))
            {
                let spec = &species.projectiles[variant];
                // Both plasma guns hold one voice between their four-frame shots.
                if streaming {
                    commands.write_message(SpatialCue(Cue(spec.sound.clone(), 1.), origin));
                }
                if *cooldown == 0 {
                    let dir = match state.pattern {
                        Pattern::Shower => Vec2::from_angle(-state.shower_angle),
                        Pattern::Stream => state.stream_aim,
                        _ => delta.normalize_or_zero(),
                    };
                    flight::cast(
                        commands,
                        journey.at,
                        origin,
                        dir,
                        (variant, species),
                        (shooter, &mut self.demask),
                        !streaming,
                    );
                    *cooldown = spec.delay;
                    if streaming {
                        self.combat.recovery = spec.delay;
                    }
                }
            }
            return self.target.distance_squared(body.feet) < (100. / TILE).powi(2)
                && fastrand::f32() < 0.1;
        }
        state.phase == Phase::Travel
    }
}

#[test]
#[ignore = "requires compiled research and core regions"]
fn revisiting_bosses_resets_the_phase_without_restarting_the_encounter() {
    use crate::room::Region;
    let lands: BTreeMap<String, Vec<u8>> = crate::content::test_game().decode("lands").unwrap();
    for (land, id) in [("nio", "bossraider"), ("core", "bossultra")] {
        let region: Region = postcard::from_bytes(&lands[land]).unwrap();
        let obj = region
            .rooms
            .values()
            .flat_map(|r| &r.objects)
            .find(|o| o.id == id)
            .unwrap();
        let mut brain = Brain {
            velocity: Vec2::X,
            mode: Mode::Pursue,
            ..default()
        };
        let initial = Vec2::from(obj.center);
        let mut position = Position(initial + Vec2::X);
        if land == "core" {
            let mut guardian = Ultra::new(obj);
            guardian.phase = Phase::Attack;
            guardian.ticks = 12;
            guardian.cooldown[Pattern::Stream as usize] = 3;
            assert!(!guardian.upgrade(guardian.threshold));
            assert!(guardian.upgrade(guardian.threshold - 1.));
            assert_eq!(guardian.cooldown[Pattern::Stream as usize], 0);
            assert_eq!(guardian.field, 4. * guardian.capacity);
            guardian.field = 37.;
            brain.ultra = Some(Box::new(guardian));
        }
        brain.reenter_boss(obj, &mut position, obj.hp * 0.4);
        assert!(brain.mode == Mode::Idle);
        if let Some(mut guardian) = brain.ultra {
            assert_eq!(position.0, initial + Vec2::X);
            assert!(guardian.phase == Phase::Idle && guardian.enhanced);
            assert!(!guardian.upgrade(guardian.threshold - 1.));
            assert_eq!((guardian.ticks, guardian.field), (12, 37.));
        } else {
            assert_eq!(position.0, initial);
            assert_eq!(brain.velocity, Vec2::ZERO);
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled guardian"]
fn difficulty_change_keeps_the_active_shield_fraction_and_phase() {
    let lands: BTreeMap<String, Vec<u8>> = crate::content::test_game().decode("lands").unwrap();
    let region: crate::room::Region = postcard::from_bytes(&lands["core"]).unwrap();
    let mut obj = region
        .rooms
        .into_values()
        .flat_map(|r| r.objects)
        .find(|o| o.id == "bossultra")
        .unwrap();
    obj.initialize_unit(None);
    let mut guardian = Ultra::new(&obj);
    guardian.raise_field(true);
    guardian.field *= 0.25;
    let old = guardian.capacity;
    obj.change_difficulty(2).unwrap();
    guardian.rescale(&obj, level::Level::for_object(&obj));
    assert!(guardian.capacity > old);
    assert_eq!(guardian.active_capacity, guardian.capacity * 4.);
    assert_eq!(guardian.field, guardian.active_capacity * 0.25);
    assert_eq!(guardian.threshold, obj.full_health() * 0.5);
}
