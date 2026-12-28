use bevy::{prelude::*, time::TimeUpdateStrategy};
use rust_remains::{
    SimulationPlugin,
    catalog::{Catalog, Definition, Detail, Id, Kind, Role},
    inventory::{Inventory, Refused, SelectionRules},
};
use std::time::Duration;

fn definition(name: &str, role: Role) -> Definition {
    Definition {
        name: name.into(),
        variant: 0,
        role,
        alicorn_only: false,
        detail: Detail::NoLabel,
    }
}

fn pair() -> (Catalog, Id, Id) {
    let catalog = Catalog::build(vec![
        definition("a", Role::Equipment),
        definition("b", Role::Equipment),
    ])
    .unwrap();
    let a = catalog.find(Kind::Weapon, "a", 0).unwrap();
    let b = catalog.find(Kind::Weapon, "b", 0).unwrap();
    (catalog, a, b)
}

fn world() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, SimulationPlugin));
    app.finish();
    app.cleanup();
    frame(&mut app, Duration::ZERO);
    assert_eq!(
        app.world().resource::<Time<Fixed>>().timestep(),
        Duration::from_nanos(7_812_500)
    );
    app
}

fn frame(app: &mut App, duration: Duration) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(duration));
    app.update();
}

fn ticks(app: &mut App, mut count: u32) {
    let step = app.world().resource::<Time<Fixed>>().timestep();
    while count > 0 {
        let n = count.min(32); // Within the virtual clock's default 250 ms frame cap.
        frame(app, step * n);
        count -= n;
    }
}

fn bag(app: &mut App, entity: Entity) -> Mut<'_, Inventory> {
    app.world_mut().get_mut::<Inventory>(entity).unwrap()
}

#[test]
fn inspecting_a_new_weapon_clears_only_its_mark() {
    let (catalog, a, b) = pair();
    let mut bag = Inventory::default();
    bag.take(&catalog, a, SelectionRules::default()).unwrap();
    bag.take(&catalog, b, SelectionRules::default()).unwrap();
    let selected = bag.selected();
    assert!(bag.mark(a).is_some() && bag.mark(b).is_some());
    assert!(bag.read_mark(b));
    assert!(bag.mark(b).is_none());
    assert!(!bag.read_mark(b));
    assert!(bag.mark(a).is_some());
    assert_eq!(bag.selected(), selected);
}

#[test]
fn switch_has_separate_selected_held_and_ready_states() {
    let (catalog, a, b) = pair();
    let rules = SelectionRules::default();
    let mut app = world();
    let player = app.world_mut().spawn(Inventory::default()).id();
    bag(&mut app, player).take(&catalog, a, rules).unwrap();
    assert_eq!(bag(&mut app, player).selected(), Some(a));
    ticks(&mut app, 128);
    bag(&mut app, player).take(&catalog, b, rules).unwrap();
    bag(&mut app, player).select(&catalog, b, rules).unwrap();
    assert_eq!(bag(&mut app, player).selected(), Some(b));
    for (steps, held, busy) in [
        (42, Some(a), true),
        (1, None, true),
        (42, None, true),
        (1, Some(b), true),
        (41, Some(b), true),
        (1, Some(b), false),
    ] {
        ticks(&mut app, steps);
        let inv = bag(&mut app, player);
        assert_eq!((inv.held(), inv.is_switching()), (held, busy));
    }
    bag(&mut app, player).select(&catalog, b, rules).unwrap();
    assert_eq!(bag(&mut app, player).selected(), None);
    ticks(&mut app, 128);
    assert_eq!(bag(&mut app, player).held(), None);
}

#[test]
fn paused_menu_can_undo_a_selection_without_starting_a_switch() {
    let (catalog, a, b) = pair();
    let rules = SelectionRules::default();
    let mut app = world();
    let player = app.world_mut().spawn(Inventory::default()).id();
    bag(&mut app, player).take(&catalog, a, rules).unwrap();
    ticks(&mut app, 128);
    bag(&mut app, player).take(&catalog, b, rules).unwrap();
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    for (click, selected) in [
        (b, Some(b)),
        (b, None),
        (a, Some(a)),
        (a, None),
        (a, Some(a)),
        (b, Some(b)),
    ] {
        bag(&mut app, player)
            .select(&catalog, click, rules)
            .unwrap();
        ticks(&mut app, 256);
        let inv = bag(&mut app, player);
        assert_eq!((inv.selected(), inv.held()), (selected, Some(a)));
        assert_eq!(inv.is_switching(), selected != Some(a));
    }
    app.world_mut().resource_mut::<Time<Virtual>>().unpause();
    ticks(&mut app, 43);
    assert_eq!(bag(&mut app, player).held(), None);
    bag(&mut app, player).select(&catalog, a, rules).unwrap();
    // Retargeting after the old weapon detaches does not restart the timer.
    ticks(&mut app, 42);
    assert_eq!(bag(&mut app, player).held(), None);
    ticks(&mut app, 1);
    assert_eq!(bag(&mut app, player).held(), Some(a));
}

#[test]
fn render_cadence_does_not_change_switch_boundaries() {
    for fps in [30, 60, 144, 240] {
        let (catalog, a, _) = pair();
        let mut app = world();
        let player = app.world_mut().spawn(Inventory::default()).id();
        bag(&mut app, player)
            .take(&catalog, a, SelectionRules::default())
            .unwrap();
        let mut previous = Duration::ZERO;
        for i in 1..=fps {
            let now = Duration::from_secs(i) / fps as u32;
            frame(&mut app, now - previous);
            previous = now;
            let elapsed = app.world().resource::<Time<Fixed>>().elapsed();
            let inv = bag(&mut app, player);
            assert_eq!(
                inv.held(),
                (elapsed * 3 >= Duration::from_secs(2)).then_some(a)
            );
            assert_eq!(inv.is_switching(), i < fps, "at frame {i}/{fps}");
        }
    }
}

#[test]
fn invalid_clicks_and_hidden_entries_cannot_replace_a_pending_selection() {
    let (catalog, a, b) = pair();
    let mut inv = Inventory::default();
    let rules = SelectionRules::default();
    assert_eq!(inv.select(&catalog, b, rules), Err(Refused::NotOwned));
    inv.take(&catalog, b, rules).unwrap();
    inv.set_hidden(&catalog, b, true).unwrap();
    inv.take(&catalog, a, rules).unwrap();
    assert_eq!(inv.select(&catalog, b, rules), Err(Refused::Hidden));
    inv.set_hidden(&catalog, b, false).unwrap();
    let blocked = SelectionRules {
        action_blocked: true,
    };
    assert_eq!(
        inv.select(&catalog, b, blocked),
        Err(Refused::ActionBlocked)
    );
    assert_eq!(inv.selected(), Some(a));
}

#[test]
fn catalog_rejects_duplicate_keys_orphans_and_trailing_bytes() {
    let a = definition("same", Role::Equipment);
    assert!(Catalog::build(vec![a.clone(), a.clone()]).is_err());
    assert!(Catalog::build(vec![definition("other", Role::SpellItem)]).is_err());
    assert!(Catalog::build(vec![Definition { variant: 1, ..a }]).is_err());
    let mut bytes = pair().0.encode().unwrap();
    bytes.push(0);
    assert!(Catalog::decode(&bytes).is_err());
}

#[test]
#[ignore = "requires the compiled inventory in gameplay.rrpack"]
fn tutorial_and_skip_presets_keep_outfit_slots_and_favorites_independent() {
    let game =
        rust_remains::content::Pack::game(concat!(env!("CARGO_MANIFEST_DIR"), "/.build/play"))
            .unwrap();
    let catalog = Catalog::decode(&game.read("inventory").unwrap()).unwrap();
    let armor = |name| catalog.find(Kind::Armor, name, 0).unwrap();
    let weapon = |name| catalog.find(Kind::Weapon, name, 0).unwrap();
    let item = |name| catalog.find(Kind::Item, name, 0).unwrap();
    let uniform = armor("pip");
    let charm = armor("amul_adept");
    let mut bag = Inventory::new_game(&catalog, false);
    assert_eq!(bag.gear().collect::<Vec<_>>(), [(uniform, false)]);
    assert_eq!(bag.worn(), Some(uniform));
    assert_eq!(bag.selected(), None);
    assert_eq!(bag.stacks().count(), 0);
    assert!(!bag.toggle_armor(&catalog, charm));
    bag.take(&catalog, charm, SelectionRules::default())
        .unwrap();
    assert!(bag.toggle_armor(&catalog, charm));
    assert!(bag.toggle_armor(&catalog, uniform));
    assert_eq!((bag.worn(), bag.accessory()), (None, Some(charm)));

    let mut bag = Inventory::new_game(&catalog, true);
    assert_eq!((bag.selected(), bag.held()), (Some(weapon("r32")), None));
    assert_eq!(bag.worn(), Some(uniform));
    assert_eq!(bag.gear().count(), 5);
    for id in [
        uniform,
        weapon("r32"),
        weapon("rech"),
        weapon("mont"),
        weapon("bat"),
    ] {
        assert_eq!(bag.durability(id), Some(1.));
    }
    for (name, count) in [
        ("p32", 16),
        ("money", 50),
        ("pot0", 1),
        ("pot1", 1),
        ("screwdriver", 1),
    ] {
        assert_eq!(bag.quantity(item(name)), count);
    }
    assert_eq!(bag.slot(1), Some(weapon("mont")));
    assert_eq!(bag.slot(2), Some(weapon("r32")));
    let med = item("pot1");
    assert!(bag.bind_shortcut(med, 1));
    assert_eq!(bag.shortcut(weapon("mont")), None);
    assert!(bag.consume_one(med));
    assert!(!bag.consume_one(med));
    assert_eq!(bag.slot(1), None);
    bag.take(&catalog, med, SelectionRules::default()).unwrap();
    assert_eq!(bag.slot(1), Some(med));
    assert!(bag.bind_shortcut(med, 24));
    assert_eq!(bag.slot(1), None);
    assert!(bag.bind_shortcut(med, 24));
    assert_eq!(bag.shortcut(med), None);
}

#[test]
#[ignore = "requires the compiled inventory in gameplay.rrpack"]
fn steam_104_details_and_inventory_share_the_same_definitions() {
    let game =
        rust_remains::content::Pack::game(concat!(env!("CARGO_MANIFEST_DIR"), "/.build/play"))
            .unwrap();
    let catalog = Catalog::decode(&game.read("inventory").unwrap()).unwrap();
    assert_eq!(catalog.entries().len(), 819);
    let weapon = |name| catalog.find(Kind::Weapon, name, 0).unwrap();
    let item = |name| catalog.find(Kind::Item, name, 0).unwrap();
    let mut app = world();
    let player = app.world_mut().spawn(Inventory::default()).id();
    let rules = SelectionRules::default();

    let variant = catalog.find(Kind::Weapon, "hammer", 1).unwrap();
    assert!(
        matches!(&catalog.get(variant).detail, Detail::Image {symbol, ..} if &**symbol == "vishammer_1")
    );
    let mut inv = bag(&mut app, player);
    inv.take(&catalog, variant, rules).unwrap();
    assert_eq!(
        inv.select(&catalog, weapon("hammer"), rules),
        Err(Refused::NotOwned)
    );
    inv.take(&catalog, item("pinkslime"), rules).unwrap();
    assert_eq!(
        inv.select(&catalog, weapon("pinkslime"), rules),
        Err(Refused::NotOwned)
    );
    inv.take(&catalog, weapon("a_magic"), rules).unwrap();
    assert_eq!(
        inv.select(&catalog, weapon("a_magic"), rules),
        Err(Refused::WrongForm)
    );
    // The first pickup is already selected. Repeating it before the
    // switch completes cancels it, just as it does in the equipment list.
    assert_eq!(inv.selected(), Some(variant));
    inv.select(&catalog, variant, rules).unwrap();
    assert_eq!(inv.selected(), None);
    inv.select(&catalog, variant, rules).unwrap();
    ticks(&mut app, 80);

    let mut inv = bag(&mut app, player);
    inv.take(&catalog, item("sp_moon"), rules).unwrap();
    inv.select(&catalog, weapon("sp_moon"), rules).unwrap();
    assert_eq!(inv.spell(), Some(weapon("sp_moon")));
    assert_eq!(inv.selected(), Some(variant));
    assert_eq!(inv.quantity(item("sp_moon")), 1);
    ticks(&mut app, 6);
    let mut inv = bag(&mut app, player);
    assert_eq!(inv.held(), Some(variant));
    inv.select(&catalog, weapon("sp_moon"), rules).unwrap();
    assert_eq!(inv.spell(), None);
    inv.take(&catalog, weapon("telebul"), rules).unwrap();
    inv.select(&catalog, weapon("telebul"), rules).unwrap();
    assert_eq!(inv.selected(), Some(weapon("telebul")));
    assert!(
        matches!(&catalog.get(weapon("telebul")).detail, Detail::Image {symbol, frame: 12, ..} if &**symbol == "itemIco")
    );
    inv.take(&catalog, item("dinamit"), rules).unwrap();
    inv.select(&catalog, weapon("dinamit"), rules).unwrap();
    assert_eq!(inv.quantity(item("dinamit")), 1);
    ticks(&mut app, 128);
    assert_eq!(bag(&mut app, player).held(), Some(weapon("dinamit")));
}
