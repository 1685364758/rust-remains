//! Both raider chiefs follow a scripted cycle. Closing the distance
//! during the aiming phases switches to a rush without restarting its timer.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Wait,
    Rush,
    Aim,
    Volley,
    Quake,
    Recover,
}

#[derive(Clone)]
pub(super) struct State {
    phase: Phase,
    left: u16,
    jump: u8,
    called: u8,
    start_y: f32,
}

impl State {
    pub(super) fn new(obj: &Object) -> Self {
        Self {
            phase: Phase::Wait,
            left: 80,
            jump: 0,
            called: lost_quarters(obj.hp, obj.full_health()),
            start_y: obj.center[1] - obj.size[1] * 0.5,
        }
    }

    pub(super) fn reset(&mut self) {
        self.phase = Phase::Wait;
    }

    fn step(&mut self, stunned: bool) {
        self.jump = self.jump.saturating_sub(1);
        if stunned {
            self.phase = Phase::Wait;
            self.left = 3;
        }
        if self.left != 0 {
            self.left -= 1;
            return;
        }
        self.phase = match self.phase {
            Phase::Wait | Phase::Recover => Phase::Rush,
            Phase::Rush => Phase::Aim,
            Phase::Aim => Phase::Volley,
            Phase::Volley => Phase::Quake,
            Phase::Quake => Phase::Recover,
        };
        self.left = match self.phase {
            Phase::Rush | Phase::Volley => fastrand::u16(150..250),
            _ => 30,
        };
    }
}

fn lost_quarters(hp: f32, full: f32) -> u8 {
    ((full - hp) / full * 4.).floor() as u8
}

impl Brain {
    pub(in crate::creature) fn quaking(&self) -> bool {
        self.combat
            .chief
            .as_ref()
            .is_some_and(|s| s.phase == Phase::Quake)
    }

    pub(in crate::creature) fn boss_active(&self) -> bool {
        self.combat.chief.is_some()
            || self.ultra.is_some()
            || self.moon.is_some()
            || self.necr.is_some()
            || self.mega_drone()
    }

    pub(in crate::creature) fn body_strength(&self, rig: Rig, player_vx: f32) -> f32 {
        if let Some(state) = &self.combat.chief {
            let speed = match state.phase {
                Phase::Rush => (self.velocity.x - player_vx).abs(),
                Phase::Recover => self.velocity.x.abs(),
                _ => 0.,
            };
            if speed <= 8. * SPEED {
                return 0.5;
            }
        }
        if self.combat.look.is_some() {
            return if (self.combat.charging || self.combat.grenades.is_some())
                && self.velocity.x.abs() > 8. * SPEED
            {
                1.
            } else {
                0.5
            };
        }
        if rig == Rig::Bossalicorn
            || matches!(rig, Rig::Alicorn | Rig::Hellhound) && self.shock > 0
            || self.ultra.as_ref().is_some_and(|u| u.attacking())
        {
            0.5
        } else {
            1.
        }
    }

    pub(in crate::creature) fn calls_backup(&mut self, obj: &Object, hp: f32) -> bool {
        if obj.actor.as_ref().is_none_or(|a| a.campaign < 0) {
            return false;
        }
        // A fatal hit can already have replaced the live brain with a body.
        let Some(state) = &mut self.combat.chief else {
            return hp <= 0.;
        };
        if lost_quarters(hp, obj.full_health()) <= state.called {
            return false;
        }
        state.called += 1;
        true
    }

    pub(in crate::creature) fn chief(
        &mut self,
        stats: &Stats,
        obj: &Object,
        body: &Body,
        ctx: &mut Context,
    ) -> bool {
        let stunned = self.stun > 0;
        self.stun = self.stun.saturating_sub(1);
        self.combat.recovery = self.combat.recovery.saturating_sub(1);
        self.mode = Mode::Idle;
        if !ctx.active() {
            return false;
        }
        let edge = self.at_edge(body.feet.x);
        let Some(state) = self.combat.chief.as_mut() else {
            return false;
        };
        state.step(stunned);
        if state.left % 10 == 1 {
            (self.target, self.aimed_at_pet) = ctx.boss_target(body.room, stats, 0.4);
            self.tracking = true;
        }
        if !self.tracking || state.phase == Phase::Wait {
            return false;
        }
        let origin = body.feet + Vec2::Y * body.size.y * 0.58;
        let delta = self.target - (body.feet + Vec2::Y * body.size.y);
        let distance2 = delta.length_squared();
        self.through = delta.y < -160. / TILE;
        let armed = matches!(state.phase, Phase::Aim | Phase::Volley);
        if state.phase == Phase::Rush || armed && delta.x.abs() > stats.engagement / TILE {
            self.mode = if state.phase == Phase::Rush {
                Mode::Pursue
            } else {
                Mode::Patrol
            };
            if state.left % 15 == 1 && fastrand::bool() && delta.x.abs() > 100. / TILE {
                self.facing = delta.x.signum();
            }
            if self.wall.is_some_and(|side| side.blocks(self.facing)) {
                self.turn -= 1;
                if delta.x * self.facing < 0. || self.turn < 0 {
                    self.facing = -self.facing;
                    self.turn = fastrand::i16(5..25);
                }
                self.wall = None;
            }
            if self.ground.is_some() && state.jump == 0 {
                let fallen = state.start_y - body.feet.y >= 40. / TILE;
                let jump = if fallen || stats.id == "bossraider" && delta.y > 100. / TILE {
                    1.
                } else if edge && delta.y >= -40. / TILE && fastrand::bool() {
                    0.5
                } else {
                    0.
                };
                if jump > 0. {
                    state.jump = fastrand::u8(30..80);
                    self.velocity.y = stats.jump * jump * SPEED;
                    if self.facing < 0. {
                        self.velocity.x *= 0.8;
                    } else {
                        self.velocity.x += stats.acceleration * 2. * SPEED;
                    }
                }
            }
        } else if armed {
            self.facing = if delta.x > 0. { 1. } else { -1. };
            if distance2 < (200. / TILE).powi(2) {
                state.phase = Phase::Rush;
            }
        }
        let fire = match state.phase {
            Phase::Rush => return true,
            Phase::Quake if state.left == 5 => {
                let offset = (fastrand::f32() - 0.5) * 40. / TILE;
                quake::start(
                    ctx.commands,
                    ctx.journey.at,
                    body.feet + Vec2::X * offset,
                    40.,
                );
                return false;
            }
            Phase::Recover => {
                if state.left == 5 && stats.id == "bossraider1" {
                    let center = body.feet + Vec2::Y * body.size.y * 0.5;
                    ctx.commands
                        .write_message(nest::Hatch::Deploy(ctx.source, center));
                }
                fastrand::f32() < 0.02
            }
            Phase::Volley => {
                if self.combat.burst == 0 {
                    self.combat.burst = ((0.8 + fastrand::f32() * 0.4) * 12.).round() as u8;
                }
                self.combat.burst -= 1;
                self.combat.burst >= 3
            }
            _ => return false,
        };
        // UnitBossRaider fires at its last sighting even after the target
        // ducks behind cover. The projectile resolves the obstructing tile.
        if fire
            && self.combat.recovery == 0
            && let Some(gear) = obj.actor.as_ref().and_then(|a| a.equipped.as_ref())
            && let Some(choices) = ctx.content.ranged.get(&gear.id)
            && let Some(spec) = choices
                .get(usize::from(gear.variant))
                .or_else(|| choices.first())
        {
            self.combat.recovery = spec.rapid.ceil() as u16;
            self.expose(spec.shine);
            let skill = stats.skill * self.level.skill();
            ctx.commands.write_message(Attack {
                origin,
                source: Source::Ranged(projectile::Volley {
                    mount: stats.weapon_mount(),
                    gunner: crate::pulse::Gunner::Resident(ctx.source),
                    rival: ctx.senses.population.shot_target(self.rival),
                    id: spec.id.clone(),
                    variant: gear.variant,
                    faction: stats.faction_for(obj),
                    aim: self.target,
                    skill,
                    precision: self.ailments.modifiers.precision,
                    spread: spec.deviation / (skill + 0.01),
                }),
                damage: spec.damage * self.level.weapon(),
                penetration: spec.penetration,
                critical: Critical::weapon(spec.crit, spec.crit_damage, self.level.value),
                kind: spec.kind,
                sound: spec.sound.clone(),
            });
        }
        distance2 < (100. / TILE).powi(2) && fastrand::f32() < 0.1
    }
}

#[test]
fn chief_cycles_keep_the_entry_tick_and_interrupt_on_stun() {
    let mut state = State {
        phase: Phase::Volley,
        left: 0,
        jump: 0,
        called: 0,
        start_y: 0.,
    };
    state.step(false);
    assert_eq!((state.phase, state.left), (Phase::Quake, 30));
    for _ in 0..25 {
        state.step(false);
    }
    assert_eq!((state.phase, state.left), (Phase::Quake, 5));
    for _ in 0..6 {
        state.step(false);
    }
    assert_eq!((state.phase, state.left), (Phase::Recover, 30));
    state.step(true);
    assert_eq!((state.phase, state.left), (Phase::Wait, 2));
    assert_eq!(lost_quarters(75., 100.), 1);
    assert_eq!(lost_quarters(75.1, 100.), 0);
}
