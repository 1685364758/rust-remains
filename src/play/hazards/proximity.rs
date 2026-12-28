//! Mine.control samples feet in room coordinates. Solid cover also stops
//! the sensor here, before the mine can consume a Light Step sample.
use super::*;
use crate::pip_data::TossSpec;

pub(in crate::play) const PLAYER: i32 = 100;
const WAKE: u8 = 100;

// Mine rolls damage once. Only Location.createUnit also calls setLevel;
// WThrow creates an unlevelled charge with its own skill and sapper bonuses.
pub(in crate::play) fn mine_damage(base: f32, level: f32, roll: f32) -> f32 {
    base * (0.85 + 0.3 * roll) * (1. + 0.1 * (level - 10.).max(0.))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::play) enum Trip {
    Player,
    Other,
}

#[derive(Clone)]
pub(in crate::play) struct Sensor {
    wake: u8,
    phase: u8,
    light_steps: u8,
}

impl Default for Sensor {
    fn default() -> Self {
        // Mine.setNull runs when a room becomes active.
        Self {
            wake: WAKE / 2,
            phase: fastrand::u8(0..5),
            light_steps: 0,
        }
    }
}

impl Sensor {
    pub(in crate::play) fn reenter(&mut self) {
        // Mine.setNull resets oduplenie, preserving aiN and otschet.
        self.wake = WAKE / 2;
    }

    pub(in crate::play) fn placed() -> Self {
        // A newly created Unit has its full wake delay. WThrow's shorter
        // reload timer runs concurrently, including for remote charges.
        Self {
            wake: WAKE,
            ..Self::default()
        }
    }

    fn awake(&mut self) -> bool {
        // Keep Mine.aiN's four-frame scans and ten-frame levitation rolls
        // on the same phase without overflowing a long-lived counter.
        self.phase = (self.phase + 1) % 20;
        if self.wake > 0 {
            self.wake -= 1;
            return false;
        }
        true
    }

    pub(in crate::play) fn check(
        &mut self,
        (room, residents): (&Room, &devices::Residents),
        spec: &TossSpec,
        feet: Vec2,
        faction: i32,
        lifted: bool,
        player: Option<(&Player, &Vitals)>,
    ) -> Option<Trip> {
        let player = player.map(|(actor, stats)| (room, actor, stats));
        self.check_with(spec, feet, faction, lifted, player, |scan| {
            residents.near_placement(room, scan)
        })
    }

    pub(in crate::play) fn check_with(
        &mut self,
        spec: &TossSpec,
        feet: Vec2,
        faction: i32,
        lifted: bool,
        player: Option<(&Room, &Player, &Vitals)>,
        near: impl FnOnce(&mut Scan) -> bool,
    ) -> Option<Trip> {
        if !self.awake() || spec.sensor <= 0. {
            return None;
        }
        if self.phase.is_multiple_of(4) {
            let mut scan = Scan {
                origin: feet,
                range: spec.sensor / TILE,
                faction,
                emp: spec.kind == 8,
                light_steps: &mut self.light_steps,
            };
            // Location.addPlayer follows the room's residents. On the same
            // scan, another unit can trip the pin before the player arrives.
            if near(&mut scan) {
                return Some(Trip::Other);
            }
            if let Some((room, actor, stats)) = player
                && stats.health > 0.
                && scan.contains(room, actor.feet)
                && scan.trips(PLAYER, stats.trap_tier(), stats.bonuses.vulnerability(8))
            {
                return Some(Trip::Player);
            }
        }
        (lifted && self.phase % 10 == 1 && fastrand::f32() < 0.1).then_some(Trip::Other)
    }
}

pub(in crate::play) struct Scan<'a> {
    origin: Vec2,
    range: f32,
    faction: i32,
    emp: bool,
    light_steps: &'a mut u8,
}

impl Scan<'_> {
    pub(in crate::play) fn contains(&self, room: &Room, feet: Vec2) -> bool {
        feet.cmpgt(self.origin - vec2(1., 0.4) * self.range).all()
            && feet.cmplt(self.origin + Vec2::splat(self.range)).all()
            && room.line_open(blast_center(self.origin), blast_center(feet))
    }

    pub(in crate::play) fn trips(&mut self, side: i32, tier: u8, emp: f32) -> bool {
        if side == 0 || side == self.faction || tier == 0 || self.emp && emp <= 0. {
            return false;
        }
        if tier == 1 {
            if side != PLAYER {
                return self.faction == PLAYER;
            }
            // Light Step consumes ten qualifying samples per mine, even
            // across separate passes. A failed check never resets them.
            if *self.light_steps < 10 {
                *self.light_steps += 1;
                return false;
            }
        }
        true
    }
}

pub(in crate::play) fn blast_center(feet: Vec2) -> Vec2 {
    feet + Vec2::Y * (3. / TILE)
}

#[test]
fn mines_compare_feet_and_trap_tiers_across_factions() {
    let room = Room::test_grid(5, 5);
    let origin = vec2(2., 2.);
    let mut scan = Scan {
        origin,
        range: 1.,
        faction: 2,
        emp: false,
        light_steps: &mut 0,
    };
    let near = |offset| scan.contains(&room, origin + offset);
    assert!(near(vec2(0.99, 0.99)));
    assert!(near(vec2(-0.99, -0.39)));
    assert!(!near(vec2(0., -0.4)));
    assert!(!near(Vec2::X) && !near(Vec2::Y));
    assert!(!scan.trips(0, 2, 1.) && !scan.trips(2, 2, 1.));
    assert!(!scan.trips(4, 0, 1.) && !scan.trips(4, 1, 1.));
    assert!(scan.trips(4, 2, 0.));
    scan.emp = true;
    assert!(!scan.trips(4, 2, 0.));
    assert!(!scan.trips(PLAYER, 1, 0.));
    assert!((0..10).all(|_| !scan.trips(PLAYER, 1, 1.)));
    assert!(scan.trips(PLAYER, 1, 1.));
    scan.faction = PLAYER;
    assert!(!scan.trips(PLAYER, 2, 1.));
    assert!(scan.trips(4, 1, 1.));
}

#[test]
fn mine_proximity_stops_at_solid_cover_until_it_opens() {
    let mut room = crate::creature::tests::arena();
    let scan = Scan {
        origin: vec2(2.5, 1.),
        range: 2.5,
        faction: PLAYER,
        emp: false,
        light_steps: &mut 0,
    };
    let barrier = room.columns as usize + 3;
    let across = vec2(4.5, 1.);
    room.tiles[barrier].solid = true;
    assert!(scan.contains(&room, vec2(1., 1.)));
    assert!(!scan.contains(&room, across));
    room.tiles[barrier].solid = false;
    assert!(scan.contains(&room, across));
}

#[test]
fn newly_placed_mines_wake_later_than_room_mines() {
    for (mut sensor, delay) in [(Sensor::default(), 50), (Sensor::placed(), 100)] {
        assert!((0..delay).all(|_| !sensor.awake()));
        let scans = (1..=12)
            .filter(|_| sensor.awake() && sensor.phase.is_multiple_of(4))
            .collect::<Vec<_>>();
        assert_eq!(scans.len(), 3);
        assert!(scans.windows(2).all(|pair| pair[1] - pair[0] == 4));
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires tutorial turrets and camp training targets"]
fn player_mines_detect_dummies_and_hostile_turrets_without_a_brain() {
    use bevy::ecs::system::SystemState;
    let game = crate::content::test_game();
    let tutorial: crate::room::Region = game.decode("region").unwrap();
    let lands: std::collections::BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let camp: crate::room::Region = postcard::from_bytes(&lands["rbl"]).unwrap();
    let mut room = crate::creature::tests::arena();
    let gun = tutorial
        .rooms
        .values()
        .flat_map(|r| &r.objects)
        .find(|o| o.is_turret() && o.id == "turret0")
        .unwrap()
        .clone();
    let dummy = camp
        .rooms
        .values()
        .flat_map(|r| &r.objects)
        .find(|o| o.kind == Kind::Training)
        .unwrap()
        .clone();
    room.objects = vec![gun, dummy];
    let mut world = World::new();
    world.insert_resource(
        game.decode::<crate::creature::CreatureData>("creatures")
            .unwrap(),
    );
    let position = vec2(3., 2.);
    let id = world.spawn((Prop(0), Position(position), Health(1.))).id();
    let mut state = SystemState::<devices::Residents>::new(&mut world);
    let player = Player::new(Vec2::ZERO);
    let vitals = Vitals::new(default());
    let mut probe = |world: &mut World, room: &Room| {
        let residents = state.get_mut(world).unwrap();
        let mut scan = Scan {
            origin: position,
            range: 100. / TILE,
            faction: PLAYER,
            emp: true,
            light_steps: &mut 0,
        };
        let detected = residents.near_placement(room, &mut scan);
        assert_eq!(
            detected,
            residents.contains_opponent(room, position, PLAYER, &player, &vitals)
        );
        detected
    };
    assert!(probe(&mut world, &room));
    room.objects[0].actor.as_mut().unwrap().ai = "ally".into();
    assert!(!probe(&mut world, &room));
    world.entity_mut(id).insert(Prop(1));
    assert!(probe(&mut world, &room));
    world.entity_mut(id).insert(Health(0.));
    assert!(!probe(&mut world, &room));

    let pip: crate::pip_data::PipData = game.decode("pip").unwrap();
    let player = Player::new(position);
    let mut vitals = vitals;
    vitals.health = 100.;
    let mut trip = |world: &mut World| {
        let residents = state.get_mut(world).unwrap();
        let mut sensor = Sensor {
            wake: 0,
            phase: 3,
            light_steps: 0,
        };
        sensor.check(
            (&room, &residents),
            &pip.toss["zebmine"],
            position,
            2,
            false,
            Some((&player, &vitals)),
        )
    };
    assert!(matches!(trip(&mut world), Some(Trip::Player)));
    world.entity_mut(id).insert(Health(1.));
    assert!(matches!(trip(&mut world), Some(Trip::Other)));
}
