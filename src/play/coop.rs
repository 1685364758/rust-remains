//! Local co-op. One authority runs the ordinary game; clients exchange
//! actions and observations in memory. No sockets, filesystem or wall clock.
use super::*;
use crate::input::{Bindings, InputButton, Pending, Step, Streamed};
use bevy::input::ButtonState;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};

#[cfg(feature = "client")]
pub use crate::pip::{Trade, WorkAt, craft, spend_points};
pub(crate) mod local;
pub use local::local_players;
mod retention;
pub(crate) use retention::watch_finale;
pub use retention::{cycle_observer, leave, resume, suspend, watch};
pub(super) use retention::{disengage, rejoin_observers};

/// The one local audio mix. This never selects a target for AI or gameplay.
#[derive(Clone, Copy, Resource)]
pub(crate) struct Listening(pub PlayerId);

/// Same floor, actors and spawn rules for interactive play and headless tests.
pub fn factory(
    library: &crate::room::expedition::Library,
    seed: u64,
) -> Result<(Journey, Room), String> {
    let mut run = library.start(1, 0);
    run.seed = seed;
    Journey::enter(library.build(&run)?, None).map_err(String::from)
}

/// Session rules do not change factions or the player's single-player save.
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rules {
    pub friendly_fire: bool,
    pub shared_sight: bool,
}

/// Only co-op installs conditions on these sets. An occupied camp
/// schedules its own land while the host advances the shared campaign.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Authority {
    Land,
    Campaign,
}

pub const GUEST: PlayerId = PlayerId(1);
pub const MAX_PLAYERS: usize = 32;
const STEP: f32 = 1. / crate::SIMULATION_HZ as f32;
const BATCH: u64 = 2;
const RESEND: u64 = 2 * BATCH;
const HISTORY: usize = (BATCH + RESEND) as usize;
const PREDICTION: usize = crate::SIMULATION_HZ as usize / 2;

/// Opt in on a fresh, in-memory PlayPlugin session, without save storage.
pub struct CoopPlugin {
    /// Initial party, including the host.
    pub players: usize,
}

impl Plugin for CoopPlugin {
    fn build(&self, app: &mut App) {
        let count = self.players;
        assert!((2..=MAX_PLAYERS).contains(&count));
        app.add_systems(Startup, (move || count).pipe(join).after(spawn_room));
        campaign(app);
    }
}

/// Install only the additional schedules. The campaign loader supplies the
/// host and imported characters before the first simulation step.
pub fn campaign(app: &mut App) {
    app.init_resource::<journey::active::Rooms>();
    journey::active::install(app);
    install(app);
}

#[cfg(feature = "client")]
pub(super) fn host(world: &mut World) {
    let actor = world
        .query_filtered::<Entity, (With<Player>, Without<crate::RemotePlayer>)>()
        .single(world)
        .unwrap();
    let visit = *world.resource::<RoomVisit>();
    world.entity_mut(actor).insert(Inbox::new(visit));
    world.insert_resource(Session {
        seats: vec![Some(actor)],
        visit,
        ..default()
    });
}

#[cfg(feature = "client")]
pub(super) fn attach(
    world: &mut World,
    (save, mut stats, mut bag): (save::GuestSave, Vitals, Inventory),
) -> Result<PlayerId, String> {
    let session = world.resource::<Session>();
    if session.seats.len() >= MAX_PLAYERS || session.ended {
        return Err("no free seat".into());
    }
    let host = session.seats[0].unwrap();
    let id = PlayerId(session.seats.len() as u32);
    let visit = world.get::<Inbox>(host).unwrap().visit;
    let active = world.get::<Vitals>(host).unwrap().alicorn;
    finale::sync_form(
        active,
        &mut stats,
        &mut bag,
        world.resource(),
        world.resource(),
    );
    let feet = world.get::<Player>(host).unwrap().feet;
    let mut actors = world.query::<&Player>();
    let room = world.resource::<Room>();
    let occupied = actors
        .iter(world)
        .map(|p| (p.feet, p.size(room)))
        .collect::<Vec<_>>();
    let feet = room.beside_entry(feet, Player::new(feet).standing_size(room), &occupied);
    let body = player_body(room, Player::new(feet), bag, stats);
    let entity = world
        .spawn((id, crate::RemotePlayer, Inbox::new(visit), save, body))
        .id();
    // Campaign guests arrive after PostStartup. The first frame (or a
    // manual export) can run before the next fixed vision update.
    world.run_system_cached(vision::start).unwrap();
    world.resource_mut::<Session>().seats.push(Some(entity));
    world.resource_mut::<journey::active::Rooms>().add_seat();
    if world.get::<Client>(host).is_some() {
        local::connect(world);
    }
    Ok(id)
}

/// Spread the test party over ordinary factory rooms before sampling.
pub fn position_party(world: &mut World) -> Result<usize, String> {
    journey::active::position_party(world)
}

fn install(app: &mut App) {
    sats::install(app);
    loot::install(app);
    app.init_resource::<Rules>()
        .add_systems(
            FixedUpdate,
            apply
                .in_set(crate::input::ReadButtons)
                .in_set(ApplyControls),
        )
        .add_systems(
            FixedLast,
            finish_step
                .after(RoomTransition)
                .run_if(resource_exists::<Session>),
        );
}

pub(super) fn install_room(app: &mut App, players: usize) {
    app.insert_resource(Session {
        seats: vec![None; players],
        ..default()
    });
    journey::active::install(app);
    install(app);
    local::install(app);
}

#[derive(Resource, Default)]
pub(crate) struct Session {
    // Vacancies stay vacant. Projectiles and sleeping rooms retain PlayerIds.
    pub(super) seats: Vec<Option<Entity>>,
    away: BTreeMap<PlayerId, retention::Away>,
    pub(super) visit: RoomVisit,
    pub(super) tick: u64,
    ended: bool,
    collision: Option<Arc<Room>>,
}

impl Session {
    pub(super) fn inherit(&mut self, previous: &mut Self) {
        self.away = std::mem::take(&mut previous.away);
        self.ended = previous.ended;
    }

    pub(crate) fn entity(&self, id: PlayerId) -> Option<Entity> {
        self.seats.get(id.0 as usize).copied().flatten()
    }

    pub(super) fn present(&self, id: PlayerId) -> bool {
        self.entity(id).is_some()
    }

    fn controls(&self, id: PlayerId) -> bool {
        (id.0 as usize) < self.seats.len() && !self.away.contains_key(&id)
    }
}

fn join(
    In(count): In<usize>,
    mut commands: Commands,
    host: crate::LocalActor<(Entity, &Player, &mut Inventory)>,
    visit: Res<RoomVisit>,
    room: Res<Room>,
    journey: Res<Journey>,
    loadout: Res<Loadout>,
    catalog: Res<Catalog>,
    data: Res<crate::pip_data::PipData>,
) {
    let (entity, player, mut host_bag) = host.into_inner();
    commands.entity(entity).insert(Inbox::new(*visit));
    // The reusable potion lets each player change shape without a campaign menu.
    let potion = catalog
        .find(GoodKind::Item, "potion_rat", 0)
        .expect("rat potion");
    let equip = |pack: &mut Inventory| {
        pack.add_stack(potion, 1);
        pack.bind_shortcut(potion, 3);
    };
    equip(&mut host_bag);
    let mut seats = Vec::with_capacity(count);
    let mut occupied = Vec::with_capacity(count);
    let size = player.standing_size(&room);
    seats.push(Some(entity));
    occupied.push((player.feet, size));
    let palette = [
        (0xa3cfd6, 0x294674),
        (0xe6b7aa, 0x823e4d),
        (0xbbd7ab, 0x31564c),
        (0xc9bbde, 0x59417a),
        (0xf3d094, 0x935831),
        (0xabb8cc, 0x393250),
        (0xd7acc7, 0x7a385b),
    ];
    for (i, (coat, mane)) in (1..count).zip(palette.into_iter().cycle()) {
        let (mut bag, mut stats) = starter(&room, &journey, &catalog, &data, &loadout);
        equip(&mut bag);
        stats.appearance = crate::room::Appearance {
            colors: [coat, mane, 0xffffff, 0xf9ad51, 0x42ceff],
            hair: 3,
            ..default()
        };
        let feet = room.beside_entry(player.feet, size, &occupied);
        occupied.push((feet, size));
        let guest = commands.spawn((
            PlayerId(i as u32),
            crate::RemotePlayer,
            Inbox::new(*visit),
            player_body(&room, Player::new(feet), bag, stats),
        ));
        seats.push(Some(guest.id()));
    }
    commands.insert_resource(Session {
        seats,
        visit: *visit,
        ..default()
    });
}

/// Advance the simulation by one fixed step after startup. A crossing
/// can change the current World, so keep seat IDs rather than ECS handles.
pub fn advance(app: &mut App) {
    app.update();
    journey::active::handover(app.world_mut());
}

// A secondary may already have acknowledged the departing actor this tick.
// The local arrival is authoritative even at that same tick.
pub(super) fn acknowledge_arrival(world: &mut World, id: PlayerId) {
    let actor = world.resource::<Session>().seats[id.0 as usize].unwrap();
    if let Some(client) = world.get::<Client>(actor)
        && client.avatar().visit != world.get::<Inbox>(actor).unwrap().visit
    {
        let update = snapshot(world);
        world.get_mut::<Client>(actor).unwrap().reconcile(update);
    }
}

pub fn tick(world: &World) -> u64 {
    world.resource::<Session>().tick
}

pub fn visit(world: &World) -> u64 {
    let host = world.resource::<Session>().seats[0].unwrap();
    world.get::<Inbox>(host).unwrap().visit.0
}

/// The sender does not choose a player. The authority binds a stream to a seat.
#[derive(Clone)]
pub struct Command {
    visit: RoomVisit,
    number: u64,
    actions: Step,
}

#[derive(Component, Default)]
#[require(Streamed)]
pub(super) struct Inbox {
    visit: RoomVisit,
    queued: BTreeMap<u64, Step>,
    through: u64,
    elapsed: u64,
    missing: u64,
    last: Step,
}

#[cfg(feature = "client")]
pub(crate) use journey::active::find_room;

#[cfg(feature = "client")]
pub(crate) fn view_visit(room: &World, owner: PlayerId) -> Option<(PlayerId, RoomVisit)> {
    let game = room.resource::<Session>();
    let actor = game.entity(owner)?;
    Some((owner, room.get::<Inbox>(actor)?.visit))
}

/// Visit the room shown to this player, including when spectating.
pub(crate) fn observe<T>(
    world: &mut World,
    id: PlayerId,
    run: impl FnOnce(&mut World) -> T,
) -> Option<T> {
    let owner = world.resource::<Session>().observing(id);
    journey::active::for_seat(world, owner, run)
}

/// Execute an authority action beside the player, even when their room is
/// separate from the host's. Entity handles must not escape the callback.
pub fn with_player<T>(
    world: &mut World,
    id: PlayerId,
    run: impl FnOnce(&mut World, Entity) -> T,
) -> Option<T> {
    if !world.resource::<Session>().controls(id) {
        return None;
    }
    journey::active::for_seat(world, id, |room| {
        let entity = room.resource::<Session>().seats[id.0 as usize].unwrap();
        run(room, entity)
    })
}

pub fn submit(world: &mut World, seat: PlayerId, cmd: &Command) -> bool {
    world.resource::<Session>().controls(seat)
        && journey::active::inbox(world, seat).is_some_and(|mut inbox| inbox.accept(cmd))
}

impl Inbox {
    fn new(visit: RoomVisit) -> Self {
        Self { visit, ..default() }
    }

    // A retransmission may fill a gap, never replace an accepted step.
    fn accept(&mut self, cmd: &Command) -> bool {
        use std::collections::btree_map::Entry;
        // The client starts at zero on entry. Use elapsed simulation
        // steps, not the last received number, so a long outage is safe.
        if cmd.visit != self.visit
            || cmd.number <= self.through
            || cmd.number > self.elapsed + PREDICTION as u64
        {
            return false;
        }
        // When a burst arrives after a stall, skip commands outside the
        // resend window rather than replaying the backlog at game speed.
        let newest = self
            .queued
            .last_key_value()
            .map_or(cmd.number, |(&n, _)| n.max(cmd.number));
        let expired = newest.saturating_sub(HISTORY as u64);
        if cmd.number <= expired {
            return false;
        }
        while self
            .queued
            .first_key_value()
            .is_some_and(|(&n, _)| n <= expired)
        {
            self.queued.pop_first();
        }
        if let Entry::Vacant(slot) = self.queued.entry(cmd.number) {
            slot.insert(cmd.actions.clone());
            return true;
        }
        false
    }

    // A fresh controller cannot inherit movement from before a disconnect
    // or from a spectator's last frame as a living character.
    pub(super) fn restart(&mut self) {
        *self = Self::new(RoomVisit(self.visit.0 + 1));
    }

    pub(super) fn cross_room(&mut self) {
        self.visit.0 += 1;
        self.queued.clear();
        self.through = 0;
        self.elapsed = 0;
        self.missing = 0;
        // The first batch in the new room arrives on step two. Keep the
        // held movement for that step without replaying the previous click.
        self.last.movement_only();
        self.last.cursor = None;
    }

    fn advance(&mut self) {
        self.elapsed += 1;
        // Let the next batch repair a short gap. Once a full resend window
        // is already here, waiting for earlier commands only builds latency.
        let expired = self.missing >= RESEND || self.queued.len() >= HISTORY;
        if let Some(next) = self.queued.first_entry()
            && (*next.key() == self.through + 1 || expired)
        {
            (self.through, self.last) = next.remove_entry();
            self.missing = 0;
        } else if expired {
            self.last.release();
        } else {
            self.missing += 1;
            self.last.movement_only();
        }
    }
}

#[test]
fn repeated_lost_batches_do_not_accumulate_input_lag() {
    let mut inbox = Inbox::default();
    // Lose three consecutive batches every cycle. The missing first step
    // can no longer be resent, even though later commands keep coming.
    for tick in 1_u64..=256 {
        if tick.is_multiple_of(BATCH) && !(10..16).contains(&(tick % 32)) {
            let first = tick.saturating_sub(HISTORY as u64).max(inbox.through) + 1;
            for n in first..=tick {
                inbox.queued.entry(n).or_default();
            }
        }
        inbox.advance();
        if tick.is_multiple_of(32) {
            assert!(tick - inbox.through < HISTORY as u64);
        }
    }
}

fn apply(
    story: Res<StoryState>,
    mut players: Query<(
        &PlayerId,
        &mut Inbox,
        &mut Controls,
        &mut Pointer,
        &Vitals,
        Option<&Client>,
    )>,
) {
    for (&id, mut inbox, mut input, mut pointer, stats, client) in &mut players {
        inbox.advance();
        pointer.0 = inbox.last.cursor;
        inbox.last.apply(&mut input);
        if stats.health <= 0.
            || client.is_some_and(Client::inspecting)
            || story.for_actor(id).is_some_and(StoryState::input_blocked)
        {
            input.suppress_step();
        }
    }
}

fn finish_step(
    mut game: ResMut<Session>,
    visit: Res<RoomVisit>,
    story: Res<StoryState>,
    mut players: Query<(&PlayerId, &mut Inbox, &mut Surfaces)>,
) {
    game.tick += 1;
    game.ended = story.game_over();
    if game.visit != *visit {
        game.visit = *visit;
        game.collision = None;
        for (&id, mut inbox, mut surfaces) in &mut players {
            if id == PlayerId::HOST {
                inbox.cross_room();
            }
            *surfaces = default();
        }
    }
}

#[derive(Clone)]
struct MovingShelf {
    index: usize,
    start: Vec2,
    path: crate::room::PathMotion,
    track: platforms::Travel,
}

#[derive(Clone)]
struct Motor {
    actor: Player,
    input: Controls,
    surfaces: Surfaces,
    platforms: Vec<MovingShelf>,
    hands: Hands,
    can_predict: bool,
}

impl Motor {
    fn predict(&mut self, room: &Room, step: &Step) {
        if !self.can_predict {
            return;
        }
        for platform in &mut self.platforms {
            let shelf = &mut self.surfaces.shelves[platform.index];
            shelf.previous_top = Some(shelf.top.y);
            if platform.track.active() {
                let (offset, _) = platform
                    .track
                    .offset(platform.path, STEP, room.stacking_trial());
                shelf.top = platform.start + offset;
            }
        }
        step.apply(&mut self.input);
        let (actor, input) = (&mut self.actor, &mut self.input);
        self.hands.prepare(actor, room, input);
        let blocked = self.hands.strike_blocked(input);
        actor.begin_step(room, input, STEP, &self.surfaces, blocked);
        move_step(actor, room, input, STEP, &self.surfaces, |_| {});
    }
}

#[derive(Clone)]
pub struct Avatar {
    pub health: f32,
    pub loaded: u32,
    visit: RoomVisit,
    confirmed: u64,
    motor: Motor,
}

impl Avatar {
    pub fn player(&self) -> &Player {
        &self.motor.actor
    }
}

/// Clients read the room directly in this process. Only capture what
/// they need to reconcile motion and observe the result of their actions.
pub struct Snapshot {
    pub tick: u64,
    pub visit: RoomVisit,
    pub at: crate::room::RoomKey,
    pub ended: bool,
    seats: Vec<Option<Avatar>>,
    map: Arc<Room>,
}

impl Snapshot {
    pub fn actor(&self, id: PlayerId) -> Option<&Avatar> {
        self.seats.get(id.0 as usize)?.as_ref()
    }
}

/// Sample after FixedLast. No snapshot work runs in solo play.
pub fn snapshot(world: &mut World) -> Arc<Snapshot> {
    world.run_system_cached(capture).unwrap()
}

/// Read the map and players visible to one seat, including after a split.
pub fn snapshot_for(world: &mut World, id: PlayerId) -> Option<Arc<Snapshot>> {
    observe(world, id, snapshot)
}

fn capture(
    mut game: ResMut<Session>,
    journey: Res<Journey>,
    room: Res<Room>,
    players: Query<(
        &Player,
        &Controls,
        &Surfaces,
        &Inventory,
        &Vitals,
        &Focus,
        &Inbox,
    )>,
    tracks: Query<(&Prop, &Position, &platforms::Travel)>,
) -> Arc<Snapshot> {
    // Doors, terrain edits and water use the same revision as sleeping rooms.
    // All clients reuse this map across acknowledgements and input replays.
    game.collision.take_if(|r| {
        r.sight.revision != room.sight.revision || r.objects.len() != room.objects.len()
    });
    let map = game
        .collision
        .get_or_insert_with(|| Arc::new(room.clone()))
        .clone();
    let observe = |seat| {
        let (actor, input, surfaces, bag, stats, focus, inbox) = players.get(seat).unwrap();
        Avatar {
            health: stats.health,
            loaded: bag.held().map_or(0, |id| bag.loaded(id)),
            visit: inbox.visit,
            confirmed: inbox.through,
            motor: Motor {
                actor: actor.clone(),
                input: input.clone(),
                surfaces: surfaces.clone(),
                platforms: surfaces
                    .shelves
                    .iter()
                    .enumerate()
                    .filter_map(|(index, shelf)| {
                        shelf.previous_top?;
                        let (slot, pos, track) = tracks.get(shelf.id).ok()?;
                        let obj = &room.objects[slot.0];
                        Some(MovingShelf {
                            index,
                            start: Vec2::from(obj.center) + (shelf.top - pos.0),
                            path: obj.path?,
                            track: track.forecast(obj),
                        })
                    })
                    .collect(),
                hands: Hands::new(bag, stats, focus),
                can_predict: stats.health > 0. && !input.suppressed(),
            },
        }
    };
    let seats: Vec<_> = game.seats.iter().map(|seat| seat.map(observe)).collect();
    Arc::new(Snapshot {
        tick: game.tick,
        visit: seats[0].as_ref().map_or(game.visit, |host| host.visit),
        at: journey.scene.at,
        ended: game.ended,
        seats,
        map,
    })
}

/// One independent local view. Prediction is deliberately restricted to
/// movement. Inventory, impacts, doors and rewards come from the authority.
#[derive(Component)]
pub struct Client {
    pub(crate) cursor: Option<Vec2>,
    pub(crate) separate_hover: bool,
    pub pickups: crate::options::PickupFilter,
    seat: PlayerId,
    buttons: Pending,
    menu: bool,
    sent: u64,
    pending: VecDeque<Command>,
    current: Arc<Snapshot>,
    motion: Motor,
}

impl Client {
    pub fn new(seat: PlayerId, state: Arc<Snapshot>) -> Self {
        let avatar = state.actor(seat).expect("local player must be seated");
        let motion = avatar.motor.clone();
        Self {
            seat,
            cursor: None,
            buttons: default(),
            separate_hover: false,
            pickups: avatar.motor.input.pickups,
            sent: avatar.confirmed,
            menu: false,
            pending: default(),
            current: state,
            motion,
        }
    }

    pub fn seat(&self) -> PlayerId {
        self.seat
    }
    pub fn state(&self) -> &Snapshot {
        &self.current
    }
    pub fn avatar(&self) -> &Avatar {
        self.current.actor(self.seat).unwrap()
    }
    pub fn player(&self) -> &Player {
        &self.motion.actor
    }

    pub fn button(&mut self, button: InputButton, state: ButtonState, cursor: Option<Vec2>) {
        // Scripted controls and the second keyboard layout use the stock keys.
        static DEFAULT: std::sync::LazyLock<Bindings> = std::sync::LazyLock::new(Bindings::default);
        self.bound_button(button, state, cursor, &DEFAULT);
    }

    pub(crate) fn bound_button(
        &mut self,
        button: InputButton,
        state: ButtonState,
        cursor: Option<Vec2>,
        keys: &Bindings,
    ) {
        if !self.menu {
            let when = Duration::from_secs_f64(self.sent as f64 * f64::from(STEP));
            self.buttons.button(button, state, keys, when, cursor);
        }
    }

    pub fn release_buttons(&mut self) {
        self.buttons = default();
    }

    pub fn inspecting(&self) -> bool {
        self.menu
    }

    pub fn menu(&mut self, open: bool) {
        if open {
            self.release_buttons();
        }
        self.menu = open;
    }

    /// A client may resend these together before a delayed acknowledgement.
    pub fn unconfirmed(&self) -> impl DoubleEndedIterator<Item = &Command> {
        self.pending.iter()
    }

    /// Include the most recent unconfirmed steps so a lost input can be
    /// recovered without waiting for a retransmission request.
    pub fn recent(&self) -> impl Iterator<Item = &Command> {
        self.pending
            .iter()
            .skip(self.pending.len().saturating_sub(HISTORY))
    }

    pub fn advance(&mut self, cursor: Option<Vec2>) -> &Command {
        let hover = self.separate_hover;
        let actions =
            self.buttons
                .take_step(if self.menu { None } else { cursor }, hover, self.pickups);
        self.sent += 1;
        if self.pending.len() == PREDICTION {
            self.pending.pop_front();
        } else {
            self.motion.predict(&self.current.map, &actions);
        }
        self.pending.push_back_mut(Command {
            visit: self.avatar().visit,
            number: self.sent,
            actions,
        })
    }

    pub fn receive(&mut self, update: Arc<Snapshot>) {
        if update.tick > self.current.tick {
            self.reconcile(update);
        }
    }

    fn reconcile(&mut self, update: Arc<Snapshot>) {
        let Some(own) = update.actor(self.seat) else {
            return;
        };
        let changed = own.visit != self.avatar().visit;
        if changed {
            self.sent = own.confirmed;
            self.pending.clear();
            self.cursor = None;
            self.buttons.cross_room();
            self.menu = false;
        } else {
            // Retire the prefix already included in the new position.
            self.sent = self.sent.max(own.confirmed);
            let count = self
                .pending
                .partition_point(|cmd| cmd.number <= own.confirmed);
            self.pending.drain(..count);
        }
        self.motion.clone_from(&own.motor);
        // Do not replay a disconnected tail against an old position.
        if self.sent - own.confirmed == self.pending.len() as u64 {
            for cmd in &self.pending {
                self.motion.predict(&update.map, &cmd.actions);
            }
        }
        self.current = update;
    }
}
