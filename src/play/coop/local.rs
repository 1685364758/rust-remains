//! In-process clients share the same authority, on desktop or in a headless test.
use super::*;

/// Tests that control delivery themselves can install just CoopPlugin.
pub fn local_players(players: usize) -> impl Plugin {
    move |app: &mut App| {
        app.add_plugins(CoopPlugin { players })
            .add_systems(PostStartup, capture.pipe(connect))
            .add_systems(FixedFirst, transmit)
            .add_systems(
                FixedLast,
                capture
                    .pipe(acknowledge)
                    .run_if(snapshot_due)
                    .after(finish_step),
            );
    }
}

fn connect(
    In(initial): In<Arc<Snapshot>>,
    mut commands: Commands,
    players: Query<(Entity, &PlayerId), With<Inbox>>,
) {
    for (entity, &id) in &players {
        commands
            .entity(entity)
            .insert(Client::new(id, initial.clone()));
    }
}

fn transmit(visit: Res<RoomVisit>, mut seats: Query<(&mut Client, &mut Inbox)>) {
    for (mut client, mut inbox) in &mut seats {
        let cursor = client.cursor;
        if client.advance(cursor).number.is_multiple_of(BATCH) {
            for input in client.recent() {
                inbox.accept(*visit, input);
            }
        }
    }
}

fn snapshot_due(host: crate::LocalActor<&Client>, game: Res<Session>) -> bool {
    let last = host.state();
    game.ended || game.visit != last.visit || game.tick - last.tick >= 2 * BATCH
}

fn acknowledge(In(state): In<Arc<Snapshot>>, mut clients: Query<&mut Client>) {
    for mut client in &mut clients {
        client.receive(state.clone());
    }
}
