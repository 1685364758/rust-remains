#![cfg(feature = "physics")]
use bevy::{input::ButtonState::*, prelude::*};
use rust_remains::{
    content::Pack,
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

fn factory(start: Option<Vec2>) -> (App, [Client; 2]) {
    let pack = Pack::game(concat!(env!("CARGO_MANIFEST_DIR"), "/.build/play")).unwrap();
    let books: BTreeMap<String, Library> = pack.decode("libraries").unwrap();
    let (journey, mut room) = coop::factory(&books["random_plant"], 17).unwrap();
    if let Some(at) = start {
        let spawn = room
            .objects
            .iter_mut()
            .find(|o| o.kind == rust_remains::room::Kind::Spawn)
            .unwrap();
        spawn.center = at.to_array();
    }
    let mut app = super::simulation(&pack);
    app.insert_resource(journey)
        .insert_resource(room)
        .insert_resource(Loadout::SkipTraining)
        .add_plugins((PlayPlugin, CreaturePlugin, CoopPlugin));
    app.finish();
    app.cleanup();
    app.update();
    let snapshot = coop::snapshot(app.world_mut());
    (
        app,
        [
            Client::new(HOST, snapshot.clone()),
            Client::new(GUEST, snapshot),
        ],
    )
}

fn advance(app: &mut App, clients: &mut [Client; 2], aim: Vec2, steps: usize) {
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
    let (mut app, mut clients) = factory(None);
    let origin = clients[0].player().feet;
    assert_ne!(clients[1].player().feet, origin);
    let aim = origin + vec2(9., 1.);
    // Wait for the initial draw, then reload both weapons.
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
    assert!(now.actor(GUEST).player().feet.x > early.x);
    assert_eq!(now.actor(HOST).player().feet.x, origin.x);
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
    assert!(kicks.actors.iter().all(|p| p.player().strike.is_some()));
    advance(&mut app, &mut clients, aim, 110);
    let ammo = |world: &mut World| {
        let state = coop::snapshot(world);
        [HOST, GUEST].map(|id| state.actor(id).loaded)
    };
    let before = ammo(app.world_mut());
    assert!(before[1] > 0, "ammo {before:?}");
    clients[1].button(Mouse(MouseButton::Left), Pressed, Some(aim));
    let click = clients[1].advance(Some(aim)).clone();
    assert!(coop::submit(app.world_mut(), GUEST, &click));
    assert!(!coop::submit(app.world_mut(), GUEST, &click));
    coop::submit(app.world_mut(), HOST, clients[0].advance(Some(aim)));
    app.update();
    clients[1].button(Mouse(MouseButton::Left), Released, Some(aim));
    advance(&mut app, &mut clients, aim, 20);
    assert!(!coop::submit(app.world_mut(), GUEST, &click));
    assert_eq!(ammo(app.world_mut()), [before[0], before[1] - 1]);
}

#[test]
#[ignore = "requires the factory pack"]
fn party_waits_for_living_members_and_rejects_old_commands_after_return() {
    use KeyCode::{KeyA, KeyD, KeyZ};
    use rust_remains::input::{Action, Controls};
    let (mut app, mut clients) = factory(Some(vec2(45., 9.)));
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
            assert!(c.state().actor(HOST).health > 0.);
            assert_ne!(c.state().visit, visit);
            assert_eq!(c.unconfirmed().count(), 0);
            assert_eq!(c.player().feet, c.state().actor(c.seat()).player().feet);
            c.button(Key(key), Released, None);
        }
    }
    assert_eq!(clients[0].state().at, entrance);
    assert!(!coop::submit(app.world_mut(), HOST, old.as_ref().unwrap()));
}
