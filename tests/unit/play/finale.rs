use super::*;

#[cfg(feature = "client")]
#[test]
#[ignore = "requires compiled game content"]
fn story_armor_grants_only_its_own_weapons_and_releases_them_on_exit() {
    let (catalog, data) = crate::content::inventory_tables();
    let mut stats = Vitals::new(data.physiology);
    stats.recalculate(data);
    let before = stats.max_health;
    stats.radiation = 10.;
    stats.health = 1.;
    stats.spells.shield = 500.;
    stats.addictions.insert("post_mint".into(), 250);
    let mut bag = Inventory::default();
    heal(&mut stats);
    sync_form(true, &mut stats, &mut bag, catalog, data);
    let full = stats.magic_health;
    stats.strain(20., 1., true);
    assert_eq!(stats.magic_health, full);
    assert!(stats.exertion(false).can_fly);
    assert!(stats.addictions.is_empty());
    assert_eq!(stats.exertion(false).knocked, 0.1);
    assert_eq!(
        (stats.max_health, stats.health, stats.radiation),
        (before * 5., before * 5., 0.)
    );
    let mut player = Player::new(Vec2::ZERO);
    let mut focus = Focus::default();
    let mut hit = |stats: &mut Vitals, raw| {
        health::Protection::equipped(&bag, catalog, data).hit_with_impact(
            &mut player,
            stats,
            raw,
            0,
            &mut bag,
            &mut focus,
        )
    };
    // The alicorn effect adds 30 to the player's base 100 shield armor.
    let skin = stats.bonuses.value("skin", 0.);
    assert_eq!(hit(&mut stats, skin + 125.), 0.);
    assert!(hit(&mut stats, skin + 200.) > 0.);
    assert_eq!(stats.organs, [stats.organ_hp; 3]);
    assert_eq!(stats.blood, stats.organ_hp);
    let shield = stats.spells.shield;
    assert!(shield > 0. && shield < 500.);
    let mut restored = bag.snapshot(catalog).restore(catalog, data).unwrap();
    restored.set_alicorn(catalog, true);
    let weapons = WEAPONS.map(|key| catalog.find(GoodKind::Weapon, key, 0).unwrap());
    for id in weapons {
        assert_eq!(restored.owned_variant(id), Some(id));
        assert!(restored.available_in_form(catalog.get(id)));
    }
    sync_form(false, &mut stats, &mut restored, catalog, data);
    assert_eq!(stats.max_health, before);
    assert_eq!(stats.spells.shield, shield);
    assert!(
        weapons
            .into_iter()
            .all(|id| !restored.available_in_form(catalog.get(id)))
    );
}

#[test]
#[ignore = "requires compiled story equipment"]
fn only_present_participants_receive_the_one_time_transformation() {
    use bevy::ecs::entity_disabling::Disabled;
    let (catalog, data) = crate::content::test_game().test_inventory();
    let armor = catalog.find(GoodKind::Armor, "metal", 0).unwrap();
    let weapon = catalog.find(GoodKind::Weapon, WEAPONS[0], 0).unwrap();
    let mut world = World::new();
    world.init_resource::<Messages<StoryCommand>>();
    world.init_resource::<Messages<PlayerEmission>>();
    world.init_resource::<Messages<SpatialCue>>();
    let [host, guest, spectator] = [PlayerId::HOST, coop::GUEST, PlayerId(2)].map(|id| {
        let mut stats = Vitals::new(data.physiology);
        stats.recalculate(&data);
        stats.health = 1.;
        stats.pets.selected = Some(summon::pet::Kind::Owl);
        world
            .spawn((
                id,
                Player::new(Vec2::ZERO),
                Position(Vec2::ZERO),
                stats,
                Inventory::default(),
            ))
            .id()
    });
    world.entity_mut(spectator).insert(Disabled);
    world.insert_resource(catalog);
    world.insert_resource(data);
    world.write_message(StoryCommand::Armor("metal".into()));
    world.run_system_cached(transform).unwrap();
    assert_eq!(world.get::<Inventory>(host).unwrap().worn(), Some(armor));
    assert!(
        world
            .get::<Inventory>(guest)
            .unwrap()
            .owned_variant(armor)
            .is_none()
    );

    world.write_message(StoryCommand::Alicorn(true));
    world.run_system_cached(transform).unwrap();
    for entity in [host, guest] {
        let stats = world.get::<Vitals>(entity).unwrap();
        assert!(stats.alicorn && stats.pets.selected.is_none());
        assert_eq!(stats.health, stats.max_health);
        assert_eq!(
            world
                .get::<Inventory>(entity)
                .unwrap()
                .owned_variant(weapon),
            Some(weapon)
        );
    }
    let watcher = world.get::<Vitals>(spectator).unwrap();
    assert!(!watcher.alicorn && watcher.pets.selected.is_some());
    world.get_mut::<Vitals>(guest).unwrap().health = 7.;
    world.write_message(StoryCommand::Alicorn(true));
    world.run_system_cached(transform).unwrap();
    assert_eq!(world.get::<Vitals>(guest).unwrap().health, 7.);
    assert_eq!(world.resource::<Messages<PlayerEmission>>().len(), 2);

    let catalog = world.resource::<Catalog>();
    let data = world.resource::<PipData>();
    let mut late = Vitals::new(data.physiology);
    late.recalculate(data);
    late.health = late.max_health * 0.25;
    late.addictions.insert("post_mint".into(), 250);
    let mut bag = Inventory::default();
    sync_form(true, &mut late, &mut bag, catalog, data);
    assert_eq!(late.health, late.max_health * 0.25);
    assert_eq!(late.addictions["post_mint"], 250);
    assert_eq!(bag.owned_variant(weapon), Some(weapon));
}
