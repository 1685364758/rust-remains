//! A unit's level is a property of its placement. Region construction,
//! save validation and the ECS all start from the same unscaled prototype.
use super::*;
use crate::room::Object;

#[derive(Clone, Copy, Default)]
pub(crate) struct Level {
    pub(crate) value: f32,
    pub(super) hero: u8,
    observ: f32,
    pub(super) boss_campaign: i8,
    summon_power: Option<f32>,
}

impl Level {
    pub(crate) fn for_object(obj: &Object) -> Self {
        let Some(actor) = obj.actor.as_ref().filter(|_| obj.gains_levels()) else {
            return Self::default();
        };
        // UnitThunderHead, UnitThunderTurret and UnitDestr override
        // setLevel completely. Only the first two use campaign multipliers.
        if matches!(obj.id.as_str(), "thunderhead" | "ttur" | "destr1") {
            return Self::default();
        }
        // Location.createUnit varies ordinary placements by 0.7..1.1.
        // Use the stable placement code, without advancing the map RNG or
        // consuming the loot rolls again on a load or after leaving a room.
        // Land.setLocDif writes an integer enemyLevel before the roll.
        // Gear, locks and loot still use the fractional location difficulty.
        let difficulty = actor.difficulty.trunc() + f32::from(actor.campaign.max(0)) * 2.;
        let value = if actor.hero != 0 || obj.is_boss() {
            difficulty
        } else {
            let roll = f64::from(crc32fast::hash(obj.code.as_bytes())) / (f64::from(u32::MAX) + 1.);
            (f64::from(difficulty) * (1.1 - 0.4 * roll)).round() as f32
        };
        Self {
            value,
            hero: actor.hero,
            observ: actor.observ,
            // UnitBossEncl gets the ordinary placement roll, then the
            // campaign multiplier in setLevel, independently of Unit.boss.
            boss_campaign: if obj.is_boss() || actor.command_slot.is_some() {
                actor.campaign
            } else {
                0
            },
            summon_power: match actor.wave {
                Some(crate::room::WaveOrigin::Conjured { power, .. }) => Some(power),
                _ => None,
            },
        }
    }

    pub(super) fn boss_factor(self) -> f32 {
        match self.boss_campaign {
            1 => 1.2,
            2 => 1.5,
            _ => 1.,
        }
    }

    pub(super) fn summon_factor(self) -> f32 {
        self.summon_power.unwrap_or(1.)
    }

    pub(super) fn contact(self) -> f32 {
        let factor = match self.hero {
            1 => 1.8,
            2 | 3 => 1.2,
            4 => 1.4,
            _ => 1.,
        };
        (1. + self.value * 0.07) * factor * self.boss_factor() * self.summon_factor()
    }

    // Unit.setLevel scales damage only for tip 0. WClub gets the
    // skill multiplier instead, and both weapons inherit setHero.
    pub(super) fn weapon(self) -> f32 {
        self.boss_factor() * self.summon_factor() * if self.hero == 1 { 1.5 } else { 1. }
    }

    pub(super) fn primary(self) -> f32 {
        (1. + self.value * 0.07) * self.weapon()
    }

    pub(crate) fn skill(self) -> f32 {
        1. + self.value * 0.035
    }

    /// Unit.setLevel boosts only the primary's direct damage for tip 0.
    /// Other primaries raise owner.weaponSkill, shared by all weapons.
    /// Subclasses can separately boost a secondary or its explosion.
    pub(super) fn projectile_power(self, rig: Rig, shot: &Secretion) -> (f32, f32) {
        let direct = match rig {
            Rig::Bossencl => self.weapon(),
            Rig::Bossdron => self.primary() / self.boss_factor(),
            Rig::Bossultra if shot.model == "robogatp2" => self.boss_factor(),
            Rig::Bossalicorn if matches!(shot.model.as_str(), "alipsy2" | "alimray") => 1.,
            Rig::Alicorn if shot.secondary != 0 => 1.,
            Rig::Alicorn => self.primary() * (1. + self.value * 0.05),
            Rig::Sentinel if shot.secondary != 0 => 1. + self.value * 0.1,
            Rig::Gutsy if shot.secondary != 0 => {
                let base = if shot.id == "gutsy1" { 2. } else { 1. };
                base * (1. + self.value * 0.12)
            }
            _ => self.primary(),
        };
        let splash = if rig == Rig::Bossultra {
            self.primary()
        } else {
            self.summon_factor()
        };
        (direct, splash)
    }

    pub(super) fn perception(self) -> f32 {
        self.observ + (self.value * 0.6).min(15.) + if self.hero == 4 { 8. } else { 0. }
    }

    pub(super) fn run(self) -> f32 {
        if self.hero == 4 { 1.25 } else { 1. }
    }

    pub(super) fn walk(self) -> f32 {
        if self.hero == 4 { 1.4 } else { 1. }
    }
}

impl Object {
    /// Non-AI targets keep the unscaled skin in their placement. Snare
    /// armor follows Unit.setLevel, including its piercing calculation.
    pub(crate) fn passive_skin(&self) -> f32 {
        if self.kind == Kind::Snare {
            self.threshold * armor_scale(self.encounter_level())
        } else {
            self.threshold
        }
    }

    pub(crate) fn contact_damage(&self, damage: f32) -> f32 {
        damage * Level::for_object(self).contact()
    }

    pub(crate) fn encounter_level(&self) -> f32 {
        Level::for_object(self).value
    }

    pub(crate) fn is_boss(&self) -> bool {
        self.kind == Kind::Creature
            && matches!(
                self.id.as_str(),
                "bossraider"
                    | "bossraider1"
                    | "bossultra"
                    | "bossalicorn"
                    | "bossnecr"
                    | "bossdron"
                    | "thunderhead"
                    | "destr1"
            )
    }

    pub(crate) fn leveled_health(&self, prototype_hp: f32) -> f32 {
        if !self.scales_health() {
            return prototype_hp;
        }
        // Unit.getXmlParam applies easy-mode HP before subclass setLevel.
        let hp = prototype_hp * self.campaign_health();
        let campaign = self.actor.as_ref().map_or(0, |a| a.campaign.max(0));
        match self.id.as_str() {
            "thunderhead" => return hp * (1. + f32::from(campaign) * 0.1),
            "ttur" => {
                let hp = hp * (1. + f32::from(campaign) * 0.5);
                return if thunder::shielded(self) {
                    hp * 10.
                } else {
                    hp
                };
            }
            "destr1" => return hp,
            _ => {}
        }
        let level = Level::for_object(self);
        let growth = if self.is_turret() {
            0.2
        } else if self.id == "msp" {
            0.12
        } else {
            0.11
        };
        // Unit.setHero follows setLevel, including scripted waves. The
        // placement and encounter libraries both hold unscaled base HP.
        let elite = match level.hero {
            // UnitMonstrik.setHero doubles the inherited type-one health.
            1 if matches!(
                self.id.as_str(),
                "rat" | "molerat" | "scorp1" | "scorp2" | "scorp3"
            ) =>
            {
                2.5 * 2.
            }
            1 => 2.5,
            2 | 3 => 3.,
            4 => 2.,
            _ => 1.,
        };
        let health = hp * (1. + level.value * growth) * level.boss_factor() * elite;
        if self.bound_blade() {
            health * 8.
        } else {
            health
        }
    }

    fn campaign_health(&self) -> f32 {
        // Mine assigns weapon.maxhp itself. UnitTrap reads the combat
        // fields via getXmlParam, including the easy-mode reduction.
        if self.kind == Kind::Mine {
            return 1.;
        }
        match self.actor.as_ref().map(|a| a.campaign) {
            Some(-2) => 0.4,
            Some(-1) => 0.7,
            _ => 1.,
        }
    }

    /// Only used on fresh room definitions, variants and cloned prototypes,
    /// before an optional saved HP value is applied.
    pub(crate) fn initialize_unit(&mut self, difficulty: Option<f32>) {
        if self.scales_health() {
            if let Some(actor) = &mut self.actor {
                actor.base_hp = Some(self.hp);
                if let Some(value) = difficulty {
                    actor.difficulty = value;
                }
            }
            self.hp = self.leveled_health(self.hp);
        }
    }

    #[cfg(feature = "client")]
    pub(crate) fn change_difficulty(&mut self, campaign: i8) -> Option<HealthScale> {
        let actor = self.actor.as_ref()?;
        if actor.campaign == campaign || !self.gains_levels() {
            return None;
        }
        let hp = actor.base_hp.map(|base| (base, self.leveled_health(base)));
        self.actor.as_mut().unwrap().campaign = campaign;
        let (base, old) = hp?;
        let new = self.leveled_health(base);
        let scale = HealthScale { old, new };
        self.hp = scale.apply(self.hp);
        if let Some(actor) = &mut self.actor {
            actor.spawn_hp = (self.hp != new).then_some(new);
        }
        Some(scale)
    }

    pub(crate) fn full_health(&self) -> f32 {
        self.actor
            .as_ref()
            .and_then(|a| a.spawn_hp)
            .unwrap_or(self.hp)
    }
}

#[cfg(feature = "client")]
#[derive(Clone, Copy)]
pub(crate) struct HealthScale {
    old: f32,
    new: f32,
}

#[cfg(feature = "client")]
impl HealthScale {
    pub(crate) fn apply(self, hp: f32) -> f32 {
        if self.old > 0. && hp > 0. {
            (hp / self.old).min(1.) * self.new
        } else {
            hp
        }
    }
}

#[cfg(feature = "client")]
impl Brain {
    pub(crate) fn rescale(&mut self, obj: &Object, stats: &Stats, scale: HealthScale) {
        self.last_hp = scale.apply(self.last_hp);
        let old = self.level;
        self.level = Level::for_object(obj);
        if let Some(wings) = &mut self.wings {
            wings.rescale_field(old.value, self.level.value);
        }
        let mut armor = Armor::new(obj, stats, self.level);
        if self.armor.capacity > 0. {
            armor.hp *= self.armor.hp / self.armor.capacity;
        }
        self.armor = armor;
        if let Some(ultra) = &mut self.ultra {
            ultra.rescale(obj, self.level);
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Armor {
    hp: f32,
    capacity: f32,
}

impl Armor {
    pub(super) fn new(obj: &Object, stats: &Stats, level: Level) -> Self {
        if stats.armor_chance <= 0. || (stats.armor <= 0. && stats.magic_armor <= 0.) {
            return Self::default();
        }
        // Map hpmult affects both sources of durability. Difficulty reduces
        // only the HP fallback, and UnitMsp skips ordinary armor scaling.
        let placement = obj.full_health() / obj.leveled_health(stats.max_hp);
        let base = if stats.armor_hp > 0. {
            stats.armor_hp
        } else {
            stats.max_hp * obj.campaign_health()
        };
        let capacity = base * placement * (1. + stats.armor_level(level.value) * 0.1);
        Self {
            hp: capacity,
            capacity,
        }
    }

    fn wear(&mut self, amount: f32, kind: u8, scale: f32) -> bool {
        if self.hp <= 0. {
            return false;
        }
        self.hp = (self.hp - armor_wear(amount, kind, scale)).max(0.);
        self.hp == 0.
    }
}

/// Unit.damage wears the armor before rolling coverage, even for damage
/// over time. Armor-piercing ammo never increases wear.
pub(super) fn armor_wear(amount: f32, kind: u8, scale: f32) -> f32 {
    let factor = match kind {
        4 => 2.,
        10 => 4.,
        0..=3 | 5..=7 | 9 | 11 | 14 | 15 | 18 => 1.,
        _ => return 0.,
    };
    amount.max(0.) * factor / scale.max(1.)
}

fn armor_scale(level: f32) -> f32 {
    1. + level * 0.05
}

pub(super) fn protection(kind: u8, skin: f32, armor: f32, magic: f32, chance: f32) -> f32 {
    let rating = match kind {
        0..=2 | 4 | 10 | 14 => armor,
        3 | 5 | 6 | 9 | 11 | 18 => magic,
        _ => return 0.,
    };
    if rating > 0. && chance > 0. && fastrand::f32() < chance {
        skin + rating
    } else {
        skin
    }
}

impl Stats {
    // AS doop units are passive hazards, even if they have an attack.
    // Both pet acquisition and the HUD observation hint skip them.
    pub(crate) fn tracks_targets(&self) -> bool {
        !self.slime
            && !matches!(
                self.rig,
                Rig::Necros | Rig::Spectre | Rig::Transmitter | Rig::Scythe | Rig::Destr1
            )
    }

    fn armor_level(&self, level: f32) -> f32 {
        if self.rig == Rig::Msp { 0. } else { level }
    }

    pub(crate) fn armor_scale(&self, level: f32) -> f32 {
        armor_scale(self.armor_level(level))
    }

    pub(crate) fn scaled_skin(&self, level: f32, hero: u8) -> f32 {
        // UnitAnt.setHero adds four points after the normal level scaling.
        let bonus = if self.rig == Rig::Ant && hero == 1 {
            4.
        } else {
            0.
        };
        self.skin * self.armor_scale(level) + bonus
    }

    pub(crate) fn protection(&self, kind: u8, intact: bool, level: f32, hero: u8) -> f32 {
        let chance = if intact { self.armor_chance } else { 0. };
        let scale = self.armor_scale(level);
        protection(
            kind,
            self.scaled_skin(level, hero),
            self.armor * scale,
            self.magic_armor * scale,
            chance,
        )
    }
}

/// Retain the full protection roll even when it exceeds the incoming hit.
/// Unit.damage charges this same value to a penetrating round.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Defense {
    pub amount: f32,
    pub armor: f32,
    pub broken: bool,
}

impl Defense {
    pub(crate) fn new(incoming: f32, armor: f32, broken: bool) -> Self {
        Self {
            amount: (incoming - armor).max(0.),
            armor,
            broken,
        }
    }
}

impl Brain {
    #[cfg(feature = "client")]
    pub(crate) fn perception(&self, stats: &Stats) -> f32 {
        stats.observ + self.level.perception()
    }

    pub(crate) fn combat_level(&self) -> f32 {
        self.level.value
    }

    pub(crate) fn armor_health(&self) -> Option<(f32, f32)> {
        (self.armor.hp > 0.).then_some((self.armor.hp, self.armor.capacity))
    }

    pub(crate) fn defend(
        &mut self,
        stats: &Stats,
        amount: f32,
        scale: f32,
        kind: u8,
        penetration: f32,
        periodic: bool,
    ) -> Defense {
        if stats.rig == Rig::Ttur && self.frame >= 2 {
            return Defense::new(0., 0., false);
        }
        let (mut amount, shield) = self.shield(amount, kind, periodic);
        let broken = self.armor.wear(amount - shield, kind, scale);
        if periodic {
            return Defense::new(amount, 0., broken);
        }
        if let Some(wings) = self.wings.as_mut() {
            amount = wings.absorb(amount, scale);
        }
        let rating = stats.protection(
            kind,
            self.armor_health().is_some(),
            self.level.value,
            self.level.hero,
        ) + shield;
        Defense::new(amount, (rating * scale - penetration).max(0.), broken)
    }
}

#[test]
#[ignore = "requires compiled encounter data"]
fn location_level_is_integer_and_finale_targets_keep_easy_health() {
    let region: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let mut unit = region.encounters["rat"].clone();
    unit.code.clear(); // Zero placement hash gives the upper roll of 1.1.
    let actor = unit.actor.as_mut().unwrap();
    actor.difficulty = 10.5;
    actor.campaign = 0;
    assert_eq!(unit.encounter_level(), 11.);

    for id in ["thunderhead", "ttur", "destr1"] {
        unit.id = id.into();
        for (difficulty, expected) in [(-2, 40.), (-1, 70.), (0, 100.)] {
            unit.actor.as_mut().unwrap().campaign = difficulty;
            assert_eq!(unit.leveled_health(100.), expected, "{id} at {difficulty}");
        }
    }
}

#[test]
fn armor_wear_and_flat_protection_have_distinct_damage_classes() {
    for kind in [8, 12, 13, 16, 17, 19, 100, 101] {
        assert_eq!(armor_wear(20., kind, 1.), 0.);
        assert_eq!(protection(kind, 2., 10., 5., 1.), 0.);
    }
    for kind in [7, 15] {
        assert_eq!(armor_wear(20., kind, 1.), 20.);
        assert_eq!(protection(kind, 2., 10., 5., 1.), 0.);
    }
    assert_eq!(armor_wear(20., 4, 2.), 20.);
    assert_eq!(armor_wear(20., 10, 0.5), 80.);
    assert_eq!(protection(5, 2., 10., 5., 1.), 7.);
    assert_eq!(protection(0, 2., 10., 5., 0.), 2.);
}

#[test]
#[ignore = "requires the compiled creature tables"]
fn ranger_loses_coverage_on_the_breaking_hit() {
    let data = &crate::content::CREATURES;
    let stats = &data.entries["ranger1"].stats;
    let mut unit = Brain {
        armor: Armor {
            hp: stats.armor_hp,
            capacity: stats.armor_hp,
        },
        ..default()
    };
    let hit = unit.defend(stats, 20., 1., 0, 0., false);
    assert_eq!(hit.amount, 0.);
    assert!(!hit.broken && hit.armor >= 20.);
    assert_eq!(unit.armor_health(), Some((580., 600.)));
    assert_eq!(
        unit.defend(stats, 20., 1., 5, 0., false),
        Defense::new(20., 15., false)
    );
    assert_eq!(
        unit.defend(stats, 135., 1., 10, 0., true),
        Defense::new(135., 0., false)
    );
    assert_eq!(unit.armor_health(), Some((20., 600.)));
    assert_eq!(
        unit.defend(stats, 10., 1., 4, 0., false),
        Defense::new(10., 0., true)
    );
    assert_eq!(unit.armor_health(), None);
    assert_eq!(
        unit.defend(stats, 10., 1., 0, 0., false),
        Defense::new(10., 0., false)
    );
}
