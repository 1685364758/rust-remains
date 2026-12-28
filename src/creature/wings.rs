//! Winged guards and alicorns steer at the animation rate. Fixed updates
//! resolve movement and retain contacts until the next decision.
use super::*;

/// UnitAlicorn.control holds a group of energy doors instead of advancing
/// its combat AI. Moving the caster or sounding an alarm does not break it.
#[derive(Component, Default)]
pub(super) struct Channel {
    frames: u8,
}

impl Channel {
    pub(super) fn active(room: &Room, actor: &crate::room::Object) -> bool {
        actor.barriers().iter().any(|&index| {
            let door = &room.objects[index];
            !door.broken && !door.opened
        })
    }

    pub(super) fn pulse(&mut self, caster: Entity, horn: Vec2, commands: &mut Commands) {
        self.frames += 1;
        if self.frames == 5 {
            self.frames = 0;
            #[cfg(feature = "client")]
            commands.write_message(view::StatusParticle {
                source: caster,
                position: horn,
                name: "unlock",
            });
            #[cfg(not(feature = "client"))]
            let _ = (caster, horn, commands);
        }
    }
}

#[derive(Clone)]
pub(super) struct Wings {
    soaring: bool,
    falling: u8,
    landing: u8,
    hover_phase: f32,
    special: Special,
}

#[derive(Clone)]
enum Special {
    Armed {
        left: u8,
        next: u16,
        cooldown: u16,
    },
    Magic {
        aspect: Aspect,
        gift: Gift,
        memory_limit: u8,
        backup: u16,
        attack: i8,
        ready: u16,
        material: Material,
        field: f32,
        field_age: u8,
        recharge: u16,
        concealed: u16,
        infrared: bool,
        lift: Lift,
    },
}

const VEIL_DURATION: u16 = 300;

fn special_cooldown(aspect: Aspect) -> u16 {
    let delay = if aspect == Aspect::Blink { 250. } else { 500. };
    90 + ((0.8 + fastrand::f32() * 0.4) * delay).ceil() as u16
}

#[derive(Clone, Copy)]
enum Material {
    Solid { blocked: u8 },
    Phasing,
}

impl Material {
    // UnitAlicorn.castNomater shares the superSila clock. We store
    // tGotov - t_gotov, so casting at t_gotov >= 0 resets it to 90 - (-200).
    fn advance(&mut self, pressing: bool, ready: &mut u16) {
        let Self::Solid { blocked } = self else {
            return;
        };
        if !pressing {
            *blocked = 0;
            return;
        }
        *blocked = blocked.saturating_add(1);
        if *blocked >= 30 && *ready <= 90 {
            *self = Self::Phasing;
            *ready = 90 + 200;
        }
    }
}

// UnitAlicorn.osob is rolled once per individual. Only the first two
// aspects consume their gift, and setNull rearms it on room entry.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gift {
    None,
    Ready,
    Spent,
}

impl Gift {
    fn roll(aspect: Aspect, highest_difficulty: bool) -> Self {
        let chance = match aspect {
            Aspect::Veil => 0.7,
            Aspect::Blink => 0.5,
            Aspect::Psy => 0.4,
        };
        if highest_difficulty || fastrand::f32() < chance {
            Self::Ready
        } else {
            Self::None
        }
    }
}

pub(crate) enum AmbushResponse {
    Blast,
    // The original hit misses even if all twenty landings are blocked.
    Blink(Option<Vec2>),
}

// UnitAlicorn.control: the telekinesis timer runs independently of
// lightning, the shield and the aspect's special ability.
#[derive(Clone, Copy)]
enum Lift {
    ReadyIn(u16),
    Holding { grip: grip::Grip, left: u8 },
}

impl Wings {
    pub(super) fn grip(&self) -> Option<grip::Grip> {
        match self.special {
            Special::Magic {
                lift: Lift::Holding { grip, .. },
                ..
            } => Some(grip),
            _ => None,
        }
    }

    pub(super) fn new(stats: &Stats, highest_difficulty: bool) -> Option<Box<Self>> {
        let special = match stats.rig {
            Rig::Merc | Rig::Encl => Special::Armed {
                left: stats.grenades,
                next: fastrand::u16(50..=200),
                cooldown: 0,
            },
            Rig::Alicorn => {
                let aspect = stats.aspect?;
                Special::Magic {
                    aspect,
                    gift: Gift::roll(aspect, highest_difficulty),
                    memory_limit: MEMORY,
                    backup: 1500 + (fastrand::f32() * 600.).round() as u16,
                    attack: 0,
                    field: 0.,
                    field_age: 0,
                    recharge: if aspect == Aspect::Psy { 45 } else { 90 },
                    ready: 90,
                    material: Material::Solid { blocked: 0 },
                    concealed: 0,
                    infrared: false,
                    lift: Lift::ReadyIn(100),
                }
            }
            _ => return None,
        };
        Some(Box::new(Self {
            soaring: false,
            falling: 0,
            landing: 0,
            hover_phase: fastrand::f32(),
            special,
        }))
    }

    pub(super) fn start_airborne(&mut self) {
        self.soaring = true;
    }

    pub(super) fn armed_flight(&self) -> bool {
        self.soaring && matches!(self.special, Special::Armed { .. })
    }

    pub(super) fn concealed(&self) -> bool {
        matches!(self.special, Special::Magic { concealed, .. } if concealed != 0)
    }

    // A guard changes thrust on every control frame. An alicorn holds
    // its circular hover impulse until the next sight check.
    fn drift(&mut self, scan: bool) -> Vec2 {
        let magic = matches!(self.special, Special::Magic { .. });
        if !magic || scan {
            let step = if magic { 0.212 } else { 0.0512 };
            self.hover_phase = (self.hover_phase + step) % std::f32::consts::TAU;
        }
        let (x, y) = self.hover_phase.sin_cos();
        vec2(if magic { 2. * x } else { x }, -2. * y) * SPEED
    }

    pub(super) fn absorb(&mut self, incoming: f32, scale: f32) -> f32 {
        let Special::Magic { field, aspect, .. } = &mut self.special else {
            return incoming;
        };
        if *field <= 0. {
            return incoming;
        }
        *field = (*field - incoming).max(0.);
        let (armor, multiplier) = if *aspect == Aspect::Psy {
            (50., 0.4)
        } else {
            (25., 0.6)
        };
        (incoming - armor * scale).max(0.) * multiplier
    }

    #[cfg(feature = "client")]
    pub(super) fn rescale_field(&mut self, old: f32, new: f32) {
        if let Special::Magic { field, .. } = &mut self.special {
            *field *= (1. + new * 0.1) / (1. + old * 0.1);
        }
    }

    #[cfg(feature = "client")]
    pub(super) fn field_health(&self, level: f32) -> Option<(f32, f32)> {
        let Special::Magic { field, aspect, .. } = self.special else {
            return None;
        };
        let capacity = if aspect == Aspect::Psy { 500. } else { 300. };
        (field > 0.).then_some((field, capacity * (1. + level * 0.1)))
    }

    #[cfg(feature = "client")]
    pub(super) fn shield(&self) -> Option<(&'static str, u8)> {
        match self.special {
            Special::Magic {
                field,
                field_age,
                aspect,
                ..
            } if field > 0. => Some((
                if aspect == Aspect::Psy {
                    "visShit2"
                } else {
                    "visShit"
                },
                field_age,
            )),
            _ => None,
        }
    }
}

// UnitAlicorn.aiAttackT holds the trigger for fifteen frames. Weapon
// adds two preparation ticks per press and loses one between presses.
// A full cool-down outlasts the residual charge of the previous spell.
fn lightning(attack: &mut i8, request: bool, warmup: u8) -> Option<u8> {
    const HOLD: i8 = 15;
    if request && *attack == -HOLD {
        *attack = HOLD + 1;
    }
    *attack = (*attack - 1).max(-HOLD);
    (*attack > 0).then(|| warmup.saturating_sub((HOLD - *attack + 2) as u8))
}

pub(super) struct Mount {
    pub(super) grip: Vec2,
    #[cfg(feature = "client")]
    pub(super) joint: Vec2,
    #[cfg(feature = "client")]
    pub(super) angle: f32,
}

impl Brain {
    // UnitMerc and UnitEncl keep searching for fifty perception scans.
    // Their ten-scan transition from fighting to searching is unchanged.
    pub(super) fn memory_limit(&self) -> u8 {
        match self.wings.as_deref().map(|w| &w.special) {
            Some(Special::Armed { .. }) => 50,
            Some(Special::Magic { memory_limit, .. }) => *memory_limit,
            _ => MEMORY,
        }
    }

    // UnitAlicorn.alarma samples the land alert on wake-up. A direct
    // sighting alone does not change an individual's search duration.
    pub(super) fn alarm_guard(&mut self, point: Vec2, alicorn_alarm: bool) {
        if let Some(Special::Magic { memory_limit, .. }) =
            self.wings.as_mut().map(|w| &mut w.special)
        {
            *memory_limit = if alicorn_alarm { 75 } else { MEMORY };
        }
        let shock = self.shock;
        self.alert(point);
        self.memory = self.memory_limit() + 10;
        self.shock = shock.max(fastrand::u8(5..20));
    }

    pub(super) fn alicorn_decision(&mut self) -> bool {
        self.mode = if self.memory == 0 {
            Mode::Idle
        } else if self.memory < self.memory_limit() {
            Mode::Search
        } else {
            Mode::Pursue
        };
        self.mode == Mode::Pursue
    }

    // UnitAlicorn.t_alarm counts control frames spent in aiState 2.
    // Other states pause this single countdown for the whole visit.
    pub(super) fn calls_alicorn(&mut self) -> bool {
        if self.mode != Mode::Search {
            return false;
        }
        let Some(Special::Magic { backup, .. }) = self.wings.as_mut().map(|w| &mut w.special)
        else {
            return false;
        };
        if *backup == 0 {
            return false;
        }
        *backup -= 1;
        *backup == 0
    }

    pub(super) fn soaring(&self) -> bool {
        self.wings.as_ref().is_some_and(|w| w.soaring)
            || self.moon.as_ref().is_some_and(|m| m.flying)
    }

    pub(crate) fn target_dexterity(&self, stats: &Stats, base: f32) -> f32 {
        if stats.rig == Rig::Thunderhead {
            // The hull has its own hit gate. A successful probe cannot miss again.
            0.
        } else if self.ghost_form() {
            2.
        } else if matches!(
            self.wings.as_deref().map(|w| &w.special),
            Some(Special::Magic {
                aspect: Aspect::Veil,
                infrared: false,
                ..
            })
        ) {
            2. - self.veil.alpha()
        } else if stats.raider() && self.soaring() {
            base * 1.5
        } else {
            base
        }
    }

    // UnitAlicorn.superSila may also fire on an idle patrol decision,
    // irrespective of combat readiness. Both paths restart the same clock.
    pub(super) fn hide_at_rest(&mut self) {
        if let Some(Special::Magic {
            aspect: Aspect::Veil,
            ready,
            concealed,
            ..
        }) = self.wings.as_mut().map(|w| &mut w.special)
        {
            *ready = special_cooldown(Aspect::Veil);
            *concealed = VEIL_DURATION;
        }
    }

    pub(super) fn alicorn_flight(&self) -> bool {
        self.wings
            .as_ref()
            .is_some_and(|w| w.soaring && matches!(w.special, Special::Magic { .. }))
    }

    pub(crate) fn phasing(&self) -> bool {
        matches!(
            self.wings.as_deref().map(|w| &w.special),
            Some(Special::Magic {
                material: Material::Phasing,
                ..
            })
        )
    }

    pub(super) fn materialize(&mut self, body: &Body, mut ghosts: impl Iterator<Item = Vec2>) {
        let Some(Special::Magic { material, .. }) = self.wings.as_mut().map(|w| &mut w.special)
        else {
            return;
        };
        if !matches!(material, Material::Phasing) || !body.room.clear_for(body.feet, body.size) {
            return;
        }
        let center = body.feet + Vec2::Y * (body.size.y * 0.5);
        let edge = (body.size + Vec2::ONE) * 0.5;
        if !ghosts.any(|tile| (tile - center).abs().cmplt(edge).all()) {
            *material = Material::Solid { blocked: 0 };
        }
    }

    pub(super) fn mount_anchor(&self, species: &Species, feet: Vec2) -> Vec2 {
        let [x, y] = species.clips[&self.clip].mounts[self.pose_frame(species)];
        feet + vec2(x * self.look_direction(), y) / TILE
    }

    pub(super) fn follow_grip(&mut self, species: &Species, feet: Vec2, weight: f32) {
        let anchor = self.mount_anchor(species, feet);
        let grip = self.combat.floating_grip.get_or_insert(anchor);
        *grip = grip.lerp(anchor, weight);
    }

    /// UnitMerc places the carried model at the arm's emit marker.
    /// The spell origin is the horn itself and needs no extra offset.
    pub(super) fn mount_pose(&self, species: &Species, feet: Vec2) -> Mount {
        let facing = self.look_direction();
        let joint = self
            .combat
            .floating_grip
            .unwrap_or_else(|| self.mount_anchor(species, feet));
        let delta = self.target - joint;
        let angle = facing
            * if self.tracking || self.combat.windup > 0 {
                delta.y.atan2(delta.x.abs())
            } else {
                -0.25
            };
        let offset = vec2(species.stats.grip_x * facing, species.stats.grip_y) / TILE;
        Mount {
            grip: joint + Vec2::from_angle(angle).rotate(offset),
            #[cfg(feature = "client")]
            joint,
            #[cfg(feature = "client")]
            angle,
        }
    }

    // Grounded alicorns try a jump or spend extra turn time at the
    // obstruction. The direction of a stale waypoint cannot flip them.
    fn alicorn_wall_jump(&mut self) -> bool {
        let Some(wall) = self.wall.take() else {
            return false;
        };
        let jump = self.roll_wall_hop() && fastrand::bool();
        self.turn_at_wall(wall, jump, true);
        jump
    }

    /// Returns whether an alicorn is pressing into a blocked search path.
    fn steer_wings(
        &mut self,
        stats: &Stats,
        center: Vec2,
        height: f32,
        wet: bool,
        interrupted: bool,
    ) -> bool {
        let magic = stats.rig == Rig::Alicorn;
        let delta = self.target - center;
        let above_head = delta.y - height * 0.5;
        let awake = self.memory > 0;
        let chase = if magic { self.mode.chasing() } else { awake };
        let vertical = self.vertical_wall.take();
        let grounded = self.ground.is_some() || vertical == Some(VerticalSide::Floor);
        let phasing = self.phasing();
        let jump = magic
            && !interrupted
            && chase
            && grounded
            && !self.soaring()
            && self.alicorn_wall_jump();
        let Some(wings) = self.wings.as_mut() else {
            return false;
        };
        if interrupted {
            wings.soaring = false;
            wings.falling = 0;
            wings.landing = 0;
            return false;
        }
        // UnitRaider and UnitAlicorn spread their wings after six frames
        // of free fall. A single brush against the floor is not a landing.
        if grounded || wings.soaring {
            wings.falling = 0;
        } else {
            wings.falling += 1;
        }
        if wings.soaring && grounded && !wet {
            wings.landing += 1;
            if !awake || wings.landing > 20 {
                wings.soaring = false;
                wings.landing = 0;
                return false;
            }
        }
        if !wings.soaring {
            let threshold = if magic { 40. / TILE } else { REACH };
            let high = chase && above_head > threshold;
            if !wet && !high && !jump && wings.falling <= 6 {
                return false;
            }
            wings.soaring = true;
            if magic && (high || jump) {
                self.velocity.y = stats.jump * SPEED * if wet { 1.5 } else { 1. };
                self.ground = None;
                self.slope = 0;
                return false;
            }
        }
        self.ground = None;
        self.slope = 0;
        let mut direction = if awake { delta } else { Vec2::Y };
        if !wet {
            let wall = self.wall.take();
            if self.thrown == 0 {
                flight::air_drag(&mut self.velocity, self.walk, stats.brake);
            }
            let drift = wings.drift(self.decision % 10 == 1);
            if !awake {
                self.velocity.x *= 0.85;
                self.velocity.y = (self.velocity.y - SPEED).max(-10. * SPEED);
                return false;
            }
            // The flight brake distance is independent of attack range.
            if self.tracking && !phasing && delta.length_squared() < (stats.stalk / TILE).powi(2) {
                self.velocity = self.velocity * 0.85 + drift;
                return false;
            }
            if !magic && self.mode == Mode::Idle {
                return false;
            }
            // A searching alicorn keeps thrust against the obstacle until
            // castNomater. Turning away here would interrupt every attempt.
            let pressing = magic
                && self.memory > 10
                && !self.tracking
                && (wall.is_some() || vertical.is_some());
            if !pressing && wall.is_some_and(|side| side.blocks(delta.x)) {
                direction.x = 0.;
                if !magic {
                    self.facing = -delta.x.signum();
                    if !self.tracking {
                        self.target.x =
                            center.x + self.facing * (50. + fastrand::f32() * 100.) / TILE;
                    }
                }
            }
            if !pressing
                && ((grounded && direction.y < 0.) || (self.jump_blocked && direction.y > 0.))
            {
                direction.y = 0.;
            }
            let scale = if magic && !chase {
                0.5
            } else {
                (vec2(delta.x, above_head).length_squared() / (100. / TILE).powi(2)).min(1.)
            };
            let steer = flight::steer(direction, stats.acceleration * SPEED * scale);
            self.velocity += steer + drift;
            if !pressing && wall.is_some_and(|side| side.blocks(self.velocity.x)) {
                self.velocity.x = 0.;
            }
            return pressing;
        }
        if self.mode != Mode::Pursue {
            direction.x = 0.;
        }
        direction.y = direction.y.abs().max(1.);
        let desired = (direction * TILE).clamp_length_max(stats.run) * SPEED;
        self.velocity = self
            .velocity
            .move_towards(desired, stats.acceleration * SPEED);
        false
    }

    // UnitMerc.attack and UnitEncl.attack advance t_gren even when
    // shooting at a last-known position. Only a live target permits a throw.
    pub(super) fn wing_attack(
        &mut self,
        species: &Species,
        ctx: &mut raider::Context,
        origin: Vec2,
        aim_error: f32,
    ) {
        let Some(Special::Armed {
            left,
            next,
            cooldown,
        }) = self.wings.as_mut().map(|w| &mut w.special)
        else {
            return;
        };
        if *left == 0 {
            return;
        }
        *next = next.saturating_sub(1);
        if *next != 0 {
            return;
        }
        *next = fastrand::u16(50..=200);
        if self.tracking
            && *cooldown == 0
            && fastrand::bool()
            && let Some((variant, grenade)) = species
                .projectiles
                .iter()
                .enumerate()
                .find(|(_, shot)| shot.secondary != 0)
        {
            flight::throw_sticky(
                ctx.commands,
                ctx.journey.at,
                [origin, self.target],
                (variant, grenade),
                (species.stats.skill * self.level.skill(), self.level.value),
                aim_error,
                1.,
            );
            *cooldown = grenade.delay;
            *left -= 1;
        }
    }

    pub(crate) fn forget_lift(&mut self) {
        self.clear_rival();
        // The six-scan grace period refers to a live target in one room.
        // A carried mine and a companion lock also belong to that visit.
        self.combat.forget_contacts();
        self.aimed_at_pet = false;
        if let Some(Special::Magic { lift, gift, .. }) = self.wings.as_mut().map(|w| &mut w.special)
        {
            if *gift == Gift::Spent {
                *gift = Gift::Ready;
            }
            if matches!(lift, Lift::Holding { .. }) {
                // Cached actors cannot carry an entity from a previous room.
                *lift = Lift::ReadyIn(fastrand::u16(50..150));
            }
        }
    }

    pub(crate) fn respond_to_ambush(
        &mut self,
        room: &Room,
        player: &Player,
        center: Vec2,
        size: Vec2,
        melee: bool,
    ) -> Option<AmbushResponse> {
        // UnitAlicorn.damage tests aiState (idle or patrol) before the
        // ordinary hit can alert the victim. actPort(true) does not spend
        // the separately timed superSila ability.
        if !matches!(self.mode, Mode::Idle | Mode::Patrol) {
            return None;
        }
        let Special::Magic { aspect, gift, .. } = &mut self.wings.as_mut()?.special else {
            return None;
        };
        if *gift != Gift::Ready {
            return None;
        }
        match aspect {
            Aspect::Veil if melee => {
                *gift = Gift::Spent;
                Some(AmbushResponse::Blast)
            }
            Aspect::Blink => {
                *gift = Gift::Spent;
                Some(AmbushResponse::Blink(
                    self.relocate(room, player, center, size, true),
                ))
            }
            _ => None,
        }
    }

    pub(super) fn alicorn_lift(&mut self, body: &Body, stats: &Stats, battle: &mut grip::Battle) {
        let Some(Special::Magic { aspect, lift, .. }) = self.wings.as_mut().map(|w| &mut w.special)
        else {
            return;
        };
        if let Lift::ReadyIn(wait) = lift {
            *wait = wait.saturating_sub(1);
            if *wait > 0 {
                return;
            }
            let caster = grip::Caster::Alicorn(*aspect);
            let Some(grip) = (self.memory > 0 && self.stun == 0)
                .then(|| caster.acquire(battle, body, self.tracking))
                .flatten()
            else {
                *wait = fastrand::u16(50..150);
                return;
            };
            *lift = Lift::Holding { grip, left: 60 };
        }
        let Lift::Holding { grip, left } = lift else {
            return;
        };
        let cooldown = if *aspect == Aspect::Blink { 400 } else { 600 };
        if !grip.guide(battle, body, self.facing) {
            grip::Grip::release(Some(*grip), battle.commands);
            *lift = Lift::ReadyIn(cooldown);
        } else if *left > 0 {
            *left -= 1;
        } else if self.tracking {
            grip.launch(
                battle,
                body.room,
                self.target,
                self.facing,
                stats.damage * self.level.contact(),
            );
            *lift = Lift::ReadyIn(cooldown);
        } else {
            grip::Grip::release(Some(*grip), battle.commands);
            *lift = Lift::ReadyIn(cooldown / 2);
        }
    }

    pub(super) fn wing_step(
        &mut self,
        species: &Species,
        body: &Body,
        ctx: &mut raider::Context,
        _source: Entity,
    ) -> bool {
        let awake = self.memory > 0;
        let stats = &species.stats;
        let interrupted = self.stun > 0;
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        let pressing = self.steer_wings(
            stats,
            center,
            body.size.y,
            body.wet,
            interrupted || body.lifted,
        );
        let origin = self.mount_pose(species, body.feet).grip;
        let aim = (self.weapon_target(stats, origin) - origin).normalize_or_zero();
        let shooter = self.shooter();
        let Some(wings) = self.wings.as_mut() else {
            return false;
        };
        let delta = self.target - center;
        let visible = !interrupted && self.tracking && awake;
        let mut cast = |commands: &mut Commands, secondary| {
            if let Some(variant) = species
                .projectiles
                .iter()
                .position(|s| (s.secondary != 0) == secondary)
            {
                flight::cast(
                    commands,
                    ctx.journey.at,
                    origin,
                    aim,
                    (variant, species),
                    (shooter, &mut self.demask),
                    true,
                );
            }
        };
        match &mut wings.special {
            Special::Armed { cooldown, .. } => {
                *cooldown = cooldown.saturating_sub(1);
                false
            }
            Special::Magic {
                aspect,
                gift,
                attack,
                ready,
                material,
                field,
                field_age,
                recharge,
                concealed,
                infrared,
                ..
            } => {
                // UnitAlicorn expires the previous spell before casting and
                // fading. A fresh cast retains its full first frame.
                *concealed = concealed.saturating_sub(1);
                if awake || *recharge > 150 || *aspect == Aspect::Psy && *gift == Gift::Ready {
                    *recharge = recharge.saturating_sub(1);
                }
                if *field <= 0. && *recharge == 0 {
                    // Raising the shield exposes the caster even mid-cloak.
                    self.veil = veil::Veil::None;
                    let capacity = if *aspect == Aspect::Psy { 500. } else { 300. };
                    *field = capacity * (1. + self.level.value * 0.1);
                    *recharge = 1000;
                }
                if *field > 0. {
                    *field_age = field_age.saturating_add(1);
                } else if *field_age != 0 {
                    *field_age = 0;
                    #[cfg(feature = "client")]
                    for _ in 0..12 {
                        let offset = vec2(fastrand::f32() * 2. - 1., fastrand::f32() * 2. - 1.);
                        ctx.commands.write_message(view::StatusParticle {
                            source: _source,
                            position: center + offset * (100. / TILE),
                            name: "pole",
                        });
                    }
                }
                if awake && !interrupted {
                    // UnitAlicorn triggers only after t_gotov exceeds 90.
                    // Its reset floors a negative number of frames.
                    if *ready > 0 {
                        *ready -= 1;
                    } else {
                        *ready = special_cooldown(*aspect);
                        match aspect {
                            Aspect::Veil => *concealed = VEIL_DURATION,
                            Aspect::Blink
                                if !visible || delta.length() < 200. / TILE || fastrand::bool() =>
                            {
                                self.mobility = Mobility::Warp;
                            }
                            // superSila fires at the remembered search point even
                            // after losing sight. Only lightning needs a fresh lock.
                            Aspect::Psy => cast(ctx.commands, true),
                            _ => (),
                        }
                    }
                }
                material.advance(pressing, ready);
                // A lost lock prevents the next request. It does not undo
                // one already in progress. The projectile tests the wall.
                if interrupted {
                    *attack = 0;
                }
                let primary = &species.projectiles[0];
                let request = visible
                    && *recharge < 900
                    && self.combat.recovery == 0
                    && self.decision % 5 == 1
                    && fastrand::f32() < 0.25;
                let charge = lightning(attack, request, primary.warmup);
                self.combat.windup = charge.unwrap_or_default();
                let fired = charge == Some(0) && self.combat.recovery == 0;
                if fired {
                    cast(ctx.commands, false);
                    self.combat.recovery = primary.delay;
                }
                if *aspect == Aspect::Veil {
                    *infrared = ctx.vitals.bonuses.value("infravis", 0.) > 0.;
                    self.veil.conceal(
                        *concealed != 0 && !*infrared,
                        fired,
                        self.velocity.abs().max_element() > 2. * SPEED,
                    );
                }
                visible
                    && delta.x.abs() < 200. / TILE
                    && (delta.y - body.size.y * 0.5).abs() < REACH
            }
        }
    }
}

#[test]
fn alicorn_phasing_needs_continuous_pressure_and_an_available_spell_clock() {
    let mut material = Material::Solid { blocked: 0 };
    let mut ready = 90;
    for _ in 0..29 {
        material.advance(true, &mut ready);
    }
    material.advance(false, &mut ready);
    for _ in 0..29 {
        material.advance(true, &mut ready);
    }
    assert!(matches!(material, Material::Solid { blocked: 29 }));
    ready = 91;
    material.advance(true, &mut ready);
    assert!(matches!(material, Material::Solid { .. }));
    ready -= 1;
    material.advance(true, &mut ready);
    assert!(matches!(material, Material::Phasing));
    assert_eq!(ready, 290);
}

#[test]
#[ignore = "requires compiled winged units"]
fn winged_units_only_fold_on_real_ground() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let mut room = super::tests::arena();
    room.tiles[3..5].fill(default());
    for id in ["alicorn1", "merc1", "encl1"] {
        let stats = &data.entries[id].stats;
        let mut brain = Brain {
            wings: Wings::new(stats, false),
            ..default()
        };
        brain.wings.as_mut().unwrap().start_airborne();
        for (feet, shaft) in [(vec2(4., 0.04), true), (vec2(1.5, 1.04), false)] {
            let body = Body {
                room: &room,
                feet,
                size: vec2(1.75, 2.5),
                wet: false,
                lifted: false,
            };
            brain.velocity = Vec2::NEG_Y * 4.;
            let (center, contact) = brain.travel(&body, 1. / REFERENCE_HZ, 0.);
            assert_eq!(contact.rim.y < 0., shaft, "{id}");
            brain.steer_wings(stats, center, body.size.y, false, false);
            assert_eq!(brain.soaring(), shaft, "{id}");
        }
    }
}

#[test]
#[ignore = "requires the compiled alicorn data"]
fn alicorn_crosses_only_internal_tiles_and_must_clear_them_before_landing() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let stats = &data.entries["alicorn1"].stats;
    let mut brain = Brain {
        wings: Wings::new(stats, true),
        mode: Mode::Search,
        memory: 20,
        target: vec2(7., 1.5),
        ..default()
    };
    brain.wings.as_mut().unwrap().soaring = true;
    let mut room = super::tests::arena();
    room.tiles[8 + 3].solid = true;
    let mut body = Body {
        room: &room,
        feet: vec2(2.5, 1.),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    let center = body.feet + Vec2::Y * 0.5;
    for _ in 0..30 {
        brain.velocity = Vec2::X;
        assert_eq!(brain.travel(&body, 0.5, 0.).0, center);
        let pressing = brain.steer_wings(stats, center, 1., false, false);
        assert!(pressing);
        if let Special::Magic {
            material, ready, ..
        } = &mut brain.wings.as_mut().unwrap().special
        {
            material.advance(pressing, ready);
        }
    }
    brain.velocity = Vec2::X;
    body.feet = Brain::feet_at(brain.travel(&body, 1., 0.).0, body.size);
    brain.materialize(&body, std::iter::empty());
    assert!(brain.phasing());
    let edge = brain.travel(&body, 10., 0.).0;
    assert_eq!(edge, vec2(7.5, 1.5));
    assert_eq!(brain.velocity.x, 0.);
    body.feet = Brain::feet_at(edge, body.size);
    brain.materialize(&body, std::iter::once(edge));
    assert!(brain.phasing());
    brain.materialize(&body, std::iter::empty());
    assert!(!brain.phasing());
}

#[test]
#[ignore = "requires the compiled alicorn data"]
fn alicorn_backup_only_counts_search_frames_and_never_repeats() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let mut brain = Brain {
        wings: Wings::new(&data.entries["alicorn1"].stats, true),
        ..default()
    };
    let point = vec2(3., 7.);
    brain.alarm_guard(point, false);
    assert_eq!((brain.target, brain.memory), (point, 40));
    assert!(brain.alicorn_decision());
    assert!(!brain.calls_alicorn());
    brain.alarm_guard(point, true);
    assert_eq!(brain.memory, 85);
    brain.memory = 74;
    assert!(!brain.alicorn_decision());
    assert!(brain.mode == Mode::Search);
    let Special::Magic { backup, .. } = brain.wings.as_ref().unwrap().special else {
        unreachable!()
    };
    assert!((1500..=2100).contains(&backup));
    for _ in 1..backup {
        assert!(!brain.calls_alicorn());
    }
    brain.mode = Mode::Pursue;
    assert!(!brain.calls_alicorn());
    brain.mode = Mode::Search;
    assert!(brain.calls_alicorn());
    assert!(!brain.calls_alicorn());
}

#[test]
#[ignore = "requires the compiled alicorn data"]
fn alicorn_ambush_reacts_once_per_visit_even_if_the_blink_is_blocked() {
    use AmbushResponse::{Blast, Blink};
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let spawn = |id: &str| Brain {
        wings: Wings::new(&data.entries[id].stats, true),
        mode: Mode::Patrol,
        ..default()
    };
    let player = Player::new(vec2(7., 1.));
    let mut room = super::tests::arena();
    let hit = |brain: &mut Brain, room: &Room, melee| {
        brain.respond_to_ambush(room, &player, vec2(2., 2.), Vec2::splat(2.), melee)
    };
    let mut first = spawn("alicorn1");
    assert!(hit(&mut first, &room, false).is_none());
    assert!(matches!(hit(&mut first, &room, true), Some(Blast)));
    assert!(hit(&mut first, &room, true).is_none());
    let mut second = spawn("alicorn2");
    second.mode = Mode::Pursue;
    assert!(hit(&mut second, &room, false).is_none());
    second.mode = Mode::Idle;
    second.velocity = Vec2::ONE;
    second.combat.recovery = 30;
    let Some(Blink(Some(destination))) = hit(&mut second, &room, false) else {
        panic!("open arena always has a landing");
    };
    assert_eq!(second.previous, destination);
    assert_eq!(second.velocity, Vec2::ZERO);
    assert_eq!(second.combat.recovery, 0);
    assert!(second.tracking && second.facing == 1.);
    assert!(hit(&mut second, &room, true).is_none());
    second.forget_lift();
    for tile in &mut room.tiles {
        tile.solid = true;
    }
    assert!(matches!(hit(&mut second, &room, true), Some(Blink(None))));
    assert!(hit(&mut second, &room, true).is_none());
}

#[test]
#[ignore = "requires the compiled alicorn projectiles"]
fn psychic_attack_fires_at_the_remembered_point_after_losing_sight() {
    use bevy::ecs::system::SystemState;
    let game = crate::content::test_game();
    let data: CreatureData = game.decode("creatures").unwrap();
    let species = &data.entries["alicorn3"];
    let mut brain = Brain {
        facing: 1.,
        wings: Wings::new(&species.stats, true),
        target: vec2(7., 2.),
        clip: Clip::Stay,
        ..default()
    };
    let body = Body {
        room: &super::tests::arena(),
        feet: vec2(3., 1.),
        size: Vec2::splat(2.),
        wet: false,
        lifted: false,
    };
    let mut world = World::new();
    world.insert_resource(game.decode::<PipData>("pip").unwrap());
    world.init_resource::<Messages<SpatialCue>>();
    let mut state =
        SystemState::<(Commands, crate::play::TeleGuard, Res<PipData>)>::new(&mut world);
    let (mut commands, mut guard, pip) = state.get_mut(&mut world).unwrap();
    let mut ctx = raider::Context {
        source: 0,
        actor: &Player::new(vec2(1., 6.)),
        pet: None,
        vitals: &mut Vitals::new(pip.physiology),
        guard: &mut guard,
        carried: None,
        senses: &mut default(),
        journey: &mut default(),
        content: &pip,
        catalog: &Catalog::decode(&game.read("inventory").unwrap()).unwrap(),
        commands: &mut commands,
        enabled: true,
    };
    for _ in 0..45 {
        brain.wing_step(species, &body, &mut ctx, Entity::PLACEHOLDER);
    }
    assert!(matches!(
        brain.wings.as_ref().unwrap().special,
        Special::Magic { field, ready: 90, .. } if field > 0.
    ));
    brain.memory = MEMORY;
    for _ in 0..90 {
        brain.wing_step(species, &body, &mut ctx, Entity::PLACEHOLDER);
    }
    assert!(matches!(
        brain.wings.as_ref().unwrap().special,
        Special::Magic { ready: 0, .. }
    ));
    brain.wing_step(species, &body, &mut ctx, Entity::PLACEHOLDER);
    state.apply(&mut world);
    let bolt = world.query::<&flight::Droplet>().single(&world).unwrap();
    assert_eq!(bolt.spec(&data).model, "alipsy");
    let remembered = (brain.target - bolt.start).normalize();
    assert!(bolt.velocity.normalize().dot(remembered) > 0.99);
}

#[test]
fn alicorn_finishes_a_committed_lightning_charge_after_losing_sight() {
    let mut attack = 0;
    for _ in 0..15 {
        assert_eq!(lightning(&mut attack, true, 12), None);
    }
    assert_eq!(lightning(&mut attack, true, 12), Some(10));
    for remaining in (0..10).rev() {
        assert_eq!(lightning(&mut attack, false, 12), Some(remaining));
    }
    for _ in 0..4 {
        assert_eq!(lightning(&mut attack, false, 12), Some(0));
    }
    assert_eq!(lightning(&mut attack, false, 12), None);
}

#[test]
#[ignore = "requires the compiled winged units"]
fn winged_mounts_follow_orientation_and_fields_do_not_absorb_after_breaking() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    // Same target, behind both enemies. Only the floating gun can
    // point left while its wielder is still facing right.
    let mut shooter = Brain {
        facing: 1.,
        target: -Vec2::X,
        clip: Clip::Stay,
        ..default()
    };
    let fixed = &data.entries["raider1"];
    let floating = &data.entries["raider2"];
    assert_eq!(
        shooter.target_dexterity(&data.entries["thunderhead"].stats, 1.),
        0.
    );
    assert_eq!(shooter.weapon_target(&fixed.stats, Vec2::ZERO), Vec2::X);
    assert_eq!(shooter.weapon_target(&floating.stats, Vec2::ZERO), -Vec2::X);
    shooter.follow_grip(floating, Vec2::ZERO, 0.2);
    let before = shooter.mount_pose(floating, Vec2::ZERO).grip;
    shooter.follow_grip(floating, Vec2::X, 0.2);
    let after = shooter.mount_pose(floating, Vec2::X).grip;
    assert!((after - before - 0.2 * Vec2::X).length() < 1e-5);
    for key in ["merc1", "merc5", "alicorn1", "alicorn2", "alicorn3"] {
        let species = &data.entries[key];
        let mut brain = Brain {
            facing: 1.,
            wings: Wings::new(&species.stats, true),
            ..default()
        };
        assert_eq!(
            brain.memory_limit(),
            if key.starts_with("merc") { 50 } else { 30 }
        );
        assert_eq!(brain.target_dexterity(&species.stats, 1.), 1.);
        brain.wings.as_mut().unwrap().soaring = true;
        assert_eq!(
            brain.target_dexterity(&species.stats, 1.),
            if key.starts_with("merc") { 1.5 } else { 1. }
        );
        brain.wings.as_mut().unwrap().soaring = false;
        if key == "alicorn1" {
            brain.hide_at_rest();
            assert!(!brain.visible_for_targeting());
            assert!(matches!(
                brain.wings.as_ref().unwrap().special,
                Special::Magic {
                    ready: 490..=690,
                    concealed: 300,
                    ..
                }
            ));
            for _ in 0..20 {
                brain.veil.conceal(true, false, false);
            }
            #[cfg(feature = "client")]
            assert_eq!(brain.cloak_distortion(), Some(0.5));
            assert_eq!(brain.target_dexterity(&species.stats, 1.), 2.);
            if let Special::Magic { infrared, .. } = &mut brain.wings.as_mut().unwrap().special {
                *infrared = true;
            }
            assert_eq!(brain.target_dexterity(&species.stats, 1.), 1.);
        }
        for clip in [Clip::Stay, Clip::Walk, Clip::Fly] {
            brain.clip = clip;
            brain.frame = species.clips[&clip].frames.len() - 1;
            brain.facing = 1.;
            let right = brain.mount_pose(species, Vec2::ZERO).grip;
            brain.facing = -1.;
            let left = brain.mount_pose(species, Vec2::ZERO).grip;
            assert_eq!(left, vec2(-right.x, right.y));
            assert!(left.x < 0. && left.y > 0.);
        }
        let wings = brain.wings.as_mut().unwrap();
        if let Special::Magic { field, .. } = &mut wings.special {
            *field = 20.;
            assert_eq!(wings.absorb(20., 1.), 0.);
        }
        assert_eq!(wings.absorb(20., 1.), 20.);
        wings.hover_phase = 0.;
        if matches!(wings.special, Special::Magic { .. }) {
            let thrust = wings.drift(true);
            assert!((thrust.length() - 2. * SPEED).abs() < 1e-5);
            for _ in 0..9 {
                assert_eq!(wings.drift(false), thrust);
            }
            assert_ne!(wings.drift(true), thrust);
        } else {
            let stats = &species.stats;
            assert!(stats.raider());
            brain.walk = stats.walk;
            brain.memory = MEMORY;
            brain.mode = Mode::Patrol;
            brain.tracking = true;
            brain.target = Vec2::splat(stats.stalk) / TILE;
            brain.steer_wings(stats, Vec2::ZERO, 2., false, false);
            assert!(brain.velocity.x > 0. && brain.velocity.y > 0.);

            brain.velocity.x = 0.;
            brain.wall = Some(WallSide::Right);
            brain.steer_wings(stats, Vec2::ZERO, 2., false, false);
            assert_eq!(brain.velocity.x, 0.);
            assert!(brain.velocity.y > 0. && brain.wall.is_none());

            brain.target = Vec2::Y;
            brain.velocity = Vec2::ZERO;
            brain.steer_wings(stats, Vec2::ZERO, 2., false, false);
            assert!(brain.velocity.x > 0. && brain.velocity.y < 0.);
            assert!(brain.velocity.length() <= 2. * SPEED);
        }
    }
}
