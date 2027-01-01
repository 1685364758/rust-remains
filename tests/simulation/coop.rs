#![cfg(feature = "physics")]
use bevy::{input::ButtonState::*, prelude::*};
use rust_remains::{
    creature::CreaturePlugin,
    input::InputButton::{Key, Mouse},
    play::{
        Loadout, PlayPlugin, PlayerId, Vitals,
        coop::{self, Client, CoopPlugin, GUEST},
    },
    room::expedition::Library,
};
use std::collections::BTreeMap;

const HOST: PlayerId = PlayerId::HOST;

fn scene(start: Option<Vec2>, coop: impl Plugin) -> App {
    let books: BTreeMap<String, Library> = super::GAME.decode("libraries").unwrap();
    let (journey, mut room) = coop::factory(&books["random_plant"], 17).unwrap();
    if let Some(at) = start {
        let spawn = room
            .objects
            .iter_mut()
            .find(|o| o.kind == rust_remains::room::Kind::Spawn)
            .unwrap();
        spawn.center = at.to_array();
    }
    let mut app = super::simulation();
    app.insert_resource(journey)
        .insert_resource(room)
        .insert_resource(Loadout::SkipTraining)
        .add_plugins((PlayPlugin, CreaturePlugin, coop));
    app.finish();
    app.cleanup();
    app.update();
    app
}

fn factory<const N: usize>(start: Option<Vec2>) -> (App, [Client; N]) {
    let mut app = scene(start, CoopPlugin { players: N });
    let snapshot = coop::snapshot(app.world_mut());
    (
        app,
        std::array::from_fn(|i| Client::new(PlayerId(i as u32), snapshot.clone())),
    )
}

fn advance(app: &mut App, clients: &mut [Client], aim: Vec2, steps: usize) {
    for _ in 0..steps {
        for client in &mut *clients {
            let seat = client.seat();
            let cmd = client.advance(Some(aim));
            assert!(coop::submit(app.world_mut(), seat, cmd));
        }
        app.update();
    }
}

#[test]
#[ignore = "requires the factory pack"]
fn factory_clients_predict_reconcile_and_share_one_room() {
    let (mut app, mut clients) = factory::<3>(None);
    let origin = clients[0].player().feet;
    assert_ne!(clients[1].player().feet, origin);
    assert_ne!(clients[2].player().feet, origin);
    assert_ne!(clients[2].player().feet, clients[1].player().feet);
    let aim = origin + vec2(9., 1.);
    // Wait for the initial draw, then reload everyone's weapon.
    advance(&mut app, &mut clients, aim, 144);
    for client in &mut clients {
        client.button(Key(KeyCode::KeyR), Pressed, None);
        client.button(Key(KeyCode::KeyR), Released, None);
    }
    advance(&mut app, &mut clients, aim, 168);
    let first = coop::snapshot(app.world_mut());
    for client in &mut clients {
        client.receive(first.clone());
    }
    clients[0].menu(true);
    clients[1].button(Key(KeyCode::KeyD), Pressed, None);
    let early = clients[1].player().feet;
    let mut delayed = first;
    for i in 0..24 {
        advance(&mut app, &mut clients, aim, 1);
        if i == 12 {
            delayed = coop::snapshot(app.world_mut());
        }
    }
    assert!(clients[1].player().feet.x > early.x);
    let predicted = clients[1].player().feet;
    let seed = fastrand::get_seed();
    clients[1].receive(delayed.clone());
    assert_eq!(fastrand::get_seed(), seed, "replay advanced the combat RNG");
    assert!(clients[1].player().feet.distance(predicted) < 0.04);
    let now = coop::snapshot(app.world_mut());
    assert!(now.actor(GUEST).unwrap().player().feet.x > early.x);
    assert_eq!(now.actor(HOST).unwrap().player().feet.x, origin.x);
    for client in &mut clients {
        client.receive(now.clone());
        client.receive(delayed.clone());
        assert_eq!(client.state().tick, now.tick);
        assert_eq!(client.unconfirmed().count(), 0);
    }

    clients[0].menu(false);
    clients[1].button(Key(KeyCode::KeyD), Released, None);
    advance(&mut app, &mut clients, aim, 16);
    // Lose both transmissions of a short tap. The last resend still
    // contains the original pair, so the server must not discard it.
    for tick in 0..4 {
        for client in &mut clients {
            if let Some(&edge) = [Pressed, Released].get(tick) {
                client.button(Key(KeyCode::KeyF), edge, Some(aim));
            }
            client.advance(Some(aim));
        }
        app.update();
    }
    for client in &mut clients {
        client.advance(Some(aim));
        for cmd in client.recent() {
            coop::submit(app.world_mut(), client.seat(), cmd);
        }
    }
    app.update();
    let kicks = coop::snapshot(app.world_mut());
    assert!(
        clients
            .iter()
            .all(|c| kicks.actor(c.seat()).unwrap().player().strike.is_some())
    );
    advance(&mut app, &mut clients, aim, 110);
    let ammo = |world: &mut World| {
        let state = coop::snapshot(world);
        [HOST, GUEST, PlayerId(2)].map(|id| state.actor(id).unwrap().loaded)
    };
    let before = ammo(app.world_mut());
    assert!(before[1] > 0, "ammo {before:?}");
    clients[1].button(Mouse(MouseButton::Left), Pressed, Some(aim));
    let click = clients[1].advance(Some(aim)).clone();
    assert!(coop::submit(app.world_mut(), GUEST, &click));
    assert!(!coop::submit(app.world_mut(), GUEST, &click));
    for c in clients.iter_mut().filter(|c| c.seat() != GUEST) {
        coop::submit(app.world_mut(), c.seat(), c.advance(Some(aim)));
    }
    app.update();
    clients[1].button(Mouse(MouseButton::Left), Released, Some(aim));
    advance(&mut app, &mut clients, aim, 20);
    assert!(!coop::submit(app.world_mut(), GUEST, &click));
    assert_eq!(ammo(app.world_mut()), [before[0], before[1] - 1, before[2]]);
}

#[test]
#[ignore = "requires the factory pack"]
fn long_gap_discards_the_click_but_accepts_the_next_input() {
    let (mut app, [_, mut guest]) = factory::<2>(None);
    guest.button(Key(KeyCode::KeyF), Pressed, None);
    guest.button(Key(KeyCode::KeyF), Released, None);
    for _ in 0..486 {
        guest.advance(None);
        app.update();
    }
    assert_eq!(guest.unconfirmed().count(), 64);
    for cmd in guest.recent() {
        assert!(coop::submit(app.world_mut(), GUEST, cmd));
    }
    for _ in 0..6 {
        app.update();
    }
    guest.receive(coop::snapshot(app.world_mut()));
    assert_eq!(guest.unconfirmed().count(), 0);
    assert!(guest.player().strike.is_none());
    guest.button(Key(KeyCode::KeyF), Pressed, None);
    assert!(coop::submit(app.world_mut(), GUEST, guest.advance(None)));
    app.update();
    guest.receive(coop::snapshot(app.world_mut()));
    assert!(guest.player().strike.is_some());
}

#[test]
#[ignore = "requires the factory pack"]
fn reconnect_restores_the_same_character_and_follows_the_party_across_exits() {
    use rust_remains::inventory::Inventory;

    let mut app = scene(Some(vec2(45., 9.)), coop::local_players(2));
    let world = app.world_mut();
    let mut players = world.query::<(&PlayerId, &mut Inventory, &mut Vitals, &mut Client)>();
    let (_, mut bag, mut stats, guest) = players.iter_mut(world).find(|p| *p.0 == GUEST).unwrap();
    let potion = bag.slot(3).unwrap();
    assert!(bag.consume_one(potion));
    let left = bag.quantity(potion);
    let feet = guest.player().feet;
    stats.health = 27.;
    assert!(coop::suspend(world, GUEST));
    assert!(coop::snapshot(world).actor(GUEST).is_none());
    assert!(coop::resume(world, GUEST));
    let (_, bag, mut stats, guest) = players.iter_mut(world).find(|p| *p.0 == GUEST).unwrap();
    assert_eq!(bag.quantity(potion), left);
    assert_eq!(stats.health, 27.);
    assert_eq!(guest.player().feet, feet);
    stats.health = 0.;
    app.update();
    let world = app.world_mut();
    assert!(coop::suspend(world, GUEST));
    assert!(coop::resume(world, GUEST));
    assert_eq!(coop::snapshot(world).actor(GUEST).unwrap().health, 0.);
    assert!(coop::suspend(world, GUEST));
    let visit = coop::visit(world);
    players
        .single_mut(world)
        .unwrap()
        .3
        .button(Key(KeyCode::KeyD), Pressed, None);
    for _ in 0..100 {
        app.update();
        if coop::visit(app.world()) != visit {
            break;
        }
    }
    let world = app.world_mut();
    let arrived = coop::visit(world);
    assert_ne!(arrived, visit);
    assert!(coop::resume(world, GUEST));
    let (_, bag, stats, guest) = players.iter_mut(world).find(|p| *p.0 == GUEST).unwrap();
    assert_eq!(bag.quantity(potion), left);
    assert!(stats.health > 0.);
    assert_eq!(guest.state().visit.0, arrived);
    assert!(coop::suspend(world, GUEST));
    assert!(coop::leave(world, GUEST));
    assert!(!coop::resume(world, GUEST));
}

#[test]
#[ignore = "requires the factory pack"]
fn local_party_keeps_surviving_inputs_and_ends_on_the_last_defeat() {
    let mut app = scene(Some(vec2(45., 9.)), coop::local_players(8));
    let world = app.world_mut();
    let mut clients = world.query::<&mut Client>();
    assert_eq!(clients.iter(world).count(), 8);
    let mut departed = clients.iter_mut(world).find(|c| c.seat() == GUEST).unwrap();
    let late = departed.advance(None).clone();
    assert!(!coop::leave(world, HOST));
    assert!(coop::leave(world, GUEST));
    assert!(!coop::submit(world, GUEST, &late));
    for _ in 0..128 {
        app.update();
    }
    let mut last = clients
        .iter_mut(app.world_mut())
        .find(|c| c.seat() == PlayerId(7))
        .unwrap();
    last.button(Key(KeyCode::KeyF), Pressed, None);
    last.button(Key(KeyCode::KeyF), Released, None);
    for _ in 0..8 {
        app.update();
    }
    let state = coop::snapshot(app.world_mut());
    assert_eq!(clients.iter(app.world()).count(), 7);
    assert!(state.actor(GUEST).is_none());
    for client in clients.iter(app.world()) {
        assert_eq!(
            client.avatar().player().strike.is_some(),
            client.seat() == PlayerId(7)
        );
        assert!(client.state().tick + 4 > state.tick);
    }
    // A downed guest can cross with the host once the stragglers have left.
    let world = app.world_mut();
    for (client, mut stats) in world.query::<(&mut Client, &mut Vitals)>().iter_mut(world) {
        match client.seat() {
            HOST => client
                .into_inner()
                .button(Key(KeyCode::KeyD), Pressed, None),
            PlayerId(7) => stats.health = 0.,
            _ => (),
        }
    }
    for _ in 0..80 {
        app.update();
    }
    assert_eq!(coop::snapshot(app.world_mut()).visit, state.visit);
    for i in 2..7 {
        assert!(coop::leave(app.world_mut(), PlayerId(i)));
    }
    for _ in 0..80 {
        app.update();
    }
    for client in clients.iter(app.world()) {
        assert_ne!(client.state().visit, state.visit);
        assert!(client.avatar().health > 0.);
    }
    assert!(coop::leave(app.world_mut(), PlayerId(7)));
    let world = app.world_mut();
    world
        .query::<&mut Vitals>()
        .single_mut(world)
        .unwrap()
        .health = 0.;
    app.update();
    assert!(coop::snapshot(app.world_mut()).ended);
}

#[test]
#[ignore = "requires the factory pack"]
fn party_waits_for_living_members_and_rejects_old_commands_after_return() {
    use KeyCode::{KeyA, KeyD, KeyZ};
    use rust_remains::input::{Action, Controls};
    let (mut app, mut clients) = factory::<2>(Some(vec2(45., 9.)));
    clients[1].bindings.0.insert(Key(KeyZ), Action::Hover);
    clients[1].button(Key(KeyZ), Pressed, None);
    let entrance = clients[0].state().at;
    let mut old = None;

    // Walk through the east exit and immediately back. Skip one send and
    // deliver queued steps in reverse order to exercise the authority's inbox.
    for key in [KeyD, KeyA] {
        let visit = clients[0].state().visit;
        // Leave one player behind on the way out. Down the lead player
        // on the return leg so the survivor can cross without waiting.
        if key == KeyA {
            let world = app.world_mut();
            for (&id, mut stats) in world.query::<(&PlayerId, &mut Vitals)>().iter_mut(world) {
                if id == HOST {
                    stats.health = 0.;
                }
            }
        }
        clients[0].button(Key(key), Pressed, None);
        let join = if key == KeyD { 84 } else { 1 };
        for step in 1..=160 {
            if step == join {
                clients[1].button(Key(key), Pressed, None);
            }
            for c in &mut clients {
                let seat = c.seat();
                let cmd = c.advance(None);
                if old.is_none() {
                    old = Some(cmd.clone());
                }
                if step % 2 == 0 && step != 6 {
                    for cmd in c.unconfirmed().rev() {
                        coop::submit(app.world_mut(), seat, cmd);
                    }
                }
            }
            app.update();
            if key == KeyA && step <= 2 {
                // The first batch after crossing arrives one tick late.
                // Holding hover must survive the gap without a fresh press.
                let world = app.world_mut();
                let mut keys = world.query::<(&PlayerId, &Controls)>();
                let (_, input) = keys.iter(world).find(|(id, _)| **id == GUEST).unwrap();
                assert!(input.held(Action::Hover) && !input.pressed(Action::Hover));
            }
            let crossed = *app.world().resource::<rust_remains::play::RoomVisit>() != visit;
            if step % 4 == 0 || crossed {
                let state = coop::snapshot(app.world_mut());
                for c in &mut clients {
                    c.receive(state.clone());
                }
            }
            if crossed {
                assert!(step >= join);
                break;
            }
        }
        for c in &mut clients {
            assert!(c.state().actor(HOST).unwrap().health > 0.);
            assert_ne!(c.state().visit, visit);
            assert_eq!(c.unconfirmed().count(), 0);
            assert_eq!(c.player().feet, c.avatar().player().feet);
            c.button(Key(key), Released, None);
        }
    }
    assert_eq!(clients[0].state().at, entrance);
    assert!(!coop::submit(app.world_mut(), HOST, old.as_ref().unwrap()));
}
