//! UnitPet uses a mounted Weapon. It has its own magazine and trigger,
//! but the resulting bullets follow the same path as other allied fire.
use super::pet::Kind;
use crate::{
    pip_data::{Affliction, RangedSpec},
    play::{
        Cue, PlayerId, SpatialCue,
        ranged::{AlliedCycle, Discharge, Flights},
    },
    room::TILE,
};
use bevy::prelude::*;

struct Gun {
    symbol: &'static str,
    mount: Vec2,
    capacity: u32,
    reload: u16,
    round: RangedSpec,
}

impl Gun {
    // UnitPet.setLevel replaces the base damage; neither weapon inherits
    // the player's skill, critical chance or ammunition modifiers.
    fn mounted(kind: Kind, damage: f32) -> Option<Self> {
        let round = RangedSpec {
            damage,
            count: 1,
            destroy: 10.,
            rapid: 2.,
            warmup: 10,
            ..default()
        };
        Some(match kind {
            Kind::Moon => return None,
            Kind::Phoenix => Self {
                symbol: "visphoenix",
                mount: vec2(15., 1.) / TILE,
                capacity: 30,
                reload: 60,
                round: RangedSpec {
                    precision: 8.,
                    kind: 3,
                    decal: 11,
                    speed: 40.,
                    deviation: 8.,
                    stream: 2,
                    turn_active: 5.,
                    penetration: 5.,
                    ..round
                },
            },
            Kind::Owl => Self {
                symbol: "visowllaser",
                mount: vec2(11., -1.) / TILE,
                capacity: 15,
                reload: 30,
                round: RangedSpec {
                    precision: 15.,
                    kind: 5,
                    decal: 12,
                    speed: 2000.,
                    turn_active: 1.,
                    penetration: 50.,
                    status: Some(Affliction::Blindness),
                    chance: 0.02,
                    ..round
                },
            },
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Weapon {
    elapsed: f32,
    cycle: AlliedCycle,
    mount: Vec2,
    flash: u8,
}

impl Weapon {
    pub(super) fn enter(&mut self) {
        // UnitPlayer.setLocPos calls Weapon.setNull through the pet. Keep
        // ammunition, cancel recovery and reload. Warmup expires during
        // the entrance delay and the mixer stops the old spatial loop.
        *self = Self {
            cycle: self.cycle.stowed(),
            ..default()
        };
    }

    pub(super) fn round(kind: Kind, damage: f32) -> Option<RangedSpec> {
        Gun::mounted(kind, damage).map(|gun| gun.round)
    }

    #[cfg(feature = "client")]
    pub(super) fn flash(&self) -> Option<(Vec2, f32, usize)> {
        (self.flash > 0).then(|| (self.mount, self.cycle.angle, usize::from(4 - self.flash)))
    }

    fn trigger(&mut self, gun: &Gun, held: bool) -> (bool, bool) {
        match self
            .cycle
            .step(held, &gun.round, gun.capacity, 1, gun.reload)
        {
            Discharge::Idle | Discharge::Reload => (false, false),
            Discharge::Preparing => (true, false),
            Discharge::Fired => (true, true),
        }
    }

    pub(super) fn step(
        &mut self,
        (commands, flights, owner): (&mut Commands, &mut Flights, (PlayerId, Entity)),
        kind: Kind,
        center: Vec2,
        target: Option<Vec2>,
        damage: f32,
        step: f32,
    ) {
        self.elapsed += step;
        if self.elapsed < 1. {
            return;
        }
        let Some(gun) = Gun::mounted(kind, damage) else {
            self.elapsed = 0.;
            return;
        };
        while self.elapsed >= 1. {
            self.elapsed -= 1.;
            self.flash = self.flash.saturating_sub(1);
            if let Some(target) = target {
                let side = if target.x > center.x { 1. } else { -1. };
                self.mount = gun.mount * vec2(side, 1.);
                let delta = target - (center + self.mount);
                self.cycle
                    .track(&gun.round, vec2(delta.x.abs() * side, delta.y));
            }
            let (active, fire) = self.trigger(&gun, target.is_some());
            let origin = center + self.mount;
            if active && kind == Kind::Phoenix {
                // Refresh the spatial loop once per source frame. Release,
                // empty magazine and room changes all let the mixer stop it.
                commands.write_message(SpatialCue(Cue("arson_s".into(), 1.), origin));
            }
            if !fire {
                continue;
            }
            flights.companion(owner, gun.symbol, &gun.round, origin, self.cycle.angle);
            if kind == Kind::Owl {
                self.flash = 4;
                commands.write_message(SpatialCue(Cue("owl_s".into(), 1.), origin));
            }
        }
    }
}

#[test]
fn mounted_weapons_warm_up_and_reload_only_when_requested() {
    for kind in [Kind::Phoenix, Kind::Owl] {
        let gun = Gun::mounted(kind, 2.).unwrap();
        let mut weapon = Weapon::default();
        for frame in 1..=9 {
            assert_eq!(weapon.trigger(&gun, true), (true, frame == 9));
        }
        for _ in 1..gun.capacity {
            assert_eq!(weapon.trigger(&gun, true), (true, false));
            assert_eq!(weapon.trigger(&gun, true), (true, true));
        }
        weapon.flash = 4;
        weapon.enter();
        assert!(weapon.flash == 0 && !weapon.cycle.spinning());
        for _ in 0..gun.reload {
            assert_eq!(weapon.trigger(&gun, false), (false, false));
        }
        for _ in 0..gun.reload {
            assert!(!weapon.trigger(&gun, true).1);
        }
        assert_eq!(weapon.trigger(&gun, true), (true, true));
    }
}
