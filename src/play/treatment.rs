//! Invent.usePotion. A direct use can spend a bandage at full HP.
//! H and B decide whether to pick an item before asking to use it.
mod items;

use super::{Vitals, summon::pet::Kind as Pet};
use crate::{
    catalog::{Catalog, Id},
    inventory::Inventory,
    pip_data::{PipData, UseKind},
};

/// Effect.setEff emits the same black particles on a fresh dose and a refresh.
pub(super) fn transforms_body(effect: &str) -> bool {
    matches!(effect, "potion_shadow" | "potion_fly")
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Unavailable,
    Alicorn,
    Combat,
    NotNeeded,
    NoInjury,
    Medicine(u8),
    Message(&'static str),
}

#[derive(Debug)]
pub enum Kind {
    Medicine,
    Cleanse(Vec<String>),
    Transform,
    Organ,
    Food,
    Drink,
    Memory(Vec<crate::progression::Advancement>),
    Permanent(crate::progression::Advancement),
    Repair(Id, u32),
    Difficulty(u8),
    Device { started: bool },
}

/// Floaters count effective recovery from this dose, including new gradual healing.
#[derive(Debug)]
pub struct Recovery {
    pub kind: Kind,
    pub hp: f32,
    pub radiation: f32,
    pub magic: f32,
    pub notice: Option<(&'static str, Option<u32>)>,
}

#[derive(Clone, Copy)]
pub(crate) enum Organ {
    Head,
    Torso,
    Legs,
}

impl Organ {
    /// Invent.getMed compares each usable kit to the deficit at the
    /// selected site, with a 114 point bias towards smaller doses.
    #[cfg(any(feature = "client", test))]
    pub(crate) fn kit(
        self,
        stats: &Vitals,
        bag: &Inventory,
        catalog: &Catalog,
        data: &PipData,
    ) -> Option<Id> {
        let missing = stats.organ_hp - stats.organs[self as usize];
        let medic = stats.progress.rank("medic");
        bag.stacks()
            .filter_map(|(id, _)| {
                let item = data.entry(catalog.get(id));
                (item.heal == "organ" && item.min_medicine <= medic).then_some((
                    id,
                    (item.organ - missing + 114.).abs(),
                    item.organ,
                ))
            })
            // The original firstaid, doctor, surgeon order breaks ties.
            .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.total_cmp(&b.2)))
            .map(|(id, _, _)| id)
    }
}

impl Vitals {
    pub fn consume(
        &mut self,
        bag: &mut Inventory,
        catalog: &Catalog,
        data: &PipData,
        id: Id,
        in_battle: bool,
    ) -> Result<Recovery, Refusal> {
        self.consume_at(bag, catalog, data, id, in_battle, None)
    }

    pub(crate) fn consume_at(
        &mut self,
        bag: &mut Inventory,
        catalog: &Catalog,
        data: &PipData,
        id: Id,
        in_battle: bool,
        target: Option<Organ>,
    ) -> Result<Recovery, Refusal> {
        let item = data.entry(catalog.get(id));
        if self.health <= 0. || bag.quantity(id) == 0 {
            return Err(Refusal::Unavailable);
        }
        if let Some(organ) = target {
            if item.heal != "organ" {
                return Err(Refusal::Unavailable);
            }
            // A wound elsewhere cannot justify spending a kit on a
            // healthy site when a specific body part was requested.
            if self.organ_hp - self.organs[organ as usize] < 1. {
                return Err(Refusal::NoInjury);
            }
        }
        let consumable = data.consumables.get(&item.id);
        // Invent.usePotion leaves medicine usable. Only the other three
        // consumable groups and the restricted devices are suppressed.
        if bag.alicorn()
            && (matches!(item.category.as_str(), "pot" | "him" | "food" | "spell")
                || matches!(item.id.as_str(), "stealth" | "retr")
                || consumable.is_some_and(|use_item| use_item.pet.is_some()))
        {
            return Err(Refusal::Alicorn);
        }
        if let Some(result) = self.use_special_item(bag, catalog, data, id, item) {
            return result;
        }
        if item.heal == "poison" && self.poison < 0.1 {
            return Err(Refusal::NotNeeded);
        }
        let mut kind = if let Some(use_item) = consumable {
            if in_battle
                && matches!(
                    use_item.kind,
                    UseKind::Food | UseKind::Drink | UseKind::Memory
                )
            {
                return Err(Refusal::Combat);
            }
            match use_item.kind {
                UseKind::Drink => Kind::Drink,
                UseKind::Food => Kind::Food,
                UseKind::Device => Kind::Device { started: false },
                UseKind::Memory => {
                    if self.progress.skill_points >= crate::progression::MAX_UNSPENT_POINTS {
                        return Err(Refusal::NotNeeded);
                    }
                    Kind::Memory(Vec::new())
                }
                UseKind::Medicine => Kind::Medicine,
            }
        } else {
            // A missing wound takes priority over the skill requirement.
            match item.heal.as_str() {
                "rad" if self.radiation < 1. => return Err(Refusal::NotNeeded),
                "blood" if self.organ_hp - self.blood < 1. => return Err(Refusal::NotNeeded),
                "mana" if self.max_magic_health - self.magic_health < 1. => {
                    return Err(Refusal::NotNeeded);
                }
                "organ" if self.organs.iter().all(|hp| self.organ_hp - hp < 1.) => {
                    return Err(Refusal::NoInjury);
                }
                "organ" => Kind::Organ,
                "cut" | "hp" | "mana" | "rad" | "blood" | "purify" => Kind::Medicine,
                // Direct HP potions without @heal are absent from auto-heal.
                "" if item.category == "pot" && item.hp > 0. => Kind::Medicine,
                _ => return Err(Refusal::Unavailable),
            }
        };
        if item.min_medicine > self.progress.rank("medic") {
            return Err(Refusal::Medicine(item.min_medicine));
        }
        // Invent.usePotion addresses the named pet, even when recalled.
        // Pet healing uses its own dose, unaffected by the medicine skill.
        if let Some(used) = consumable
            && let Some(name) = used.pet.as_deref()
        {
            let kind = match name {
                "phoenix" => Pet::Phoenix,
                _ => return Err(Refusal::Unavailable),
            };
            let pet = self.pet_stats(kind);
            if pet.max_hp - pet.hp < 1. || !self.heal_pet(kind, used.pet_heal) {
                return Err(Refusal::NotNeeded);
            }
        }
        // Invent.usePotion applies each dose but skips minusItem for @inf.
        if !consumable.is_some_and(|use_item| use_item.reusable) && !bag.consume_one(id) {
            return Err(Refusal::Unavailable);
        }
        if let Some(used) = consumable {
            self.add_contamination(used.contamination);
            if used.detox > 0 {
                kind = Kind::Cleanse(self.detoxify(data, used.detox));
            }
        }
        if let Kind::Memory(learned) = &mut kind {
            self.progress.grant_skill_points(1);
            if self.progress.auto_allocate(&data.progression, learned) {
                self.recalculate(data);
            }
            return Ok(Recovery {
                kind,
                hp: 0.,
                radiation: 0.,
                magic: 0.,
                notice: None,
            });
        }
        if item.heal == "purify" {
            kind = Kind::Cleanse(self.dispel(data, |effect| effect.purifiable));
            self.recalculate(data);
        }
        let (hp, gradual) = item.hp_recovery(self.heal_mult);
        let hp = self.recover_health(hp) + self.plan_healing(gradual);
        let before = self.radiation;
        let radiation = item.radiation * self.heal_mult;
        self.radiation = (self.radiation - radiation).max(0.);
        if radiation < 0. {
            // A negative cure (Quantum) adds radiation. Apply the
            // Pers.setParameters cap now so another potion cannot heal
            // against a negative capacity before the next stat change.
            self.limit_radiation();
        }
        let radiation = before - self.radiation;
        self.bleeding = (self.bleeding - item.cut).max(0.);
        self.poison = (self.poison - item.poison).max(0.);
        if item.organ > 0. {
            // Pers.heal chooses the worst wound only when no site was
            // specified. Equal damage favors torso, then head, then legs.
            let part = target.unwrap_or_else(|| {
                let [head, torso, legs] = self.organs;
                if legs < head && legs < torso {
                    Organ::Legs
                } else if head < torso {
                    Organ::Head
                } else {
                    Organ::Torso
                }
            });
            let hp = &mut self.organs[part as usize];
            *hp = (*hp + item.organ).min(self.organ_hp);
        }
        for organ in &mut self.organs {
            *organ = (*organ + item.organs).min(self.organ_hp);
        }
        self.blood = (self.blood + item.blood).min(self.organ_hp);
        let magic = self.recover_magic(item.mana);
        self.update_trauma();
        let mut notice = None;
        if let Some(used) = consumable
            && let Some(effect) = &used.effect
        {
            if effect == "potion_swim" {
                self.breath = 1000.;
            }
            let duration = if item.category == "him" {
                used.seconds * self.parameter("himTimeMult")
            } else {
                used.seconds
            };
            let added = self.add_effect(data, effect, duration);
            if let Some(range) = used.addiction
                && let Some(after) = &data.timed_effects[effect].after
            {
                notice = self.increase_addiction(after, range).map(|key| (key, None));
            }
            if !self.can_attack() {
                bag.stow();
            }
            // Unit.addEffect calls setEff for a refresh too. Only the
            // device activation notice is restricted to a new slot.
            if transforms_body(effect) {
                kind = Kind::Transform;
            }
            if let Kind::Device { started } = &mut kind {
                *started = added;
            }
        }
        Ok(Recovery {
            kind,
            hp,
            radiation,
            magic,
            notice,
        })
    }

    fn detoxify(&mut self, data: &PipData, mut limit: u16) -> Vec<String> {
        // Invent.usePotion makes up to five passes. It checks the budget
        // after each reduction, allowing the final roll to exceed it.
        'passes: for _ in 0..5 {
            for points in self.addictions.values_mut().filter(|n| **n > 0) {
                let reduction = ((25. + fastrand::f32() * 50.).round() as u16).min(*points);
                *points -= reduction;
                limit = limit.saturating_sub(reduction);
                if limit == 0 {
                    break 'passes;
                }
            }
        }
        let removed = self.dispel(data, |effect| effect.detoxifiable);
        self.restore_addictions(data);
        removed
    }
}

#[test]
#[ignore = "requires the compiled 1.04 item and player definitions"]
fn radcookie_heals_the_named_phoenix_only_after_the_food_and_wound_checks() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let cookie = catalog
        .find(crate::catalog::Kind::Item, "radcookie", 0)
        .unwrap();
    let mut bag = Inventory::default();
    bag.take(&catalog, cookie, Default::default()).unwrap();
    let mut stats = Vitals::new(data.physiology);
    stats.progress.level = 70;
    stats.recalculate(&data);
    stats.health = 10.;
    let feed = |stats: &mut Vitals, bag: &mut Inventory, combat| {
        stats.consume(bag, &catalog, &data, cookie, combat)
    };
    assert_eq!(
        feed(&mut stats, &mut bag, false).unwrap_err(),
        Refusal::NotNeeded
    );
    stats.pets.phoenix = 0.5;
    let before = stats.pet_stats(Pet::Phoenix).hp;
    assert_eq!(
        feed(&mut stats, &mut bag, true).unwrap_err(),
        Refusal::Combat
    );
    assert_eq!(bag.quantity(cookie), 1);
    feed(&mut stats, &mut bag, false).unwrap();
    assert!((stats.pet_stats(Pet::Phoenix).hp - before - 200.).abs() < 0.001);
    assert_eq!(stats.health, 10.);
    assert_eq!(bag.quantity(cookie), 0);
}

#[test]
#[ignore = "requires compiled gameplay.rrpack"]
fn quick_heal_can_treat_a_wound_before_gradual_recovery_finishes() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut bag = Inventory::default();
    let [small, medium, large] = ["pot1", "pot2", "pot3"].map(|name| {
        let id = catalog.find(crate::catalog::Kind::Item, name, 0).unwrap();
        bag.add_stack(id, 2);
        id
    });
    let mut stats = Vitals::new(data.physiology);
    stats.max_health = 200.;
    stats.radiation = 20.;
    stats.health = 80.;
    stats.heal_mult = 1.;
    let select = |v: &Vitals, bag: &Inventory| {
        bag.healing_item(
            &catalog,
            &data,
            "hp",
            v.max_health - v.radiation - v.health,
            v.healing,
            v.heal_mult,
        )
        .unwrap()
    };
    assert_eq!(select(&stats, &bag), small);
    let first = stats
        .consume(&mut bag, &catalog, &data, small, true)
        .unwrap();
    assert_eq!(first.hp, 100.);
    assert_eq!((stats.health, stats.healing), (120., 60.));
    assert_eq!(select(&stats, &bag), medium);
    let second = stats
        .consume(&mut bag, &catalog, &data, medium, true)
        .unwrap();
    assert_eq!(second.hp, 60.);
    assert_eq!((stats.health, stats.healing), (180., 0.));
    assert_eq!(bag.quantity(large), 2);

    // Only the unclaimed part of the missing health counts as new gradual healing.
    stats.health = 100.;
    stats.healing = 20.;
    let top_up = stats
        .consume(&mut bag, &catalog, &data, small, true)
        .unwrap();
    assert_eq!(top_up.hp, 60.);
    assert_eq!((stats.health, stats.healing), (140., 40.));
    stats.recover_health(30.);
    assert_eq!(stats.healing, 10.);
    stats.health -= 50.;
    stats.sustain(1000., false, false);
    assert_eq!((stats.health, stats.healing), (130., 0.));
}

#[test]
#[ignore = "requires the compiled 1.04 item and player definitions"]
fn a_near_full_magic_bar_reports_only_the_missing_points() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut stats = Vitals::new(data.physiology);
    let potion = catalog
        .find(crate::catalog::Kind::Item, "potm1", 0)
        .unwrap();
    let mut bag = Inventory::default();
    bag.add_stack(potion, 1);
    stats.magic_health = stats.max_magic_health - 2.;
    assert_eq!(stats.recover_magic(50.), 2.);
    assert_eq!(stats.recover_magic(50.), 0.);
    stats.magic_health -= 3.;
    let recovery = stats
        .consume(&mut bag, &catalog, &data, potion, false)
        .unwrap();
    assert_eq!(recovery.magic, 3.);
}

#[test]
#[ignore = "requires the compiled 1.04 item and player definitions"]
fn first_aid_checks_the_wound_then_the_skill_and_treats_one_organ() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let kit = catalog
        .find(crate::catalog::Kind::Item, "firstaid", 0)
        .unwrap();
    let mut bag = Inventory::default();
    bag.take(&catalog, kit, Default::default()).unwrap();
    let mut stats = Vitals::new(data.physiology);
    stats.recalculate(&data);
    let treat =
        |stats: &mut Vitals, bag: &mut Inventory| stats.consume(bag, &catalog, &data, kit, false);
    assert_eq!(treat(&mut stats, &mut bag).unwrap_err(), Refusal::NoInjury);
    stats.organs = [100.; 3];
    stats.update_trauma();
    assert_eq!(
        treat(&mut stats, &mut bag).unwrap_err(),
        Refusal::Medicine(2)
    );
    assert_eq!(bag.quantity(kit), 1);
    stats.progress.skills.insert("medic".into(), 5);
    stats.recalculate(&data);
    treat(&mut stats, &mut bag).unwrap();
    assert_eq!(stats.organs, [100., stats.organ_hp, 100.]);
    assert_eq!(bag.quantity(kit), 0);
}

#[test]
#[ignore = "requires the compiled 1.04 item and player definitions"]
fn targeted_medicine_selects_a_usable_kit_for_the_clicked_wound() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut bag = Inventory::default();
    let [small, medium, large] = ["firstaid", "doctor", "surgeon"].map(|name| {
        let kit = catalog.find(crate::catalog::Kind::Item, name, 0).unwrap();
        bag.take(&catalog, kit, Default::default()).unwrap();
        kit
    });
    let mut stats = Vitals::new(data.physiology);
    stats.progress.level = 21;
    stats.progress.skills.insert("medic".into(), 5);
    stats.recalculate(&data);
    stats.organs = [100., 690., 600.];
    stats.update_trauma();
    let pick = |site: Organ, stats: &Vitals| site.kit(stats, &bag, &catalog, &data).unwrap();
    assert_eq!(pick(Organ::Head, &stats), small);
    stats.progress.skills.insert("medic".into(), 14);
    stats.recalculate(&data);
    assert_eq!(pick(Organ::Head, &stats), large);
    // The original 114-point bias keeps the 310-point wound on first aid.
    assert_eq!(pick(Organ::Torso, &stats), small);
    assert_eq!(pick(Organ::Legs, &stats), medium);
    let legs = Some(Organ::Legs);
    stats
        .consume_at(&mut bag, &catalog, &data, medium, true, legs)
        .unwrap();
    assert_eq!(stats.organs, [100., 690., 1000.]);
    assert_eq!(
        stats
            .consume_at(&mut bag, &catalog, &data, small, true, legs)
            .unwrap_err(),
        Refusal::NoInjury
    );
    assert_eq!(bag.quantity(small), 1);
}
