//! UnitZombie's extra actions share the actor clock with the ordinary AI.
//! A ghoul acquires a target before telegraphing an action. The windup holds
//! that point so there is time to move away before the effect starts.
use super::veil::Veil;
use super::*;

mod movement;

const DIG_FRAMES: u8 = 24;
const BURIED_EAR: f32 = 0.2;

impl Veil {
    pub(super) fn buried_ear(&self) -> f32 {
        match self {
            Self::Listening => 1.8,
            Self::Sealed => 0.,
            _ => BURIED_EAR,
        }
    }

    pub(super) fn ambush_start(room: &Room, obj: &crate::room::Object, feet: Vec2) -> Option<Self> {
        let actor = obj.actor.as_ref()?;
        if actor.spawn_hp.is_some() || !room.supports_ambush(feet) {
            return None;
        }
        match actor.ai.as_str() {
            "dig" => Some(Self::Buried),
            "ambush" => {
                // Fixed residents retain both their authored code and their
                // selected species in the existing save. Reloading a room
                // must not roll a fresh ambush.
                let code = u64::from(crc32fast::hash(obj.code.as_bytes()));
                let species = u64::from(crc32fast::hash(obj.id.as_bytes()));
                crate::room::population::digs(actor.difficulty, code | (species << 32))
                    .then_some(Self::Buried)
            }
            "listen" => Some(Self::Listening),
            "wait_up" => {
                // On disk only the predecessor's death persists. Do not trap
                // an already released group underground when rebuilding it.
                let released = room.objects.iter().any(|source| source.hp <= 0. &&
                    source.on_die.iter().any(|e| matches!(e, crate::room::Effect::Raise(id) if *id == obj.uid || *id == obj.code)));
                (!released).then_some(Self::Sealed)
            }
            _ => None,
        }
    }
}

impl Brain {
    // UnitZombie.command bypasses the normal sound and sight tests.
    pub(crate) fn raise(&mut self, target: Vec2) {
        if matches!(self.veil, Veil::Sealed | Veil::Listening) {
            self.veil = Veil::Buried;
            self.dig(target);
        }
    }

    pub(super) fn dig(&mut self, target: Vec2) {
        if matches!(self.veil, Veil::Buried | Veil::Stirring | Veil::Listening) {
            self.target = target;
            self.notice_delay = 0;
            self.veil = Veil::Digging;
            self.decision = DIG_FRAMES;
            self.clip = Clip::Dig;
            self.frame = 0;
            self.cursor = 0.;
        }
    }

    /// UnitZombie.control states 5 and 6. A discovered player only triggers
    /// the rise on a decision boundary. An alarm starts the animation now.
    pub(super) fn advance_ambush(&mut self, room: &Room, feet: Vec2, size: Vec2) {
        let waiting = !matches!(self.veil, Veil::Digging);
        if waiting && !room.supports_ambush(feet) || !waiting && self.decision == 0 {
            if waiting && self.memory == 0 {
                self.target = feet + Vec2::X * (size.x * self.facing * 2.);
            }
            self.veil = Veil::None;
            self.mode = Mode::Pursue;
            self.memory = MEMORY + 10;
            self.decision = 30;
            self.clip = Clip::Stay;
            self.frame = 0;
            self.cursor = 0.;
            return;
        }
        // UnitZombie.control permits terrain destruction to expose these
        // bodies. Neither of them acquires a visible target underground.
        if matches!(self.veil, Veil::Sealed | Veil::Listening) {
            return;
        }
        if self.decision == 0 {
            if matches!(self.veil, Veil::Stirring) {
                self.dig(self.target);
            } else {
                self.decision = 30;
            }
        }
        if matches!(self.veil, Veil::Digging) {
            self.frame = usize::from(DIG_FRAMES - self.decision);
        }
        self.decision -= 1;
    }

    pub(super) fn ambush(
        &mut self,
        body: &Body,
        (observation, track): (f32, Option<&CombatTrack>),
        view: &mut Perception,
    ) {
        self.advance_ambush(body.room, body.feet, body.size);
        // Once sight has started combat, keep the last confirmed position
        // through this decision interval. Losing sight behind a wall must
        // not cancel the rise. Perception resumes during the dig itself.
        if self.decision % 10 == 1 && matches!(self.veil, Veil::Buried | Veil::Digging) {
            // The buried creature has zero height and can see behind it.
            let observer = Observer {
                delay: self.notice_delay,
                eye: body.feet + Vec2::X * (body.size.x * 0.25 * self.facing),
                center: body.feet,
                facing: None,
                vision: if self.memory == 0 { 0.7 } else { 1. },
                hearing: BURIED_EAR,
                scent_range: 0.,
                perception: observation + self.level.perception(),
            };
            let player = view.player;
            let (contact, alert) =
                view.senses
                    .find_target(body.room, player, view.bonuses, observer);
            self.tracking = contact == Detection::Seen;
            if self.tracking {
                if matches!(self.veil, Veil::Buried) {
                    self.veil = Veil::Stirring;
                }
                view.journey.spotted(self.quarry, track);
                self.target = player_target(body.room, player);
                self.memory = MEMORY + 10;
            } else {
                if contact == Detection::Heard {
                    self.target = heard_position(player);
                }
                self.memory = if alert {
                    MEMORY - 1
                } else {
                    self.memory.saturating_sub(1)
                };
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Leap(u8),
    Pull(Option<Entity>),
    Spit,
    Glow,
    Quake,
}

#[derive(Clone, Copy)]
enum Phase {
    Chase(u16),
    Windup(u8),
    Active(u8),
}

#[derive(Clone)]
pub(super) struct Power {
    kind: Kind,
    phase: Phase,
    target: Vec2,
    threshold: u16,
    preparation: u8,
    duration: u8,
}

impl Power {
    pub(super) fn new(code: u8, hero: bool) -> Option<Box<Self>> {
        let (kind, threshold, preparation, duration) = match code {
            1 => (Kind::Leap(30), 90, 30, 20),
            2 | 7 => (Kind::Pull(None), 120, 10, 50),
            3 | 4 => (Kind::Spit, 150, 18, 10),
            8 => (Kind::Spit, 120, 18, 10),
            9 => (Kind::Leap(40), 75, 30, 20),
            5 => (Kind::Glow, 140, 30, 45),
            6 => (Kind::Quake, 220, 15, 45),
            _ => return None,
        };
        Some(Box::new(Self {
            kind,
            phase: Phase::Chase(0),
            target: Vec2::ZERO,
            threshold: if hero { threshold * 3 / 5 } else { threshold },
            preparation,
            duration,
        }))
    }

    pub(super) fn clip(&self, species: &Species) -> Option<Clip> {
        let clip = match self.phase {
            Phase::Windup(_) => Clip::Pre,
            Phase::Active(_) => Clip::Super,
            _ => return None,
        };
        species.clips.contains_key(&clip).then_some(clip)
    }

    pub(super) fn leaping(&self) -> bool {
        matches!(self.kind, Kind::Leap(_)) && matches!(self.phase, Phase::Active(_))
    }

    // UnitZombie keeps teleUnit separately from the remembered position.
    // Alarm and sound can charge a cast without supplying a body to pull.
    fn observe(&mut self, seen: Option<Entity>, memory: u8) {
        if let Kind::Pull(target) = &mut self.kind
            && !matches!(self.phase, Phase::Active(_))
            && (seen.is_some() || memory < MEMORY + 5)
        {
            *target = seen;
        }
    }

    pub(super) fn pulling(&self, entity: Entity) -> bool {
        matches!(self.phase, Phase::Active(_))
            && matches!(self.kind, Kind::Pull(Some(target)) if target == entity)
    }

    fn finish(&mut self) {
        self.phase = Phase::Chase(0);
        if let Kind::Pull(target) = &mut self.kind {
            *target = None;
        }
    }

    // An existing superSila2 keeps expiring even when the player leaves.
    // Only the active controller may start a new cast.
    fn tick_active(&mut self) -> bool {
        let Phase::Active(left) = self.phase else {
            return false;
        };
        if left > 1 {
            self.phase = Phase::Active(left - 1);
            return false;
        }
        self.finish();
        true
    }

    // UnitZombie.findSuper searches the left pair of free tiles first.
    // Y points up here, so the bottom of the target row is y, not y + 1.
    fn aim(&self, body: &Body, target: Vec2) -> Vec2 {
        let leap = matches!(self.kind, Kind::Leap(_));
        if !leap && !matches!(self.kind, Kind::Pull(_)) {
            return target;
        }
        if target.y - body.feet.y <= 120. / TILE {
            return if leap { target } else { body.feet };
        }
        let x = target.x.floor() as i32;
        let y = (target.y - 40. / TILE).ceil() as i32 - 1;
        let open = |column| !body.room.tile(column, y).solid;
        for offset in [0, 1, -1, -2, 2, 3] {
            if open(x + offset - 1) && open(x + offset) {
                let height = if leap {
                    y as f32 - body.size.y
                } else {
                    target.y - 70. / TILE
                };
                return vec2((x + offset) as f32, height);
            }
        }
        body.feet
    }

    /// UnitZombie tests the bite first. Only a miss rolls the alternate
    /// chance, and either outcome can spend charge at most once this frame.
    pub(super) fn after_attack(&mut self, connected: bool) {
        if let Phase::Chase(charge) = &mut self.phase
            && *charge > 80
            && (connected || fastrand::f32() < 0.2)
        {
            *charge -= 25;
        }
    }
}

impl Brain {
    pub(super) fn rise(&mut self, center: Vec2, hp: f32, code: u8) {
        self.previous = center;
        self.last_hp = hp;
        self.killed_by_rival = false;
        self.decision = 30;
        self.power = Power::new(code, false);
        if let Some(power) = &mut self.power {
            power.threshold = 120;
        }
    }

    pub(crate) fn expire_offscreen_power(&mut self) {
        if let Some(power) = &mut self.power {
            if self.stun > 0 {
                power.finish();
            } else {
                power.tick_active();
            }
        }
    }

    pub(crate) fn radiation(&self) -> Option<(f32, f32)> {
        let power = self.power.as_ref().filter(|p| p.kind == Kind::Glow)?;
        Some(if let Phase::Active(left) = power.phase {
            (
                1. + (19. + self.level.value) * f32::from(left) / f32::from(power.duration),
                1200.,
            )
        } else {
            (1., 120.)
        })
    }

    /// A power in progress overrides ordinary pursuit. It still uses the
    /// same near-target window for contact as a running ghoul.
    pub(super) fn ghoul_step(
        &mut self,
        body: &Body,
        species: &Species,
        battle: &mut grip::Battle,
        senses: &mut Senses,
        population: &mut opponents::Population,
    ) -> Option<bool> {
        // The last scan is at aiTCh == 1, after decrementing the windup.
        // State 7 freezes that result until superSilaVse.
        if self.stun == 0
            && let Some(Power {
                kind: Kind::Pull(_),
                phase: Phase::Windup(2),
                ..
            }) = self.power.as_deref()
        {
            let mut observer =
                body.observer(&species.stats, self.facing, self.level, self.notice_delay);
            observer.vision = 1.;
            self.scan_ground(
                species,
                body,
                observer,
                &mut Perception {
                    player: battle.player,
                    bonuses: &battle.vitals.bonuses,
                    senses,
                    population,
                    journey: battle.journey,
                },
            );
        }
        let delta = self.target - (body.feet + Vec2::Y * body.size.y);
        let in_range = self.in_ghoul_range(&species.stats, delta);
        let shooter = self.shooter();
        let power = self.power.as_mut()?;
        // UnitZombie.control sets shok during levitation, but only
        // stun interrupts the windup or a power already in progress.
        if self.stun > 0 {
            power.finish();
            return None;
        }
        power.observe(
            self.tracking.then_some(self.rival.unwrap_or(battle.avatar)),
            self.memory,
        );
        let room = battle.journey.scene.at;
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        let origin = body.feet + vec2(self.facing * 30. / TILE, body.size.y * 0.8);
        self.emission = self.emission.saturating_sub(1);
        if in_range {
            // The necromancer can fire independently of its pull animation.
            if species.stats.ghoul_power == 7
                && self.emission == 0
                && fastrand::f32() < 0.1
                && let Some(spec) = species.projectiles.first()
            {
                let dir = (self.target - origin).normalize_or_zero();
                flight::cast(
                    battle.commands,
                    room,
                    origin,
                    dir,
                    (0, species),
                    (shooter, &mut self.demask),
                    true,
                );
                self.emission = spec.delay.min(u16::from(u8::MAX)) as u8;
            }
        }
        match power.phase {
            Phase::Chase(ref mut charge) => {
                if self.memory == 0 {
                    *charge = 0;
                } else if self.mode == Mode::Pursue {
                    *charge += 1;
                }
                if *charge <= power.threshold {
                    return None;
                }
                power.phase = Phase::Windup(power.preparation);
                power.target = power.aim(body, self.target);
            }
            Phase::Windup(left) if left > 1 => power.phase = Phase::Windup(left - 1),
            Phase::Windup(_) => {
                let mut duration = power.duration;
                match power.kind {
                    Kind::Leap(speed) if self.ground.is_some() && power.target != body.feet => {
                        let speed = f32::from(speed);
                        let delta = power.target - body.feet;
                        self.velocity = delta.normalize_or_zero() * (speed * SPEED);
                        duration =
                            ((delta.length() * TILE / speed).round() as u8).clamp(1, duration);
                    }
                    Kind::Spit => {
                        if !species.projectiles.is_empty() {
                            let dir = (power.target - origin).normalize_or_zero();
                            flight::cast(
                                battle.commands,
                                room,
                                origin,
                                dir,
                                (0, species),
                                (shooter, &mut self.demask),
                                true,
                            );
                        }
                    }
                    Kind::Glow => {
                        battle.commands.write_message(Wave {
                            center,
                            heal: 30. * (1. + self.level.value * 0.16),
                        });
                    }
                    _ => (),
                }
                power.phase = Phase::Active(duration);
            }
            Phase::Active(_) => {
                if power.tick_active() {
                    self.mode = Mode::Pursue;
                    self.decision = fastrand::u8(50..100);
                    return None;
                }
            }
        }
        // superSila2 also runs on the frame that enters state 7.
        if let Phase::Active(left) = power.phase {
            if power.kind == Kind::Quake && left % 4 == 1 {
                let at = body.feet + Vec2::X * (fastrand::f32() - 0.5);
                quake::start(battle.commands, room, at, 12.);
            }
            if let Kind::Pull(Some(target)) = power.kind {
                if left == 30 {
                    power.target = body.feet;
                }
                battle.pull_player(target, power.target);
            }
        }
        if matches!(power.phase, Phase::Windup(_)) && delta.x.abs() > 40. / TILE {
            self.facing = delta.x.signum();
        }
        self.mode = Mode::Idle;
        if body.lifted {
            self.shock = 15;
        }
        Some(in_range)
    }
}

#[test]
fn radiation_burst_expires_without_starting_another_cast() {
    let mut brain = Brain {
        power: Power::new(5, false),
        ..default()
    };
    brain.power.as_mut().unwrap().phase = Phase::Active(2);
    let (initial, radius) = brain.radiation().unwrap();
    brain.expire_offscreen_power();
    let (next, reach) = brain.radiation().unwrap();
    assert!(next < initial && radius == reach);
    brain.expire_offscreen_power();
    assert_eq!(brain.radiation(), Some((1., 120.)));
}

#[test]
fn ghoul_pull_requires_a_seen_body_and_keeps_it_during_the_cast() {
    let player = Entity::PLACEHOLDER;
    let mut power = Power::new(2, false).unwrap();
    power.observe(None, MEMORY + 10);
    power.phase = Phase::Active(50);
    assert!(!power.pulling(player));

    power.finish();
    power.observe(Some(player), MEMORY + 10);
    power.observe(None, MEMORY + 4);
    power.phase = Phase::Active(50);
    assert!(!power.pulling(player));

    power.finish();
    power.observe(Some(player), MEMORY + 10);
    power.observe(None, MEMORY + 5);
    power.phase = Phase::Active(50);
    power.observe(None, 0);
    assert!(power.pulling(player));
    power.finish();
    assert!(!power.pulling(player));
}

#[derive(Message, Clone)]
pub(crate) struct Wave {
    pub(super) center: Vec2,
    heal: f32,
}

pub(super) fn heal(
    mut waves: MessageReader<Wave>,
    room: Res<Room>,
    data: Res<CreatureData>,
    mut actors: Query<(&Prop, &Position, &mut Health, &mut Brain)>,
) {
    for wave in waves.read() {
        for (prop, pos, mut hp, mut brain) in &mut actors {
            let obj = &room.objects[prop.0];
            if !hp.alive() || !data.entries[&obj.id].stats.ghoul {
                continue;
            }
            let max = obj.full_health();
            let factor = 1. - wave.center.distance(pos.0) / (1200. / TILE);
            if factor > 0. && hp.0 < max {
                let healed = (hp.0 + wave.heal * factor).min(max);
                brain.last_hp += healed - hp.0;
                hp.0 = healed;
            }
        }
    }
}
