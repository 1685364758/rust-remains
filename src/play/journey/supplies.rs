//! Land.refill is checked at an exit and again when advancing a floor. Use
//! persistent resident outcomes so resuming a checkpoint cannot reset credit.
use super::*;

impl Journey {
    pub(super) fn discovery_key(region: &str, [x, y, z]: crate::room::RoomKey) -> String {
        // Unit.setCel marks only the current Location. A trial can contain
        // its own horseshoes at the same map coordinates as the main room.
        format!("spotted/{region}/{x}/{y}/{z}")
    }

    pub(in crate::play) fn discovered(&self, region: &str) -> bool {
        self.triggers
            .contains(&Self::discovery_key(region, self.at))
    }

    #[cfg(feature = "client")]
    pub(in crate::play) fn reset_floor_stock(&mut self, region: &str) {
        Self::clear_floor(&mut self.vendors, &mut self.triggers, region);
        self.last_spotted = None;
    }

    #[cfg(feature = "client")]
    pub(in crate::play) fn clear_floor(
        vendors: &mut crate::pip::VendorLedger,
        triggers: &mut BTreeSet<String>,
        region: &str,
    ) {
        vendors.discard_region(region);
        triggers.remove(&format!("refill/{region}"));
        let spotted = format!("spotted/{region}/");
        triggers.retain(|k| !k.starts_with(&spotted));
    }

    fn earned_refill(&self, active: &Room) -> bool {
        if !self.runs.contains_key(&active.region) {
            return true;
        }
        // Land.allXp sums the primary rooms only. Defeats in attached rooms
        // and trials also contribute to Land.summXp. Late spawns only grant player XP.
        let mut budget = 0_u64;
        let mut earned = 0_u64;
        for (key, room) in self
            .region
            .rooms
            .iter()
            .chain(std::iter::once((&self.at, active)))
        {
            for unit in &room.objects {
                let xp = u64::from(unit.resident_xp());
                if key[2] == 0 {
                    budget += xp;
                }
                if unit.hp <= 0. || unit.turret_xp_claimed() {
                    earned += xp;
                }
            }
        }
        earned * 10 > budget
    }

    pub(in crate::play) fn restock(
        &mut self,
        room: &Room,
        catalog: &Catalog,
        data: &crate::pip_data::PipData,
        bag: &mut Inventory,
        stats: &Vitals,
    ) -> bool {
        let key = format!("refill/{}", room.region);
        if self.triggers.contains(&key) || !self.earned_refill(room) {
            return false;
        }
        self.triggers.insert(key);
        #[cfg(feature = "client")]
        self.vendors.refill(data, stats);
        #[cfg(not(feature = "client"))]
        let _ = (data, stats);
        // Game.refillVendors replaces Velvet's allowance with Pers.goodHp.
        // The invisible stack persists between visits just like medical gel.
        let kindness = catalog
            .find(GoodKind::Item, "good", 0)
            .expect("clinic currency");
        bag.remove_up_to(kindness, u32::MAX);
        bag.add_stack(kindness, 1000);
        // Game.refillVendors releases merchandise promised on the next shipment.
        let ready: Vec<_> = self
            .triggers
            .iter()
            .filter_map(|flag| flag.strip_suffix("=wait").map(str::to_owned))
            .collect();
        for id in ready {
            self.triggers.remove(&format!("{id}=wait"));
            self.triggers.insert(id);
        }
        true
    }
}

#[test]
#[cfg(feature = "client")]
#[ignore = "requires compiled expedition libraries"]
fn restock_needs_more_than_a_tenth_and_runs_once_per_floor() {
    let factory = &crate::content::LIBRARIES["random_plant"];
    let (catalog, data) = crate::content::test_game().test_inventory();
    let stats = Vitals::new(data.physiology);
    let kindness = catalog.find(GoodKind::Item, "good", 0).unwrap();
    let mut bag = Inventory::default();
    let mut run = factory.start(1, 0);
    run.seed = 17;
    let (mut journey, mut room) = Journey::enter(factory.build(&run).unwrap(), None).unwrap();
    let enemy = journey.region.encounters["molerat"].clone();
    assert!(enemy.xp > 0 && enemy.hp > 0.);
    journey.region.rooms.clear();
    room.objects = vec![enemy; 10];
    room.objects[0].hp = 0.;
    journey.triggers.insert("pending=wait".into());
    assert!(!journey.restock(&room, &catalog, &data, &mut bag, &stats));
    assert_eq!(bag.quantity(kindness), 0);
    room.objects[1].hp = 0.;
    assert!(journey.restock(&room, &catalog, &data, &mut bag, &stats));
    assert_eq!(bag.remove_up_to(kindness, 400), 400);
    assert!(!journey.restock(&room, &catalog, &data, &mut bag, &stats));
    assert_eq!(bag.quantity(kindness), 600);
    assert!(journey.triggers.contains("pending"));
    journey.reset_floor_stock(&room.region);
    assert!(journey.restock(&room, &catalog, &data, &mut bag, &stats));
    assert_eq!(bag.quantity(kindness), 1000);
}
