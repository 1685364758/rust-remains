//! Item.checkAuto tests overlapping allow lists. A manual request bypasses
//! these preferences, including the filters for weapons already in the bag.
use super::*;
use crate::{options::PickupRule::*, pip_data::Entry};

pub(super) fn accepts(
    options: &GameOptions,
    entry: &Entry,
    known: bool,
    bag: &Inventory,
    catalog: &Catalog,
    data: &PipData,
) -> bool {
    if entry.kind == GoodKind::Weapon {
        // A variant of an owned weapon is a repair even at full durability.
        return options.auto_take(if known { WeaponRep } else { WeaponNew });
    }
    if entry.kind == GoodKind::Armor || entry.category == "spell" || entry.mass == 0. {
        return true;
    }
    // The third inventory compartment also holds non-storable items with
    // weight. Its broad switch is additive with each individual category.
    if matches!(entry.vault_tab, 0 | 3) && options.auto_take(StuffAll) {
        return true;
    }
    let rule = match entry.category.as_str() {
        "a" => {
            return options.auto_take(AmmoAll)
                || options.auto_take(AmmoTek)
                    && bag.weighed_gear().any(|id| {
                        let def = catalog.get(id);
                        if def.role != Role::Equipment {
                            return false;
                        }
                        let base = &data.entry(def).ammo;
                        !base.is_empty() && (base == &entry.id || base == &entry.base)
                    });
        }
        "e" => ExplAll,
        "med" | "pot" => MedAll,
        "him" => HimAll,
        "equip" => EqipAll,
        "valuables" => Val,
        "book" | "sphera" => Book,
        "food" | "eda" => Food,
        "stuff" | "compa" | "compw" | "compe" | "compm" => Comp,
        "compp" => Ingr,
        _ => return false,
    };
    options.auto_take(rule)
}

#[test]
#[ignore = "requires compiled ammunition, equipment and carry categories"]
fn auto_pickup_combines_categories_and_checks_ammo_against_carried_guns() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut bag = Inventory::new_game(&catalog, true);
    let item = |options: &GameOptions, bag: &Inventory, id: &str| {
        let entry = &data.entries[&GoodKind::Item][id];
        accepts(options, entry, false, bag, &catalog, &data)
    };
    let mut options = GameOptions::default();
    options.toggle_auto_take(AmmoAll);
    assert!(item(&options, &bag, "p32_1"));
    assert!(!item(&options, &bag, "p556"));
    let gun = catalog.find(GoodKind::Weapon, "r32", 0).unwrap();
    let weapon = data.entry(catalog.get(gun));
    options.toggle_auto_take(WeaponNew);
    assert!(!accepts(&options, weapon, false, &bag, &catalog, &data));
    assert!(accepts(&options, weapon, true, &bag, &catalog, &data));
    bag.set_hidden(&catalog, gun, true).unwrap();
    assert!(!item(&options, &bag, "p32_1"));

    options.toggle_auto_take(Comp);
    assert!(item(&options, &bag, "frag"));
    options.toggle_auto_take(StuffAll);
    assert!(!item(&options, &bag, "frag"));
    assert!(item(&options, &bag, "gland"));
    options.toggle_auto_take(Ingr);
    assert!(!item(&options, &bag, "gland"));
    assert!(item(&options, &bag, "gel"));
}
