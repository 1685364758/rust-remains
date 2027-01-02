use super::*;
use crate::play::save::{self, CoopStart, NewGame};

fn party() -> (App, PlayerId, PlayerId) {
    let mut app = save::campaign_app();
    let mut join = || {
        CoopStart::New(NewGame::default())
            .join(app.world_mut())
            .unwrap()
    };
    let first = join();
    let second = join();
    (app, first, second)
}

fn location(world: &mut World, id: PlayerId) -> String {
    coop::with_player(world, id, |room, _| room.resource::<Room>().region.clone()).unwrap()
}

fn travel(app: &mut App, target: &str, via: LandEntry) {
    app.world_mut().resource_mut::<Journey>().travel = Some((target.into(), via));
    app.world_mut()
        .resource_mut::<StoryState>()
        .depart_in_blackout();
    coop::advance(app);
    assert_eq!(app.world().resource::<Room>().region, target);
    app.insert_resource(StoryState::default());
}

fn guest_at_floor_exit() -> (App, Entity, Entity) {
    let (mut app, guest, _) = party();
    let world = app.world_mut();
    let seats = &world.resource::<coop::Session>().seats;
    let (host, guest) = (seats[0].unwrap(), seats[guest.0 as usize].unwrap());
    let mut below = crate::creature::tests::arena();
    below.tiles.fill(default());
    let mut land = world.resource_mut::<Journey>();
    let [x, y, z] = land.scene.at;
    land.region.rooms.remove(&[x - 1, y, z]);
    land.region.rooms.insert([x, y + 1, z], below);
    let mut actor = world.get_mut::<Player>(guest).unwrap();
    actor.feet = vec2(4., 0.);
    actor.outward = Vec2::NEG_Y;
    (app, host, guest)
}

#[test]
#[ignore = "requires the home camp"]
fn a_blocked_host_does_not_ground_a_guest_crossing_the_floor() {
    let (mut app, host, guest) = guest_at_floor_exit();
    let world = app.world_mut();
    world.get_mut::<Player>(host).unwrap().outward = Vec2::NEG_X;
    let mut actor = world.get_mut::<Player>(guest).unwrap();
    actor.velocity.y = -2.;
    world.run_system_cached(cross).unwrap();
    assert_eq!(world.resource::<Journey>().transits.len(), 1);
    assert_eq!(world.get::<Player>(guest).unwrap().velocity.y, -2.);
}

#[test]
#[ignore = "requires the home camp"]
fn the_last_frame_of_a_boss_fight_still_blocks_guest_exits() {
    let (mut app, host, _) = guest_at_floor_exit();
    let world = app.world_mut();
    let mut stats = world.get_mut::<Vitals>(host).unwrap();
    stats.alicorn = true;
    stats.health = 0.;
    world.resource_mut::<Journey>().scene.boss = Some(Entity::PLACEHOLDER);
    world.run_system_cached(cross).unwrap();
    let land = world.resource::<Journey>();
    assert!(!land.boss_fight());
    assert!(land.transits.is_empty());
}

#[test]
#[ignore = "requires the home camp, mountain and story programs"]
fn a_clinic_transfer_waits_for_the_guests_one_time_amulet_story() {
    use bevy::{
        input::{ButtonState, mouse::MouseButtonInput},
        window::WindowEvent,
    };
    let (mut app, guest, _) = party();
    travel(&mut app, "mtn", LandEntry::Transfer(None));
    move_one(app.world_mut(), guest, "mtn", &LandEntry::Checkpoint).unwrap();
    app.insert_resource(crate::story::Content::test_programs())
        .add_message::<WindowEvent>();
    crate::story::StoryPlugin.build(&mut app);

    // A guest can collect the boss drop while the host awaits evacuation.
    let world = app.world_mut();
    let host = world.resource::<coop::Session>().seats[0].unwrap();
    world
        .get_mut::<Vitals>(host)
        .unwrap()
        .apply_injury(10_000., 7);
    world.entity_mut(host).insert(Downed { elapsed: 149.9 });
    world.write_message(Trigger::Take("amul_al".into(), guest));
    for _ in 0..320 {
        coop::advance(&mut app);
    }
    let world = app.world();
    let land = world.resource::<Journey>();
    let story = world.resource::<StoryState>();
    assert!(land.campaign.triggers.contains("take/mtn/amul_al"));
    assert!(land.travel.is_some() && story.speaking() && !story.departed());
    assert!(!land.campaign.triggers.contains("story_canter"));

    app.world_mut()
        .write_message(WindowEvent::MouseButtonInput(MouseButtonInput {
            button: MouseButton::Right,
            state: ButtonState::Pressed,
            window: Entity::PLACEHOLDER,
        }));
    for _ in 0..350 {
        coop::advance(&mut app);
    }
    let world = app.world();
    assert_eq!(world.resource::<Room>().region, Journey::HOME);
    let land = world.resource::<Journey>();
    assert!(land.campaign.triggers.contains("story_canter"));
    assert!(land.land_cleared("mtn"));
}

#[test]
#[ignore = "requires the factory and campaign packs"]
fn expedition_reuses_the_active_floor_and_leaves_camp_visitors_in_place() {
    let (mut app, scout, trader) = party();
    let field = "random_plant";
    app.world_mut()
        .resource_mut::<Journey>()
        .campaign
        .triggers
        .insert(format!("openland_{field}"));
    let world = app.world_mut();
    move_one(world, scout, field, &LandEntry::WorldMap).unwrap();
    assert_eq!(location(world, scout), Journey::HOME);
    #[cfg(feature = "client")]
    {
        let actor = world.resource::<coop::Session>().entity(scout).unwrap();
        let notices = &world.get::<Focus>(actor).unwrap().notices;
        assert_eq!(notices.back().unwrap().key, "info/coopTravel");
    }
    travel(&mut app, field, LandEntry::WorldMap);
    let world = app.world_mut();
    assert_eq!(location(world, trader), Journey::HOME);
    let checkpoint = world.resource::<Journey>().checkpoint;
    world.resource_mut::<Journey>().campaign.guest_travel.push((
        scout,
        field.into(),
        LandEntry::Checkpoint,
    ));
    coop::advance(&mut app);
    let world = app.world_mut();
    assert_eq!(location(world, scout), field);
    assert_eq!(world.resource::<Journey>().checkpoint, checkpoint);
    let xp = |world: &mut World, id| {
        coop::with_player(world, id, |room, e| {
            room.get::<Vitals>(e).unwrap().progress.xp
        })
        .unwrap()
    };
    let before = xp(world, trader);
    world.write_message(Experience {
        amount: 17,
        center: None,
    });
    coop::advance(&mut app);
    assert_eq!(xp(app.world_mut(), trader), before + 17);
    // The guest left the exit while the host was reading its dialogue.
    let world = app.world_mut();
    let land = world.resource::<Journey>();
    let exit = land.region.exit.unwrap();
    assert_ne!(land.scene.at, exit);
    let source = std::sync::Arc::new(crate::story::RoomScript {
        region: field.into(),
        at: exit,
        request: StoryRequest::Script {
            id: "exit".into(),
            owner: String::new(),
        },
    });
    world.resource_mut::<StoryState>().room_commands.extend([
        (source.clone(), StoryCommand::UpLand),
        (source, StoryCommand::Passed),
    ]);
    script::dispatch(world);
    let land = world.resource::<Journey>();
    assert!(land.campaign.runs[field].cleared && land.land_cleared(field));
    travel(&mut app, field, LandEntry::NextFloor);
    assert_eq!(location(app.world_mut(), scout), field);
    assert_eq!(location(app.world_mut(), trader), Journey::HOME);
    travel(&mut app, Journey::HOME, LandEntry::Checkpoint);
    let world = app.world_mut();
    assert_eq!(location(world, scout), Journey::HOME);
    assert_eq!(location(world, trader), Journey::HOME);
    assert!(world.resource::<Rooms>().empty());

    // A generated base also has a seed when the host hasn't visited it yet.
    let pi = "stable_pi";
    world
        .resource_mut::<Journey>()
        .campaign
        .triggers
        .insert(format!("openland_{pi}"));
    move_one(world, trader, pi, &LandEntry::WorldMap).unwrap();
    let seed = world.resource::<Journey>().campaign.runs[pi].seed;
    move_one(world, trader, Journey::HOME, &LandEntry::WorldMap).unwrap();
    move_one(world, trader, pi, &LandEntry::WorldMap).unwrap();
    // Let the home arrival's queued scripts leave the save window.
    coop::advance(&mut app);
    coop::advance(&mut app);
    let output = std::path::Path::new(".build/temp/tests/party/occupied.rrsav");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    save::export_player(app.world_mut(), PlayerId::HOST, output).unwrap();
    travel(&mut app, pi, LandEntry::WorldMap);
    assert_eq!(location(app.world_mut(), trader), pi);
    assert_eq!(
        app.world().resource::<Journey>().campaign.runs[pi].seed,
        seed
    );
}

fn camp_passages(world: &mut World, id: PlayerId) -> (Passage, Passage) {
    coop::with_player(world, id, |world, e| {
        let actor = world.get::<Player>(e).unwrap();
        let size = actor.standing_size(world.resource());
        let land = world.resource::<Journey>();
        let entrance = Passage {
            to: land.scene.at,
            feet: actor.feet,
            arrival: Arrival::Script,
        };
        let side = land
            .region
            .rooms
            .iter()
            .filter(|(_, room)| !room.guarded_entry())
            .filter(|(_, room)| room.objects.iter().any(Object::spawns_entity))
            .find_map(|(&at, room)| room.test_entry(at, size))
            .expect("camp with a furnished side room");
        (entrance, side)
    })
    .unwrap()
}

fn take_passage(world: &mut World, id: PlayerId, passage: Passage) {
    coop::with_player(world, id, |room, _| {
        let mut land = room.resource_mut::<Journey>();
        let from = land.scene.at;
        land.transits.push(Transit { from, id, passage });
    })
    .unwrap();
}

#[test]
#[ignore = "requires the home camp"]
fn a_local_guest_sees_the_arrival_and_can_click_before_the_next_step() {
    use crate::input::InputButton;
    use bevy::input::ButtonState;

    let (mut app, guest, _) = party();
    coop::local::install(&mut app);
    coop::local::connect(app.world_mut());
    let (entrance, side) = camp_passages(app.world_mut(), guest);
    for passage in [side, entrance] {
        if passage.to == entrance.to {
            // Time the return so the room being left also sends its regular
            // acknowledgement on the crossing step.
            for _ in 0..3 {
                coop::advance(&mut app);
            }
        }
        take_passage(app.world_mut(), guest, passage);
        coop::advance(&mut app);
        let tick = coop::tick(app.world());
        let click = coop::with_player(app.world_mut(), guest, |room, e| {
            let feet = room.get::<Player>(e).unwrap().feet;
            let mut client = room.get_mut::<coop::Client>(e).unwrap();
            assert_eq!((client.state().tick, client.state().at), (tick, passage.to));
            assert_eq!(client.player().feet, feet);
            let point = Some(feet + Vec2::X);
            let button = InputButton::Mouse(MouseButton::Left);
            client.button(button, ButtonState::Pressed, point);
            client.button(button, ButtonState::Released, point);
            client.advance(point).clone()
        })
        .unwrap();
        assert!(coop::submit(app.world_mut(), guest, &click));
    }
}

#[test]
#[ignore = "requires the home camp"]
fn a_host_round_trip_keeps_guests_and_props_in_their_occupied_rooms() {
    let (mut app, visitor, scout) = party();
    let (entrance, side) = camp_passages(app.world_mut(), scout);
    take_passage(app.world_mut(), scout, side);
    coop::advance(&mut app);
    let host = PlayerId::HOST;
    coop::with_player(app.world_mut(), host, |room, e| {
        let client = coop::Client::new(host, coop::snapshot(room));
        room.entity_mut(e).insert(client);
    })
    .unwrap();

    let residents = |world: &mut World| {
        [(visitor, entrance.to), (scout, side.to)].map(|(id, at)| {
            coop::with_player(world, id, |room, guest| {
                assert_eq!(room.resource::<Journey>().scene.at, at);
                let props = room
                    .query::<(Entity, &Prop)>()
                    .iter(room)
                    .map(|(entity, prop)| (prop.0, entity))
                    .collect::<BTreeMap<_, _>>();
                assert!(!props.is_empty());
                (room.id(), guest, props)
            })
            .unwrap()
        })
    };
    let before = residents(app.world_mut());
    let xp = |world: &mut World| {
        [host, visitor, scout].map(|id| {
            coop::with_player(world, id, |room, guest| {
                room.get::<Vitals>(guest).unwrap().progress.xp
            })
            .unwrap()
        })
    };
    let expected = xp(app.world_mut()).map(|v| v + 13);
    app.world_mut().write_message(Experience {
        amount: 13,
        center: None,
    });
    let folder = std::path::Path::new(".build/temp/tests/party");
    std::fs::create_dir_all(folder).unwrap();
    for passage in [side, entrance] {
        let tick = coop::tick(app.world()) + 1;
        take_passage(app.world_mut(), host, passage);
        coop::advance(&mut app);
        coop::with_player(app.world_mut(), host, |room, e| {
            assert_eq!(room.resource::<Journey>().scene.at, passage.to);
            // On return, the old room's regular snapshot is due this same step.
            let view = room.get::<coop::Client>(e).unwrap().state();
            assert_eq!((view.tick, view.at), (tick, passage.to));
        })
        .unwrap();
        assert_eq!(residents(app.world_mut()), before);
        assert_eq!(xp(app.world_mut()), expected);
        if passage.to == side.to {
            // Entry triggers block export while they are still queued.
            for _ in 0..3 {
                coop::advance(&mut app);
            }
            save::export_player(app.world_mut(), host, &folder.join("side.rrsav")).unwrap();
        }
    }
}

#[test]
#[ignore = "requires the home camp"]
fn pit_recovery_counts_once_when_the_last_player_leaves() {
    let (mut app, visitor, scout) = party();
    let (_, side) = camp_passages(app.world_mut(), scout);
    for id in [visitor, scout, PlayerId::HOST] {
        take_passage(app.world_mut(), id, side);
    }
    // A pit receipt is written in FixedLast, after the ordinary trigger pass.
    app.add_systems(
        FixedLast,
        (|mut out: MessageWriter<Trigger>| {
            out.write(Trigger::LimitPicked("book_cm".into()));
        })
        .after(loot::pit_receipts)
        .before(transfer::collect_exits),
    );
    for _ in 0..3 {
        coop::advance(&mut app);
    }
    let land = app.world().resource::<Journey>();
    assert_eq!(land.scene.at, side.to);
    assert_eq!(land.trigger_value("book_cm"), 1);
}

#[test]
#[ignore = "requires the home camp and factory"]
fn the_last_visitor_leaves_the_lobby_but_the_camp_keeps_running() {
    let (mut app, visitor, scout) = party();
    let field = "random_plant";
    app.world_mut()
        .resource_mut::<Journey>()
        .campaign
        .triggers
        .insert(format!("openland_{field}"));
    travel(&mut app, field, LandEntry::WorldMap);
    move_one(app.world_mut(), scout, field, &LandEntry::Checkpoint).unwrap();
    let (entrance, side) = camp_passages(app.world_mut(), visitor);
    take_passage(app.world_mut(), visitor, side);
    for _ in 0..4 {
        coop::advance(&mut app);
    }
    let world = app.world_mut();
    let camp = &world.resource::<Rooms>().camps[Journey::HOME];
    assert_eq!(camp.resource::<Journey>().scene.at, side.to);
    assert!(camp.resource::<Rooms>().live.is_empty());
    move_one(world, scout, Journey::HOME, &LandEntry::WorldMap).unwrap();
    coop::advance(&mut app);
    let world = app.world_mut();
    for (seat, at) in [(visitor, side.to), (scout, entrance.to)] {
        let view = coop::snapshot_for(world, seat).unwrap();
        assert_eq!(view.at, at);
        assert_eq!(view.tick, coop::tick(world));
    }
}

#[test]
#[ignore = "requires the trial gallery and campaign inventory"]
fn the_host_opens_the_trial_and_settles_the_remaining_prize_once() {
    let mut app = save::campaign_app();
    travel(
        &mut app,
        crate::play::debug::QUEST_HALL,
        LandEntry::Transfer(None),
    );
    let guest = CoopStart::New(NewGame::default())
        .join(app.world_mut())
        .unwrap();
    let host = PlayerId::HOST;
    let land = app.world().resource::<Journey>();
    let lobby = land.scene.at;
    let trial = land.region.trial_destination(lobby, "tech").unwrap();
    let gate = app
        .world()
        .resource::<Room>()
        .objects
        .iter()
        .position(|o| o.kind == Kind::Trial && o.label == "tech")
        .unwrap();
    let oscilloscope = app
        .world()
        .resource::<Catalog>()
        .find(GoodKind::Item, "tool_oscilloscope", 0)
        .unwrap();
    let here = |app: &mut App, id| {
        coop::with_player(app.world_mut(), id, |world, entity| {
            (
                world.resource::<Journey>().scene.at,
                world
                    .get::<Inventory>(entity)
                    .unwrap()
                    .quantity(oscilloscope),
            )
        })
        .unwrap()
    };
    let enter = |app: &mut App, id, slot| {
        coop::with_player(app.world_mut(), id, |world, entity| {
            world.resource_scope(|world, mut land: Mut<Journey>| {
                let room = world.resource::<Room>();
                let size = world.get::<Player>(entity).unwrap().size(room);
                assert!(land.use_door(room, slot, id, size));
            });
        })
        .unwrap();
        coop::advance(app);
    };

    enter(&mut app, guest, gate);
    assert_eq!(here(&mut app, guest), (lobby, 0));
    enter(&mut app, host, gate);
    assert_eq!(here(&mut app, host), (trial, 0));
    assert_eq!(here(&mut app, guest), (lobby, 0));
    enter(&mut app, guest, gate);
    assert_eq!(here(&mut app, guest), (trial, 0));

    // Leave the side chest untouched and let the guest finish the last goal.
    let last = {
        let room = &mut *app.world_mut().resource_mut::<Room>();
        let goals = &room.trial.as_ref().unwrap().goals;
        let last = *goals.last().unwrap();
        for &goal in goals {
            room.objects[goal].opened = goal != last || room.objects[goal].kind != Kind::Button;
        }
        last
    };
    app.world_mut().write_message(Trigger::Use(last, guest));
    coop::advance(&mut app);
    let room = app.world().resource::<Room>();
    assert!(room.cleared_trial());
    let back = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Backtrack && o.enabled)
        .unwrap();

    enter(&mut app, guest, back);
    assert_eq!(here(&mut app, guest), (lobby, 0));
    assert_eq!(here(&mut app, host), (trial, 0));
    assert!(app.world().resource::<Room>().cleared_trial());
    enter(&mut app, guest, gate);
    assert_eq!(here(&mut app, guest), (trial, 0));
    enter(&mut app, host, back);
    assert_eq!(here(&mut app, guest), (lobby, 0));
    assert_eq!(here(&mut app, host), (lobby, 1));
    assert!(app.world().resource::<Rooms>().empty());
}

#[test]
#[ignore = "requires the campaign and story weapons"]
fn fallen_finale_guest_watches_without_rewards_until_the_form_ends() {
    let mut app = save::campaign_app();
    let world = app.world_mut();
    let other = CoopStart::New(default()).join(world).unwrap();
    coop::local::connect(world);
    world.write_message(StoryCommand::Alicorn(true));
    coop::advance(&mut app);
    let world = app.world_mut();
    let seats = &world.resource::<coop::Session>().seats;
    let team = seats[other.0 as usize].unwrap();
    world.get_mut::<coop::Client>(team).unwrap().menu(true);
    let guest = CoopStart::New(default()).join(world).unwrap();
    assert!(world.get::<coop::Client>(team).unwrap().inspecting());
    let id = world.resource::<coop::Session>().seats[guest.0 as usize].unwrap();
    assert!(world.get::<coop::Client>(id).is_some());
    let mut stats = world.get_mut::<Vitals>(id).unwrap();
    assert!(stats.alicorn);
    stats.health = 0.;
    let before = stats.progress.xp;
    coop::advance(&mut app);
    let world = app.world_mut();
    assert_eq!(
        world.resource::<coop::Session>().observing(guest),
        PlayerId::HOST
    );
    assert!(coop::snapshot(world).actor(guest).is_none());
    assert!(coop::with_player(world, guest, |_, _| ()).is_none());
    assert!(coop::watch(world, guest, other));
    assert!(!coop::resume(world, guest));
    assert!(coop::suspend(world, guest));
    assert!(coop::resume(world, guest));
    assert!(coop::snapshot(world).actor(guest).is_none());
    world.write_message(Experience {
        amount: 11,
        center: None,
    });
    coop::advance(&mut app);
    let world = app.world_mut();
    assert_eq!(
        coop::with_player(world, other, |room, e| room
            .get::<Vitals>(e)
            .unwrap()
            .progress
            .xp),
        Some(before + 11)
    );
    world.write_message(StoryCommand::Alicorn(false));
    coop::advance(&mut app);
    let world = app.world_mut();
    let id = world.resource::<coop::Session>().seats[guest.0 as usize].unwrap();
    let stats = world.get::<Vitals>(id).unwrap();
    assert!(!stats.alicorn && stats.health > 0.);
    assert_eq!(stats.progress.xp, before);
    world.write_message(Experience {
        amount: 17,
        center: None,
    });
    coop::advance(&mut app);
    assert_eq!(
        coop::with_player(app.world_mut(), guest, |room, e| {
            room.get::<Vitals>(e).unwrap().progress.xp
        }),
        Some(before + 17)
    );
}

#[test]
#[ignore = "requires the home camp"]
fn spectators_follow_another_room_without_borrowing_the_actor() {
    let (mut app, viewer, scout) = party();
    let world = app.world_mut();
    let (_, side) = camp_passages(world, scout);
    assert!(!coop::watch(world, viewer, PlayerId(3)));
    assert!(coop::watch(world, viewer, scout));
    assert!(!coop::watch(world, scout, viewer));
    assert!(coop::with_player(world, viewer, |_, _| ()).is_none());
    take_passage(world, scout, side);
    coop::advance(&mut app);
    let world = app.world_mut();
    let view = coop::snapshot_for(world, viewer).unwrap();
    assert_eq!(view.at, side.to);
    assert!(view.actor(scout).is_some() && view.actor(viewer).is_none());
    assert!(coop::cycle_observer(world, viewer, true));
    assert_eq!(
        world.resource::<coop::Session>().observing(viewer),
        PlayerId::HOST
    );
    assert!(coop::cycle_observer(world, viewer, false));
    assert_eq!(world.resource::<coop::Session>().observing(viewer), scout);
    assert!(coop::leave(world, scout));
    assert_eq!(
        world.resource::<coop::Session>().observing(viewer),
        PlayerId::HOST
    );
    assert!(coop::resume(world, viewer));
    assert!(coop::snapshot(world).actor(viewer).is_some());
}

#[test]
#[ignore = "requires the factory and campaign inventory"]
fn guest_shortcuts_work_in_an_occupied_camp() {
    use crate::inventory::quick::{QuickItems, QuickSlot};
    let (mut app, guest, _) = party();
    let world = app.world_mut();
    let catalog = world.resource::<Catalog>();
    let data = world.resource::<PipData>();
    let items = QuickItems::resolve(catalog, data).unwrap();
    let selected = catalog
        .find(GoodKind::Item, &data.quick_items[0].id, 0)
        .unwrap();
    let potion = catalog.find(GoodKind::Item, "pot1", 0).unwrap();
    coop::with_player(world, guest, |room, e| {
        room.get_mut::<QuickSlot>(e)
            .unwrap()
            .pickup(&items, selected, 0.);
        let mut bag = room.get_mut::<Inventory>(e).unwrap();
        bag.add_stack(selected, 1);
        bag.add_stack(potion, 1);
        assert!(bag.bind_shortcut(potion, 7));
    })
    .unwrap();
    world.insert_resource(items);
    world
        .resource_mut::<Journey>()
        .campaign
        .triggers
        .insert("openland_random_plant".into());
    travel(&mut app, "random_plant", LandEntry::WorldMap);
    let before = coop::with_player(app.world_mut(), guest, |camp, e| {
        assert_eq!(
            camp.get::<QuickSlot>(e).unwrap().selected(camp.resource()),
            Some(selected)
        );
        camp.get_mut::<Vitals>(e).unwrap().health = 10.;
        camp.write_message(crate::play::UseShortcut(7, e));
        camp.get::<Inventory>(e).unwrap().quantity(potion)
    })
    .unwrap();
    coop::advance(&mut app);
    coop::with_player(app.world_mut(), guest, |camp, e| {
        assert_eq!(
            camp.get::<Inventory>(e).unwrap().quantity(potion),
            before - 1
        );
        assert!(camp.get::<Vitals>(e).unwrap().health > 10.);
    })
    .unwrap();
}

#[test]
#[ignore = "requires the campaign and recipe packs"]
fn a_guest_invests_and_crafts_with_their_own_supplies_while_the_host_explores() {
    let (mut app, guest, _) = party();
    let world = app.world_mut();
    let data = world.resource::<PipData>();
    let catalog = world.resource::<Catalog>();
    let item = |key: &str| catalog.find(GoodKind::Item, key, 0).unwrap();
    let kit = item("mworklab");
    let (recipe, plan) = data
        .recipes
        .iter()
        .enumerate()
        .find(|(_, r)| {
            r.station == crate::pip_data::CraftStation::Lab
                && !r.single
                && r.rank > 0
                && r.output == GoodKind::Item
                && data
                    .progression
                    .find(&r.skill)
                    .is_some_and(|s| !s.advanced && !s.perk)
        })
        .unwrap();
    let skill = plan.skill.clone();
    let product = item(&plan.product);
    let supplies = plan
        .ingredients
        .iter()
        .map(|(id, n)| (item(id), *n))
        .chain([(item(&plan.plan), 1), (kit, 1)])
        .collect::<Vec<_>>();
    world
        .resource_mut::<Journey>()
        .campaign
        .triggers
        .insert("openland_random_plant".into());
    travel(&mut app, "random_plant", LandEntry::WorldMap);
    coop::with_player(app.world_mut(), guest, |camp, e| {
        camp.get_mut::<Vitals>(e).unwrap().progress.skill_points = 20;
        for (id, n) in supplies {
            camp.get_mut::<Inventory>(e).unwrap().add_stack(id, n);
        }
        let make = |world: &mut World| coop::craft(world, e, coop::WorkAt::Portable(kit), recipe);
        assert_eq!(make(camp), None);
        assert!(coop::spend_points(camp, e, [(skill.clone(), 20)].into()));
        assert_eq!(make(camp).unwrap().0, product);
        assert!(camp.get::<Inventory>(e).unwrap().quantity(product) > 0);
    })
    .unwrap();
    coop::with_player(app.world_mut(), PlayerId::HOST, |field, e| {
        assert_eq!(field.get::<Vitals>(e).unwrap().progress.points(&skill), 0);
    })
    .unwrap();
}
