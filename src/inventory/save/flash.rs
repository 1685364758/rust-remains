use super::*;
use crate::play::save::{flash::amf::Value as V, recovery};

fn stack_count(name: &str, value: &V) -> Result<u32, String> {
    if matches!(value, V::Null) {
        return Ok(0);
    }
    value
        .unsigned(MAX_STACK)
        .ok_or_else(|| format!("invalid Flash stack {name}"))
}

impl InventorySave {
    pub(crate) fn import_flash(
        v: &V,
        c: &Catalog,
        d: &PipData,
        vault: &mut Vec<(ItemKey, u32)>,
        armor: &mut Vec<(ItemKey, u8)>,
    ) -> Result<Self, String> {
        let mut bag = Inventory::default();
        let item_id = |name: &str| {
            c.find(Kind::Item, name, 0)
                .ok_or_else(|| format!("unknown Flash item {name}"))
        };
        for (name, item) in v.get("items").fields()? {
            let n = stack_count(name, item)?;
            if n > 0 {
                bag.store_item(c, item_id(name)?, n, 1.)
                    .map_err(|_| format!("invalid Flash item {name}"))?;
            }
        }
        if !matches!(v.get("vault"), V::Null) {
            for (name, item) in v.get("vault").fields()? {
                let stored = stack_count(name, item)?;
                if stored == 0 {
                    continue;
                }
                let id = item_id(name)?;
                if c.get(id).role == Role::Throwable && bag.quantity(id) == 0 {
                    bag.link_item(c, id);
                }
                bag.restore_vault(id, stored, c, d)?;
                vault.push((ItemKey::new(c, id), stored));
            }
        }
        for (kind, key) in [(Kind::Weapon, "weapons"), (Kind::Armor, "armors")] {
            for record in v.get(key).fields()?.values() {
                // Invent keeps placeholders so the workbench can display unbuilt recipes.
                if kind == Kind::Weapon && record.get("respect").num() == 3.
                    || kind == Kind::Armor && record.get("lvl").num() == -1.
                {
                    continue;
                }
                let name = record.get("id").text();
                let variant = record.get("variant").num() as u8;
                let Some(id) = c
                    .find(kind, name, variant)
                    .or_else(|| c.find(kind, name, 0))
                else {
                    return Err(format!("unknown Flash equipment {name}"));
                };
                let def = c.get(id);
                if matches!(def.role, Role::Internal | Role::Spell) {
                    continue;
                }
                // A discovered throwable can have neither a carried nor a stored charge.
                if kind == Kind::Weapon
                    && let Some(item) = c.find(Kind::Item, name, 0)
                    && c.get(item).role == Role::Throwable
                {
                    bag.add_gear(c, id, Some(item));
                    continue;
                }
                ItemKey::new(c, id).resolve(c, d)?;
                let max = Inventory::max_hp(c, d, id);
                let condition = if max == 0 {
                    1.
                } else {
                    record.get("hp").num() as f32 / max as f32
                };
                bag.store_item(c, id, 1, condition)
                    .map_err(|_| "invalid equipment")?;
                let lvl = record.get("lvl").num() as u8;
                if kind == Kind::Armor && lvl > 0 && d.armor_for(def, lvl).is_some() {
                    armor.push((ItemKey::new(c, id), lvl));
                }
            }
        }
        for (key, name) in v.get("fav").fields()? {
            if let Ok(slot) = key.parse::<u8>()
                && let Some(id) = c.grant_id(name.text())
            {
                let id = bag.owned_variant(id).unwrap_or(id);
                if Inventory::accepts_slot(c, d, id, slot) {
                    bag.bind_shortcut(id, slot);
                } else {
                    recovery::warn(format_args!(
                        "invalid Flash shortcut {slot} for {}",
                        name.text()
                    ));
                }
            }
        }
        let mut inv = bag.snapshot(c);
        for g in &mut inv.gear {
            let def = c.get(g.key.resolve(c, d)?);
            let key = match def.role {
                Role::Equipment => "cWeaponId",
                Role::Spell => "cSpellId",
                Role::Outfit => "cArmorId",
                _ => "cAmulId",
            };
            g.equipped = v.get(key).text() == def.name.as_ref();
            if def.role == Role::Equipment {
                let w = v.get("weapons").get(&def.name);
                let entry = d.entry(def);
                let ammo = w.get("ammo").text();
                if let Some(id) = c.find(
                    Kind::Item,
                    if ammo.is_empty() { &entry.ammo } else { ammo },
                    0,
                ) && d.entry(c.get(id)).base == entry.ammo
                {
                    g.load = Some(LoadSave {
                        ammo: ItemKey::new(c, id),
                        amount: (w.get("hold").num() as u32)
                            .min(entry.magazine(def.variant).capacity),
                    });
                }
            }
            if def.role.kind() == Kind::Weapon {
                g.respect = match v.get("weapons").get(&def.name).get("respect").num() as i32 {
                    1 if !g.equipped => Respect::Hidden,
                    0 => Respect::Unused,
                    _ => Respect::Used,
                };
            }
        }
        Ok(inv)
    }
    pub(crate) fn export_flash(
        &self,
        c: &Catalog,
        d: &PipData,
        vault: &[(ItemKey, u32)],
        armor: &[(ItemKey, u8)],
        previous_armor: Option<&str>,
        deliveries: &[(&str, u32)],
    ) -> Result<V, String> {
        let mut v = V::object();
        v.put("prevArmor", previous_armor.unwrap_or_default());
        for key in ["cWeaponId", "cSpellId", "cArmorId", "cAmulId"] {
            v.put(key, "");
        }
        let mut items = V::array();
        let mut stored = V::array();
        let mut weapons = V::array();
        let mut armors = V::array();
        let mut fav = V::array();
        for (k, n) in vault {
            items.put(&k.name, 0);
            stored.put(&k.name, *n);
        }
        for s in &self.stacks {
            items.put(&s.key.name, s.count);
        }
        for &(id, count) in deliveries {
            let held = items.get(id).num() as u32;
            items.put(id, held.saturating_add(count).min(MAX_STACK));
        }
        // Invent.addLoad only copies item counts. PipPageWork also needs an
        // unbuilt equipment record. Actual gear below replaces its placeholder.
        for recipe in &d.recipes {
            if recipe.kind == Kind::Item || items.get(&recipe.plan).num() == 0. {
                continue;
            }
            let mut item = V::object();
            item.put("id", &recipe.product);
            item.put("hp", 0xff_ffff);
            if recipe.kind == Kind::Weapon {
                item.put("respect", 3);
                item.put("variant", 0);
                item.put("hold", 0);
                item.put("ammo", "");
                weapons.put(&recipe.product, item);
            } else {
                item.put("lvl", -1);
                armors.put(&recipe.product, item);
            }
        }
        for (slot, k) in &self.shortcuts {
            fav.put(&slot.to_string(), k.name.as_ref());
        }
        for g in &self.gear {
            let id = g.key.resolve(c, d)?;
            let def = c.get(id);
            let key = match def.role {
                Role::Equipment => "cWeaponId",
                Role::Spell => "cSpellId",
                Role::Outfit => "cArmorId",
                _ => "cAmulId",
            };
            if g.equipped {
                v.put(key, def.name.as_ref());
            }
            let mut item = V::object();
            item.put("id", def.name.as_ref());
            item.put(
                "hp",
                (Inventory::max_hp(c, d, id) as f32 * g.durability).round(),
            );
            if g.key.kind == Kind::Weapon {
                item.put("variant", def.variant);
                item.put(
                    "respect",
                    match g.respect {
                        Respect::Unused => 0,
                        Respect::Hidden => 1,
                        Respect::Used => 2,
                    },
                );
                if let Some(LoadSave { ammo, amount }) = &g.load {
                    item.put("ammo", ammo.name.as_ref());
                    item.put("hold", *amount);
                } else {
                    item.put("ammo", "");
                    item.put("hold", 0);
                }
                weapons.put(&def.name, item);
            } else {
                item.put(
                    "lvl",
                    armor
                        .iter()
                        .find(|(k, _)| k.name == def.name)
                        .map_or(0, |(_, n)| *n),
                );
                armors.put(&def.name, item);
            }
        }
        for (k, x) in [
            ("items", items),
            ("vault", stored),
            ("fav", fav),
            ("weapons", weapons),
            ("armors", armors),
        ] {
            v.put(k, x);
        }
        Ok(v)
    }
}

#[test]
#[ignore = "requires compiled gameplay.rrpack"]
fn flash_distinguishes_plans_owned_gear_and_empty_throwable_slots() {
    let pack = crate::content::test_game();
    let d: PipData = pack.decode("pip").unwrap();
    let c = Catalog::decode(&pack.read("inventory").unwrap()).unwrap();
    let mut bag = Inventory::default();
    let item = |name| c.find(Kind::Item, name, 0).unwrap();
    let grenade = item("grenade");
    let spent = item("hgren");
    for id in [grenade, spent, item("s_hsword"), item("s_chitin")] {
        bag.store_item(&c, id, 1, 1.).unwrap();
    }
    bag.set_stored(grenade, 1);
    bag.remove_up_to(spent, 1);
    assert!(bag.bind_shortcut(grenade, 1));
    assert!(bag.bind_shortcut(spent, 2));
    let vault = [(ItemKey::new(&c, grenade), 1)];
    let weapon = c.find(Kind::Weapon, "hsword", 0).unwrap();
    let armor = c.find(Kind::Armor, "chitin", 0).unwrap();
    for built in [false, true] {
        if built {
            for id in [weapon, armor] {
                bag.store_item(&c, id, 1, 1.).unwrap();
            }
        }
        let v = bag
            .snapshot(&c)
            .export_flash(&c, &d, &vault, &[], None, &[])
            .unwrap();
        assert_eq!(
            v.get("weapons").get("hsword").get("respect").num() == 3.,
            !built
        );
        assert_eq!(
            v.get("armors").get("chitin").get("lvl").num() == -1.,
            !built
        );
        let mut stored = Vec::new();
        let saved = InventorySave::import_flash(&v, &c, &d, &mut stored, &mut vec![]).unwrap();
        let mut restored = saved.restore(&c, &d).unwrap();
        for (key, count) in stored {
            restored
                .restore_vault(key.resolve(&c, &d).unwrap(), count, &c, &d)
                .unwrap();
        }
        assert_eq!(restored.stored(grenade), 1);
        assert_eq!(restored.quantity(grenade), 0);
        assert_eq!(restored.shortcut(grenade), Some(1));
        assert_eq!(restored.shortcut(spent), Some(2));
        assert_eq!(restored.quantity(item("s_chitin")), 1);
        for id in [weapon, armor] {
            assert_eq!(restored.owned_variant(id).is_some(), built);
        }
    }
}
