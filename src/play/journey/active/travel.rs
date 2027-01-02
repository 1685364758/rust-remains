//! One active expedition and any occupied camps. Travel between them runs
//! after ordinary crossings. Camp names never stand in for a room key.
use super::*;
use crate::play::save::{Atlas, travel::Landing};

pub(super) fn install(app: &mut App) {
    app.add_systems(
        FixedLast,
        move_guests
            .after(settle)
            .before(share_experience)
            .in_set(RoomTransition)
            .in_set(coop::Authority::Campaign)
            .run_if(|land: Res<Journey>| !land.campaign.guest_travel.is_empty()),
    );
}

fn host_stats(world: &World) -> &Vitals {
    world
        .get::<Vitals>(world.resource::<coop::Session>().seats[0].unwrap())
        .unwrap()
}

/// The campaign is on loan from the expedition. Keep the camp's own
/// exploration for its next visit, independent of each player's Vision.
#[derive(Resource)]
pub(in crate::play) struct Camp {
    pub(in crate::play) vision: vision::Vision,
    entrance: (RoomKey, Vec2),
}

fn open_camp(main: &mut World, id: &str) -> Result<World, String> {
    let Landing {
        journey,
        room,
        vision,
        drops,
        player,
        ..
    } = main.resource_scope(|main, mut journey: Mut<Journey>| {
        main.resource::<Atlas>().prepare_camp(
            id,
            &mut journey.campaign,
            host_stats(main),
            main.resource(),
            main.resource(),
        )
    })?;
    let mut camp = simulate_room(main, journey.scene.at);
    camp.init_resource::<Rooms>();
    camp.insert_resource(Camp {
        vision,
        entrance: (journey.scene.at, player.feet),
    });
    camp.insert_resource(journey);
    camp.insert_resource(room);
    let tick = coop::tick(main) + 1;
    in_room(main, &mut camp, |world| {
        world.run_system_cached_with(start, tick).unwrap();
        loot::restore_floor(&mut world.commands(), drops);
        world.flush();
    });
    Ok(camp)
}

fn park_camp(main: &mut World, id: &str, camp: &mut World) -> Result<(), String> {
    let difficulty = host_stats(main).difficulty;
    in_room(main, camp, |world| {
        retire_empty(world);
        world.run_system_cached_with(sleep, None).unwrap();
        let room = world.remove_resource::<Room>().unwrap();
        world.resource_scope(|world, mut journey: Mut<Journey>| {
            let key = journey.scene.at;
            journey.region.rooms.insert(key, room);
            world.resource::<Atlas>().park_camp(
                id,
                &mut journey,
                &world.resource::<Camp>().vision,
                difficulty,
            )
        })
    })
}

// A camp has no permanent host. Move its map clock to a room with a
// participant before ticking again. The new room keeps all its live bodies.
fn anchor(main: &mut World, camp: &mut World, key: RoomKey) {
    let mut rooms = camp.remove_resource::<Rooms>().unwrap();
    let mut next = rooms.live.remove(&key).unwrap();
    let previous = camp.resource::<Journey>().scene.at;
    switch_scene(camp, &mut next);
    lend::<Camp>(camp, &mut next);
    std::mem::swap(camp, &mut next);
    rooms.live.insert(previous, next);
    in_room(main, camp, |land| rooms.sleep_vacant(land));
    camp.insert_resource(rooms);
}

pub(super) fn close_empty(main: &mut World, rooms: &mut Rooms) {
    rooms.camps.retain(|id, camp| {
        if occupied(camp) {
            return true;
        }
        if let Some((&at, _)) = camp
            .resource::<Rooms>()
            .live
            .iter()
            .find(|(_, room)| occupied(room))
        {
            anchor(main, camp, at);
            return true;
        }
        if let Err(error) = park_camp(main, id, camp) {
            warn!("Unable to retain camp {id}: {error}");
        }
        false
    });
}

fn arrive(world: &mut World, mut body: PassengerBody, feet: Vec2, via: &LandEntry) {
    let room = world.resource::<Room>();
    via.arrive_actor(
        room.base,
        body.downed.is_some(),
        &mut body.player.stats,
        &mut body.player.bag,
        &mut body.player.sats,
        world.resource(),
        world.resource(),
    );
    body.release_scene();
    body.combat = 0.;
    body.player.actor = Player::new(feet);
    body.player.inbox.cross_room();
    body.player.vision = default();
    body.player.vision.enter(
        room,
        world.resource::<Journey>().scene.at,
        &body.player.actor,
    );
    body.put(world, None);
}

fn destination(main: &World) -> (RoomKey, Vec2) {
    let land = main.resource::<Journey>();
    land.recall_point(main.resource()).unwrap_or_else(|| {
        let entity = main.resource::<coop::Session>().seats[0].unwrap();
        (land.scene.at, main.get::<Player>(entity).unwrap().feet)
    })
}

fn move_guests(main: &mut World) {
    let mut requests = std::mem::take(&mut main.resource_mut::<Journey>().campaign.guest_travel);
    requests.sort_by_key(|t| t.0);
    requests.dedup_by_key(|t| t.0);
    for (id, target, via) in requests.drain(..) {
        if let Err(error) = move_one(main, id, &target, &via) {
            warn!("Travel to {target} refused for {id:?}: {error}");
        }
    }
    main.resource_mut::<Journey>().campaign.guest_travel = requests;
}

fn move_one(main: &mut World, id: PlayerId, target: &str, via: &LandEntry) -> Result<(), String> {
    let source = coop::with_player(main, id, |world, _| world.resource::<Room>().region.clone())
        .ok_or("absent player")?;
    let host_region = &main.resource::<Room>().region;
    let atlas = main.resource::<Atlas>();
    if !atlas.guest_destination(
        target,
        &source,
        host_region,
        main.resource(),
        main.resource(),
    ) {
        coop::with_player(main, id, |world, entity| {
            world
                .get_mut::<Focus>(entity)
                .unwrap()
                .notify("info/coopTravel");
        });
        return Ok(());
    }
    if target != host_region && !main.resource::<Rooms>().camps.contains_key(target) {
        let camp = open_camp(main, target)?;
        main.resource_mut::<Rooms>()
            .camps
            .insert(target.into(), camp);
    }
    let body = coop::with_player(main, id, |world, entity| {
        if *via == LandEntry::ReturnRune {
            let (base, rune) = world.resource::<Atlas>().rune_target(
                world.resource(),
                &source,
                world.get::<Inventory>(entity).unwrap(),
                world.resource(),
            )?;
            if base != target
                || !world
                    .get_mut::<Inventory>(entity)
                    .unwrap()
                    .consume_one(rune)
            {
                return Err("invalid return rune");
            }
        }
        world.run_system_cached_with(coop::disengage, id).unwrap();
        Ok(PassengerBody::take(world, id))
    })
    .unwrap()?;
    main.resource_scope(|main, mut rooms: Mut<Rooms>| {
        if let Some(camp) = rooms.camps.get_mut(target) {
            in_room(main, camp, |camp| {
                let (at, feet) = camp.resource::<Camp>().entrance;
                camp.resource_scope(|main, mut rooms: Mut<Rooms>| {
                    rooms.visit(main, at, |room| arrive(room, body, feet, via));
                });
            });
        } else {
            let (to, feet) = destination(main);
            rooms.visit(main, to, |world| arrive(world, body, feet, via));
        }
        rooms.sleep_vacant(main);
        close_empty(main, &mut rooms);
    });
    Ok(())
}

struct Occupants {
    at: RoomKey,
    bindings: Bindings,
    guests: Vec<PassengerBody>,
}

#[derive(Resource)]
struct Departure {
    from: String,
    stay: bool,
    via: LandEntry,
    source: Vec<Occupants>,
    waiting: Vec<Occupants>,
}

fn gather(world: &mut World) -> Vec<Occupants> {
    let mut groups = Vec::new();
    let mut collect = |room: &mut World| {
        let guests = take_guests(room);
        if !guests.is_empty() {
            groups.push(Occupants {
                at: room.resource::<Journey>().scene.at,
                bindings: Bindings::capture(room),
                guests,
            });
        }
    };
    collect(world);
    for mut other in std::mem::take(&mut world.resource_mut::<Rooms>().live).into_values() {
        collect(&mut other);
    }
    groups
}

fn restore(world: &mut World, groups: Vec<Occupants>) {
    world.resource_scope(|main, mut rooms: Mut<Rooms>| {
        for group in groups {
            rooms.visit(main, group.at, |room| {
                group.bindings.restore(room, group.guests)
            });
        }
    });
}

pub(in crate::play) fn depart_host(main: &mut World, target: &str, via: LandEntry) {
    let from = main.resource::<Room>().region.clone();
    let stay = main
        .resource::<PipData>()
        .destinations
        .iter()
        .any(|d| d.id == from && d.base && d.revisit);
    let source = gather(main);
    let waiting = main
        .resource_mut::<Rooms>()
        .camps
        .remove(target)
        .map(|mut camp| gather(&mut camp))
        .unwrap_or_default();
    main.insert_resource(Departure {
        from,
        stay,
        via,
        source,
        waiting,
    });
}

pub(in crate::play) fn arrive_host(main: &mut World) {
    let Departure {
        from,
        stay,
        via,
        mut source,
        waiting,
    } = main.remove_resource::<Departure>().unwrap();
    if stay && !source.is_empty() {
        match open_camp(main, &from) {
            Ok(mut camp) => {
                in_room(main, &mut camp, |camp| {
                    restore(camp, std::mem::take(&mut source))
                });
                main.resource_mut::<Rooms>().camps.insert(from, camp);
            }
            Err(error) => warn!("Unable to reopen {from}: {error}"),
        }
    }
    let host = main.resource::<coop::Session>().seats[0].unwrap();
    let feet = main.get::<Player>(host).unwrap().feet;
    for body in source.into_iter().flat_map(|group| group.guests) {
        arrive(main, body, feet, &via);
    }
    restore(main, waiting);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "../../../../tests/unit/play/journey/party.rs"]
mod tests;
