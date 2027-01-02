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
        coop::advance(app);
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
        coop::advance(&mut app);
    }
    for client in &mut clients {
        client.advance(Some(aim));
        for cmd in client.recent() {
            coop::submit(app.world_mut(), client.seat(), cmd);
        }
    }
    coop::advance(&mut app);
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
    coop::advance(&mut app);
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
        coop::advance(&mut app);
    }
    assert_eq!(guest.unconfirmed().count(), 64);
    for cmd in guest.recent() {
        assert!(coop::submit(app.world_mut(), GUEST, cmd));
    }
    for _ in 0..6 {
        coop::advance(&mut app);
    }
    guest.receive(coop::snapshot(app.world_mut()));
    assert_eq!(guest.unconfirmed().count(), 0);
    assert!(guest.player().strike.is_none());
    guest.button(Key(KeyCode::KeyF), Pressed, None);
    assert!(coop::submit(app.world_mut(), GUEST, guest.advance(None)));
    coop::advance(&mut app);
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
    coop::advance(&mut app);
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
        coop::advance(&mut app);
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
    assert_eq!(
        stats.health, 0.,
        "a new room must not skip the revive timer"
    );
    assert_eq!(guest.state().visit.0, arrived);
    assert!(coop::suspend(world, GUEST));
    assert!(coop::leave(world, GUEST));
    assert!(!coop::resume(world, GUEST));
}

#[test]
#[ignore = "requires the factory pack"]
fn local_party_keeps_input_identity_after_a_departure() {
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
        coop::advance(&mut app);
    }
    let mut last = clients
        .iter_mut(app.world_mut())
        .find(|c| c.seat() == PlayerId(7))
        .unwrap();
    last.button(Key(KeyCode::KeyF), Pressed, None);
    last.button(Key(KeyCode::KeyF), Released, None);
    for _ in 0..8 {
        coop::advance(&mut app);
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
}

#[test]
#[ignore = "requires the factory pack"]
fn one_player_can_leave_and_return_while_the_other_keeps_their_input_stream() {
    use KeyCode::{KeyA, KeyD};
    for traveller in [GUEST, HOST] {
        let (mut app, mut clients) = factory::<2>(Some(vec2(45., 9.)));
        let idx = traveller.0 as usize;
        let entrance = clients[0].state().at;
        let mut old = None;
        for key in [KeyD, KeyA] {
            clients[idx].button(Key(key), Pressed, None);
            let departing = clients[idx].state().at;
            for _ in 0..180 {
                for c in &mut clients {
                    let seat = c.seat();
                    let cmd = c.advance(None);
                    if seat == traveller {
                        old.get_or_insert_with(|| cmd.clone());
                    }
                    assert!(
                        coop::submit(app.world_mut(), seat, cmd),
                        "seat {seat:?} on tick {} while {traveller:?} presses {key:?}",
                        coop::tick(app.world())
                    );
                }
                coop::advance(&mut app);
                for c in &mut clients {
                    let snapshot = coop::snapshot_for(app.world_mut(), c.seat()).unwrap();
                    c.receive(snapshot);
                }
                assert_eq!(clients[1 - idx].state().at, entrance);
                if clients[idx].state().at != departing {
                    break;
                }
            }
            assert_ne!(clients[idx].state().at, departing);
            assert!(!coop::submit(
                app.world_mut(),
                traveller,
                old.as_ref().unwrap()
            ));
            clients[idx].button(Key(key), Released, None);
            if key == KeyD {
                assert!(clients[0].state().actor(GUEST).is_none());
                assert!(clients[1].state().actor(HOST).is_none());
            }
        }
        assert_eq!(clients[idx].state().at, entrance);
        assert!(clients[0].state().actor(GUEST).is_some());
        assert!(clients[1].state().actor(HOST).is_some());
    }
}

#[test]
#[ignore = "requires the factory pack"]
fn divided_party_runs_once_per_tick_and_shares_each_reward_once() {
    use rust_remains::play::Experience;
    let mut app = scene(None, CoopPlugin { players: 8 });
    let world = app.world_mut();
    assert_eq!(coop::position_party(world).unwrap(), 8);
    let ids = std::array::from_fn::<_, 8, _>(|i| PlayerId(i as u32));
    let xp = |world: &mut World| {
        ids.map(|id| {
            coop::with_player(world, id, |w, e| w.get::<Vitals>(e).unwrap().progress.xp).unwrap()
        })
    };
    let before = xp(world);
    for id in [HOST, GUEST, PlayerId(7)] {
        coop::with_player(world, id, |w, _| {
            w.write_message(Experience {
                amount: 10,
                center: None,
            });
        })
        .unwrap();
    }
    for _ in 0..8 {
        coop::advance(&mut app);
    }
    let world = app.world_mut();
    let earned = xp(world);
    assert_eq!(earned, before.map(|old| old + 30));
    let mut active = std::collections::BTreeSet::new();
    for id in ids {
        let state = coop::snapshot_for(world, id).unwrap();
        assert!(active.insert(state.at));
        assert_eq!(state.tick, coop::tick(world));
        assert!(state.actor(id).is_some());
    }
    assert!(coop::suspend(world, GUEST));
    assert!(coop::snapshot_for(world, GUEST).is_none());
    assert!(coop::resume(world, GUEST));
    assert_eq!(xp(world), earned);
}

#[test]
#[ignore = "requires the factory pack"]
fn crossing_does_not_cancel_a_teammates_reload_or_revive_them() {
    let (mut app, mut clients) = factory::<3>(Some(vec2(45., 9.)));
    let origin = clients[0].state().at;
    let aim = vec2(48., 10.);
    advance(&mut app, &mut clients, aim, 144);
    for state in [Pressed, Released] {
        clients[1].button(Key(KeyCode::KeyR), state, None);
    }
    let down = PlayerId(2);
    coop::with_player(app.world_mut(), down, |w, e| {
        w.get_mut::<Vitals>(e).unwrap().health = 0.
    })
    .unwrap();
    clients[0].button(Key(KeyCode::KeyD), Pressed, None);
    for _ in 0..108 {
        advance(&mut app, &mut clients, aim, 1);
        let snapshot = coop::snapshot(app.world_mut());
        if snapshot.at != origin {
            break;
        }
    }
    clients[0].button(Key(KeyCode::KeyD), Released, None);
    assert_ne!(coop::snapshot(app.world_mut()).at, origin);
    for _ in 0..170 {
        coop::advance(&mut app);
    }
    let room = coop::snapshot_for(app.world_mut(), GUEST).unwrap();
    assert_eq!(room.at, origin);
    assert!(room.actor(GUEST).unwrap().loaded > 0);
    assert_eq!(room.actor(down).unwrap().health, 0.);
    for _ in 0..690 {
        coop::advance(&mut app);
    }
    let room = coop::snapshot_for(app.world_mut(), down).unwrap();
    assert_eq!(room.at, origin);
    assert!(room.actor(down).unwrap().health > 0.);
}
