use super::*;
use serde::{Deserialize, Serialize};

/// Keep the rolled stack. Rebuild support against the restored terrain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(in crate::play) struct DropSave {
    kind: GoodKind,
    pub(in crate::play) id: String,
    pub(in crate::play) origin: LootOrigin,
    #[serde(skip)]
    prize: bool,
    variant: u8,
    count: u32,
    condition: f32,
    condition_mult: f32,
    feet: [f32; 2],
    policy: PickupPolicy,
}

#[test]
#[ignore = "requires compiled encounter gear and pickup profiles"]
fn encounter_gear_restores_in_an_empty_room_and_throwables_replenish_stacks() {
    let game = crate::content::test_game();
    let mut data: PipData = game.decode("pip").unwrap();
    let catalog = Catalog::decode(&game.read("inventory").unwrap()).unwrap();
    let region = crate::content::test_land("raiders");
    let mut room = region.rooms[&region.start].clone();
    room.objects.clear();
    let mut rng = fastrand::Rng::with_seed(7);
    let mut grenade = None;
    for actor in region
        .encounters
        .values()
        .filter_map(|obj| obj.actor.as_ref())
    {
        for gear in &actor.gear {
            let item = &gear.item;
            for spec in std::iter::once(item.clone()).chain(gear.elite.map(|v| v.equip(item))) {
                let raw = Drop::rolled(spec, Vec2::splat(3.), &mut rng);
                let saved = DropSave::snapshot(&raw);
                let pickup = saved.clone().restore(&room, &catalog, &data).unwrap();
                assert_eq!(pickup.size, raw.size);
                assert!(!pickup.fall_sound.is_empty());
                if data.toss.contains_key(&item.id) {
                    assert_eq!(pickup.kind, GoodKind::Item);
                    let mut bag = Inventory::default();
                    let id = catalog
                        .find(pickup.kind, &pickup.id, pickup.variant)
                        .unwrap();
                    bag.take_drop(
                        &catalog,
                        id,
                        pickup.count,
                        pickup.condition,
                        default(),
                        default(),
                    )
                    .unwrap();
                    assert_eq!(bag.quantity(id), 1);
                    if pickup.id == "grenade" {
                        grenade = Some(saved);
                    }
                } else {
                    assert_eq!(pickup.kind, GoodKind::Weapon);
                    assert_eq!(pickup.condition, raw.condition);
                }
            }
        }
    }
    // Even an incomplete art/sound table cannot invalidate a valid item.
    data.pickup_sizes.clear();
    data.floor.clear();
    for row in data
        .entries
        .values_mut()
        .filter_map(|items| items.get_mut("grenade"))
    {
        row.fall.clear();
    }
    let item = grenade.unwrap().restore(&room, &catalog, &data).unwrap();
    assert_eq!((item.kind, item.count), (GoodKind::Item, 1));
    assert!(item.size.min_element() > 0.);
    assert!(item.landing_sound(10.).is_none());
}

impl DropSave {
    // Discarded stacks and display items are not unclaimed container loot.
    pub(in crate::play) fn ordinary_stack(&self) -> Option<(&str, u32)> {
        (self.policy == PickupPolicy::Automatic
            && self.kind == GoodKind::Item
            && matches!(self.origin, LootOrigin::Ordinary))
        .then_some((self.id.as_str(), self.count))
    }

    pub(in crate::play) fn snapshot(drop: &Drop) -> Self {
        Self {
            kind: drop.kind,
            id: drop.id.clone(),
            origin: drop.origin.clone(),
            prize: drop.prize,
            variant: drop.variant,
            count: drop.count,
            condition: drop.condition,
            condition_mult: drop.condition_mult,
            feet: drop.feet.into(),
            policy: drop.policy,
        }
    }

    pub(in crate::play) fn valid_in(&self, room: &Room) -> bool {
        if let Err(reason) = self.validate(room) {
            crate::play::save::recovery::warn(format_args!(
                "{} {}: skipping {}: {reason}",
                room.region, room.name, self.id
            ));
            return false;
        }
        true
    }

    fn validate(&self, room: &Room) -> Result<(), &'static str> {
        if !room.contains_point(self.feet.into())
            || (self.policy == PickupPolicy::Display && !room.base)
            || self.count == 0
            || (self.kind != GoodKind::Item && self.count != 1)
            || !(0.0..=1.0).contains(&self.condition)
            || !(0.0..=1.0).contains(&self.condition_mult)
        {
            return Err("invalid saved floor item");
        }
        Ok(())
    }

    pub(in crate::play) fn restore(
        self,
        room: &Room,
        catalog: &Catalog,
        pip: &PipData,
    ) -> Result<Drop, String> {
        self.validate(room)
            .map_err(|reason| format!("{}: {reason}", self.id))?;
        catalog
            .find(self.kind, &self.id, self.variant)
            .ok_or_else(|| format!("unknown {:?}/{}^{}", self.kind, self.id, self.variant))?;
        let name = loot_art_name(&self.id, self.variant);
        // Dimensions and sound are presentation data. Losing either must
        // never lock the player out of a map or change the stored stack.
        let size = pip
            .pickup_sizes
            .get(&name)
            .or_else(|| pip.pickup_sizes.get(&self.id))
            .or_else(|| pip.floor.get(&self.id))
            .copied()
            .unwrap_or_else(|| {
                crate::play::save::recovery::warn(format_args!(
                    "Missing pickup size for {name} in {}/{}; using half a tile",
                    room.region, room.name
                ));
                [0.5; 2]
            });
        let fall_sound = &pip
            .entries
            .get(&self.kind)
            .and_then(|items| items.get(&self.id))
            .ok_or_else(|| format!("missing inventory entry for {:?}/{name}", self.kind))?
            .fall;
        let spec = LootSpec {
            origin: self.origin,
            kind: self.kind,
            id: self.id,
            variant: self.variant,
            quantity: Quantity::Fixed(self.count),
            size,
            fall_sound: fall_sound.clone(),
        };
        let mut drop = Drop::placed(spec, self.feet.into(), self.policy);
        drop.prize = self.prize;
        drop.count = self.count;
        drop.condition = self.condition;
        drop.condition_mult = self.condition_mult;
        drop.ejected = self.policy != PickupPolicy::Display;
        drop.resolve_throwable(pip);
        drop.resolve_mass(Some(pip));
        Ok(drop)
    }
}
