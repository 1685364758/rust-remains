//! UnitBossNecr. The actor clock drives movement choices, curses, and
//! defenses independently. Motion still uses the common fixed-step solver.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Idle,
    Flee,
    Volley,
    Defend,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Guard {
    Shadow,
    Conceal,
    Heal,
}

impl Guard {
    fn next(self) -> Self {
        match self {
            Self::Shadow => Self::Conceal,
            Self::Conceal => Self::Heal,
            Self::Heal => Self::Shadow,
        }
    }
}

#[derive(Clone)]
pub(super) struct State {
    ghost: bool,
    action: Action,
    remaining: u16,
    through: u8,
    attack: u16,
    round: u32,
    curse: u16,
    defense: u16,
    next_guard: Guard,
    guard: Option<(Guard, u16)>,
    shot: u16,
}

impl State {
    pub(super) fn new(ghost: bool) -> Self {
        Self {
            ghost,
            action: Action::Idle,
            remaining: 80,
            through: 0,
            attack: 150,
            round: 0,
            curse: 150,
            defense: 200,
            next_guard: Guard::Shadow,
            guard: None,
            shot: 0,
        }
    }

    pub(super) fn ghost(&self) -> bool {
        self.ghost
    }

    pub(super) fn shadow(&self) -> bool {
        matches!(self.guard, Some((Guard::Shadow, _)))
    }

    pub(super) fn concealed(&self) -> bool {
        matches!(self.guard, Some((Guard::Conceal, _)))
    }

    pub(super) fn casting(&self) -> bool {
        self.action == Action::Defend
    }

    pub(super) fn reenter(&mut self, ghost: bool) {
        self.ghost = ghost;
        self.action = Action::Idle;
        self.shot = 0;
    }

    pub(super) fn revive(&mut self) {
        self.reenter(true);
        self.guard = None;
        self.remaining = 10;
    }

    pub(super) fn hit(&mut self, damage: f32) {
        if self.action == Action::Idle {
            self.action = Action::Flee;
        }
        if self.defense == 0 && damage > 0. && self.action == Action::Flee {
            self.action = Action::Defend;
            self.remaining = 30;
        }
        self.curse = self.curse.saturating_sub((damage / 40.) as u16);
        self.attack = self.attack.saturating_sub((damage / 30.) as u16);
    }

    /// An odd turn is a summon. A missed sight test or the shadow form
    /// consumes the volley and takes the next summon on the same frame.
    fn next_attack(&mut self, seen: bool) -> Option<Brood> {
        if self.round.is_multiple_of(2) {
            self.round += 1;
            if seen && !self.shadow() {
                return None;
            }
        }
        let selection = (self.round % if self.ghost { 8 } else { 6 }) / 2;
        self.round += 1;
        Some([Brood::Necrotic, Brood::Pink, Brood::Swarm, Brood::Jumper][selection as usize])
    }
}

/// UnitBossNecr.spawn always uses explicit variants, even when the
/// corresponding population entry normally rolls from a leveled pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Brood {
    Necrotic,
    Pink,
    Swarm,
    Jumper,
}

impl Brood {
    pub(super) fn definition(self) -> (&'static str, f32) {
        match self {
            Self::Necrotic => ("zombie7", 0.85),
            Self::Pink => ("zombie8", 0.75),
            Self::Swarm => ("necros", 0.65),
            Self::Jumper => ("zombie9", 0.65),
        }
    }
}

impl State {
    fn protect(&mut self, lifted: bool) -> Guard {
        self.defense = 600;
        let choice = if lifted {
            Guard::Shadow
        } else {
            self.next_guard
        };
        self.next_guard = self.next_guard.next();
        if choice != Guard::Heal {
            self.guard = Some((choice, 250));
        }
        if choice == Guard::Shadow {
            self.attack = 5;
        }
        choice
    }

    fn clocks(&mut self, context: &mut raider::Context, room: &Room) {
        if let Some((_, time)) = &mut self.guard {
            *time -= 1;
            if *time <= 1 {
                self.guard = None;
            }
        }
        self.defense = self.defense.saturating_sub(1);
        self.shot = self.shot.saturating_sub(1);
        if self.curse > 0 {
            self.curse -= 1;
        } else {
            let pattern = if self.ghost && fastrand::f32() < 0.25 {
                2
            } else {
                u8::from(fastrand::f32() < 0.25)
            };
            cast_curse(
                context.commands,
                room,
                context.actor,
                if self.ghost { 2 } else { 1 },
                pattern,
            );
            let interval = if self.ghost { 220. } else { 300. };
            self.curse = ((fastrand::f32() * 1.6 + 0.2) * interval) as u16;
        }
    }

    fn attack_step(
        &mut self,
        context: &mut raider::Context,
        body: &Body,
        observer: Observer,
        faction: i32,
    ) -> bool {
        if matches!(self.action, Action::Volley | Action::Defend) {
            return false;
        }
        if self.attack > 0 {
            self.attack -= 1;
            return false;
        }
        let seen = self.round.is_multiple_of(2)
            && !self.shadow()
            && context
                .senses
                .detect(body.room, context.actor, &context.vitals.bonuses, observer)
                == Detection::Seen;
        self.attack = ((fastrand::f32() * 0.6 + 0.7) * 350.) as u16;
        if let Some(brood) = self.next_attack(seen) {
            context.commands.write_message(Conjuration::Raise {
                source: context.source,
                brood,
                faction,
            });
            return false;
        }
        self.guard = None;
        self.action = Action::Volley;
        self.remaining = 140;
        true
    }
}

impl Brain {
    pub(crate) fn ghost_form(&self) -> bool {
        self.necr.as_ref().is_some_and(|state| state.ghost())
    }

    pub(super) fn in_shadow(&self) -> bool {
        self.necr.as_ref().is_some_and(|state| state.shadow())
    }

    pub(super) fn necr_pose(&self, lifted: bool) -> Clip {
        if self.necr.as_ref().is_some_and(|state| state.casting()) {
            Clip::Cast
        } else if self.ground.is_none() {
            if lifted { Clip::Derg } else { Clip::Jump }
        } else if self.velocity.x.abs() < SPEED {
            Clip::Stay
        } else if self.mode == Mode::Pursue {
            Clip::Run
        } else {
            Clip::Trot
        }
    }

    /// Returns true only on the frame a healing spell resolves. Merely
    /// checking HP would otherwise wake the initially hidden HUD bar.
    pub(super) fn necr_step(
        &mut self,
        species: &Species,
        body: &Body,
        context: &mut raider::Context,
        _entity: Entity,
    ) -> bool {
        let stats = &species.stats;
        let obj = &body.room.objects[context.source];
        if !context.active() {
            self.mode = Mode::Idle;
            return false;
        }
        let observer = body.observer(stats, self.facing, self.level, self.notice_delay);
        let at_edge = self.at_edge(body.feet.x);
        let shooter = self.shooter();
        let state = self.necr.as_mut().expect("necromancer controller");
        let mut protection = None;
        if body.lifted && state.defense == 0 {
            protection = Some(state.protect(true));
        }
        self.through = state.through > 0;
        state.through = state.through.saturating_sub(1);
        state.clocks(context, body.room);
        self.stun = self.stun.saturating_sub(1);

        let volley = state.attack_step(context, body, observer, stats.faction_for(obj));
        if volley {
            self.velocity.x *= 0.5;
            #[cfg(feature = "client")]
            context
                .commands
                .write_message(view::Flash("necrblast3", observer.center));
        }
        let mut jump = 0.;
        if state.remaining > 0 {
            state.remaining -= 1;
        } else {
            if state.action == Action::Defend {
                protection = Some(state.protect(false));
                state.action = Action::Idle;
            }
            let away = if self.target.x > body.feet.x { -1. } else { 1. };
            if state.action == Action::Idle {
                state.action = Action::Flee;
                self.facing = if fastrand::f32() < 0.8 { away } else { -away };
            } else {
                if fastrand::bool() {
                    self.facing = away;
                }
                state.action = if fastrand::f32() < 0.7 {
                    Action::Flee
                } else {
                    Action::Idle
                };
            }
            if fastrand::f32() < 0.3 {
                jump = 1.;
            }
            if fastrand::f32() < 0.3 {
                self.through = true;
                state.through = 5;
            }
            state.remaining = fastrand::u16(40..140);
        }

        if let Some(guard) = protection {
            #[cfg(feature = "client")]
            context.commands.write_message(view::StatusParticle {
                source: _entity,
                position: observer.center,
                name: "black",
            });
            if guard == Guard::Conceal {
                self.veil = veil::Veil::Cloaked(0);
            }
        }
        let hidden = state.concealed() && context.vitals.bonuses.value("infravis", 0.) == 0.;
        self.veil.conceal(hidden, false, false);

        let update = state.remaining % 10 == 1;
        if update || volley {
            (self.target, self.aimed_at_pet) =
                context.boss_target(body.room, stats, if update { 0.4 } else { 0. });
            self.tracking = true;
        }
        let delta = self.target - body.feet - Vec2::Y * body.size.y;
        self.mode = Mode::Idle;
        match state.action {
            Action::Idle => {
                if self.velocity.x.abs() > 0.5 * SPEED {
                    self.facing = self.velocity.x.signum();
                }
            }
            Action::Flee => {
                self.mode = Mode::Pursue;
                if update
                    && delta.y.abs() < 80. / TILE
                    && delta.x.abs() < 400. / TILE
                    && delta.x != 0.
                {
                    self.facing = -delta.x.signum();
                }
                if self.wall_ahead() {
                    self.turn -= 1;
                    if delta.x * self.facing < 0. || self.turn < 0 {
                        self.facing = -self.facing;
                        self.turn = fastrand::i16(5..25);
                    }
                    self.wall = None;
                }
                if self.ground.is_some() {
                    if at_edge && fastrand::f32() < 0.8 {
                        jump = 0.4;
                    }
                    let home = obj.center[1] - body.size.y * 0.5;
                    if home - body.feet.y >= 35. / TILE {
                        jump = 0.6;
                    }
                    if jump > 0. {
                        self.velocity.y = stats.jump * SPEED * jump;
                        if self.facing < 0. {
                            self.velocity.x *= 0.8;
                        } else {
                            self.velocity.x += self.facing * stats.acceleration * 2. * SPEED;
                        }
                    }
                }
            }
            Action::Volley => {
                self.velocity.x *= 0.7;
                self.facing = if delta.x > 0. { 1. } else { -1. };
                if state.remaining < 120 && state.shot == 0 {
                    let origin = body.feet + Vec2::Y * body.size.y * 0.58;
                    let spec = &species.projectiles[0];
                    flight::Volley::primary(species, shooter).launch(
                        &mut self.demask,
                        context.commands,
                        context.journey.scene.at,
                        origin,
                        (self.target - origin).normalize_or(Vec2::X * self.facing),
                        true,
                    );
                    state.shot = spec.delay;
                }
            }
            Action::Defend => {}
        }
        protection == Some(Guard::Heal)
    }
}

mod wave;
pub(super) use wave::{Conjuration, resolve as resolve_conjurations};

#[test]
fn defenses_alternate_and_the_second_life_extends_the_summon_cycle() {
    let mut state = State::new(false);
    state.hit(120.);
    assert!(state.action == Action::Flee);
    assert_eq!((state.curse, state.attack), (147, 146));
    state.defense = 0;
    state.hit(40.);
    assert!(state.casting());
    assert_eq!(state.remaining, 30);
    assert!(state.protect(false) == Guard::Shadow);
    assert_eq!(state.attack, 5);
    // Shadow and a blocked line of sight both skip the ranged attack.
    assert_eq!(state.next_attack(true), Some(Brood::Necrotic));
    state.guard = None;
    assert_eq!(state.next_attack(false), Some(Brood::Pink));
    assert_eq!(state.next_attack(true), None);
    assert_eq!(state.next_attack(true), Some(Brood::Swarm));
    let mut mortal = state.clone();
    assert_eq!(mortal.next_attack(false), Some(Brood::Necrotic));
    assert!(state.protect(false) == Guard::Conceal);
    state.revive();
    assert!(state.ghost() && state.guard.is_none());
    assert_eq!(state.next_attack(false), Some(Brood::Jumper));
    assert!(state.protect(false) == Guard::Heal);
    assert!(state.protect(true) == Guard::Shadow);
}
