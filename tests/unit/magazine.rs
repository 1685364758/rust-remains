use super::*;

#[test]
fn cover_turn_defers_reload_input_without_restarting_a_hold() {
    let mut key = ReloadKey::default();
    let held = Controls::holding(&[Action::Reload]);
    let mut turn = Controls::holding(&[Action::Reload, Action::Left]);
    turn.suppress_step();
    let idle = Controls::default();

    assert_eq!(key.step(&held, 24.), None);
    assert_eq!(key.step(&turn, 12.), None);
    assert_eq!(key.step(&held, 6.), Some(ReloadAction::Unload));
    assert_eq!(key.step(&held, 12.), None);
    assert_eq!(key.step(&idle, 1.), None);

    assert_eq!(key.step(&held, 5.), None);
    key.released = true;
    assert_eq!(key.step(&turn, 12.), None);
    assert_eq!(key.step(&idle, 1.), Some(ReloadAction::Load));
    assert_eq!(key.step(&held, 5.), None);
    assert_eq!(key.step(&idle, 1.), None);

    let mut forced = Controls::holding(&[Action::Reload]);
    forced.compel(
        crate::input::Compulsion {
            aim: Vec2::ZERO,
            active: true,
        },
        false,
    );
    assert_eq!(key.step(&held, 5.), None);
    assert_eq!(key.step(&forced, 1.), Some(ReloadAction::Load));
    assert_eq!(key.step(&forced, 30.), None);
}

#[test]
fn sustained_actions_carry_fractional_source_frames_but_idle_time_does_not_bank() {
    use crate::catalog::Role;
    let catalog = Catalog::fixture(&[("mbul", Role::Equipment)]);
    let cast = catalog.find(Kind::Weapon, "mbul", 0).unwrap();
    let ticks = REFERENCE_HZ / crate::SIMULATION_HZ as f32;
    let mut bag = Inventory::default();
    let mut count = 0;
    for _ in 0..crate::SIMULATION_HZ {
        if bag.reserve_cast(cast, 1.).is_ok() {
            count += 1;
        }
        bag.magazines.advance_recovery(ticks);
    }
    assert_eq!(count, REFERENCE_HZ as u32);
    for _ in 0..crate::SIMULATION_HZ {
        bag.magazines.advance_recovery(ticks);
    }
    bag.reserve_cast(cast, 1.).unwrap();
    assert_eq!(bag.attack_cooldown(), 1.);
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires the compiled 1.04 inventory and Pip-Buck metadata"]
fn checkpoint_keeps_loadout_and_spent_stacks_without_resuming_actions() {
    use crate::inventory::{InventorySave, SelectionRules};
    let (catalog, data) = crate::content::inventory_tables();
    let roundtrip = |bag: &Inventory| {
        let bytes = postcard::to_allocvec(&bag.snapshot(catalog)).unwrap();
        let save: InventorySave = postcard::from_bytes(&bytes).unwrap();
        save.restore(catalog, data).unwrap()
    };
    let mut bag = Inventory::default();
    let cast = catalog.find(Kind::Weapon, "mbul", 0).unwrap();
    let item = catalog.find(Kind::Item, "hgren", 0).unwrap();
    let gear = catalog.find(Kind::Weapon, "hgren", 0).unwrap();
    let shield = catalog.find(Kind::Item, "sp_cryst", 0).unwrap();
    let direct = catalog.find(Kind::Weapon, "sp_cryst", 0).unwrap();
    let rules = SelectionRules {
        action_blocked: true,
    };
    bag.take(catalog, cast, rules).unwrap();
    bag.take(catalog, item, rules).unwrap();
    bag.take(catalog, shield, rules).unwrap();
    bag.initialize_counters(catalog, data);
    assert!(bag.bind_shortcut(shield, 25));
    assert!(bag.bind_shortcut(cast, 30));
    assert!(bag.bind_shortcut(gear, 29));
    let rapid = data.ranged["mbul"][0].rapid;
    bag.reserve_cast(cast, rapid).unwrap();
    assert!(bag.attack_cooldown() > 0.);
    bag = roundtrip(&bag);
    assert_eq!(bag.attack_cooldown(), 0.);
    assert_eq!(bag.firing_weapon(), None);
    assert!(bag.mark(item).is_none());
    assert_eq!(bag.slot(25), Some(direct));
    assert_eq!(bag.slot(30), Some(cast));
    let delay = data.toss["hgren"].rapid;
    bag.try_toss(gear, item, delay, false).unwrap();
    bag = roundtrip(&bag);
    assert_eq!(bag.slot(29), Some(gear));
    assert_eq!(bag.quantity(item), 0);

    // G can throw during a weapon change. Neither a blink nor attaching
    // the pistol may erase a quick hand's remaining recovery.
    let gun = catalog.find(Kind::Weapon, "r32", 0).unwrap();
    bag.take(catalog, gun, rules).unwrap();
    bag.take(catalog, item, rules).unwrap();
    bag.select(catalog, gun, default()).unwrap();
    assert!(bag.is_switching());
    let loaded = roundtrip(&bag);
    assert_eq!(loaded.held(), Some(gun));
    assert!(!loaded.is_switching());
}

#[test]
#[ignore = "requires the compiled weapon and inventory tables"]
fn a_worn_ripper_spends_special_cells_once_per_stroke_without_firearm_faults() {
    use std::time::Duration;

    let (catalog, data) = crate::content::test_game().test_inventory();
    let tool = catalog.find(Kind::Weapon, "ripper", 0).unwrap();
    let cell = catalog.find(Kind::Item, "batt_6", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take_drop(&catalog, tool, 1, 0.25, Duration::ZERO, default())
        .unwrap();
    bag.add_stack(cell, 6);
    let mut app = App::new();
    let player = app.world_mut().spawn(bag).id();
    let mut clock = Time::<Fixed>::default();
    clock.advance_by(Duration::from_secs(1));
    app.insert_resource(clock)
        .add_systems(FixedUpdate, advance_switches);
    app.world_mut().run_schedule(FixedUpdate);
    let mut bag = app.world_mut().get_mut::<Inventory>(player).unwrap();
    assert!(bag.reload(&catalog, &data, Some(cell)));
    bag.advance_magazine(&catalog, &data, tool, 60., 1.);
    let stroke = |bag: &mut Inventory| {
        bag.spend_charge(&catalog, &data, tool, 3., false)
            .map(|ammo| (ammo.ammo_damage, ammo.ammo_armor))
    };
    assert_eq!(stroke(&mut bag), Ok((1.5, 0.5)));
    assert_eq!(stroke(&mut bag), Err(AttackError::Busy));
    assert_eq!(bag.loaded(tool), 4);
    assert!(!bag.jammed(tool) && !bag.magazines.cues.contains(&WeaponCue::Failure(tool)));
    assert_eq!(bag.durability(tool), Some(0.25));
    bag.advance_magazine(&catalog, &data, tool, 3., 1.);
    assert_eq!(stroke(&mut bag), Ok((1.5, 0.5)));
    assert_eq!(bag.loaded(tool), 2);
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires compiled weapon and ammunition tables"]
fn pip_ammo_choice_follows_the_pending_weapon_and_commits_once() {
    let (catalog, data) = crate::content::inventory_tables();
    let rifle = catalog.find(Kind::Weapon, "zebr", 0).unwrap();
    let launcher = catalog.find(Kind::Weapon, "glau1", 0).unwrap();
    let grenade = catalog.find(Kind::Item, "gren40", 0).unwrap();
    let emp = catalog.find(Kind::Item, "gren40_9", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(catalog, rifle, default()).unwrap();
    bag.finish_switch();
    bag.take(catalog, launcher, default()).unwrap();
    bag.add_stack(grenade, 2);
    bag.add_stack(emp, 2);
    bag.select(catalog, launcher, default()).unwrap();
    bag.choose_ammo(catalog, data, emp);
    assert_eq!(bag.selected_ammo(), Some(emp));
    bag.select(catalog, rifle, default()).unwrap();
    assert_eq!(bag.selected(), Some(rifle));
    assert!(bag.magazines.choice.is_none());

    bag.select(catalog, launcher, default()).unwrap();
    for id in [grenade, emp, emp] {
        bag.choose_ammo(catalog, data, id);
    }
    bag.commit_ammo(catalog, data);
    assert_eq!((bag.held(), bag.selected_ammo()), (Some(rifle), Some(emp)));
    assert!(bag.magazines.change.is_none() && bag.magazines.cues.is_empty());
    bag.finish_switch();
    for _ in 0..2 {
        bag.commit_ammo(catalog, data);
    }
    assert_eq!(bag.magazines.cues, [WeaponCue::Reload(launcher)]);
    bag.advance_magazine(catalog, data, launcher, 60., 1.);
    assert_eq!(
        (
            bag.ammo_id(launcher),
            bag.loaded(launcher),
            bag.quantity(emp)
        ),
        (Some(emp), 1, 1)
    );
    bag.magazines.cues.clear();
    for id in [emp, grenade, emp] {
        bag.choose_ammo(catalog, data, id);
    }
    bag.commit_ammo(catalog, data);
    assert!(bag.magazines.cues.is_empty() && bag.magazines.change.is_none());
    assert_eq!(bag.selected_ammo(), Some(emp));
    bag.unload(catalog, data, launcher);
    bag.magazines.cues.clear();
    let ammo = bag.ammo_id(launcher).unwrap();
    for _ in 0..2 {
        bag.choose_ammo(catalog, data, ammo);
    }
    assert!(bag.magazines.cues.is_empty());
    bag.commit_ammo(catalog, data);
    assert_eq!(bag.magazines.cues, [WeaponCue::Reload(launcher)]);
}

#[test]
#[ignore = "requires the compiled launcher and ammunition tables"]
fn a_fired_single_shot_stays_empty_until_the_next_reload_request() {
    let (catalog, data) = crate::content::inventory_tables();
    let launcher = catalog.find(Kind::Weapon, "glau1", 0).unwrap();
    let grenade = catalog.find(Kind::Item, "gren40", 0).unwrap();
    let emp = catalog.find(Kind::Item, "gren40_9", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(catalog, launcher, default()).unwrap();
    bag.finish_switch();
    bag.add_stack(grenade, 2);
    bag.add_stack(emp, 1);
    assert!(bag.reload(catalog, data, None));
    bag.advance_magazine(catalog, data, launcher, 30., 1.);
    bag.magazines.cues.clear();
    bag.try_attack(
        catalog,
        data,
        launcher,
        FirePhase::Pull(20.),
        false,
        &default(),
    )
    .unwrap();
    bag.advance_magazine(catalog, data, launcher, 60., 1.);
    assert_eq!((bag.loaded(launcher), bag.quantity(grenade)), (0, 1));
    assert!(bag.magazines.cues.is_empty());
    assert!(bag.reload(catalog, data, Some(emp)));
    bag.advance_magazine(catalog, data, launcher, 20., 1.);
    assert_eq!(bag.ammo_id(launcher), Some(emp));
    assert_eq!((bag.loaded(launcher), bag.quantity(emp)), (1, 0));
    assert_eq!(bag.magazines.cues, [WeaponCue::Reload(launcher)]);
    // Even after the transfer, redirecting the remaining animation
    // exchanges stock without restarting the clock or replaying the cue.
    let progress = bag.reload_progress();
    for target in [grenade, emp, grenade] {
        assert!(bag.reload(catalog, data, Some(target)));
        assert_eq!(bag.ammo_id(launcher), Some(target));
        assert_eq!(bag.reload_progress(), progress);
        assert_eq!(bag.loaded(launcher), 1);
    }
    assert_eq!(bag.magazines.cues, [WeaponCue::Reload(launcher)]);
    bag.advance_magazine(catalog, data, launcher, 10., 1.);
    assert!(bag.reload_progress().is_none());
    assert_eq!((bag.quantity(grenade), bag.quantity(emp)), (0, 1));
}

#[test]
#[ignore = "requires the compiled weapon and inventory tables"]
fn queued_reload_waits_for_the_remaining_burst_rounds() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let rifle = catalog.find(Kind::Weapon, "zebr", 0).unwrap();
    let ammo = catalog.find(Kind::Item, "p556", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(&catalog, rifle, default()).unwrap();
    bag.add_stack(ammo, 48);
    let mut app = App::new();
    let player = app.world_mut().spawn(bag).id();
    let mut clock = Time::<Fixed>::default();
    clock.advance_by(std::time::Duration::from_secs(1));
    app.insert_resource(clock)
        .add_systems(FixedUpdate, advance_switches);
    app.world_mut().run_schedule(FixedUpdate);
    let mut bag = app.world_mut().get_mut::<Inventory>(player).unwrap();
    assert!(bag.reload(&catalog, &data, None));
    bag.advance_magazine(&catalog, &data, rifle, 40., 1.);
    let fire = |bag: &mut Inventory, phase| {
        bag.try_attack(&catalog, &data, rifle, phase, false, &default())
    };
    fire(&mut bag, FirePhase::Pull(3.)).unwrap();
    assert!(bag.reload(&catalog, &data, None));
    for delay in [3., 6.] {
        bag.advance_magazine(&catalog, &data, rifle, 3., 1.);
        assert_eq!(fire(&mut bag, FirePhase::Pull(3.)), Err(AttackError::Busy));
        fire(&mut bag, FirePhase::FollowUp(delay)).unwrap();
    }
    assert_eq!(bag.loaded(rifle), 21);
    bag.advance_magazine(&catalog, &data, rifle, 6., 1.);
    assert_eq!(bag.reload_progress(), Some(0.));
    bag.advance_magazine(&catalog, &data, rifle, 30., 1.);
    assert_eq!((bag.loaded(rifle), bag.quantity(ammo)), (24, 21));
}

#[test]
#[ignore = "requires the compiled 1.04 inventory and Pip-Buck metadata"]
fn tap_transfers_once_at_the_reference_frame_and_hold_returns_stock() {
    use bevy::{
        input::{
            ButtonState,
            keyboard::{Key, KeyboardInput, NativeKey},
        },
        time::TimeUpdateStrategy,
        window::WindowEvent,
    };
    let (catalog, data) = crate::content::test_game().test_inventory();
    let first = catalog.find(Kind::Weapon, "r32", 0).unwrap();
    let second = catalog.find(Kind::Weapon, "rech", 0).unwrap();
    let reserve = catalog.find(Kind::Item, "p32", 0).unwrap();
    let mut app = App::new();
    let player = app
        .world_mut()
        .spawn((
            crate::motor::Player::new(Vec2::ZERO),
            Inventory::new_game(&catalog, true),
            crate::play::Vitals::new(data.physiology),
        ))
        .id();
    let clock = Time::<Fixed>::from_hz(f64::from(crate::SIMULATION_HZ));
    app.add_plugins((MinimalPlugins, crate::input::ControlsPlugin, MagazinePlugin))
        .add_systems(FixedUpdate, advance_switches)
        .add_message::<SpatialCue>()
        .add_message::<Cue>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(clock.timestep()))
        .insert_resource(clock)
        .insert_resource(catalog)
        .insert_resource(data);
    app.finish();
    app.cleanup();
    app.update();
    let mut step = |count, events: &[ButtonState]| {
        for &state in events {
            app.world_mut()
                .write_message(WindowEvent::KeyboardInput(KeyboardInput {
                    key_code: KeyCode::KeyR,
                    logical_key: Key::Unidentified(NativeKey::Unidentified),
                    state,
                    repeat: false,
                    text: None,
                    window: Entity::PLACEHOLDER,
                }));
        }
        for _ in 0..count {
            app.update();
        }
        let bag = app.world().get::<Inventory>(player).unwrap();
        let ammo = (bag.loaded(first), bag.quantity(reserve), bag.loaded(second));
        #[cfg(feature = "client")]
        if bag.reload_progress().is_some() {
            let catalog = app.world().resource::<Catalog>();
            let restored = bag
                .snapshot(catalog)
                .restore(catalog, app.world().resource::<PipData>())
                .unwrap();
            assert!(restored.reload_progress().is_none());
            assert_eq!(
                (restored.loaded(first), restored.quantity(reserve)),
                (ammo.0, ammo.1)
            );
        }
        ammo
    };
    use ButtonState::{Pressed, Released};
    assert_eq!(step(128, &[]), (0, 16, 20));
    assert_eq!(step(149, &[Pressed, Released]), (0, 16, 20));
    assert_eq!(step(1, &[]), (5, 11, 20));
    assert_eq!(step(128, &[Pressed]), (0, 16, 20));
    assert_eq!(step(192, &[Released]), (0, 16, 20));
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires compiled workshop weapon variants"]
fn crafted_weapons_start_loaded_without_spending_loose_ammo() {
    let (catalog, data) = crate::content::inventory_tables();
    let weapon = catalog.find(Kind::Weapon, "railway", 0).unwrap();
    let ammo = catalog.find(Kind::Item, "spikenail", 0).unwrap();
    let mut bag = Inventory::default();
    bag.add_stack(ammo, 5);
    bag.take(catalog, weapon, default()).unwrap();
    bag.load_crafted_weapon(catalog, data, weapon);
    assert_eq!(bag.loaded(weapon), 12);
    assert_eq!(bag.quantity(ammo), 5);
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires compiled workshop weapon variants"]
fn upgrade_keeps_the_shortcut_ammunition_and_reload_clock() {
    let (catalog, data) = crate::content::inventory_tables();
    let rifle = catalog.find(Kind::Weapon, "zebr", 0).unwrap();
    let upgrade = catalog.find(Kind::Weapon, "zebr", 1).unwrap();
    let standard = catalog.find(Kind::Item, "p556", 0).unwrap();
    let ammo = catalog.find(Kind::Item, "p556_1", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(catalog, rifle, default()).unwrap();
    bag.finish_switch();
    assert!(bag.bind_shortcut(rifle, 1));
    bag.initialize_counters(catalog, data);
    bag.magazines.counters.get_mut(&rifle).unwrap().amount = 1;
    bag.add_stack(standard, 1);
    bag.add_stack(ammo, 2);
    assert!(bag.reload(catalog, data, None));
    bag.advance_magazine(catalog, data, rifle, 1., 1.);
    let progress = bag.reload_progress().unwrap();
    bag.choose_ammo(catalog, data, ammo);
    assert!(bag.upgrade_weapon(catalog, rifle, upgrade));
    assert!(!bag.upgrade_weapon(catalog, rifle, upgrade));
    assert_eq!(bag.slot(1), Some(upgrade));
    bag.initialize_counters(catalog, data);
    assert_eq!(bag.loaded(upgrade), 1);
    assert_eq!(bag.selected_ammo(), Some(ammo));
    bag.sync_recovery(true);
    bag.commit_ammo(catalog, data);
    assert_eq!(bag.reload_progress(), Some(progress));
    bag.advance_magazine(catalog, data, upgrade, 60., 1.);
    assert_eq!(bag.magazines.cues.len(), 1);
    let loaded = bag.snapshot(catalog).restore(catalog, data).unwrap();
    assert_eq!(
        (loaded.selected_ammo(), loaded.loaded(upgrade)),
        (Some(ammo), 2)
    );
    assert_eq!(loaded.quantity(ammo), 0);
}
