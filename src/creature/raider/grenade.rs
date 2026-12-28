//! WThrow supplies primary weapons independently from secondary grenades.
//! UnitRaider state 6 is shared by grenade avoidance and nearby lifted mines.
use super::*;
use crate::{
    pip_data::TossSpec,
    play::{Terrain, toss::Toss},
};

const ESCAPE_RANGE: f32 = 400. / TILE;

#[derive(Clone, Copy)]
pub(super) struct Throw<'a> {
    pub(super) spec: &'a TossSpec,
    pub(super) skill: f32,
    pub(super) variant: u8,
}

impl Throw<'_> {
    pub(super) fn prepare(
        self,
        brain: &mut Brain,
        catalog: &Catalog,
        origin: Vec2,
        target: Vec2,
        faction: i32,
    ) -> Option<Toss> {
        let gear = catalog.find(Good::Weapon, &self.spec.id, self.variant)?;
        if !brain.combat.release_grenade(self.spec.rapid.ceil() as u16) {
            return None;
        }
        // Only firearm bursts set UnitRaider.mazil.
        let skill = self.skill * brain.level.skill();
        Some(Toss::enemy(
            gear,
            self.spec,
            origin,
            target,
            skill,
            brain.level.value,
            faction,
        ))
    }

    pub(super) fn launch(
        self,
        brain: &mut Brain,
        catalog: &Catalog,
        commands: &mut Commands,
        origin: Vec2,
        target: Vec2,
        faction: i32,
    ) {
        let Some(item) = self.prepare(brain, catalog, origin, target, faction) else {
            return;
        };
        commands.spawn((Terrain, item));
        if !self.spec.sound.is_empty() {
            commands.write_message(SpatialCue(Cue(self.spec.sound.clone(), 1.), origin));
        }
    }
}

impl Combat {
    fn release_grenade(&mut self, rapid: u16) -> bool {
        let Some(remaining) = &mut self.grenades else {
            return false;
        };
        if self.recovery > 0 || *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        self.recovery = rapid;
        true
    }

    pub(in crate::creature) fn escaping(&self) -> bool {
        self.order == Order::Escape
    }
}

impl Body<'_> {
    // Unit.findGrenades checks line of sight from eye height, even behind
    // the observer. The range check uses the body center, not the muzzle.
    fn visible_grenade(&self, grenades: &[Vec2]) -> Option<Vec2> {
        let center = self.feet + Vec2::Y * self.size.y * 0.5;
        let eye = self.feet + Vec2::Y * self.size.y * 0.75;
        grenades.iter().copied().find(|&point| {
            point.distance_squared(center) < ESCAPE_RANGE.powi(2) && self.room.line_open(eye, point)
        })
    }
}

impl Brain {
    // WThrow.animate runs after Weapon.actions consumes the first tick.
    // The AI clock here consumes that tick at the start of the next pulse.
    #[cfg(any(feature = "client", test))]
    pub(in crate::creature) fn throw_visible(&self) -> bool {
        self.combat.recovery <= 1 && self.combat.grenades != Some(0)
    }

    /// UnitRaider.dropLoot makes one attempt with each weapon. Both use
    /// the neutral faction already assigned by Unit.die.
    pub(crate) fn death_throws(
        &mut self,
        species: &Species,
        obj: &Object,
        center: Vec2,
        data: &PipData,
        catalog: &Catalog,
        mut emit: impl FnMut(Toss, Vec2, &str),
    ) {
        let Some(actor) = &obj.actor else {
            return;
        };
        let stats = &species.stats;
        let primary = self.combat.weapon(stats, actor, data);
        let extra = stats.death_throw.as_ref().and_then(|id| data.toss.get(id));
        if !matches!(primary, Weapon::Throw(_)) && extra.is_none() {
            return;
        }
        let feet = Self::feet_at(center, obj.size.into());
        let origin =
            if stats.frame_mount() && !matches!(self.clip, Clip::Die | Clip::Death | Clip::Fall) {
                self.mount_pose(species, feet).grip
            } else {
                center
            };
        let target = || feet + vec2(fastrand::f32() * 30. - 15., fastrand::f32() * 15.) / TILE;
        // The primary's repeated retargets share one attack clock.
        if let Weapon::Throw(throw) = primary
            && let Some(item) = throw.prepare(self, catalog, origin, target(), 0)
        {
            emit(item, origin, &throw.spec.sound);
        }
        // un.drop has its own ammo and cooldown, even with an empty primary.
        if let Some(spec) = extra
            && let Some(gear) = catalog.find(Good::Weapon, &spec.id, 0)
        {
            let skill = tactics::weapon_skill(stats, actor) * self.level.skill();
            let item = Toss::enemy(gear, spec, origin, target(), skill, self.level.value, 0);
            emit(item, origin, &spec.sound);
        }
    }

    pub(super) fn flee_explosive(&mut self, dx: f32) {
        self.combat.interrupt_search();
        self.combat.order = Order::Escape;
        self.combat.windup = 0;
        self.combat.crouched = false;
        self.mode = Mode::Pursue;
        self.memory = self.memory_limit() + 10;
        self.tracking = false;
        self.decision = fastrand::u8(20..85);
        if dx.abs() > 30. / TILE {
            self.facing = -dx.signum();
        }
    }

    pub(super) fn evade_grenade(&mut self, stats: &Stats, body: &Body, senses: &Senses) -> bool {
        // A second grenade can redirect the escape without a player lock.
        if self.decision % 10 == 1
            && !senses.grenades.is_empty()
            && !stats.ignores_grenades
            && stats.raider()
            && fastrand::f32() < 0.2
            && let Some(point) = body.visible_grenade(&senses.grenades)
        {
            self.flee_explosive(point.x - body.feet.x);
        }
        if !self.combat.escaping() {
            return false;
        }
        self.mode = Mode::Pursue;
        // Winged raiders steer toward a point. Do not let their flight
        // controller pull them back to the target they just abandoned.
        if self.wings.is_some() {
            self.target = body.feet + vec2(self.facing * ESCAPE_RANGE, body.size.y * 0.5);
        }
        self.pursue_on_foot(stats, body);
        true
    }
}

#[test]
fn a_grenade_behind_cover_is_skipped_and_escape_outlasts_the_sighting() {
    let mut room = crate::creature::tests::arena();
    for y in 1..5 {
        room.tiles[y * 8 + 4].solid = true;
    }
    let body = Body {
        room: &room,
        feet: vec2(3., 1.),
        size: vec2(1., 2.),
        wet: false,
        lifted: false,
    };
    let hidden = vec2(6., 2.);
    let visible = vec2(1., 2.);
    assert_eq!(body.visible_grenade(&[hidden, visible]), Some(visible));
    let mut brain = Brain {
        facing: -1.,
        tracking: true,
        ..default()
    };
    brain.flee_explosive(visible.x - body.feet.x);
    assert!(brain.combat.escaping() && (20..85).contains(&brain.decision));
    assert!(!brain.tracking);
    assert_eq!(brain.facing, 1.);
    brain.flee_explosive(30. / TILE);
    assert_eq!(brain.facing, 1.);
}

#[test]
#[ignore = "requires compiled raider gear and throwable definitions"]
fn death_throw_is_independent_of_the_equipped_weapon_and_its_cooldown() {
    let game = crate::content::test_game();
    let books: BTreeMap<String, crate::room::expedition::Library> =
        game.decode("libraries").unwrap();
    let data: CreatureData = game.decode("creatures").unwrap();
    let (catalog, pip) = game.test_inventory();
    let species = &data.entries["zebra2"];
    assert_eq!(species.stats.death_throw.as_deref(), Some("bomb"));
    assert!(!species.stats.no_stroll && data.entries["zebra3"].stats.no_stroll);
    let encounters = &books["random_mbase"].encounters;
    let mut obj = encounters["zebra2"].clone();
    let gun = obj.actor.as_ref().unwrap().gear[0].item.clone();
    assert!(pip.ranged.contains_key(&gun.id));
    let grenade = encounters["raider9"].actor.as_ref().unwrap().gear[0]
        .item
        .clone();
    for (weapon, recovery, throws) in [(gun, 10, 1), (grenade.clone(), 10, 1), (grenade, 0, 2)] {
        obj.actor.as_mut().unwrap().equipped = Some(weapon);
        let mut brain = Brain::default();
        brain.combat.recovery = recovery;
        let mut thrown = Vec::new();
        brain.death_throws(
            species,
            &obj,
            Vec2::ZERO,
            &pip,
            &catalog,
            |item, _, sound| {
                assert_eq!(sound, pip.toss[catalog.get(item.gear).name.as_ref()].sound);
                thrown.push(item.gear);
            },
        );
        assert_eq!(thrown.len(), throws);
        assert_eq!(
            thrown.last().copied(),
            catalog.find(Good::Weapon, "bomb", 0)
        );
    }
}

#[test]
#[ignore = "requires compiled raider gear and throwable definitions"]
fn primary_grenades_share_one_cooldown_then_switch_to_body_attacks() {
    let game = crate::content::test_game();
    let books: BTreeMap<String, crate::room::expedition::Library> =
        game.decode("libraries").unwrap();
    let data: CreatureData = game.decode("creatures").unwrap();
    let (catalog, pip) = game.test_inventory();
    for (id, weapon, rapid) in [
        ("raider8", "molotov", 25),
        ("raider9", "hgren", 15),
        ("raider9", "grenade", 15),
    ] {
        let stats = &data.entries[id].stats;
        let mut actor = books["random_mbase"].encounters[id].actor.clone().unwrap();
        actor.equipped = actor
            .gear
            .iter()
            .find(|g| g.item.id == weapon)
            .map(|g| g.item.clone());
        let mut brain = Brain::default();
        let mut world = World::new();
        for remaining in (0..4).rev() {
            assert!(brain.throw_visible());
            let Weapon::Throw(throw) = brain.combat.weapon(stats, &actor, &pip) else {
                panic!("expected throwable {weapon}");
            };
            for _ in 0..3 {
                throw.launch(
                    &mut brain,
                    &catalog,
                    &mut world.commands(),
                    Vec2::ZERO,
                    Vec2::X,
                    2,
                );
            }
            assert_eq!(brain.combat.grenades, Some(remaining));
            assert_eq!(brain.combat.recovery, rapid);
            assert!(!brain.throw_visible());
            brain.combat.recovery = 0;
        }
        assert!(matches!(
            brain.combat.weapon(stats, &actor, &pip),
            Weapon::Body
        ));
        assert!(!brain.throw_visible());
        world.flush();
        assert_eq!(world.query::<&Toss>().iter(&world).count(), 4);
    }
}
