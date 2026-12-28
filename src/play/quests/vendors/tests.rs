use super::*;
use crate::room::Effect;
use std::collections::BTreeMap;

fn merchant_world() -> (World, Entity) {
    let game = crate::content::test_game();
    let (catalog, data) = game.test_inventory();
    let (journey, mut room) = Journey::enter(game.decode("region").unwrap(), None).unwrap();
    room.base = true;
    let mut world = World::new();
    let player = world
        .spawn((
            Player::new(Vec2::ZERO),
            Inventory::default(),
            Vitals::new(data.physiology),
        ))
        .id();
    world.insert_resource(catalog);
    world.insert_resource(data);
    world.insert_resource(journey);
    world.insert_resource(room);
    world.init_resource::<Time<Real>>();
    world.init_resource::<GameOptions>();
    world.init_resource::<Focus>();
    world.init_resource::<Messages<Cue>>();
    world.init_resource::<Messages<Experience>>();
    world.init_resource::<Messages<ItemTaken>>();
    world.init_resource::<Messages<StoryRequest>>();
    world.init_resource::<Messages<VendorQuest>>();
    world.init_resource::<Messages<AcceptAllQuests>>();
    world.init_resource::<Messages<Change>>();
    (world, player)
}

#[test]
#[ignore = "requires compiled quest unlocks"]
fn completed_contracts_restore_missing_flags_without_restarting_shipments() {
    let (mut world, _) = merchant_world();
    let data = world.remove_resource::<PipData>().unwrap();
    let mut journey = world.remove_resource::<Journey>().unwrap();
    for id in ["collectPaintsA", "enclArmor", "testCryo"] {
        journey.triggers.insert(format!("quest/{id}/done"));
    }
    journey.triggers.insert("test_cryo".into());
    journey.triggers.insert("quest/testCryo/4".into());
    journey.triggers.insert("quest/collectGems/1".into());
    journey.objectives.reputation = 6;
    journey
        .objectives
        .counts
        .insert("quest/testCryo/4".into(), 5);
    journey
        .objectives
        .counts
        .insert("quest/collectGems/1".into(), 10);
    journey
        .objectives
        .counts
        .insert("quest/collectGems/2".into(), 3);
    journey.restore_quest_links(&data, &mut world.commands());
    journey.restore_quest_links(&data, &mut world.commands());
    assert_eq!(journey.objectives.reputation, 6);
    assert_eq!(journey.objectives.counts["quest/testCryo/4"], 5);
    assert_eq!(journey.objectives.counts["quest/collectGems/1"], 10);
    assert_eq!(journey.objectives.counts["quest/collectGems/2"], 3);
    assert!(journey.triggers.contains("colors1"));
    assert!(journey.triggers.contains("encl_armor=wait"));
    assert!(journey.triggers.contains("test_cryo"));
    assert!(!journey.triggers.contains("test_cryo=wait"));
    assert!(!journey.triggers.contains("colors2"));
}

#[test]
#[ignore = "requires the compiled cryotechnology commission"]
fn cryo_commission_counts_outcomes_only_after_acceptance_and_keeps_spent_items() {
    let (mut world, player) = merchant_world();
    let mut schedule = Schedule::default();
    schedule.add_systems((transact, super::super::resolve).chain());
    world
        .resource_mut::<Journey>()
        .triggers
        .insert("openland_random_stable".into());
    world
        .get_mut::<Vitals>(player)
        .unwrap()
        .progress
        .skills
        .insert("explosives".into(), 9);
    let catalog = world.resource::<Catalog>();
    let item = |key| catalog.find(GoodKind::Item, key, 0).unwrap();
    let gear = |key| catalog.find(GoodKind::Weapon, key, 0).unwrap();
    let targets = [
        (gear("cryogr"), item("cryogr")),
        (gear("cryomine"), item("cryomine")),
    ];
    let plans = [item("s_cryogr"), item("s_cryomine")];
    let money = item("money");
    let submit = |w: &mut World, s: &mut Schedule| visit(w, s, "vendor_expl", "testCryo");
    world.write_message(Change::Defeat(targets[0].0));
    schedule.run(&mut world);
    submit(&mut world, &mut schedule);
    for plan in plans {
        assert_eq!(world.get::<Inventory>(player).unwrap().quantity(plan), 1);
    }
    for (tool, id) in targets {
        world.get_mut::<Inventory>(player).unwrap().add_stack(id, 1);
        world.write_message(ItemTaken {
            id,
            count: 1,
            feet: None,
        });
        schedule.run(&mut world);
        assert!(world.get_mut::<Inventory>(player).unwrap().consume_one(id));
        for _ in 0..4 {
            world.write_message(Change::Defeat(tool));
        }
    }
    world.write_message(Change::Defeat(targets[1].0));
    schedule.run(&mut world);
    submit(&mut world, &mut schedule);
    assert!(
        !world
            .resource::<Journey>()
            .triggers
            .contains("quest/testCryo/done")
    );
    world.write_message(Change::Defeat(targets[0].0));
    schedule.run(&mut world);
    submit(&mut world, &mut schedule);
    submit(&mut world, &mut schedule);
    let journey = world.resource::<Journey>();
    assert!(journey.triggers.contains("quest/testCryo/done"));
    assert!(!journey.triggers.contains("quest/testCryo/1"));
    assert_eq!(
        world.get::<Inventory>(player).unwrap().quantity(money),
        2000
    );
}

#[test]
#[ignore = "requires compiled vendor tasks"]
fn vendor_reports_distinguish_proof_from_delivery_and_manual_acceptance() {
    let (mut world, player) = merchant_world();
    let mut menu = Schedule::default();
    menu.add_systems((super::super::resolve, transact).chain());
    world
        .resource_mut::<Journey>()
        .triggers
        .insert("openland_random_mane".into());
    world.write_message(AcceptAllQuests);
    menu.run(&mut world);
    let accepted = &world.resource::<Journey>().triggers;
    assert!(accepted.contains("retPistol") && accepted.contains("collectBlaster"));
    assert!(!accepted.contains("hydroPon") && !accepted.contains("collectCanter"));
    let pistol = world.resource::<Catalog>().grant_id("psc^1").unwrap();
    // One job requires handing over the actual item. The other only checks
    // that the player owns it, and a second report cannot pay again.
    for (quest, key, delivered, reward, count) in [
        ("retPistol", "wquest1", true, "p50mg", 50),
        ("collectBlaster", "blaster", false, "bcell", 70),
    ] {
        let mut bag = world.entity_mut(player).take::<Inventory>().unwrap();
        let catalog = world.resource::<Catalog>();
        let gear = catalog.find(GoodKind::Weapon, key, 0).unwrap();
        let prize = catalog.find(GoodKind::Item, reward, 0).unwrap();
        bag.take(catalog, gear, SelectionRules::default()).unwrap();
        let before = bag.quantity(prize);
        world.entity_mut(player).insert(bag);
        for _ in 0..2 {
            visit(&mut world, &mut menu, "vendor_weapon", quest);
        }
        let bag = world.get::<Inventory>(player).unwrap();
        assert_eq!(bag.owned_variant(gear).is_none(), delivered);
        assert_eq!(bag.quantity(prize), before + count);
        assert_eq!(bag.durability(pistol), Some(1.));
        assert!(
            world
                .resource::<Journey>()
                .triggers
                .contains(&format!("quest/{quest}/done"))
        );
    }
    // The office may be found first, but the scribe cannot issue the job.
    world.write_message(Change::Stage("hydroPon".into(), 1));
    visit(&mut world, &mut menu, "vendor_sr", "hydroPon");
    assert!(!world.resource::<Journey>().triggers.contains("hydroPon"));
    world
        .resource_mut::<Journey>()
        .set_trigger("dial_dialCanter6", "1");
    world.write_message(Change::Start("hydroPon".into()));
    let caps = world
        .resource::<Catalog>()
        .find(GoodKind::Item, "money", 0)
        .unwrap();
    let balance = |w: &World| w.get::<Inventory>(player).unwrap().quantity(caps);
    let before = balance(&world);
    visit(&mut world, &mut menu, "vendor_sr", "hydroPon");
    assert_eq!(balance(&world), before);
    world.write_message(Change::Stage("hydroPon".into(), 2));
    visit(&mut world, &mut menu, "vendor_sr", "hydroPon");
    assert_eq!(balance(&world), before + 1000);
}

#[test]
#[ignore = "requires compiled vendor tasks"]
fn paused_report_rechecks_proof_after_the_last_copy_leaves_the_bag() {
    let (mut world, player) = merchant_world();
    let mut menu = Schedule::default();
    menu.add_systems(transact);
    world
        .resource_mut::<Journey>()
        .triggers
        .insert("openland_random_stable".into());
    let crystal = world.resource::<Catalog>().grant_id("fcrystal").unwrap();
    world
        .get_mut::<Inventory>(player)
        .unwrap()
        .add_stack(crystal, 1);
    let submit = |w: &mut World, s: &mut Schedule| visit(w, s, "vendor_weapon", "collectFcrystal");
    submit(&mut world, &mut menu);
    assert!(
        world
            .resource::<Journey>()
            .triggers
            .contains("quest/collectFcrystal/1")
    );
    assert!(
        world
            .get_mut::<Inventory>(player)
            .unwrap()
            .consume_one(crystal)
    );
    submit(&mut world, &mut menu);
    let flags = &world.resource::<Journey>().triggers;
    assert!(
        !flags.contains("quest/collectFcrystal/1") && !flags.contains("quest/collectFcrystal/done")
    );
    world
        .get_mut::<Inventory>(player)
        .unwrap()
        .add_stack(crystal, 1);
    submit(&mut world, &mut menu);
    assert!(
        world
            .resource::<Journey>()
            .triggers
            .contains("quest/collectFcrystal/done")
    );
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(crystal), 0);
}

#[test]
#[ignore = "requires compiled workshop and headquarters quests"]
fn headquarters_needs_the_document_and_the_leader_before_reporting() {
    let (mut world, player) = merchant_world();
    let mut checks = Schedule::default();
    checks.add_systems(super::super::resolve);
    let [document, caps, health, magic] = ["secret_doc", "money", "potHP", "potMP"]
        .map(|key| world.resource::<Catalog>().grant_id(key).unwrap());
    let quantity = |w: &World, id| w.get::<Inventory>(player).unwrap().quantity(id);
    let camp = "storyHelpCamp";
    let covert = "storyHelpCovert";
    for quest in [camp, covert] {
        world.write_message(Change::Start(quest.into()));
    }
    for n in 1..=3 {
        world.write_message(Change::Stage(camp.into(), n));
    }
    for n in 1..=4 {
        world.write_message(Change::Stage(covert.into(), n));
    }
    // A successful lockpick can put the plans in the bag before the key
    // holder is defeated. This must not allow an early hand-in.
    world
        .get_mut::<Inventory>(player)
        .unwrap()
        .add_stack(document, 1);
    checks.run(&mut world);
    assert_eq!(quantity(&world, caps), 10_000);
    let can_report = |w: &World| {
        w.resource::<Journey>()
            .triggers
            .contains("quest/storyHelpCovert/7/visible")
    };
    assert!(!can_report(&world));
    world.write_message(Change::Stage(covert.into(), 5));
    checks.run(&mut world);
    assert!(can_report(&world));
    world.write_message(Change::Stage(covert.into(), 7));
    checks.run(&mut world);
    assert_eq!(quantity(&world, document), 1);
    assert_eq!(quantity(&world, health), 0);
    world.write_message(Change::Stage(covert.into(), 8));
    world.write_message(Change::Stage(covert.into(), 0));
    checks.run(&mut world);
    assert_eq!(quantity(&world, document), 0);
    assert_eq!(quantity(&world, health), 1);
    assert_eq!(quantity(&world, magic), 1);
    let xp = world
        .resource_mut::<Messages<Experience>>()
        .drain()
        .map(|msg| msg.amount)
        .collect::<Vec<_>>();
    assert_eq!(xp, [50_000, 50_000]);
}

#[test]
#[ignore = "requires compiled vendor tasks"]
fn ranger_shipments_pay_for_delivered_items_and_finish_once() {
    let (mut world, player) = merchant_world();
    let mut menu = Schedule::default();
    menu.add_systems(transact);
    world.write_message(AcceptAllQuests);
    menu.run(&mut world);
    let quantity = |world: &World, id| {
        let bag = world.get::<Inventory>(player).unwrap();
        bag.quantity(id) + u32::from(bag.gear().any(|(owned, _)| owned == id))
    };
    for (job, key, required, price, extra, prize, kind, count) in [
        (
            "collectDatast",
            "datast",
            8,
            500,
            0,
            "amul_energ",
            GoodKind::Armor,
            1,
        ),
        (
            "collectMotiv",
            "motiv",
            10,
            300,
            1000,
            "impgr",
            GoodKind::Item,
            10,
        ),
    ] {
        let catalog = world.resource::<Catalog>();
        let item = catalog.find(GoodKind::Item, key, 0).unwrap();
        let award = catalog.find(kind, prize, 0).unwrap();
        let caps = catalog.find(GoodKind::Item, "money", 0).unwrap();
        let before = (quantity(&world, caps), quantity(&world, award));
        let journey = world.resource::<Journey>();
        let reputation = journey.objectives.reputation;
        assert!(!journey.triggers.contains(job));
        visit(&mut world, &mut menu, "vendor_sr", job);
        world
            .get_mut::<Inventory>(player)
            .unwrap()
            .add_stack(item, 2);
        visit(&mut world, &mut menu, "vendor_sr", job);
        assert_eq!(quantity(&world, caps), before.0 + price * 2);
        assert_eq!(quantity(&world, award), before.1);
        world
            .get_mut::<Inventory>(player)
            .unwrap()
            .add_stack(item, required - 1);
        for _ in 0..2 {
            visit(&mut world, &mut menu, "vendor_sr", job);
        }
        assert_eq!(quantity(&world, item), 1);
        assert_eq!(quantity(&world, caps), before.0 + price * required + extra);
        assert_eq!(quantity(&world, award), before.1 + count);
        assert_eq!(
            world.resource::<Journey>().objectives.reputation,
            reputation + 1
        );
    }
}

#[test]
#[ignore = "requires the compiled research department and vendor tasks"]
fn nio_magazines_survive_reload_and_complete_the_mechanics_order() {
    use bevy::ecs::system::RunSystemOnce;

    let (mut world, player) = merchant_world();
    let lands: BTreeMap<String, Vec<u8>> = crate::content::test_game().decode("lands").unwrap();
    let base = || postcard::from_bytes::<crate::room::Region>(&lands["nio"]).unwrap();
    let catalog = world.resource::<Catalog>();
    let data = world.resource::<PipData>();
    let item = |id| catalog.find(GoodKind::Item, id, 0).unwrap();
    let (magazine, caps, prize) = (item("col2"), item("money"), item("repair"));
    let (journey, home) = Journey::enter(base(), None).unwrap();
    let save = JourneySave::snapshot_on_entry(&base(), &journey, &home, &default()).unwrap();
    let (mut nio, ..) = save.restore(base(), catalog, data).unwrap();
    let opener = loot::Opener {
        stats: world.get::<Vitals>(player).unwrap(),
        bag: world.get::<Inventory>(player).unwrap(),
        catalog,
    };
    let mut rolls = LootRolls(fastrand::Rng::with_seed(12));
    let mut issues = Vec::new();
    for (at, mut room) in std::mem::take(&mut nio.region.rooms) {
        let scale = (nio.difficulty_at(&room, at, data), nio.loot_limit());
        for index in 0..room.objects.len() {
            let obj = &room.objects[index];
            if !obj.contents.iter().any(|s| s.id == "col2") {
                continue;
            }
            assert_eq!(obj.kind, Kind::Container);
            assert!(
                obj.offers_action(&nio) && obj.target_size(None, None).is_some(),
                "{at:?}"
            );
            let center = obj.center.into();
            let mut floor = Vec::new();
            loot::offscreen_loot(
                &mut room,
                index,
                center,
                scale,
                &mut nio.book_drops,
                &mut rolls,
                data,
                opener,
                &mut floor,
            );
            assert!(!room.objects[index].has_loot());
            let mut copies = floor.into_iter().filter(|drop| drop.id == "col2");
            let copy = copies.next().unwrap();
            assert!(
                copy.selectable() && copy.count == 1 && copies.next().is_none(),
                "{at:?}"
            );
            issues.push(copy);
        }
    }
    assert_eq!(issues.len(), 12);

    world.insert_resource(rolls);
    world.init_resource::<Time<Fixed>>();
    world.init_resource::<Messages<Trigger>>();
    world.resource_mut::<Focus>().pickup_time = 1.;
    let mut menu = Schedule::default();
    menu.add_systems(transact);
    let submit = |w: &mut World, s: &mut Schedule| visit(w, s, "vendor_mech", "collectCol2");
    submit(&mut world, &mut menu);
    let height = world
        .get::<Player>(player)
        .unwrap()
        .height(world.resource::<Room>());
    for (i, copy) in issues.into_iter().enumerate() {
        world.get_mut::<Player>(player).unwrap().feet = copy.center() - Vec2::Y * height * 0.5;
        world.spawn(copy);
        world.run_system_once(loot::collect).unwrap();
        assert_eq!(
            world.get::<Inventory>(player).unwrap().quantity(magazine),
            i as u32 % 6 + 1
        );
        if i == 5 {
            submit(&mut world, &mut menu);
            assert_eq!(world.get::<Inventory>(player).unwrap().quantity(caps), 1200);
            let saved = postcard::to_allocvec(&world.resource::<Journey>().objectives).unwrap();
            world.resource_mut::<Journey>().objectives = postcard::from_bytes(&saved).unwrap();
        }
    }
    submit(&mut world, &mut menu);
    submit(&mut world, &mut menu);
    let bag = world.get::<Inventory>(player).unwrap();
    assert_eq!(bag.quantity(magazine), 0);
    assert_eq!(bag.quantity(caps), 3400);
    assert_eq!(bag.quantity(prize), 1);
    assert!(
        world
            .resource::<Journey>()
            .triggers
            .contains("quest/collectCol2/done")
    );
}

#[test]
#[ignore = "requires compiled vendor tasks"]
fn vendor_quest_partial_payment_survives_a_save_and_never_pays_twice() {
    let (mut world, player) = merchant_world();
    let catalog = world.resource::<Catalog>();
    let item = |id| catalog.find(GoodKind::Item, id, 0).unwrap();
    let (book, volume, prize, caps, paint) = (
        item("lbook"),
        item("book_cm"),
        item("book_alicorn"),
        item("money"),
        item("p_black"),
    );
    let mut menu = Schedule::default();
    menu.add_systems(transact);
    for _ in 0..2 {
        world.write_message(AcceptAllQuests);
        menu.run(&mut world);
    }
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(paint), 1);
    assert!(world.resource::<Messages<StoryRequest>>().is_empty());
    assert!(world.resource::<Messages<Cue>>().is_empty());
    let submit = |vendor: &str| VendorQuest {
        vendor: vendor.into(),
        quest: "collectBooks".into(),
    };
    world
        .get_mut::<Inventory>(player)
        .unwrap()
        .add_stack(book, 12);
    world.write_message(submit("vendor_mech"));
    menu.run(&mut world);
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(book), 12);
    world.write_message(submit("vendor_mage"));
    menu.run(&mut world);
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(caps), 1800);
    assert!(
        !world
            .resource::<Journey>()
            .triggers
            .contains("quest/collectBooks/done")
    );
    let bytes = postcard::to_allocvec(&world.resource::<Journey>().objectives).unwrap();
    let saved: QuestProgress = postcard::from_bytes(&bytes).unwrap();
    saved.validate(world.resource::<PipData>()).unwrap();
    world.resource_mut::<Journey>().objectives = saved;
    {
        let mut bag = world.get_mut::<Inventory>(player).unwrap();
        bag.add_stack(book, 40);
        bag.add_stack(volume, 5);
    }
    // The journal shows all 40 copies, though only 38 can still be paid for.
    let quest = world
        .resource::<PipData>()
        .quests
        .iter()
        .find(|q| q.id == "collectBooks")
        .unwrap();
    let stage = quest.stages[0].status(
        world.resource::<Journey>(),
        world.resource::<Catalog>(),
        world.get::<Inventory>(player).unwrap(),
    );
    assert_eq!((stage.progress, stage.pending), (Some((12, 50)), 40));
    for _ in 0..2 {
        world.write_message(submit("vendor_mage"));
        menu.run(&mut world);
    }
    let bag = world.get::<Inventory>(player).unwrap();
    assert_eq!(bag.quantity(book), 2);
    assert_eq!(bag.quantity(volume), 0);
    assert_eq!(bag.quantity(caps), 50 * 150 + 5 * 500);
    assert_eq!(bag.quantity(prize), 1);
    assert_eq!(world.resource::<Journey>().objectives.reputation, 2);
    assert_eq!(world.resource::<Messages<StoryRequest>>().len(), 1);
}

/// Resolve the authored area and death scripts with just the local room
/// systems. A test should see a missing stage or a misdirected quest start.
fn trial_contract(region: &str, name: &str) -> (World, Entity, Schedule, Schedule) {
    let (mut world, player) = merchant_world();
    let mut room = crate::content::LIBRARIES[region]
        .templates
        .iter()
        .find(|t| t.name == name)
        .unwrap()
        .room
        .clone();
    trials::prepare(&mut room, &default());
    let feet = room
        .objects
        .iter()
        .find(|o| {
            o.kind == Kind::Area
                && o.actions
                    .iter()
                    .any(|a| matches!(a, Effect::Quest(_) | Effect::Stage(..)))
        })
        .map(|o| Vec2::from(o.center) - Vec2::Y * o.size[1] * 0.5)
        .unwrap_or_else(|| room.spawn_point().unwrap());
    world
        .entity_mut(player)
        .insert((Player::new(feet), Position(feet)));
    spawn_environment(&mut world.commands(), &room, &Default::default(), default());
    world.flush();
    world.insert_resource(room);
    world.init_resource::<Time<Fixed>>();
    world.init_resource::<LootRolls>();
    world.init_resource::<StoryState>();
    world.init_resource::<Messages<StoryCommand>>();
    world.init_resource::<Messages<events::AreaContact>>();
    world.init_resource::<Pointer>();
    world.init_resource::<ranged::Aim>();
    world.init_resource::<swing::Swing>();
    world.init_resource::<Messages<Trigger>>();
    world.init_resource::<Messages<SpatialCue>>();
    world.init_resource::<Messages<CombatNumber>>();
    world.init_resource::<Messages<RemoteUnlock>>();
    world.init_resource::<Messages<crate::creature::Alarm>>();
    world.init_resource::<Messages<crate::breakable::WallHit>>();
    let mut scripts = Schedule::default();
    scripts.add_systems((events::scan_areas, events::areas, events::resolve, resolve).chain());
    let mut merchant = Schedule::default();
    merchant.add_systems(transact);
    (world, player, scripts, merchant)
}

fn defeat(world: &mut World, scripts: &mut Schedule, index: usize) {
    let (_, mut hp) = world
        .query::<(&Prop, &mut Health)>()
        .iter_mut(world)
        .find(|(prop, _)| prop.0 == index)
        .unwrap();
    hp.0 = 0.;
    world.write_message(Trigger::Destroy(index));
    scripts.run(world);
}

fn visit(world: &mut World, menu: &mut Schedule, vendor: &str, quest: &str) {
    world.write_message(VendorQuest {
        vendor: vendor.into(),
        quest: quest.into(),
    });
    menu.run(world);
}

#[test]
#[ignore = "requires compiled trial and vendor tasks"]
fn vendor_quest_counts_the_nests_and_waits_for_a_report() {
    for (name, id, vendor, group, advance, payment) in [
        (
            "ant_breeding",
            "killAnthills",
            "vendor_expl",
            "antF1",
            10,
            1500,
        ),
        (
            "bloat_breeding",
            "killBloats",
            "vendor_weapon",
            "bloatF1",
            0,
            1000,
        ),
    ] {
        let (mut world, player, mut scripts, mut merchant) = trial_contract("random_plant", name);
        let goals = world
            .resource::<Room>()
            .trial
            .as_ref()
            .unwrap()
            .goals
            .clone();
        let catalog = world.resource::<Catalog>();
        let deposit = catalog.find(GoodKind::Item, "dinamit", 0).unwrap();
        let caps = catalog.find(GoodKind::Item, "money", 0).unwrap();
        scripts.run(&mut world);
        scripts.run(&mut world);
        let triggers = &world.resource::<Journey>().triggers;
        assert_eq!(triggers.contains("killAnthills"), id == "killAnthills");
        assert_eq!(triggers.contains("killBloats"), id == "killBloats");
        assert!(world.resource::<Messages<StoryRequest>>().is_empty());
        assert_eq!(
            world.get::<Inventory>(player).unwrap().quantity(deposit),
            advance
        );
        assert_eq!(goals.len(), 5);
        for (i, &goal) in goals.iter().enumerate() {
            if i + 1 == goals.len() {
                visit(&mut world, &mut merchant, vendor, id);
                assert_eq!(world.get::<Inventory>(player).unwrap().quantity(caps), 0);
            }
            assert!(
                world.resource::<Room>().objects[goal]
                    .on_die
                    .iter()
                    .any(|a| matches!(a, Effect::Count(event) if event == group))
            );
            defeat(&mut world, &mut scripts, goal);
        }
        assert_eq!(world.get::<Inventory>(player).unwrap().quantity(caps), 0);
        visit(&mut world, &mut merchant, vendor, id);
        assert_eq!(
            world.get::<Inventory>(player).unwrap().quantity(caps),
            payment
        );
    }
}

#[test]
#[ignore = "requires compiled trial and vendor tasks"]
fn vendor_data_discovery_precedes_acceptance_and_a_used_pass_stays_recorded() {
    let (mut world, player, mut scripts, mut merchant) = trial_contract("random_stable", "data");
    // Use the group-only terminals. A server being the trial goal must
    // not make the two prerequisite doors impossible to open.
    let terminals: Vec<_> = world
        .resource::<Room>()
        .objects
        .iter()
        .enumerate()
        .filter(|(_, o)| o.kind == Kind::Terminal && o.all_action == "open")
        .map(|(i, o)| (i, o.group.clone()))
        .collect();
    assert_eq!(terminals.len(), 4);
    for (index, group) in terminals {
        let doors: Vec<_> = world
            .resource::<Room>()
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind == Kind::Door && o.group == group)
            .map(|(i, _)| i)
            .collect();
        assert!(!doors.is_empty());
        world.write_message(Trigger::Use(index));
        scripts.run(&mut world);
        assert!(
            doors
                .iter()
                .all(|&i| world.resource::<Room>().objects[i].opened)
        );
    }
    assert!(!world.resource::<Journey>().triggers.contains("prob_data"));
    let catalog = world.resource::<Catalog>();
    let item = |id| catalog.find(GoodKind::Item, id, 0).unwrap();
    let (scheme, pass, module, data, caps) = (
        item("s_mod_hacker"),
        item("bdpass"),
        item("mod_hacker"),
        item("data_eqd"),
        item("money"),
    );
    let amulet = catalog.find(GoodKind::Armor, "amul_phis", 0).unwrap();
    let submit =
        |world: &mut World, menu: &mut Schedule| visit(world, menu, "vendor_mech", "collectData");
    world
        .resource_mut::<Journey>()
        .triggers
        .insert("openland_random_stable".into());
    scripts.run(&mut world);
    assert!(
        world
            .resource::<Journey>()
            .triggers
            .contains("quest/collectData/1")
    );
    assert!(!world.resource::<Journey>().triggers.contains("collectData"));
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(scheme), 0);

    world
        .get_mut::<Vitals>(player)
        .unwrap()
        .progress
        .skills
        .insert("science".into(), 8);
    submit(&mut world, &mut merchant);
    assert!(!world.resource::<Journey>().triggers.contains("collectData"));
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(scheme), 0);
    world
        .get_mut::<Vitals>(player)
        .unwrap()
        .progress
        .skills
        .insert("science".into(), 9);
    submit(&mut world, &mut merchant);
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(scheme), 1);
    world
        .get_mut::<Inventory>(player)
        .unwrap()
        .add_stack(pass, 1);
    world.write_message(ItemTaken {
        id: pass,
        count: 1,
        feet: None,
    });
    scripts.run(&mut world);
    assert!(
        world
            .get_mut::<Inventory>(player)
            .unwrap()
            .consume_one(pass)
    );
    submit(&mut world, &mut merchant);
    assert!(
        world
            .resource::<Journey>()
            .triggers
            .contains("quest/collectData/2")
    );
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(caps), 0);
    let server = world.resource::<Room>().trial.as_ref().unwrap().goals[0];
    interaction::activate_trial_object(&mut world, server);
    scripts.run(&mut world);
    assert!(world.resource::<Journey>().triggers.contains("prob_data"));
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(data), 0);
    assert!(!world.resource::<Room>().objects[server].has_loot());
    interaction::take_trial_drop(&mut world, "data_eqd");
    scripts.run(&mut world);
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(data), 1);
    submit(&mut world, &mut merchant);
    let bag = world.get::<Inventory>(player).unwrap();
    assert_eq!(
        (bag.quantity(pass), bag.quantity(data), bag.quantity(module)),
        (0, 0, 0)
    );
    assert_eq!(bag.quantity(caps), 2000);
    assert_eq!(bag.owned_variant(amulet), Some(amulet));
    let triggers = &world.resource::<Journey>().triggers;
    assert!(triggers.contains("quest/collectData/done"));
    assert!(triggers.contains("quest/collectData/2"));
    assert!(!triggers.contains("quest/collectData/3"));
}

#[test]
#[ignore = "requires compiled trial and vendor tasks"]
fn vendor_lucerne_death_grants_the_named_variant_once_on_report() {
    let (mut world, player, mut scripts, mut merchant) = trial_contract("random_sewer", "pit");
    let lucerne = world
        .resource::<Room>()
        .objects
        .iter()
        .position(|o| o.kind == Kind::Creature && o.label == "lucerne")
        .unwrap();
    let catalog = world.resource::<Catalog>();
    let base = catalog.find(GoodKind::Weapon, "pp127mm", 0).unwrap();
    let prize = catalog.find(GoodKind::Weapon, "pp127mm", 1).unwrap();
    let caps = catalog.find(GoodKind::Item, "money", 0).unwrap();
    // A damaged copy of the same named variant can come from a field trader.
    // Invent.take repairs it even when the incoming copy is a quest reward.
    let mut bag = Inventory::default();
    bag.take_drop(catalog, prize, 1, 0.2, default(), default())
        .unwrap();
    world.entity_mut(player).insert(bag);
    world
        .resource_mut::<Journey>()
        .triggers
        .insert("openland_raiders".into());
    visit(&mut world, &mut merchant, "vendor_weapon", "killLucerne");
    defeat(&mut world, &mut scripts, lucerne);
    #[cfg(feature = "client")]
    {
        let notices = &world.resource::<Focus>().notices;
        assert!(
            notices
                .iter()
                .any(|n| n.key == "info/killHero" && n.name.as_deref() == Some("unit/lucerne"))
        );
    }
    assert!(
        world
            .resource::<Journey>()
            .triggers
            .contains("quest/killLucerne/1")
    );
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(caps), 0);
    for _ in 0..2 {
        visit(&mut world, &mut merchant, "vendor_weapon", "killLucerne");
    }
    let bag = world.get::<Inventory>(player).unwrap();
    assert_eq!(bag.owned_variant(base), Some(prize));
    assert_eq!(bag.quantity(caps), 2500);
    assert_eq!(bag.durability(prize), Some(1.));
    assert_eq!(world.resource::<Journey>().objectives.reputation, 3);
    #[cfg(feature = "client")]
    for (item, message) in [(caps, "info/reward"), (prize, "info/reward2")] {
        let notices = &world.resource::<Focus>().notices;
        assert!(
            notices
                .iter()
                .any(|n| n.item == Some(item) && n.key == message)
        );
    }
    let awards = world
        .resource_mut::<Messages<ItemTaken>>()
        .drain()
        .filter(|pickup| pickup.id == prize && pickup.feet.is_some())
        .count();
    assert_eq!(awards, 1);
}

#[test]
#[ignore = "requires compiled director and merchant data"]
fn vendor_armor_release_waits_for_the_next_stock_cycle() {
    let (mut world, player, _, mut menu) = trial_contract("random_plant", "director");
    let goal = world.resource::<Room>().trial.as_ref().unwrap().goals[0];
    let (loot, _) = world.resource_mut::<Room>().objects[goal].take_loot();
    let plans = loot.iter().find(|item| item.id == "pro_armor").unwrap();
    let id = world
        .resource::<Catalog>()
        .find(GoodKind::Item, &plans.id, 0)
        .unwrap();
    let key = world
        .resource::<PipData>()
        .vendors
        .iter()
        .find(|offer| offer.vendor == "vendor_armor" && offer.id == "sapper")
        .unwrap()
        .trigger
        .clone();
    // Owning the plans before meeting the merchant is enough to report.
    world.get_mut::<Inventory>(player).unwrap().add_stack(id, 1);
    for _ in 0..2 {
        visit(&mut world, &mut menu, "vendor_armor", "findProArmor");
    }
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(id), 0);
    let room = world.remove_resource::<Room>().unwrap();
    let catalog = world.remove_resource::<Catalog>().unwrap();
    let data = world.remove_resource::<PipData>().unwrap();
    let stats = world.entity_mut(player).take::<Vitals>().unwrap();
    let mut bag = world.entity_mut(player).take::<Inventory>().unwrap();
    let mut journey = world.resource_mut::<Journey>();
    assert!(journey.triggers.contains("quest/findProArmor/done"));
    assert!(!journey.triggers.contains(&key));
    assert!(journey.restock(&room, &catalog, &data, &mut bag, &stats));
    assert!(journey.triggers.contains(&key));
}
