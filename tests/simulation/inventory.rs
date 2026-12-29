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

fn equipped_pair() -> (App, Entity, Catalog, Id, Id) {
    let (catalog, a, b) = pair();
    let rules = SelectionRules::default();
    let mut app = world();
    let player = app.world_mut().spawn(Inventory::default()).id();
    bag(&mut app, player).take(&catalog, a, rules).unwrap();
    assert_eq!(bag(&mut app, player).selected(), Some(a));
    ticks(&mut app, 128);
    bag(&mut app, player).take(&catalog, b, rules).unwrap();
    (app, player, catalog, a, b)
}

#[test]
fn switch_has_separate_selected_held_and_ready_states() {
    let (mut app, player, catalog, a, b) = equipped_pair();
    let rules = SelectionRules::default();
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
    let (mut app, player, catalog, a, b) = equipped_pair();
    let rules = SelectionRules::default();
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    for (click, selected) in [(b, Some(b)), (b, None), (a, Some(a)), (b, Some(b))] {
        bag(&mut app, player)
            .select(&catalog, click, rules)
            .unwrap();
        ticks(&mut app, 1);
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
fn catalog_rejects_duplicate_keys_orphans_and_trailing_bytes() {
    let a = definition("same", Role::Equipment);
    assert!(Catalog::build(vec![a.clone(), a.clone()]).is_err());
    assert!(Catalog::build(vec![definition("other", Role::SpellItem)]).is_err());
    assert!(Catalog::build(vec![Definition { variant: 1, ..a }]).is_err());
    let mut bytes = pair().0.encode().unwrap();
    bytes.push(0);
    assert!(Catalog::decode(&bytes).is_err());
}

fn compiled_catalog() -> Catalog {
    let game =
        rust_remains::content::Pack::game(concat!(env!("CARGO_MANIFEST_DIR"), "/.build/play"))
            .unwrap();
    Catalog::decode(&game.read("inventory").unwrap()).unwrap()
}

#[test]
#[ignore = "requires the compiled inventory in gameplay.rrpack"]
fn tutorial_and_skip_presets_keep_outfit_slots_and_favorites_independent() {
    let catalog = compiled_catalog();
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
    assert_eq!(bag.quantity(item("p32")), 16);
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
fn only_linked_items_grant_their_weapon_or_spell() {
    let catalog = compiled_catalog();
    let weapon = |name| catalog.find(Kind::Weapon, name, 0).unwrap();
    let item = |name| catalog.find(Kind::Item, name, 0).unwrap();
    let mut inv = Inventory::default();
    let rules = SelectionRules::default();

    let variant = catalog.find(Kind::Weapon, "hammer", 1).unwrap();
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
}
