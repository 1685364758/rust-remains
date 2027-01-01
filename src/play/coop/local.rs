//! In-process clients share the same authority, on desktop or in a headless test.
use super::*;

/// Tests that control delivery themselves can install just CoopPlugin.
pub fn local_players(players: usize) -> impl Plugin {
    move |app: &mut App| {
        app.add_plugins(CoopPlugin { players })
            .add_systems(PostStartup, capture.pipe(connect));
        install(app);
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(FixedFirst, transmit).add_systems(
        FixedLast,
        capture
            .pipe(acknowledge)
            .run_if(snapshot_due)
            .after(finish_step),
    );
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

fn transmit(mut seats: Query<(&mut Client, &mut Inbox)>) {
    for (mut client, mut inbox) in &mut seats {
        let cursor = client.cursor;
        if client.advance(cursor).number.is_multiple_of(BATCH) {
            for input in client.recent() {
                inbox.accept(input);
            }
        }
    }
}

fn snapshot_due(clients: Query<(&Client, &Inbox)>, game: Res<Session>) -> bool {
    clients.iter().any(|(client, inbox)| {
        game.ended
            || inbox.visit != client.avatar().visit
            || game.tick - client.state().tick >= 2 * BATCH
    })
}

fn acknowledge(
    In(state): In<Arc<Snapshot>>,
    mut clients: Query<&mut Client>,
    handover: Option<Res<journey::active::Handover>>,
) {
    for mut client in &mut clients {
        if client.seat() != PlayerId::HOST || !handover.as_ref().is_some_and(|p| p.pending()) {
            client.receive(state.clone());
        }
    }
}
