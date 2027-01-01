//! Wire the two clients to a single simulation for the factory test.
//! This path runs unchanged in the desktop app and the headless benchmark.
use super::*;

/// Use this plugin for local play. Transport tests install CoopPlugin
/// alone and control packet delivery themselves.
pub fn local_pair(app: &mut App) {
    app.add_plugins(CoopPlugin)
        .add_systems(PostStartup, connect)
        .add_systems(FixedFirst, transmit)
        .add_systems(FixedLast, acknowledge.after(finish_step));
}

#[derive(Resource)]
pub(crate) struct Pair {
    pub clients: [Client; 2],
    pub cursor: [Option<Vec2>; 2],
}

fn connect(world: &mut World) {
    let initial = snapshot(world);
    world.insert_resource(Pair {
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

fn acknowledge(world: &mut World) {
    let pair = world.resource::<Pair>();
    let last = pair.clients[0].state();
    let game = world.resource::<Session>();
    let changed = last.visit != game.visit;
    if !changed && game.tick - last.tick < 2 * BATCH && !game.ended {
        return;
    }
    let state = snapshot(world);
    let mut pair = world.resource_mut::<Pair>();
    for client in &mut pair.clients {
        client.receive(state.clone());
    }
    if changed {
        pair.cursor = default();
    }
}
