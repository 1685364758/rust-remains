//! Wire the two clients to a single simulation for the factory test.
//! This path runs unchanged on desktop, in the browser and in the headless benchmark.
use super::*;

/// Use this plugin for local play. Transport tests install CoopPlugin
/// alone and control packet delivery themselves.
pub fn local_pair(app: &mut App) {
    app.add_plugins(CoopPlugin)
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

#[derive(Resource)]
pub(crate) struct Pair {
    pub clients: [Client; 2],
    pub cursor: [Option<Vec2>; 2],
}

fn connect(In(initial): In<Arc<Snapshot>>, mut commands: Commands) {
    commands.insert_resource(Pair {
        clients: [PlayerId::HOST, GUEST].map(|id| Client::new(id, initial.clone())),
        cursor: default(),
    });
}

fn transmit(
    mut pair: ResMut<Pair>,
    visit: Res<RoomVisit>,
    mut seats: Query<(&PlayerId, &mut Inbox)>,
) {
    let Pair { clients, cursor } = &mut *pair;
    for (id, mut inbox) in &mut seats {
        let index = id.0 as usize;
        let client = &mut clients[index];
        if client.advance(cursor[index]).number.is_multiple_of(BATCH) {
            for input in client.recent() {
                inbox.accept(*visit, input);
            }
        }
    }
}

fn snapshot_due(pair: Res<Pair>, game: Res<Session>) -> bool {
    let last = pair.clients[0].state();
    game.ended || game.visit != last.visit || game.tick - last.tick >= 2 * BATCH
}

fn acknowledge(In(state): In<Arc<Snapshot>>, mut pair: ResMut<Pair>) {
    if state.visit != pair.clients[0].state().visit {
        pair.cursor = default();
    }
    for client in &mut pair.clients {
        client.receive(state.clone());
    }
}
