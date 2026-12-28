//! UnitBossEncl and the shared Coord clock. A warning and the following
//! door command must refer to the same draw, even after a pilot dies.
use super::*;
use crate::{play::Trigger, room::RoomKey, story::GroupAction};

#[derive(Default)]
pub(super) struct Coord {
    room: Option<(Entity, RoomKey)>,
    present: bool,
    active: usize,
    volley: u16,
    gates: u16,
    open: [bool; 6],
}

impl Coord {
    fn roll(&mut self) {
        self.open.fill(true);
        // Three independent draws can close fewer than three gates.
        for _ in 0..3 {
            self.open[fastrand::usize(..6)] = false;
        }
    }

    pub(super) fn step(
        &mut self,
        at: (Entity, RoomKey),
        creatures: &Query<Creature>,
        commands: &mut Commands,
    ) {
        if self.room != Some(at) {
            self.room = Some(at);
            // A reload at identical grid coordinates has a new player.
            // Only active pilots start a clock, never fallen placements.
            self.present = creatures.iter().any(|unit| unit.brain.pilot.is_some());
            self.volley = 100;
            self.gates = 150;
            self.active = 0;
            if self.present {
                self.roll();
            }
        }
        if !self.present {
            return;
        }
        self.volley -= 1;
        if self.volley == 0 {
            let mut alive = [false; 3];
            for unit in creatures.iter() {
                if let Some(pilot) = &unit.brain.pilot
                    && unit.health.0 > 0.
                {
                    alive[pilot.slot] = true;
                }
            }
            self.volley = fastrand::u16(150..210);
            for _ in 0..3 {
                self.active = (self.active + 1) % 3;
                if alive[self.active] {
                    break;
                }
            }
        }
        self.gates -= 1;
        if matches!(self.gates, 0 | 75) {
            for (i, open) in self.open.iter().copied().enumerate() {
                let action = match (self.gates == 0, open) {
                    (false, true) => GroupAction::Red,
                    (false, false) => GroupAction::Green,
                    (true, true) => GroupAction::Open,
                    (true, false) => GroupAction::Close,
                };
                commands.write_message(Trigger::Group(format!("a{}", i + 1), action));
            }
            if self.gates == 0 {
                self.gates = 300;
                self.roll();
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct Pilot {
    slot: usize,
    clock: u8,
    active: bool,
    vertical: f32,
    phase: f32,
    rate: f32,
    rounds: u16,
    reload: u16,
}

impl Pilot {
    pub(super) fn new(slot: u8, species: &Species) -> Self {
        let weapon = &species.projectiles[0];
        Self {
            slot: usize::from(slot),
            clock: 30,
            active: false,
            vertical: -1.,
            phase: fastrand::f32() * 10.,
            rate: 0.02 + fastrand::f32() * 0.1,
            rounds: weapon.capacity,
            reload: 0,
        }
    }

    fn weapon_step(&mut self, shot: &Secretion, combat: &mut raider::Combat, firing: bool) -> bool {
        // Weapon.attack requests a reload on an empty trigger. Once begun,
        // it continues between squad volleys, but Weapon.actions cannot
        // advance both the firing interval and reload on the same frame.
        if firing && shot.capacity > 0 && self.rounds == 0 && self.reload == 0 {
            self.reload = shot.reload;
            if self.reload == 0 {
                self.rounds = shot.capacity;
            }
        }
        combat.recovery = combat.recovery.saturating_sub(1);
        if combat.recovery > 0 {
            combat.arm_frame = (1 + shot.delay.saturating_sub(combat.recovery)).min(8);
            return false;
        }
        combat.arm_frame = 0;
        if self.reload > 0 {
            combat.arm_frame = 9 + (shot.reload - self.reload);
            self.reload -= 1;
            if self.reload > 0 {
                return false;
            }
            self.rounds = shot.capacity;
        }
        if !firing {
            return false;
        }
        self.rounds = self.rounds.saturating_sub(1);
        combat.arm_frame = 1;
        combat.recovery = shot.delay;
        true
    }
}

impl Brain {
    pub(super) fn commander(
        &mut self,
        species: &Species,
        body: &Body,
        ctx: &mut raider::Context,
        group: &Coord,
    ) -> bool {
        let stats = &species.stats;
        let shot = &species.projectiles[0];
        let pilot = self.pilot.as_mut().unwrap();
        if !body.lifted && !body.wet && self.thrown == 0 {
            flight::air_drag(&mut self.velocity, stats.walk, stats.brake);
        }
        // UnitBossEncl.control resets aiState and aiTCh on stun.
        // Ordinary hits do not stop the flight pattern or squad volley.
        if self.stun > 0 {
            pilot.active = false;
            pilot.clock = 3;
        }
        if pilot.clock == 0 {
            pilot.active = true;
            pilot.clock = fastrand::u8(150..210);
        } else {
            pilot.clock -= 1;
        }
        // setCel records both the aim point and the pilot's facing. The
        // gun can keep firing at that point as the player slips past it.
        if pilot.clock % 40 == 1 {
            self.tracking = true;
            (self.target, self.aimed_at_pet) = ctx.boss_target(body.room, stats, 0.4);
            self.facing = (self.target.x - body.feet.x).signum();
        }
        let firing =
            pilot.active && self.tracking && pilot.slot == group.active && group.volley > 45;
        let release = pilot.weapon_step(shot, &mut self.combat, firing);
        if !pilot.active {
            return false;
        }
        let y = (body.room.rows as f32 - body.feet.y) * TILE;
        if y < 250. {
            pilot.vertical = -1.;
        } else if y > 850. {
            pilot.vertical = 1.;
        }
        pilot.phase += pilot.rate;
        let horizontal = if body.feet.x < 1000. / TILE {
            1.
        } else if body.feet.x > 1600. / TILE {
            -1.
        } else {
            pilot.phase.sin() * 0.5
        };
        let speed = stats.walk * SPEED;
        let acceleration = stats.acceleration * SPEED;
        if horizontal.abs() < 1. || self.velocity.x * horizontal < speed {
            self.velocity.x += horizontal * acceleration;
        }
        if self.velocity.y * pilot.vertical < speed {
            self.velocity.y += pilot.vertical * acceleration;
        }
        if !self.tracking {
            return false;
        }
        self.memory = MEMORY;
        if release {
            let origin = self.mount_pose(species, body.feet).grip;
            flight::cast(
                ctx.commands,
                ctx.journey.at,
                origin,
                (self.weapon_target(stats, origin) - origin).normalize_or_zero(),
                (0, species),
                (self.shooter(), &mut self.demask),
                true,
            );
        }
        // The shared contact branch dispatches to the selected victim.
        true
    }
}

#[test]
#[ignore = "requires the compiled squad weapons"]
fn squad_launcher_finishes_recoil_before_reloading_between_volleys() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let launcher = &data.entries["bossencl3"];
    let shot = &launcher.projectiles[0];
    let mut pilot = Pilot::new(2, launcher);
    let mut combat = raider::Combat::default();
    assert!(pilot.weapon_step(shot, &mut combat, true));
    for _ in 1..shot.delay {
        assert!(!pilot.weapon_step(shot, &mut combat, true));
    }
    assert_eq!((pilot.rounds, pilot.reload), (0, shot.reload));
    for _ in 1..shot.reload {
        assert!(!pilot.weapon_step(shot, &mut combat, false));
    }
    assert!(pilot.weapon_step(shot, &mut combat, true));
}
