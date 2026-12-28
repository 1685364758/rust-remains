//! Non-timed item uses from Invent.useItem and Pers.addPerk.
use super::*;

pub(crate) struct KitRepair {
    pub weapon: Id,
    pub before: f32,
    pub after: f32,
    points: u32,
}

impl Vitals {
    pub(crate) fn kit_repair(
        &self,
        bag: &Inventory,
        catalog: &Catalog,
        data: &PipData,
    ) -> Result<KitRepair, &'static str> {
        // A paused selection owns the next action before the old gun detaches.
        let weapon = bag.selected().ok_or("info/noRepair2")?;
        let (hp, max) = bag
            .repair_condition(catalog, data, weapon)
            .ok_or("info/noRepair2")?;
        let efficiency = data.entry(catalog.get(weapon)).repair_eff;
        if efficiency <= 0. {
            return Err("info/noRepair2");
        }
        let points = (max as f32 * self.parameter("repairMult") * efficiency) as u32;
        if hp >= max || points == 0 {
            return Err("info/noRepair");
        }
        let points = points.min(max - hp);
        Ok(KitRepair {
            weapon,
            before: hp as f32 / max as f32,
            after: (hp + points) as f32 / max as f32,
            points,
        })
    }

    pub(super) fn use_special_item(
        &mut self,
        bag: &mut Inventory,
        catalog: &Catalog,
        data: &PipData,
        id: Id,
        item: &crate::pip_data::Entry,
    ) -> Option<Result<Recovery, Refusal>> {
        let kind = if item.category == "pot" && !item.perk.is_empty() {
            let ability = data.progression.find(&item.perk)?;
            let Some(change) = self.progress.add_perk(ability) else {
                // Do not destroy a rare potion when the perk is already capped.
                return Some(Err(Refusal::Message("info/noPerk")));
            };
            self.recalculate(data);
            Kind::Permanent(change)
        } else if let Some(difficulty) = item.difficulty_card {
            if difficulty == self.difficulty || difficulty > 4 {
                return Some(Err(Refusal::Unavailable));
            }
            self.difficulty = difficulty;
            self.recalculate(data);
            Kind::Difficulty(difficulty)
        } else if item.id == "rep" {
            let plan = match self.kit_repair(bag, catalog, data) {
                Ok(plan) => plan,
                Err(reason) => return Some(Err(Refusal::Message(reason))),
            };
            assert!(bag.repair_gear(catalog, data, plan.weapon, plan.points));
            Kind::Repair(plan.weapon, (100. * plan.after).round() as u32)
        } else {
            return None;
        };
        bag.consume_one(id);
        Some(Ok(Recovery {
            kind,
            hp: 0.,
            radiation: 0.,
            magic: 0.,
            notice: None,
        }))
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled inventory"]
fn repair_kit_follows_the_preview_during_a_paused_weapon_change() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut stats = Vitals::new(data.physiology);
    stats.recalculate(&data);
    let mut bag = Inventory::new_game(&catalog, true);
    bag.finish_switch();
    let gun = catalog
        .find(crate::catalog::Kind::Weapon, "zebr", 0)
        .unwrap();
    let kit = catalog.find(crate::catalog::Kind::Item, "rep", 0).unwrap();
    bag.add_stack(kit, 2);
    assert!(matches!(
        stats.consume(&mut bag, &catalog, &data, kit, false),
        Err(Refusal::Message("info/noRepair"))
    ));
    bag.take_drop(&catalog, gun, 1, 0., Default::default(), Default::default())
        .unwrap();
    bag.select(&catalog, gun, Default::default()).unwrap();
    let plan = stats.kit_repair(&bag, &catalog, &data).unwrap();
    assert_eq!((plan.weapon, plan.before), (gun, 0.));
    stats
        .consume(&mut bag, &catalog, &data, kit, false)
        .unwrap();
    assert_eq!(bag.durability(gun), Some(plan.after));
    assert_eq!(bag.quantity(kit), 1);
}
