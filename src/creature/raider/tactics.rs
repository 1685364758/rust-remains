//! UnitRaider and its subclasses share ranged timing, movement and reloads.
//! Zebras can dash. Rangers can also trigger two independent attacks.
use super::*;
use crate::{
    pip_data::{RangedSpec, SwingSpec},
    room::ActorSpec,
};

// UnitRaider.attackerType depends on how the weapon is held. A blade
// fixed to the body uses the same charge as an unarmed enemy.
#[derive(Clone, Copy)]
pub(super) enum Weapon<'a> {
    Body,
    Club(&'a SwingSpec),
    Gun(&'a RangedSpec),
    Throw(grenade::Throw<'a>),
}

impl Combat {
    pub(in crate::creature) fn tick_weapon(&mut self) {
        self.recovery = self.recovery.saturating_sub(1);
        self.deployment_delay = self.deployment_delay.saturating_sub(1);
        if let Some(tactics) = &mut self.tactics {
            tactics.tick();
        }
    }

    pub(super) fn follow_up(&self, gun: &RangedSpec) -> bool {
        let interval = gun.rapid as u16;
        gun.burst > 0 && self.recovery > interval && self.recovery.is_multiple_of(interval)
    }

    pub(super) fn weapon<'a>(
        &mut self,
        stats: &Stats,
        actor: &ActorSpec,
        data: &'a PipData,
    ) -> Weapon<'a> {
        let Some(item) = &actor.equipped else {
            return Weapon::Body;
        };
        let index = usize::from(item.variant);
        if let Some(gun) = data
            .ranged
            .get(&item.id)
            .and_then(|v| v.get(index).or_else(|| v.first()))
        {
            Weapon::Gun(gun)
        } else if let Some(spec) = data.toss.get(&item.id)
            && !spec.motion.placed()
        {
            // WThrow.kolAmmo is separate from the unit's secondary grenades.
            if *self.grenades.get_or_insert(4) == 0 {
                return Weapon::Body;
            }
            Weapon::Throw(grenade::Throw {
                spec,
                skill: weapon_skill(stats, actor),
                variant: item.variant,
            })
        } else if stats.floating_weapon
            && let Some(club) = data.melee_weapon(actor)
        {
            Weapon::Club(club)
        } else {
            Weapon::Body
        }
    }
}

// The room's sniper order sets weaponSkill independently of stance error.
pub(super) fn weapon_skill(stats: &Stats, actor: &ActorSpec) -> f32 {
    if actor.ai == "sniper" {
        2.
    } else {
        stats.skill
    }
}

// AI orders and Weapon.actions run independently. A blind pull can
// start a new attack; a follow-up cannot.
pub(super) enum Fire {
    Pull { locked: bool, error: f32 },
    FollowUp,
}

#[derive(Default, Clone)]
pub(super) struct Tactics {
    // A fixed gun turns with the body even while the legs continue away.
    pub(super) aim_side: Option<f32>,
    burst: u16,
    aim_error: f32,
    charge: u16,
    spent: u32,
    reload: u16,
    next_effect: u8,
    effect_delay: [u16; 2],
}

impl Tactics {
    pub(super) fn new(rig: Rig) -> Option<Box<Self>> {
        (rig == Rig::Ranger).then(|| {
            Box::new(Self {
                next_effect: fastrand::u8(50..=170),
                ..default()
            })
        })
    }

    pub(super) fn tick(&mut self) {
        self.charge = self.charge.saturating_sub(1);
        self.reload = self.reload.saturating_sub(1);
        for delay in &mut self.effect_delay {
            *delay = delay.saturating_sub(1);
        }
    }

    fn requesting(&mut self, period: u16, seen: bool, sniper: bool, shock: u8) -> bool {
        // UnitRaider.attack gates single pulls on shok, not aiAttackOch.
        if period == 0 {
            return shock == 0 && fastrand::f32() < if seen { 0.1 } else { 0.03 };
        }
        // UnitRaider.attack pauses a sniper's burst when celUnit is lost.
        // Other shooters can continue firing at their last aim point.
        if sniper && !seen {
            return false;
        }
        if self.burst == 0 {
            self.burst = (f32::from(period) * (0.8 + fastrand::f32() * 0.4)).round() as u16;
        }
        let active = self.burst > period / 4;
        self.burst -= 1;
        active
    }

    fn extra(
        &mut self,
        species: &Species,
        visible: bool,
        [origin, direction]: [Vec2; 2],
        skill: f32,
        (shooter, demask): (flight::Shooter, &mut Demask),
        ctx: &mut Context,
    ) {
        self.next_effect = self.next_effect.saturating_sub(1);
        if self.next_effect != 0 {
            return;
        }
        self.next_effect = fastrand::u8(50..=140);
        let slot = usize::from(!visible);
        let model = ["robomlau", "robogas"][slot];
        if self.effect_delay[slot] == 0
            && let Some((variant, spec)) = species
                .projectiles
                .iter()
                .enumerate()
                .find(|(_, p)| p.model == model)
        {
            // UnitRanger's rockets and gas inherit the primary gun's
            // owner skill, without its direct damage or hero bonuses.
            flight::Volley::weapon(
                species,
                variant,
                skill,
                shooter,
                self.aim_error,
                Demask::DEFAULT_SHINE,
            )
            .launch(
                demask,
                ctx.commands,
                ctx.journey.at,
                origin,
                direction,
                true,
            );
            self.effect_delay[slot] = spec.delay;
        }
    }
}

impl Combat {
    pub(super) fn can_climb(&self) -> bool {
        matches!(self.order, Order::Advance | Order::Search)
    }

    pub(in crate::creature) fn dashing(&self) -> bool {
        self.order == Order::Dash
    }

    pub(in crate::creature) fn charging(&self) -> bool {
        self.charging && !self.dashing()
    }
}

impl Brain {
    pub(in crate::creature) fn raider_contact(&mut self) {
        if self.combat.dashing() {
            self.decision = 5;
        }
    }

    // aiTCh is shared by orders, sight, grenade checks and direction changes.
    // Losing a sighting changes aiSpok. The current order runs to its end.
    fn order_expired(&mut self) -> bool {
        if self.decision > 0 {
            self.decision -= 1;
            return false;
        }
        match self.combat.order {
            Order::React => {
                if self.tracking {
                    self.memory = self.memory_limit() + 10;
                    self.combat.order = Order::Advance;
                    self.combat.siren_ready = true;
                } else {
                    self.combat.order = Order::Patrol;
                    self.mode = Mode::Patrol;
                }
            }
            Order::Prepare => {
                self.combat.order = Order::Dash;
                self.decision = 35;
            }
            _ => return true,
        }
        false
    }

    pub(super) fn next_order(
        &mut self,
        stats: &Stats,
        ai: &str,
        weapon: Weapon,
        delta: Vec2,
    ) -> bool {
        if !self.order_expired() {
            return false;
        }
        if self.memory == 0 {
            self.start_patrol(ai, stats.no_stroll);
            return false;
        }
        let limit = self.memory_limit();
        let alert = self.memory >= limit;
        // UnitRaider.budilo only broadcasts when entering combat.
        let notify = alert && !matches!(self.combat.order, Order::Advance | Order::Hold);
        self.combat.order = if !alert {
            Order::Search
        } else if ai == "sniper" {
            Order::Hold
        } else if stats.rig == Rig::Zebra && self.tracking && fastrand::f32() < 0.3 {
            Order::Prepare
        } else if matches!(weapon, Weapon::Gun(_))
            && self.memory >= limit + 8
            && delta.length_squared() < (stats.engagement / TILE).powi(2)
            && fastrand::f32() >= 0.3
        {
            Order::Hold
        } else {
            Order::Advance
        };
        self.decision = match self.combat.order {
            Order::Prepare => 20,
            Order::Hold if matches!(weapon, Weapon::Club(_)) => fastrand::u8(10..20),
            _ => fastrand::u8(100..200),
        };
        notify
    }

    // UnitRaider.control selects speed independently of the pose. A
    // moving gunner still trots, and walks when aiming backwards.
    pub(in crate::creature) fn raider_run(&self, stats: &Stats) -> bool {
        if self.combat.escaping() || self.combat.dashing() {
            return true;
        }
        if !self.mode.chasing() || stats.rig.winged() {
            return false;
        }
        let aiming_backwards = self
            .combat
            .tactics
            .as_ref()
            .is_some_and(|t| t.aim_side.is_some())
            && self.look_direction() * self.facing < 0.;
        !aiming_backwards && (stats.rig == Rig::Normal || self.combat.charging)
    }

    // UnitRaider.animate selects the stride from the current order.
    // Knockback and braking can temporarily exceed any gait's top speed.
    pub(in crate::creature) fn raider_gait(&self, species: &Species) -> Clip {
        let order = self.combat.order;
        if self.velocity.x == 0. || order == Order::Prepare {
            Clip::Stay
        } else if self.combat.charging && species.clips.contains_key(&Clip::Run) {
            Clip::Run
        } else if matches!(order, Order::Patrol | Order::Hold)
            && species.clips.contains_key(&Clip::Walk)
        {
            Clip::Walk
        } else {
            Clip::Trot
        }
    }

    pub(super) fn step_back_from_target(&mut self, stats: &Stats, body: &Body, dx: f32) {
        let toward = if dx == 0. { self.facing } else { dx.signum() };
        self.velocity.x = -toward * stats.run * 2. * SPEED;
        self.raider_jump(stats, body, 0.4);
    }

    // The feet follow aiNapr. Moving a fixed weapon to the other side
    // must not reverse the stride when the target crosses the muzzle.
    pub(super) fn steer_raider(&mut self, rig: Rig, dx: f32) {
        if self.decision % 15 != 1 || dx.abs() <= 100. / TILE {
            return;
        }
        let chance = if matches!(rig, Rig::Normal | Rig::Merc) {
            0.5
        } else {
            0.9
        };
        if fastrand::f32() < chance {
            self.facing = dx.signum();
        }
    }

    fn club_stance(&mut self, delta: Vec2) {
        let in_reach = delta.x.abs() > 50. / TILE && delta.x.abs() < 100. / TILE;
        match self.combat.order {
            Order::Advance if self.tracking && delta.y.abs() < REACH && in_reach => {
                self.combat.order = Order::Hold;
            }
            Order::Hold if !in_reach => self.combat.order = Order::Advance,
            _ => {}
        }
    }

    pub(super) fn squad_step(
        &mut self,
        species: &Species,
        actor: &ActorSpec,
        body: &Body,
        ctx: &mut Context,
        weapon: Weapon,
        mine: Option<Entity>,
    ) -> bool {
        let stats = &species.stats;
        let delta = self.target - (body.feet + Vec2::Y * body.size.y);
        let climbing = self.combat.climbing();
        let gun = matches!(weapon, Weapon::Gun(_));
        if gun {
            self.combat.tactics.get_or_insert_with(Default::default);
        }
        if matches!(weapon, Weapon::Club(_)) {
            self.club_stance(delta);
        }
        let order = if climbing || mine.is_some() {
            Order::Hold
        } else {
            self.combat.order
        };
        self.combat.charging =
            order == Order::Dash || order == Order::Advance && matches!(weapon, Weapon::Body);
        if matches!(order, Order::Hold | Order::Prepare) {
            self.mode = Mode::Idle;
            if !climbing {
                self.facing = if delta.x > 0. { 1. } else { -1. };
            }
            // State 4 gives one opportunity to leap back before
            // returning to the advance, even at point-blank range.
            if order == Order::Hold
                && gun
                && !climbing
                && mine.is_none()
                && delta.length_squared() < (200. / TILE).powi(2)
            {
                self.combat.order = Order::Advance;
                if self.ground.is_some() && fastrand::f32() < 0.6 {
                    self.step_back_from_target(stats, body, delta.x);
                }
            }
        } else {
            let fixed_aim = gun && !stats.floating_weapon && order == Order::Advance;
            if fixed_aim && let Some(tactics) = &mut self.combat.tactics {
                tactics.aim_side = Some(if delta.x > 0. { 1. } else { -1. });
            }
            self.steer_raider(stats.rig, delta.x);
            self.mode = if actor.ai == "sniper" {
                Mode::Idle
            } else if order == Order::Search {
                Mode::Search
            } else {
                Mode::Pursue
            };
            if self.mode.moving() {
                self.pursue_on_foot(stats, body);
            }
        }
        // Climbing holds the stride but does not grant an attack order.
        if mine.is_none() && matches!(self.combat.order, Order::Search | Order::Prepare) {
            return false;
        }
        let origin = self.attack_origin(species, body);
        if stats.rig == Rig::Ranger {
            let direction = (self.weapon_target(stats, origin) - origin).normalize_or_zero();
            let shooter = self.shooter();
            if let Some(tactics) = &mut self.combat.tactics {
                tactics.extra(
                    species,
                    self.tracking || mine.is_some(),
                    [origin, direction],
                    weapon_skill(stats, actor) * self.level.skill(),
                    (shooter, &mut self.demask),
                    ctx,
                );
            }
        }
        // Both the charge and the secondary shove use attKorp. Contact
        // requires overlapping bodies and consumes the player's immunity.
        if self.combat.charging && self.shock == 0 {
            return self.tracking;
        }
        match weapon {
            Weapon::Body => return self.tracking && self.shock == 0,
            Weapon::Club(_) => return self.tracking && fastrand::f32() < 0.1,
            Weapon::Gun(spec) => {
                // Ranger, mercenary and Enclave overrides omit both the
                // ladder check and UnitRaider's levitation penalty.
                let held = body.lifted && matches!(stats.rig, Rig::Normal | Rig::Zebra);
                if climbing && stats.rig != Rig::Ranger
                    || held
                        && stats.levit_attack < 1.
                        && (stats.levit_attack == 0. || fastrand::f32() > stats.levit_attack)
                {
                    return false;
                }
                let error = if held {
                    25.
                } else if stats.sniper {
                    0.
                } else if mine.is_some() || self.combat.order == Order::Hold {
                    5.
                } else {
                    16.
                };
                if self.wings.is_some() {
                    self.wing_attack(species, ctx, origin, error);
                }
                let locked = self.tracking || mine.is_some();
                self.squad_action(
                    species,
                    actor,
                    spec,
                    origin,
                    Fire::Pull { locked, error },
                    ctx,
                );
            }
            Weapon::Throw(throw) => {
                if self.tracking && fastrand::f32() < 0.02 {
                    let target = self.target;
                    throw.launch(
                        self,
                        ctx.catalog,
                        ctx.commands,
                        origin,
                        target,
                        stats.actor_faction(actor),
                    );
                }
            }
        }
        self.tracking && delta.length_squared() < (100. / TILE).powi(2) && fastrand::f32() < 0.1
    }

    pub(super) fn squad_action(
        &mut self,
        species: &Species,
        actor: &ActorSpec,
        spec: &RangedSpec,
        origin: Vec2,
        trigger: Fire,
        ctx: &mut Context,
    ) {
        if let Some(attack) = self.gun_action(
            species,
            actor,
            spec,
            origin,
            trigger,
            ctx.source,
            ctx.journey.at,
            ctx.content,
            ctx.commands,
            Some(&ctx.senses.population),
            |cmd, sample| {
                cmd.write_message(SpatialCue(Cue(sample.into(), 1.), origin));
            },
        ) {
            ctx.commands.write_message(attack);
        }
    }

    // Both visible and cached gunners pay the same warmup, ammunition,
    // attack and reload clocks. Only the destination for feedback changes.
    fn gun_action(
        &mut self,
        species: &Species,
        actor: &ActorSpec,
        spec: &RangedSpec,
        origin: Vec2,
        trigger: Fire,
        source: usize,
        at: crate::room::RoomKey,
        content: &PipData,
        commands: &mut Commands,
        population: Option<&opponents::Population>,
        mut sound: impl FnMut(&mut Commands, &str),
    ) -> Option<Attack> {
        let stats = &species.stats;
        let variant = actor.equipped.as_ref()?.variant;
        let entry = content.entries.get(&Good::Weapon)?.get(&spec.id)?;
        let crate::pip_data::MagazineSpec {
            capacity,
            cost,
            reload_ticks: reload,
        } = entry.magazine(variant);
        let period = if stats.burst == 0 && capacity > 10 {
            capacity.div_ceil(2) as u16
        } else {
            u16::from(stats.burst)
        };
        let state = self.combat.tactics.as_mut()?;
        let requested = match trigger {
            Fire::Pull { locked, error } => {
                state.aim_error = error;
                if !state.requesting(period, locked, stats.sniper, self.shock) {
                    return None;
                }
                true
            }
            Fire::FollowUp => false,
        };
        if state.reload > 0 {
            return None;
        }
        let aim_error = state.aim_error;
        if capacity > 0 && capacity.saturating_sub(state.spent) < cost {
            if requested {
                state.spent = 0;
                state.reload = reload.saturating_add(self.combat.recovery);
                if !entry.reload_sound.is_empty() {
                    sound(commands, &entry.reload_sound);
                }
            }
            return None;
        }
        if requested {
            if !spec.prepare.is_empty() && (spec.prepare == spec.sound || state.charge == 0) {
                sound(commands, &spec.prepare);
            }
            state.charge = state
                .charge
                .saturating_add(2)
                .min(spec.warmup.saturating_add(10));
            if state.charge < spec.warmup || self.combat.recovery > 0 {
                return None;
            }
            self.combat.recovery = (spec.rapid as u16).saturating_mul(u16::from(spec.burst) + 1);
        }
        if capacity > 0 {
            state.spent += cost;
        }
        let skill = weapon_skill(stats, actor) * self.level.skill();
        self.veil.exposure(spec.shine);
        let aim = self.weapon_target(stats, origin);
        if spec.radius > 0.
            && let Some(variant) = species.projectiles.iter().position(|p| p.model == spec.id)
        {
            let volley = flight::Volley::weapon(
                species,
                variant,
                skill,
                self.shooter(),
                aim_error,
                spec.shine,
            );
            let volley = if population.is_some() {
                volley
            } else {
                volley.fixed_aim()
            };
            volley.launch(
                &mut self.demask,
                commands,
                at,
                origin,
                (aim - origin).normalize_or_zero(),
                false,
            );
            let sample = &species.projectiles[variant].sound;
            if !sample.is_empty() {
                sound(commands, sample);
            }
            return None;
        }
        self.expose(spec.shine);
        let mut damage = spec.damage;
        if matches!(stats.rig, Rig::Ranger | Rig::Encl) {
            if damage < 20. {
                damage *= 1.2;
            }
            damage *= 1.2;
            if stats.rig == Rig::Encl {
                self.combat.arm_frame = 1;
                damage *= 1.25;
            }
        }
        if self.level.hero == 1 {
            damage *= 1.5;
        }
        Some(Attack {
            origin,
            source: Source::Ranged(projectile::Volley {
                mount: stats.weapon_mount(),
                gunner: crate::pulse::Gunner::Resident(source),
                rival: match population {
                    Some(live) => live.shot_target(self.rival),
                    None => self.inactive.local_target,
                },
                id: spec.id.clone(),
                variant,
                faction: stats.actor_faction(actor),
                aim,
                skill,
                precision: self.ailments.modifiers.precision,
                spread: spec.deviation / (skill + 0.01) + aim_error,
            }),
            damage,
            penetration: spec.penetration,
            critical: Critical::weapon(spec.crit, spec.crit_damage, self.level.value),
            kind: spec.kind,
            sound: if spec.sound == spec.prepare {
                String::new()
            } else {
                spec.sound.clone()
            },
        })
    }

    pub(in crate::creature) fn resident_weapon(
        &mut self,
        species: &Species,
        body: &Body,
        index: usize,
        aim: Option<super::super::resident::Aim>,
        field: &mut super::super::ResidentField,
    ) -> bool {
        let obj = &body.room.objects[index];
        let Some(actor) = obj.actor.as_ref() else {
            return false;
        };
        let stats = &species.stats;
        let locked = matches!(aim, Some(super::super::resident::Aim::Rival));
        let gun = match self.combat.weapon(stats, actor, field.pip) {
            Weapon::Throw(throw) => {
                let origin = self.attack_origin(species, body);
                let target = self.target;
                if locked
                    && fastrand::f32() < 0.02
                    && let Some(item) = throw.prepare(
                        self,
                        field.catalog,
                        origin,
                        target,
                        stats.actor_faction(actor),
                    )
                {
                    (field.toss)(item);
                    (field.sound)(origin, &throw.spec.sound);
                }
                return true;
            }
            Weapon::Gun(gun) => gun,
            Weapon::Body | Weapon::Club(_) => return false,
        };
        let trigger = if self.combat.follow_up(gun) {
            Fire::FollowUp
        } else if aim.is_some() {
            Fire::Pull {
                locked,
                error: if stats.sniper { 0. } else { 5. },
            }
        } else {
            return true;
        };
        self.combat.tactics.get_or_insert_with(Default::default);
        let origin = self.attack_origin(species, body);
        let report = &mut *field.sound;
        if let Some(attack) = self.gun_action(
            species,
            actor,
            gun,
            origin,
            trigger,
            index,
            field.key,
            field.pip,
            field.commands,
            None,
            |_, sample| report(origin, sample),
        ) {
            attack.launch_hidden(
                field.commands,
                field.catalog,
                field.pip,
                (body.room, field.key, ShotScene::Scheduled),
                field.art,
                |sample| report(origin, sample),
            );
        }
        true
    }
}

#[test]
fn only_a_completed_reaction_arms_the_siren_until_patrol_resumes() {
    for tracking in [false, true] {
        let mut guard = Brain {
            tracking,
            combat: Combat {
                order: Order::React,
                ..default()
            },
            ..default()
        };
        assert!(!guard.order_expired());
        assert_eq!(guard.combat.siren_ready, tracking);
        assert!(!guard.combat.alerted);
        guard.start_patrol("stay", false);
        assert!(!guard.combat.siren_ready);
    }
}

#[test]
fn zebra_dash_has_a_windup_and_shortens_on_contact() {
    let mut brain = Brain {
        decision: 20,
        combat: Combat {
            order: Order::Prepare,
            ..default()
        },
        ..default()
    };
    for _ in 0..20 {
        assert!(!brain.order_expired());
        assert_eq!(brain.combat.order, Order::Prepare);
    }
    assert!(!brain.order_expired());
    assert!(brain.combat.dashing());
    assert_eq!(brain.decision, 35);
    brain.raider_contact();
    assert_eq!(brain.decision, 5);
}

#[test]
fn a_lost_sighting_keeps_the_order_and_does_not_flip_the_stride() {
    let mut brain = Brain {
        facing: 1.,
        decision: 17,
        memory: MEMORY - 1,
        combat: Combat {
            order: Order::Advance,
            ..default()
        },
        ..default()
    };
    for countdown in (0..17).rev() {
        assert!(!brain.order_expired());
        assert_eq!(brain.decision, countdown);
        let distance = if countdown % 15 == 1 { 100. } else { 300. };
        brain.steer_raider(Rig::Normal, -distance / TILE);
        assert_eq!(brain.facing, 1.);
        assert_eq!(brain.combat.order, Order::Advance);
    }
    assert!(brain.order_expired());
}

#[test]
fn an_expired_search_aims_ahead_without_cutting_short_the_order() {
    let body = Body {
        room: &crate::creature::tests::arena(),
        feet: vec2(4., 2.),
        size: vec2(1.25, 1.75),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        facing: -1.,
        memory: 1,
        target: vec2(7., 1.),
        combat: Combat {
            order: Order::Search,
            ..default()
        },
        ..default()
    };
    brain.rest_aim(&body);
    assert_eq!(brain.target, vec2(7., 1.));
    brain.memory = 0;
    brain.rest_aim(&body);
    assert_eq!(brain.target, vec2(1.5, 3.75));
    assert_eq!(brain.combat.order, Order::Search);
}

#[test]
fn a_levitated_club_only_holds_the_middle_distance() {
    let mut brain = Brain {
        tracking: true,
        combat: Combat {
            order: Order::Advance,
            ..default()
        },
        ..default()
    };
    for (x, y, expected) in [
        (75., 80., Order::Advance),
        (75., 0., Order::Hold),
        (50., 0., Order::Advance),
        (65., 0., Order::Hold),
        (100., 0., Order::Advance),
    ] {
        brain.club_stance(vec2(x, y) / TILE);
        assert_eq!(brain.combat.order, expected);
    }
}

#[test]
fn shock_blocks_single_pulls_but_not_the_burst_clock() {
    let mut tactics = Tactics {
        burst: 16,
        ..default()
    };
    assert!(!tactics.requesting(0, true, false, 1));
    assert!(tactics.requesting(60, true, true, 33));
    assert_eq!(tactics.burst, 15);
    assert!(!tactics.requesting(60, true, true, 33));
    assert_eq!(tactics.burst, 14);
}

#[test]
fn ranger_pauses_a_burst_on_lost_sight() {
    let mut tactics = Tactics {
        burst: 16,
        ..default()
    };
    assert!(!tactics.requesting(60, false, true, 0));
    assert_eq!(tactics.burst, 16);
    assert!(tactics.requesting(60, true, true, 0));
    assert!(!tactics.requesting(60, true, true, 0));
    tactics.burst = 16;
    assert!(tactics.requesting(60, false, false, 0));
    assert!(!tactics.requesting(60, false, false, 0));
}

#[test]
#[ignore = "requires compiled military base templates"]
fn base_prisoners_remain_unarmed_allies_and_the_commander_keeps_her_variant() {
    let game = crate::content::test_game();
    let books: BTreeMap<String, crate::room::expedition::Library> =
        game.decode("libraries").unwrap();
    let data: CreatureData = game.decode("creatures").unwrap();
    let base = &books["random_mbase"];
    let mut prisoners = 0;
    let mut found_commander = false;
    for obj in base
        .templates
        .iter()
        .flat_map(|template| &template.room.objects)
    {
        let Some(actor) = &obj.actor else { continue };
        if matches!(obj.id.as_str(), "zebra1" | "zebra4") {
            let stats = &data.entries[&obj.id].stats;
            assert_eq!(stats.faction_for(obj), 100);
            assert!(actor.gear.is_empty() && actor.variants.is_empty());
            assert_eq!(obj.hp, base.encounters[&obj.id].hp * 0.1);
            prisoners += 1;
        } else if obj.id == "ranger3" && actor.hero == 1 {
            // The room overrides the unit health multiplier.
            assert_eq!(obj.hp, base.encounters[&obj.id].hp * 2.);
            assert_eq!(actor.ai, "quiet");
            let [choice] = &actor.gear[..] else {
                panic!("expected a fixed loadout")
            };
            assert_eq!((choice.item.id.as_str(), choice.item.variant), ("lmg", 1));
            found_commander = true;
        }
    }
    assert!(found_commander && prisoners > 0);
    assert!(
        data.entries["ranger1"]
            .projectiles
            .iter()
            .any(|p| p.model == "glau" && p.splash > 0.)
    );
}
