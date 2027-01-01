//! Temporarily remove the guest's body from combat. The transport owns
//! the reconnect deadline and authenticates the new connection.
use super::*;

pub(super) struct Away {
    visit: RoomVisit,
    actor: Player,
    bag: Inventory,
    stats: Vitals,
    sats: sats::Sats,
    local: Option<(Bindings, crate::options::PickupFilter)>,
}

fn detach(
    In(id): In<PlayerId>,
    mut session: ResMut<Session>,
    mut journey: ResMut<Journey>,
    mut residents: journey::Residents,
) -> Option<Entity> {
    if id == PlayerId::HOST {
        return None;
    }
    let entity = session.seats.get_mut(id.0 as usize)?.take()?;
    residents.forget_player(&mut journey, id);
    Some(entity)
}

/// Retire an active or disconnected guest between simulation steps.
pub fn leave(world: &mut World, id: PlayerId) -> bool {
    match world.run_system_cached_with(detach, id).unwrap() {
        Some(entity) => world.despawn(entity),
        None => world.resource_mut::<Session>().away.remove(&id).is_some(),
    }
}

pub fn suspend(world: &mut World, id: PlayerId) -> bool {
    let Some(entity) = world.run_system_cached_with(detach, id).unwrap() else {
        return false;
    };
    let visit = *world.resource::<RoomVisit>();
    let mut guest = world.entity_mut(entity);
    let local = guest.take::<Client>().map(|c| (c.bindings, c.pickups));
    let (actor, bag, stats, mut sats) = guest
        .take::<(Player, Inventory, Vitals, sats::Sats)>()
        .unwrap();
    sats.clear();
    guest.despawn();
    world.resource_mut::<Session>().away.insert(
        id,
        Away {
            visit,
            actor,
            bag,
            stats,
            sats,
            local,
        },
    );
    true
}

/// Restore from the authority's retained components, never from a client save.
pub fn resume(world: &mut World, id: PlayerId) -> bool {
    let mut players = world.query::<(&PlayerId, &Player, &Vitals)>();
    let game = world.resource::<Session>();
    let Some(away) = game.away.get(&id).filter(|_| !game.ended) else {
        return false;
    };
    let room = world.resource::<Room>();
    let crossed = away.visit != game.visit;
    let size = if crossed {
        away.actor.standing_size(room)
    } else {
        away.actor.size(room)
    };
    let feet = if !crossed && room.clear_for(away.actor.feet, size) {
        away.actor.feet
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
    let Away {
        mut actor,
        bag,
        mut stats,
        sats,
        local,
        ..
    } = world.resource_mut::<Session>().away.remove(&id).unwrap();
    let down = stats.health <= 0.;
    actor.teleport(feet);
    actor.velocity = Vec2::ZERO;
    actor.strike = None;
    if crossed {
        actor.enter_room(world.resource::<Room>(), feet, None);
        stats.enter_room();
    }
    let body = player_body(world.resource::<Room>(), actor, bag, stats);
    let mut guest = world.spawn((id, crate::RemotePlayer, Inbox::default(), body));
    guest.insert(sats);
    let entity = guest.id();
    if down && crossed {
        world
            .run_system_cached_with(revive, (entity, feet))
            .unwrap();
    } else if down {
        guest.insert(Downed);
    }
    world.resource_mut::<Session>().seats[id.0 as usize] = Some(entity);
    if let Some((bindings, pickups)) = local {
        let mut client = Client::new(id, snapshot(world));
        client.bindings = bindings;
        client.pickups = pickups;
        world.entity_mut(entity).insert(client);
    }
    true
}

fn revive(
    In((entity, at)): In<(Entity, Vec2)>,
    mut players: Query<journey::Passenger>,
    room: Res<Room>,
    pip: Res<crate::pip_data::PipData>,
    mut sounds: MessageWriter<Cue>,
) {
    let mut player = players.get_mut(entity).unwrap();
    player.rejoin(&room, at);
    player.revive(&pip, &mut sounds);
}
