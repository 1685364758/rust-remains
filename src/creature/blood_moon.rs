//! UnitBossAlicorn and its summoned apparitions. Decisions use the actor
//! clock. The movement solver and box physics keep their finer fixed step.
use super::grip::{Battle, Caster, Grip};
use super::*;
use crate::room::Object;

pub(super) const RING: u8 = 6;
const WAYPOINTS: [(u8, u8); 7] = [
    (24, 5),
    (8, 7),
    (40, 7),
    (7, 11),
    (42, 11),
    (11, 15),
    (38, 15),
];

impl Object {
    pub(crate) fn is_blood_moon(&self) -> bool {
        self.kind == Kind::Creature && self.id == "bossalicorn"
    }

    fn blade_owner(&self) -> Option<(&str, u8)> {
        if !self.summoned || self.id != "scythe" {
            return None;
        }
        let (source, slot) = self.code.rsplit_once("/scythe/")?;
        Some((source, slot.parse().ok()?))
    }

    pub(crate) fn bound_blade(&self) -> bool {
        self.blade_owner().is_some_and(|(_, slot)| slot < RING)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Arrive,
    Prepare,
    Attack,
}

#[derive(Clone, Copy, PartialEq)]
enum Pattern {
    Lightning,
    Blade,
    Psychic,
    Lift,
    Vanish,
    Ray,
}

impl Pattern {
    fn roll(campaign: i8) -> Self {
        let primary = [
            Self::Lightning,
            Self::Blade,
            Self::Psychic,
            Self::Lift,
            Self::Vanish,
        ];
        let choice = primary[fastrand::usize(..primary.len())];
        if campaign > 0 && fastrand::f32() < f32::from(campaign) * 0.1 {
            Self::Ray
        } else {
            choice
        }
    }

    /// Constructor order, verified when the content is built.
    fn projectile(self) -> Option<usize> {
        match self {
            Self::Lightning => Some(0),
            Self::Blade => Some(1),
            Self::Psychic => Some(2),
            Self::Ray => Some(3),
            Self::Lift | Self::Vanish => None,
        }
    }

    fn attack_ticks(self) -> u16 {
        match self {
            Self::Lift => 30,
            Self::Vanish => 120,
            Self::Ray => 75,
            _ => fastrand::u16(50..150),
        }
    }
}

#[derive(Clone)]
pub(super) struct Moon {
    phase: Phase,
    ticks: u16,
    point: usize,
    pattern: Pattern,
    turn: u8,
    takeoff: u8,
    pub(super) flying: bool,
    drift: f32,
    pub(super) grip: Option<Grip>,
    cooldown: [u16; 4],
    pub(super) field_frame: u8,
    pub(super) cast_frame: u8,
    pub(super) cast_direction: Vec2,
}

impl Moon {
    pub(super) fn new(broken: bool) -> Self {
        Self {
            phase: Phase::Idle,
            ticks: 80,
            point: 3,
            pattern: Pattern::Lightning,
            turn: 15,
            takeoff: 3,
            flying: false,
            drift: 0.,
            grip: None,
            cooldown: [0; 4],
            field_frame: if broken { u8::MAX } else { 0 },
            cast_frame: 0,
            cast_direction: Vec2::X,
        }
    }

    pub(super) fn reenter(&mut self, broken: bool) {
        self.phase = Phase::Idle;
        self.grip = None;
        self.field_frame = if broken { u8::MAX } else { 0 };
        self.cast_frame = 0;
    }

    fn shift(&mut self, pick: usize, rows: i32) -> Vec2 {
        self.point = (pick + usize::from(pick == self.point)) % WAYPOINTS.len();
        let (x, y) = WAYPOINTS[self.point];
        vec2(f32::from(x) + 0.5, rows as f32 - f32::from(y) - 1.)
    }

    pub(super) fn interrupt(&mut self, commands: &mut Commands) {
        Grip::release(self.grip.take(), commands);
        self.cast_frame = 0;
    }

    pub(super) fn break_field(&mut self, hp: &mut Health, full: f32) -> bool {
        if self.field_frame != 0 {
            return false;
        }
        // UnitBossAlicorn.die restores nearly a full life and returns
        // without sending the normal death, quest, loot or experience events.
        self.field_frame = 1;
        hp.0 = full - 0.1;
        self.phase = Phase::Idle;
        self.ticks = 10;
        self.cast_frame = 0;
        true
    }

    pub(super) fn summoning(&self) -> bool {
        self.phase != Phase::Idle && self.pattern == Pattern::Vanish
    }

    fn emits(&self) -> bool {
        self.summoning() && self.phase == Phase::Attack && self.ticks % 30 == 1
    }

    fn float(&mut self, velocity: &mut Vec2, grounded: bool) {
        if !grounded && !self.flying {
            self.takeoff = self.takeoff.saturating_sub(1);
            self.flying = self.takeoff == 0;
        } else {
            self.takeoff = 3;
        }
        if self.flying {
            self.drift += 0.0726;
            let (x, y) = self.drift.sin_cos();
            *velocity = *velocity * 0.9 + vec2(x, -y) * (2. * SPEED);
        }
    }

    fn aim(&mut self, delta: f32, facing: &mut f32) {
        let side = if delta > 0. { 1. } else { -1. };
        if side != *facing {
            self.turn -= 1;
            if self.turn > 0 {
                return;
            }
            *facing = side;
        }
        self.turn = 15;
    }

    /// Weapon.setRot uses drot2 from the second charging frame onwards.
    /// Keep the orientation in world space, independent of the body's turn.
    fn track_spell(&mut self, delta: Vec2, degrees: f32) {
        let target = delta.normalize_or(self.cast_direction);
        self.cast_direction = if self.cast_frame == 0 || degrees <= 0. {
            target
        } else {
            let step = degrees.to_radians();
            let change = self.cast_direction.angle_to(target).clamp(-step, step);
            Vec2::from_angle(self.cast_direction.to_angle() + change)
        };
    }

    fn cast(
        &mut self,
        species: &Species,
        origin: Vec2,
        target: Vec2,
        shooter: (flight::Shooter, &mut Demask),
        battle: &mut Battle,
    ) {
        let Some(variant) = self.pattern.projectile() else {
            return;
        };
        let spec = &species.projectiles[variant];
        self.track_spell(target - origin, spec.tracking_turn);
        let channeling = self.pattern == Pattern::Ray;
        if channeling {
            // UnitBossAlicorn holds the trigger through both the charge and
            // the beam. The mixer releases the voice when those cues stop.
            battle
                .commands
                .write_message(SpatialCue(Cue(spec.sound.clone(), 1.), origin));
        }
        if self.cooldown[variant] > 0 {
            return;
        }
        if channeling {
            // The ray charges once per sequence before pulsing every tick.
            if self.cast_frame < spec.warmup {
                self.cast_frame += 1;
                return;
            }
        } else {
            self.cast_frame = 1;
        }
        flight::cast(
            battle.commands,
            battle.journey.scene.at,
            origin,
            self.cast_direction,
            (variant, species),
            shooter,
            !channeling,
        );
        self.cooldown[variant] = spec.delay;
    }
}

#[derive(Default)]
pub(super) struct Action {
    pub(super) destination: Option<Vec2>,
    pub(super) contact: bool,
}

impl Brain {
    pub(crate) fn warded(&self) -> bool {
        self.moon.as_ref().is_some_and(|moon| moon.field_frame == 0)
    }

    pub(super) fn moon_step(
        &mut self,
        body: &Body,
        species: &Species,
        battle: &mut Battle,
    ) -> Action {
        let origin = self.mount_pose(species, body.feet).grip;
        let shooter = self.shooter();
        let moon = self.moon.as_mut().expect("blood moon controller");
        if moon.field_frame > 0 {
            moon.field_frame = moon.field_frame.saturating_add(1);
        }
        self.stun = self.stun.saturating_sub(1);
        for delay in &mut moon.cooldown {
            *delay = delay.saturating_sub(1);
        }
        if moon.cast_frame > 0 && moon.pattern != Pattern::Ray {
            moon.cast_frame = if moon.cast_frame < 6 {
                moon.cast_frame + 1
            } else {
                0
            };
        }
        if moon.ticks > 0 {
            moon.ticks -= 1;
        } else {
            match moon.phase {
                Phase::Idle | Phase::Attack => {
                    moon.phase = Phase::Arrive;
                    moon.ticks = 30;
                    moon.cast_frame = 0;
                    moon.pattern = Pattern::roll(self.level.boss_campaign);
                    self.projectile = moon.pattern.projectile();
                    let feet = moon.shift(fastrand::usize(..WAYPOINTS.len()), body.room.rows);
                    let destination = feet + Vec2::Y * body.size.y * 0.5;
                    let tile = body
                        .room
                        .tile(feet.x.floor() as i32, (feet.y - 10. / TILE).floor() as i32);
                    self.velocity = Vec2::ZERO;
                    self.ground = None;
                    self.slope = 0;
                    moon.flying = !tile.solid && !tile.shelf;
                    moon.takeoff = 3;
                    self.tracking = true;
                    if moon.summoning() {
                        self.veil = veil::Veil::Cloaked(0);
                    }
                    #[cfg(feature = "client")]
                    {
                        battle.commands.write_message(view::StatusParticle {
                            source: battle.source,
                            position: body.feet + Vec2::Y * body.size.y * 0.5,
                            name: "telered",
                        });
                        if !moon.summoning() {
                            battle.commands.write_message(view::StatusParticle {
                                source: battle.source,
                                position: destination,
                                name: "teleport",
                            });
                        }
                    }
                    return Action {
                        destination: Some(destination),
                        contact: false,
                    };
                }
                Phase::Arrive => {
                    moon.phase = Phase::Prepare;
                    moon.ticks = match moon.pattern {
                        Pattern::Lift => {
                            moon.grip = Caster::Moon.acquire(battle, body, true);
                            if moon.grip.is_some() { 45 } else { 15 }
                        }
                        Pattern::Vanish => 20,
                        _ => 30,
                    };
                }
                Phase::Prepare => {
                    moon.phase = Phase::Attack;
                    moon.ticks = moon.pattern.attack_ticks();
                    if let Some(grip) = moon.grip.take() {
                        grip.launch(
                            battle,
                            body.room,
                            self.target,
                            self.facing,
                            species.stats.damage * self.level.contact(),
                        );
                    }
                }
            }
        }
        let hidden = moon.summoning() && battle.vitals.bonuses.value("infravis", 0.) == 0.;
        self.veil.conceal(hidden, false, false);
        if !body.lifted {
            moon.float(&mut self.velocity, self.ground.is_some());
        }
        if moon.phase == Phase::Idle {
            return Action::default();
        }
        if (moon.phase == Phase::Arrive
            || matches!(
                moon.pattern,
                Pattern::Lightning | Pattern::Blade | Pattern::Psychic
            ))
            && moon.ticks % 10 == 1
            || moon.phase == Phase::Attack && moon.pattern == Pattern::Ray
        {
            let chance = if matches!(moon.pattern, Pattern::Lightning | Pattern::Blade) {
                0.2
            } else {
                0.
            };
            (self.target, self.aimed_at_pet) = boss_target(
                body.room,
                (self.quarry, battle.player),
                battle.pet,
                chance,
                battle.journey,
                species.stats.combat_track.as_ref(),
            );
        }
        moon.aim(self.target.x - body.feet.x, &mut self.facing);
        if let Some(grip) = moon.grip.as_mut()
            && !grip.guide(battle, body, self.facing)
        {
            Grip::release(moon.grip.take(), battle.commands);
        }
        if moon.phase != Phase::Attack {
            return Action::default();
        }
        moon.cast(
            species,
            origin,
            self.target,
            (shooter, &mut self.demask),
            battle,
        );
        if moon.emits() {
            battle
                .commands
                .write_message(nest::Hatch::Pursue(battle.index));
        }
        Action {
            destination: None,
            contact: !moon.summoning()
                && self.target.distance_squared(body.feet) < (100. / TILE).powi(2)
                && fastrand::f32() < 0.1,
        }
    }
}

#[derive(Component)]
pub(super) struct Anchor;

/// UnitScythe has no terrain response. Only the initial target position
/// matters to an unbound blade; it does not home in on a running player.
#[derive(Component)]
pub(super) struct Blade {
    orbit: Option<Orbit>,
    direction: Vec2,
    age: u32,
    speed: f32,
    pub(super) scale: f32,
}

struct Orbit {
    owner: usize,
    angle: f32,
}

impl Orbit {
    fn new(owner: usize, slot: u8) -> Self {
        Self {
            owner,
            angle: std::f32::consts::TAU * f32::from(slot) / f32::from(RING),
        }
    }

    fn advance(&mut self, dt: f32) {
        self.angle = (self.angle + 0.05 * REFERENCE_HZ * dt) % std::f32::consts::TAU;
    }

    fn offset(&self) -> Vec2 {
        let (s, c) = self.angle.sin_cos();
        vec2(-s, c) * (200. / TILE)
    }
}

pub(super) fn blade_origin(room: &Room) -> Vec2 {
    vec2(
        (160. + fastrand::f32() * 1600.) / TILE,
        room.rows as f32 - (100. + fastrand::f32() * 500.) / TILE,
    )
}

impl Blade {
    pub(super) fn spawn(room: &Room, object: &Object) -> Self {
        let owner = object.blade_owner().and_then(|(code, slot)| {
            room.objects
                .iter()
                .position(|o| o.code == code && o.is_blood_moon())
                .map(|index| (index, slot))
        });
        let level =
            level::Level::for_object(owner.map_or(object, |(index, _)| &room.objects[index]));
        Self {
            orbit: owner
                .filter(|&(_, slot)| slot < RING)
                .map(|(owner, slot)| Orbit::new(owner, slot)),
            direction: Vec2::ZERO,
            age: 0,
            speed: 1.5 * SPEED,
            scale: 1. + level.value * 0.1,
        }
    }

    pub(super) fn step(&mut self, brain: &mut Brain, body: &Body, target: Vec2) -> bool {
        if self.age == 0 {
            self.direction = (target - body.feet).normalize_or(Vec2::NEG_Y);
        }
        self.age = self.age.saturating_add(1);
        brain.facing = 1.;
        brain.shock = 0;
        brain.stun = 0;
        brain.rotation -= (self.age.min(60) as f32 * 0.5).to_radians();
        if self.orbit.is_none() {
            self.speed *= 1.05;
            brain.velocity = self.direction * self.speed;
        }
        self.age > 60
    }

    pub(super) fn advance_orbit(&mut self, dt: f32) {
        if let Some(orbit) = &mut self.orbit {
            orbit.advance(dt);
        }
    }
}

type Anchors<'w, 's> = Query<
    'w,
    's,
    (&'static Prop, &'static Position, &'static Health),
    (With<Anchor>, Without<Blade>),
>;

pub(super) fn fly_blades(
    room: Res<Room>,
    time: Res<Time<Fixed>>,
    anchors: Anchors,
    mut blades: Query<(&Blade, &Prop, &mut Position, &mut Health, &mut Brain)>,
) {
    for (blade, prop, mut pos, mut hp, mut brain) in &mut blades {
        if !hp.alive() {
            continue;
        }
        let half = Vec2::Y * room.objects[prop.0].size[1] * 0.5;
        let next = if let Some(orbit) = &blade.orbit {
            anchors
                .iter()
                .find(|(p, _, _)| p.0 == orbit.owner)
                .filter(|(_, _, health)| health.alive())
                .map(|(_, at, _)| at.0 + orbit.offset() + half)
        } else {
            let to = pos.0 + brain.velocity * time.delta_secs();
            let feet = to - half;
            (feet.x > 0. && feet.x < room.columns as f32 && feet.y > 0. && to.y < room.rows as f32)
                .then_some(to)
        };
        if let Some(next) = next {
            if blade.age == 0 || pos.0.distance_squared(next) > (200. / TILE).powi(2) {
                brain.previous = next;
            }
            pos.0 = next;
        } else {
            // Leaving the arena or losing an owner is not a combat kill.
            hp.0 = 0.;
            brain.last_hp = 0.;
        }
    }
}

#[test]
fn ward_breaks_once_and_only_a_reset_rearms_it() {
    let mut boss = Moon::new(false);
    let mut hp = Health(25.);
    assert!(boss.break_field(&mut hp, 4500.));
    assert_eq!(hp.0, 4500. - 0.1);
    assert_eq!(boss.ticks, 10);
    boss.reenter(true);
    assert!(!boss.break_field(&mut hp, 4500.));
    boss.reenter(false);
    assert!(boss.break_field(&mut hp, 4500.));
}

#[test]
fn channeled_ray_tracks_the_short_arc_instead_of_snapping_across_a_turn() {
    let mut boss = Moon::new(true);
    let start = Vec2::from_angle(179_f32.to_radians());
    boss.track_spell(start, 1.);
    assert!(boss.cast_direction.abs_diff_eq(start, 1e-6));
    boss.cast_frame = 1;
    boss.track_spell(Vec2::from_angle(-175_f32.to_radians()), 1.);
    assert!(boss.cast_direction.abs_diff_eq(Vec2::NEG_X, 1e-5));
    boss.track_spell(Vec2::Y, 0.);
    assert_eq!(boss.cast_direction, Vec2::Y);
}

#[test]
fn vanished_phase_sends_four_free_blades_and_ring_has_six_distinct_slots() {
    let mut boss = Moon::new(false);
    boss.phase = Phase::Attack;
    boss.pattern = Pattern::Vanish;
    let mut sent = vec![];
    for left in (0..=boss.pattern.attack_ticks()).rev() {
        boss.ticks = left;
        if boss.emits() {
            sent.push(left);
        }
    }
    assert_eq!(sent, [91, 61, 31, 1]);
    let mut ring = std::array::from_fn::<_, { RING as usize }, _>(|i| Orbit::new(0, i as u8));
    for _ in 0..crate::SIMULATION_HZ {
        for orbit in &mut ring {
            let before = orbit.offset();
            orbit.advance(1. / crate::SIMULATION_HZ as f32);
            let pixels = before.distance(orbit.offset()) * TILE;
            assert!((pixels - 300. / crate::SIMULATION_HZ as f32).abs() < 0.001);
        }
    }
    for slot in 0..ring.len() {
        let a = ring[slot].offset();
        let b = ring[(slot + 1) % ring.len()].offset();
        assert!((a.length() - 200. / TILE).abs() < 0.0001);
        assert!((a.distance(b) - 200. / TILE).abs() < 0.0001);
    }
}
