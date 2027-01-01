//! Each occupied room has its own entities, solver and fixed schedules. The
//! expedition and its data visit each room in turn, never two copies of them.
use super::*;
use crate::{creature::CreatureData, pip_data::PipData, pulse::PulseData};
use bevy::{app::FixedMain, input::InputPlugin};

#[derive(Resource)]
pub(in crate::play) struct Secondary;

#[derive(Resource, Default)]
pub(crate) struct Rooms {
    pub(in crate::play) live: BTreeMap<RoomKey, World>,
    #[cfg(feature = "client")]
    pub(in crate::play) camps: BTreeMap<String, World>,
}

mod script;
#[cfg(feature = "client")]
mod travel;
#[cfg(feature = "client")]
pub(in crate::play) use travel::{Camp, arrive_host, depart_host};

impl Rooms {
    #[cfg(feature = "client")]
    pub(in crate::play) fn add_seat(&mut self) {
        for room in self.worlds_mut() {
            room.resource_mut::<coop::Session>().seats.push(None);
            if let Some(mut nested) = room.get_resource_mut::<Rooms>() {
                nested.add_seat();
            }
        }
    }

    /// Input and local views need only the player component, not a scene swap.
    pub(crate) fn component<C: Component<Mutability = bevy::ecs::component::Mutable>>(
        &mut self,
        id: PlayerId,
    ) -> Option<Mut<'_, C>> {
        self.worlds_mut().find_map(|world| {
            if let Some(entity) = world.resource::<coop::Session>().seats[id.0 as usize] {
                return world.get_mut(entity);
            }
            world
                .get_resource_mut::<Rooms>()?
                .into_inner()
                .component(id)
        })
    }

    fn empty(&self) -> bool {
        self.worlds().next().is_none()
    }

    fn worlds(&self) -> impl Iterator<Item = &World> {
        let worlds = self.live.values();
        #[cfg(feature = "client")]
        let worlds = worlds.chain(self.camps.values());
        worlds
    }

    fn worlds_mut(&mut self) -> impl Iterator<Item = &mut World> {
        let worlds = self.live.values_mut();
        #[cfg(feature = "client")]
        let worlds = worlds.chain(self.camps.values_mut());
        worlds
    }
}

pub(in crate::play) fn install(app: &mut App) {
    use coop::Authority::{Campaign, Land};
    app.configure_sets(
        FixedFirst,
        Campaign.run_if(not(resource_exists::<Secondary>)),
    )
    .configure_sets(
        FixedUpdate,
        Campaign.run_if(not(resource_exists::<Secondary>)),
    )
    .configure_sets(
        FixedLast,
        (
            Land.run_if(resource_exists::<Rooms>),
            Campaign.run_if(not(resource_exists::<Secondary>)),
        ),
    )
    .add_systems(
        FixedUpdate,
        script::dispatch
            .in_set(Campaign)
            .after(StoryStep)
            .before(events::commands)
            .run_if(script::pending),
    );
    // MessageReader keeps a copy for other readers. Only requests written
    // after this step of the timeline may follow the host to the next room.
    app.add_systems(
        FixedUpdate,
        script::consumed
            .in_set(Campaign)
            .in_set(StoryStep)
            .after(crate::story::play)
            .run_if(resource_exists::<Handover>)
            .run_if(resource_exists::<crate::story::Content>),
    );
    #[cfg(feature = "client")]
    travel::install(app);
    app.add_systems(
        FixedLast,
        (
            transmit_form
                .before(step)
                .run_if(on_message::<StoryCommand>),
            rejoin_observers
                .after(health::award)
                .run_if(|session: Option<Res<coop::Session>>| {
                    session.is_some_and(|s| s.watching != 0)
                }),
            share_experience
                .after(quests::resolve)
                .after(settle)
                .before(health::award),
        )
            .in_set(Campaign),
    );
    app.add_systems(
        FixedLast,
        step.in_set(Land)
            .after(transfer::collect_exits)
            .before(offscreen::step)
            .run_if(|rooms: Option<Res<Rooms>>| rooms.is_some_and(|r| !r.empty())),
    )
    .add_systems(
        FixedLast,
        settle
            .after(cross)
            .in_set(RoomTransition)
            .before(health::award)
            .in_set(Land)
            .run_if(|journey: Res<Journey>| {
                !journey.transits.is_empty() || journey.traffic.pending()
            }),
    );
}

fn simulate_room(count: usize, at: RoomKey) -> World {
    let mut app = App::new();
    app.insert_resource(Secondary);
    app.add_plugins((
        MinimalPlugins,
        InputPlugin,
        TransformPlugin,
        crate::SimulationPlugin,
        PlayPlugin,
        crate::creature::CreaturePlugin,
    ));
    coop::install_room(&mut app, count);
    crate::story::install_simulation(&mut app);
    #[cfg(feature = "client")]
    crate::pip::shortcut::install(&mut app);
    // The initial population comes from activate(), even if this room
    // later runs the authority's main schedule.
    app.world_mut()
        .resource_mut::<bevy::app::MainScheduleOrder>()
        .startup_labels
        .clear();
    #[cfg(feature = "client")]
    crate::play::save::install_travel(&mut app);
    app.world_mut().resource_mut::<Journey>().scene.at = at;
    #[cfg(feature = "client")]
    let _ = app.world_mut().query::<ActiveProp>();
    app.finish();
    app.cleanup();
    std::mem::take(app.world_mut())
}

impl Room {
    fn test_entry(&self, to: RoomKey, size: Vec2) -> Option<Passage> {
        let middle = vec2(self.columns as f32, self.rows as f32) * 0.5;
        let feet = self.nearest_feet(middle, |p| {
            self.floor_below(p, size, 1.)
                .filter(|&f| self.clear_for(f, size))
        })?;
        Some(Passage {
            to,
            feet,
            arrival: Arrival::Script,
        })
    }

    pub(super) fn guarded_entry(&self) -> bool {
        self.trial.is_some() || self.objects.iter().any(|obj| obj.boss_role())
    }
}

fn lend<T: Resource>(from: &mut World, to: &mut World) {
    if let Some(value) = from.remove_resource::<T>() {
        to.insert_resource(value);
    }
}

fn switch_scene(from: &mut World, to: &mut World) {
    let room = from.remove_resource::<Room>().unwrap();
    let next = {
        let land = &mut *from.resource_mut::<Journey>();
        let local = &mut *to.resource_mut::<Journey>();
        land.region.rooms.insert(land.scene.at, room);
        let next = land.region.rooms.remove(&local.scene.at).unwrap();
        std::mem::swap(&mut land.scene, &mut local.scene);
        std::mem::swap(land, local);
        next
    };
    to.insert_resource(next);
}

fn lend_assets(from: &mut World, to: &mut World) {
    lend::<crate::story::Content>(from, to);
    lend::<Catalog>(from, to);
    lend::<PipData>(from, to);
    #[cfg(feature = "client")]
    {
        lend::<crate::play::save::Atlas>(from, to);
        lend::<crate::inventory::quick::QuickItems>(from, to);
    }
    lend::<CreatureData>(from, to);
    lend::<PulseData>(from, to);
    lend::<LootRolls>(from, to);
    lend::<crate::room::picking::Silhouettes>(from, to);
}

fn in_room<T>(main: &mut World, other: &mut World, run: impl FnOnce(&mut World) -> T) -> T {
    // A camp owns its map and its own occupied rooms. Only the campaign
    // travels to it. A room within that map borrows the map as well.
    #[cfg(feature = "client")]
    let different_land = other.contains_resource::<Camp>();
    let switch = |from: &mut World, to: &mut World| {
        lend_assets(from, to);
        #[cfg(feature = "client")]
        if different_land {
            from.resource_mut::<Journey>()
                .swap_campaign(&mut to.resource_mut::<Journey>());
            return;
        }
        switch_scene(from, to);
    };
    switch(main, other);
    let result = run(other);
    switch(other, main);
    result
}

fn relay<M: Message>(from: &mut World, to: &mut World) {
    let mut messages = from.resource_mut::<Messages<M>>();
    if !messages.is_empty() {
        to.write_message_batch(messages.drain());
    }
}

fn transmit_form(mut events: MessageReader<StoryCommand>, mut rooms: ResMut<Rooms>) {
    for event in events.read() {
        if let StoryCommand::Alicorn(active) = event {
            for room in rooms.worlds_mut() {
                if let Some(mut nested) = room.get_resource_mut::<Rooms>() {
                    for child in nested.live.values_mut() {
                        child.write_message(StoryCommand::Alicorn(*active));
                    }
                }
                room.write_message(StoryCommand::Alicorn(*active));
            }
        }
    }
}

fn rejoin_observers(world: &mut World) {
    if world.resource::<StoryState>().game_over() {
        return;
    }
    let game = world.resource::<coop::Session>();
    let host = game.seats[0].unwrap();
    if world.get::<Vitals>(host).unwrap().alicorn {
        return;
    }
    let mut watching = game.watching;
    let feet = world.get::<Player>(host).unwrap().feet;
    while watching != 0 {
        let id = PlayerId(watching.trailing_zeros());
        watching &= watching - 1;
        let mut session = world.resource_mut::<coop::Session>();
        session.set_spectating(id, false);
        if let Some(entity) = session.seats[id.0 as usize] {
            world
                .entity_mut(entity)
                .remove::<(bevy::ecs::entity_disabling::Disabled, ColliderDisabled)>();
            world
                .run_system_cached_with(restore_observer, (entity, feet))
                .unwrap();
        }
    }
}

fn restore_observer(
    In((entity, feet)): In<(Entity, Vec2)>,
    mut actors: Query<(Passenger, &mut coop::Inbox, Option<&mut coop::Client>)>,
    room: Res<Room>,
    catalog: Res<Catalog>,
    data: Res<PipData>,
) {
    let (mut actor, mut inbox, client) = actors.get_mut(entity).unwrap();
    inbox.restart();
    if let Some(mut client) = client {
        client.release_buttons();
        client.menu(false);
    }
    finale::sync_form(
        false,
        &mut actor.stats,
        &mut actor.inventory,
        &catalog,
        &data,
    );
    actor.stats.resurrect();
    actor.sats.refill_for_transition(&actor.stats);
    actor.clear_input();
    actor.rejoin(&room, feet);
}

fn sync_clock(main: &World, other: &mut World) {
    other.insert_resource(*main.resource::<coop::Rules>());
    other.insert_resource(*main.resource::<Time<Fixed>>());
    other.insert_resource(*main.resource::<Time>());
    other.insert_resource(*main.resource::<Time<Real>>());
    other.resource_mut::<coop::Session>().tick = coop::tick(main);
}

fn move_observers(from: &mut World, to: &mut World) {
    let mut watching = std::mem::take(&mut from.resource_mut::<coop::Session>().watching);
    while watching != 0 {
        let id = PlayerId(watching.trailing_zeros());
        watching &= watching - 1;
        let body = PassengerBody::take(from, id);
        to.resource_mut::<coop::Session>().set_spectating(id, true);
        body.put(to, None);
    }
}

fn step(world: &mut World) {
    world.resource_scope(|main, mut rooms: Mut<Rooms>| {
        #[cfg(feature = "client")]
        travel::close_empty(main, &mut rooms);
        // A player can leave a camp by map or disconnect between fixed steps.
        rooms.sleep_vacant(main);
        for other in rooms.worlds_mut() {
            // No render/update cycle runs here. First rotates the message
            // buffers. The authority supplies precisely one fixed step.
            other.run_schedule(First);
            sync_clock(main, other);
            in_room(main, other, |world| world.run_schedule(FixedMain));
            relay::<Experience>(other, main);
            relay::<quests::Change>(other, main);
            script::relay(other, main);
            relay::<loot::HostPickup>(other, main);
            move_observers(other, main);
        }
    });
}

fn share_experience(
    mut rewards: MessageReader<Experience>,
    mut commands: Commands,
    rooms: Res<Rooms>,
) {
    if rooms.empty() || rewards.is_empty() {
        rewards.clear();
        return;
    }
    // A floating label has no coordinates in a different room.
    let amounts: Vec<_> = rewards.read().map(|r| r.amount).collect();
    commands.queue(move |main: &mut World| {
        for_each_room(main, &mut |room| award_room(room, &amounts));
    });
}

/// Visit other occupied rooms with their current map and rules attached.
/// A camp can itself contain players in different rooms.
pub(super) fn for_each_room(main: &mut World, visit: &mut impl FnMut(&mut World)) {
    if main.contains_resource::<Rooms>() {
        main.resource_scope(|main, mut rooms: Mut<Rooms>| {
            for other in rooms.worlds_mut() {
                in_room(main, other, |room| {
                    for_each_room(room, visit);
                    visit(room);
                });
            }
        });
    }
}

fn award_room(world: &mut World, amounts: &[u32]) {
    world.write_message_batch(amounts.iter().map(|&amount| Experience {
        amount,
        center: None,
    }));
    world.run_system_cached(health::award).unwrap();
    world.resource_mut::<Messages<Experience>>().clear();
}

fn deliver(mut commands: Commands, mut journey: ResMut<Journey>, mut room: ResMut<Room>) {
    journey.deliver(Some(&mut room), &mut commands);
}

fn start(
    In(tick): In<u64>,
    mut commands: Commands,
    mut room: ResMut<Room>,
    mut journey: ResMut<Journey>,
    catalog: Res<Catalog>,
    pip: Res<PipData>,
) {
    activate(&mut commands, &mut room, &mut journey, &catalog, &pip);
    commands.queue(move |world: &mut World| {
        let visit = *world.resource::<RoomVisit>();
        let mut session = world.resource_mut::<coop::Session>();
        session.visit = visit;
        session.tick = tick;
    });
}

fn sleep(
    In(trail): In<Option<Pursuit>>,
    mut room: ResMut<Room>,
    mut journey: ResMut<Journey>,
    mut residents: Residents,
    mut drops: loot::FloorItems,
) {
    park(
        &mut journey,
        &mut room,
        &mut residents,
        &mut drops,
        trail,
        &[],
    );
}

pub(in crate::play) fn for_seat<T>(
    main: &mut World,
    id: PlayerId,
    run: impl FnOnce(&mut World) -> T,
) -> Option<T> {
    fn occupied(world: &World, id: PlayerId) -> bool {
        world
            .resource::<coop::Session>()
            .seats
            .get(id.0 as usize)
            .is_some_and(Option::is_some)
    }
    if occupied(main, id) {
        return Some(run(main));
    }
    main.get_resource::<Rooms>()?;
    main.resource_scope(|main, mut rooms: Mut<Rooms>| {
        let other = rooms.worlds_mut().find(|room| {
            occupied(room, id)
                || room
                    .get_resource::<Rooms>()
                    .is_some_and(|rooms| rooms.live.values().any(|child| occupied(child, id)))
        })?;
        in_room(main, other, |room| for_seat(room, id, run))
    })
}

pub(super) struct Transit {
    pub(super) from: RoomKey,
    pub(super) id: PlayerId,
    pub(super) passage: Passage,
}

fn settle(world: &mut World) {
    world.resource_scope(|main, mut rooms: Mut<Rooms>| {
        for (&at, other) in &mut rooms.live {
            let traffic = &main.resource::<Journey>().traffic;
            if !traffic.pending() {
                break;
            }
            if traffic.has_destination(at) {
                in_room(main, other, |world| {
                    world.run_system_cached(deliver).unwrap()
                });
            }
        }
        let mut moves = std::mem::take(&mut main.resource_mut::<Journey>().transits);
        moves.sort_unstable_by_key(|t| (t.id == PlayerId::HOST, t.id));
        for t in moves.drain(..) {
            if t.id != PlayerId::HOST {
                rooms.transfer(main, t);
                continue;
            }
            // Quests already read the room's pickups. Only the receipts
            // generated by departure (e.g. trial rewards) follow the host.
            let receipts = main.resource::<Messages<ItemTaken>>().get_cursor_current();
            t.passage.settle_trial(main);
            let alone = main
                .resource::<coop::Session>()
                .seats
                .iter()
                .skip(1)
                .all(Option::is_none);
            if alone && !rooms.live.contains_key(&t.passage.to) {
                main.resource_mut::<Journey>().set_occupied(t.from, false);
                main.run_system_cached_with(enter_primary, t.passage)
                    .unwrap();
                main.resource_mut::<Journey>()
                    .set_occupied(t.passage.to, true);
            } else if let Some(mut pending) = main.get_resource_mut::<Handover>() {
                pending.0 = Some((t, receipts));
            } else {
                rooms.follow_view(main, t.passage);
            }
        }
        main.resource_mut::<Journey>().transits = moves;
        if !main
            .get_resource::<Handover>()
            .is_some_and(Handover::pending)
        {
            rooms.sleep_vacant(main);
        }
    });
}

// A World can only change roles outside its own schedules. During FixedLast
// the host still receives this step's quest, experience and travel results.
#[derive(Resource, Default)]
pub(in crate::play) struct Handover(
    Option<(Transit, bevy::ecs::message::MessageCursor<ItemTaken>)>,
);

impl Handover {
    pub(in crate::play) fn pending(&self) -> bool {
        self.0.is_some()
    }
}

pub(in crate::play) fn handover(main: &mut World) {
    let Some((t, mut receipts)) = main.resource_mut::<Handover>().0.take() else {
        return;
    };
    let mut rooms = main.remove_resource::<Rooms>().unwrap();
    let from = t.from;
    let passage = t.passage;
    let escort = if main.resource::<Room>().guarded_entry() {
        take_guests(main)
    } else {
        Vec::new()
    };
    let host = main.resource::<coop::Session>().seats[0].unwrap();
    let center = main.get::<Player>(host).unwrap().center(main.resource());
    let trail = passage
        .vertical_step(from)
        .map(|_| Pursuit::at_edge(main.resource(), from, passage.to, center));
    rooms.transfer(main, t);
    let mut next = rooms.live.remove(&passage.to).unwrap();
    // The primary already resolved these. The next secondary step would
    // otherwise forward the same rewards and quest counters back to it.
    clear_room_messages::<Experience>(main);
    clear_room_messages::<quests::Change>(main);
    script::relay(main, &mut next);
    next.write_message_batch(
        receipts
            .read(main.resource())
            .filter(|p| p.owner == PlayerId::HOST)
            .cloned(),
    );
    relay::<LevelUp>(main, &mut next);
    lend_assets(main, &mut next);
    switch_scene(main, &mut next);
    move_observers(main, &mut next);
    for body in escort {
        body.put(&mut next, Some((from, passage)));
    }
    sync_clock(main, &mut next);
    next.resource_mut::<coop::Session>()
        .inherit(&mut main.resource_mut::<coop::Session>());
    next.remove_resource::<Secondary>();
    main.insert_resource(Secondary);
    next.insert_resource(std::mem::take(&mut *main.resource_mut::<StoryState>()));
    lend::<Handover>(main, &mut next);
    std::mem::swap(
        &mut *main.resource_mut::<bevy::time::TimeUpdateStrategy>(),
        &mut *next.resource_mut::<bevy::time::TimeUpdateStrategy>(),
    );
    #[cfg(feature = "client")]
    lend::<crate::play::save::Storage>(main, &mut next);
    lend::<crate::options::GameOptions>(main, &mut next);
    next.insert_resource(*main.resource::<Time<Virtual>>());
    std::mem::swap(main, &mut next);
    if occupied(&next) {
        in_room(main, &mut next, |room| {
            room.run_system_cached_with(coop::disengage, PlayerId::HOST)
                .unwrap()
        });
        rooms.live.insert(from, next);
    } else {
        main.resource_mut::<Journey>().set_occupied(from, false);
        retire_room(main, &mut next, trail);
    }
    rooms.sleep_vacant(main);
    main.insert_resource(rooms);
    coop::acknowledge_host(main);
}

pub(in crate::play) fn retire_empty(world: &mut World) {
    world.resource_scope(|main, mut rooms: Mut<Rooms>| {
        rooms.sleep_vacant(main);
        #[cfg(feature = "client")]
        travel::close_empty(main, &mut rooms);
    });
}

fn occupied(world: &World) -> bool {
    world
        .resource::<coop::Session>()
        .seats
        .iter()
        .any(Option::is_some)
}

// A room can go to sleep or be taken over by the primary view. In both
// cases its in-flight projectiles stay on the map's simulation clock.
fn retire_room(main: &mut World, other: &mut World, trail: Option<Pursuit>) {
    let shots = in_room(main, other, |world| {
        let shots = crate::creature::CrossingProjectile::drain(world, None);
        world.run_system_cached_with(sleep, trail).unwrap();
        shots
    });
    // Pit recovery runs after the last trigger pass. The land still owns
    // these receipts, but room-local object indices cannot travel with them.
    let mut triggers = other.resource_mut::<Messages<Trigger>>();
    main.write_message_batch(
        triggers
            .drain()
            .filter(|t| matches!(t, Trigger::Take(..) | Trigger::LimitPicked(_))),
    );
    for shot in shots {
        shot.spawn(&mut main.commands());
    }
}

impl Rooms {
    fn sleep_vacant(&mut self, main: &mut World) {
        self.live.retain(|&key, other| {
            if occupied(other) {
                return true;
            }
            main.resource_mut::<Journey>().set_occupied(key, false);
            retire_room(main, other, None);
            false
        });
    }
}

// Only portable components cross a World boundary. Contact handles, click
// targets and physics caches belong to the room that created them.
#[derive(Bundle)]
pub(in crate::play) struct PlayerBundle {
    id: PlayerId,
    pub(in crate::play) actor: Player,
    pub(in crate::play) stats: Vitals,
    pub(in crate::play) bag: Inventory,
    input: Controls,
    focus: Focus,
    aim: ranged::Aim,
    swing: swing::Swing,
    pub(in crate::play) sats: sats::Sats,
    vision: vision::Vision,
    pub(in crate::play) inbox: coop::Inbox,
    #[cfg(feature = "client")]
    quick: crate::inventory::quick::QuickSlot,
}

pub(in crate::play) struct PassengerBody {
    pub(in crate::play) player: PlayerBundle,
    client: Option<coop::Client>,
    downed: Option<Downed>,
    combat: f32,
    pet: Option<(summon::pet::Pet, summon::Shield)>,
    #[cfg(feature = "client")]
    save: Option<crate::play::save::GuestSave>,
    #[cfg(feature = "client")]
    trade: Option<coop::Trade>,
}

impl PassengerBody {
    pub(in crate::play) fn release_scene(&mut self) {
        self.player.focus = default();
        self.player.aim = default();
        self.player.swing = default();
        self.player.sats.clear();
        self.player.input = default();
        if let Some((pet, _)) = &mut self.pet {
            pet.room = None;
        }
        #[cfg(feature = "client")]
        {
            self.trade = None;
        }
    }

    pub(in crate::play) fn take(world: &mut World, id: PlayerId) -> Self {
        let seat = world.resource_mut::<coop::Session>().seats[id.0 as usize]
            .take()
            .unwrap();
        let pet = world
            .query_filtered::<(Entity, &summon::Shield), With<summon::pet::Pet>>()
            .iter(world)
            .find(|(_, shield)| shield.owner == id)
            .map(|p| p.0);
        let pet = pet.map(|entity| {
            let mut e = world.entity_mut(entity);
            let parts = e.take().unwrap();
            e.despawn();
            parts
        });
        let combat = world.resource_mut::<Journey>().take_combat(id);
        let mut e = world.entity_mut(seat);
        let body = Self {
            player: e.take().unwrap(),
            combat,
            client: e.take(),
            downed: e.take(),
            pet,
            #[cfg(feature = "client")]
            save: e.take(),
            #[cfg(feature = "client")]
            trade: e.take(),
        };
        e.despawn();
        body
    }

    pub(in crate::play) fn put(
        mut self,
        world: &mut World,
        crossing: Option<(RoomKey, Passage)>,
    ) -> Entity {
        let id = self.player.id;
        world
            .resource_mut::<Journey>()
            .resume_combat(id, self.combat);
        if crossing.is_some() {
            self.player.inbox.cross_room();
        }
        let observing = world.resource::<coop::Session>().observing(id) != id;
        let physics = player_physics(world.resource(), &self.player.actor);
        let mut entity = if id == PlayerId::HOST {
            world.spawn((self.player, physics))
        } else {
            world.spawn((self.player, physics, crate::RemotePlayer))
        };
        if observing {
            entity.insert((bevy::ecs::entity_disabling::Disabled, ColliderDisabled));
        }
        if let Some(downed) = self.downed {
            entity.insert(downed);
        }
        if let Some(client) = self.client {
            entity.insert(client);
        }
        #[cfg(feature = "client")]
        if let Some(save) = self.save {
            entity.insert(save);
        }
        #[cfg(feature = "client")]
        if crossing.is_none()
            && let Some(trade) = self.trade
        {
            entity.insert(trade);
        }
        let entity = entity.id();
        if let Some(pet) = self.pet {
            world.spawn(pet);
        }
        world.resource_mut::<coop::Session>().seats[id.0 as usize] = Some(entity);
        if let Some((from, passage)) = crossing {
            world
                .run_system_cached_with(arrive, (entity, from, passage))
                .unwrap();
        }
        entity
    }
}

fn arrive(
    In((entity, from, passage)): In<(Entity, RoomKey, Passage)>,
    mut players: Query<(Passenger, &mut vision::Vision)>,
    mut room: ResMut<Room>,
    journey: Res<Journey>,
    catalog: Res<Catalog>,
    pip: Res<PipData>,
    mut commands: Commands,
) {
    let (mut player, mut vision) = players.get_mut(entity).unwrap();
    player.clear_input();
    let travel = passage.vertical_step(from);
    if matches!(passage.arrival, Arrival::Recall) {
        player.rejoin(&room, passage.feet);
    } else {
        player.enter(&room, passage.feet, passage.arrival, travel);
    }
    if *player.id == PlayerId::HOST {
        let returning = room.base
            && !journey.region.rooms[&from].base
            && !matches!(passage.arrival, Arrival::Recall);
        room.prepare_deliveries(&journey, &player.inventory, &catalog, &pip);
        player.finish_entry(&room, returning, &catalog, &pip, &mut commands);
    }
    vision.enter(&room, passage.to, &player.actor);
}

// A room changing worlds keeps its prop slots and drop order. Rebind
// only those references, never a raw Entity from the previous solver.
#[derive(Default)]
struct Bindings {
    props: BTreeMap<usize, Entity>,
    floor: Vec<Entity>,
}

impl Bindings {
    fn capture(world: &mut World) -> Self {
        let props = world
            .query::<(Entity, &Prop)>()
            .iter(world)
            .map(|(e, p)| (p.0, e))
            .collect();
        let mut items = world
            .query::<(Entity, &Drop)>()
            .iter(world)
            .map(|(e, d)| (d.stack, e))
            .collect::<Vec<_>>();
        items.sort_unstable();
        Self {
            props,
            floor: items.into_iter().map(|(_, e)| e).collect(),
        }
    }

    fn restore(self, world: &mut World, guests: Vec<PassengerBody>) {
        let new = Self::capture(world);
        let map = self
            .props
            .into_iter()
            .filter_map(|(key, old)| new.props.get(&key).map(|&id| (old, id)))
            .chain(self.floor.into_iter().zip(new.floor))
            .collect::<BTreeMap<_, _>>();
        let target = |old| map.get(&old).copied();
        for mut body in guests {
            body.player
                .actor
                .remap_support(|old| target(old).unwrap_or(Entity::PLACEHOLDER));
            let focus = &mut body.player.focus;
            focus.selected = focus.selected.and_then(target);
            focus.carried = focus.carried.and_then(target);
            if focus.carried.is_none() {
                focus.drop_carried();
            }
            focus.working = focus.working.and_then(|w| {
                Some(Work {
                    entity: target(w.entity)?,
                    ..w
                })
            });
            body.player.sats.rebind(target);
            body.player.swing.rebind(target);
            if let Some((pet, _)) = &mut body.pet {
                pet.rebind(target);
            }
            #[cfg(feature = "client")]
            if let Some(trade) = &mut body.trade {
                trade.source = trade.source.and_then(target);
            }
            body.put(world, None);
        }
    }
}

fn take_guests(world: &mut World) -> Vec<PassengerBody> {
    let count = world.resource::<coop::Session>().seats.len();
    (1..count)
        .filter_map(|i| {
            world.resource::<coop::Session>().seats[i]?;
            let id = PlayerId(i as u32);
            (world.resource::<coop::Session>().observing(id) == id)
                .then(|| PassengerBody::take(world, id))
        })
        .collect()
}

impl Rooms {
    // Windowed clients still own render entities in the original World.
    fn follow_view(&mut self, main: &mut World, passage: Passage) {
        let from = main.resource::<Journey>().scene.at;
        let to = passage.to;
        let left = take_guests(main);
        let mut joining = None;
        if let Some(mut other) = self.live.remove(&to) {
            joining = Some((Bindings::capture(&mut other), take_guests(&mut other)));
            retire_room(main, &mut other, None);
        }
        let together = main.resource::<Room>().guarded_entry();
        let retained = !together && !left.is_empty();
        main.resource_mut::<Journey>().set_occupied(from, retained);
        let staying = retained.then(|| {
            (
                Bindings::capture(main),
                crate::creature::CrossingProjectile::drain(main, Some(from)),
            )
        });
        main.run_system_cached_with(enter_primary, passage).unwrap();
        main.resource_mut::<Journey>().set_occupied(to, true);
        if let Some((bindings, joining)) = joining {
            bindings.restore(main, joining);
        }
        if together {
            for body in left {
                body.put(main, Some((from, passage)));
            }
        } else if let Some((bindings, rounds)) = staying {
            self.visit(main, from, |room| {
                for round in rounds {
                    round.spawn(&mut room.commands());
                }
                room.flush();
                bindings.restore(room, left);
            });
        }
    }

    fn transfer(&mut self, main: &mut World, t: Transit) {
        let here = main.resource::<Journey>().scene.at;
        let to = t.passage.to;
        let body = PassengerBody::take(
            if t.from == here {
                main
            } else {
                self.live.get_mut(&t.from).unwrap()
            },
            t.id,
        );
        self.visit(main, to, |world| body.put(world, Some((t.from, t.passage))));
    }

    fn visit<T>(&mut self, main: &mut World, to: RoomKey, run: impl FnOnce(&mut World) -> T) -> T {
        let here = main.resource::<Journey>().scene.at;
        if here == to {
            return run(main);
        }
        use std::collections::btree_map::Entry;
        let slot = match self.live.entry(to) {
            Entry::Occupied(room) => {
                return in_room(main, room.into_mut(), run);
            }
            Entry::Vacant(slot) => slot,
        };
        let mut journey = main.resource_mut::<Journey>();
        journey.set_occupied(here, true);
        journey.set_occupied(to, true);
        let other = slot.insert(simulate_room(
            main.resource::<coop::Session>().seats.len(),
            to,
        ));
        let tick = coop::tick(main) + 1;
        in_room(main, other, |world| {
            world.run_system_cached_with(start, tick).unwrap();
            run(world)
        })
    }
}

impl PassengerItem<'_, '_> {
    pub(super) fn recall(&mut self, room: &Room, land: &mut Journey, to: RoomKey, feet: Vec2) {
        self.clear_input();
        if to == land.scene.at {
            self.rejoin(room, feet);
        } else {
            land.transits.push(Transit {
                from: land.scene.at,
                id: *self.id,
                passage: Passage {
                    to,
                    feet,
                    arrival: Arrival::Recall,
                },
            });
        }
    }

    pub(super) fn advance_defeat(
        &mut self,
        room: &Room,
        journey: &mut Journey,
        residents: &mut Residents,
        session: &mut coop::Session,
        dt: f32,
        commands: &mut Commands,
        sounds: &mut MessageWriter<Cue>,
    ) {
        if let Some(downed) = &mut self.downed {
            downed.elapsed += dt;
            self.stats.health = 0.;
            if downed.elapsed >= 200. {
                let (to, feet) = journey
                    .recall_point(room)
                    .unwrap_or((journey.scene.at, self.actor.feet));
                self.revive(&residents.pip, sounds);
                commands.entity(self.entity).remove::<Downed>();
                self.recall(room, journey, to, feet);
            }
            return;
        }
        self.leave_combat(journey, residents);
        self.actor.release_anchors();
        if self.stats.alicorn {
            session.set_spectating(*self.id, true);
            commands
                .entity(self.entity)
                .insert((bevy::ecs::entity_disabling::Disabled, ColliderDisabled));
        } else {
            commands.entity(self.entity).insert(Downed::default());
        }
    }
}

pub(in crate::play) fn position_party(world: &mut World) -> Result<usize, String> {
    let seats = &world.resource::<coop::Session>().seats;
    let n = seats.len();
    let from = world.resource::<Journey>().scene.at;
    let size = world
        .get::<Player>(seats[0].unwrap())
        .unwrap()
        .standing_size(world.resource());
    let mut targets = world
        .resource::<Journey>()
        .region
        .rooms
        .iter()
        .filter(|(_, room)| {
            !room.guarded_entry()
                && !room.base
                && room
                    .objects
                    .iter()
                    .any(|obj| obj.enabled && (obj.kind == Kind::Creature || obj.is_turret()))
        })
        .filter_map(|(&to, room)| room.test_entry(to, size))
        .take(n - 1)
        .collect::<Vec<_>>();
    if targets.len() + 1 != n {
        return Err("not enough ordinary rooms".into());
    }
    world.resource_scope(|main, mut rooms: Mut<Rooms>| {
        for (i, passage) in targets.drain(..).enumerate() {
            rooms.transfer(
                main,
                Transit {
                    from,
                    id: PlayerId(i as u32 + 1),
                    passage,
                },
            );
        }
    });
    Ok(n)
}
