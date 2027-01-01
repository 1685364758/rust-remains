//! Disconnected seats retain the same portable components as a room crossing.
use super::*;
use journey::active::{self, PassengerBody};

pub(super) struct Away {
    origin: Option<RoomVisit>,
    body: PassengerBody,
    observing: bool,
}

pub(in crate::play) fn disengage(
    In(id): In<PlayerId>,
    mut journey: ResMut<Journey>,
    mut residents: journey::Residents,
) {
    residents.forget_player(&mut journey, id);
}

pub fn leave(world: &mut World, id: PlayerId) -> bool {
    suspend(world, id);
    world.resource_mut::<Session>().away.remove(&id).is_some()
}

pub fn suspend(world: &mut World, id: PlayerId) -> bool {
    if id == PlayerId::HOST {
        return false;
    }
    let Some(away) = active::for_seat(world, id, |room| {
        room.run_system_cached_with(disengage, id).unwrap();
        let origin =
            (!room.contains_resource::<active::Secondary>()).then(|| RoomVisit(visit(room)));
        let mut body = PassengerBody::take(room, id);
        let mut game = room.resource_mut::<Session>();
        let observing = game.observing(id) != id;
        game.set_spectating(id, false);
        body.release_scene();
        Away {
            origin,
            body,
            observing,
        }
    }) else {
        return false;
    };
    world.resource_mut::<Session>().away.insert(id, away);
    active::retire_empty(world);
    true
}

/// Rejoin the host if the session has moved on. Travelling never revives a player.
pub fn resume(world: &mut World, id: PlayerId) -> bool {
    let mut players = world.query::<(&PlayerId, &Player, &Vitals)>();
    let game = world.resource::<Session>();
    let Some(away) = game.away.get(&id).filter(|_| !game.ended) else {
        return false;
    };
    let room = world.resource::<Room>();
    let crossed = away.origin != Some(RoomVisit(visit(world)));
    let actor = &away.body.player.actor;
    let size = if crossed {
        actor.standing_size(room)
    } else {
        actor.size(room)
    };
    let feet = if !crossed && room.clear_for(actor.feet, size) {
        actor.feet
    } else {
        let alive = players
            .iter(world)
            .filter(|(_, _, stats)| stats.health > 0.);
        let Some((_, anchor, _)) = alive.clone().min_by_key(|(id, ..)| **id) else {
            return false;
        };
        let Some(at) = room.rescue_feet(anchor.feet, size) else {
            return false;
        };
        let occupied = alive
            .map(|(_, p, _)| (p.feet, p.size(room)))
            .collect::<Vec<_>>();
        room.beside_entry(at, size, &occupied)
    };
    let host = world.get::<Vitals>(game.seats[0].unwrap()).unwrap();
    let (finale, difficulty) = (host.alicorn, host.difficulty);
    let Away {
        mut body,
        observing,
        ..
    } = world.resource_mut::<Session>().away.remove(&id).unwrap();
    let player = &mut body.player;
    if player.stats.difficulty != difficulty {
        player.stats.difficulty = difficulty;
        player.stats.recalculate(world.resource());
    }
    finale::sync_form(
        finale,
        &mut player.stats,
        &mut player.bag,
        world.resource(),
        world.resource(),
    );
    if observing && !finale {
        player.stats.resurrect();
        player.sats.refill_for_transition(&player.stats);
    }
    player.actor.teleport(feet);
    player.actor.velocity = Vec2::ZERO;
    player.actor.strike = None;
    player.inbox.restart();
    if crossed {
        player
            .actor
            .enter_room(world.resource::<Room>(), feet, None);
        player.stats.enter_room();
    }
    let entity = body.put(world, None);
    if let Some(local) = world.entity_mut(entity).take::<Client>() {
        let mut client = Client::new(id, snapshot(world));
        client.bindings = local.bindings;
        client.pickups = local.pickups;
        world.entity_mut(entity).insert(client);
    }
    if observing && finale {
        world.resource_mut::<Session>().set_spectating(id, true);
        world
            .entity_mut(entity)
            .insert((bevy::ecs::entity_disabling::Disabled, ColliderDisabled));
    }
    true
}
