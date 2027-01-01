//! Same-room co-op. One authority runs the ordinary game; clients exchange
//! actions and observations in memory. No sockets, filesystem or wall clock.
use super::*;
use crate::input::{Bindings, InputButton, Pending, Step, Streamed};
use bevy::input::ButtonState;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};

pub(crate) mod local;
pub use local::local_pair;

/// Same floor, actors and spawn rules for interactive play and headless tests.
pub fn factory(
    library: &crate::room::expedition::Library,
    seed: u64,
) -> Result<(Journey, Room), String> {
    let mut run = library.start(1, 0);
    run.seed = seed;
    Journey::enter(library.build(&run)?, None).map_err(String::from)
}

pub const GUEST: PlayerId = PlayerId(1);
const STEP: f32 = 1. / crate::SIMULATION_HZ as f32;
const BATCH: u64 = 2;
const RESEND: u64 = 2 * BATCH;
const HISTORY: usize = (BATCH + RESEND) as usize;

/// Opt in on a fresh, in-memory PlayPlugin session, without save storage.
pub struct CoopPlugin;

impl Plugin for CoopPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, join.after(spawn_room))
            .add_systems(
                FixedUpdate,
                apply
                    .in_set(crate::input::ReadButtons)
                    .in_set(ApplyControls),
            )
            .add_systems(FixedLast, finish_step.after(RoomTransition));
    }
}

#[derive(Resource)]
pub(crate) struct Session {
    seats: [Entity; 2],
    visit: RoomVisit,
    tick: u64,
    ended: bool,
    collision: Option<Arc<Room>>,
}

fn join(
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
    commands.entity(entity).insert(Inbox::default());
    let (mut bag, mut stats) = starter(&room, &journey, &catalog, &data, &loadout);
    // Keep the starter weapon keys. The reusable potion lets either player
    // change shape without a campaign inventory screen.
    let potion = catalog
        .find(GoodKind::Item, "potion_rat", 0)
        .expect("rat potion");
    for pack in [&mut *host_bag, &mut bag] {
        pack.add_stack(potion, 1);
        pack.bind_shortcut(potion, 3);
    }
    // Use the character editor's normal palette so the two players are
    // distinguishable even where their labels or weapon sprites overlap.
    stats.appearance = crate::room::Appearance {
        colors: [0xa3cfd6, 0x294674, 0xffffff, 0xf9ad51, 0x42ceff],
        hair: 3,
        ..default()
    };
    let guest = Player::new(room.beside_entry(player.feet, player.standing_size(&room)));
    let second = commands
        .spawn((
            GUEST,
            crate::RemotePlayer,
            Inbox::default(),
            player_body(&room, guest, bag, stats),
        ))
        .id();
    commands.insert_resource(Session {
        seats: [entity, second],
        visit: *visit,
        tick: 0,
        ended: false,
        collision: None,
    });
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
struct Inbox {
    queued: BTreeMap<u64, Step>,
    through: u64,
    missing: u64,
    last: Step,
}

pub fn submit(world: &mut World, seat: PlayerId, cmd: &Command) -> bool {
    let Some(&entity) = world.resource::<Session>().seats.get(seat.0 as usize) else {
        return false;
    };
    let visit = *world.resource::<RoomVisit>();
    world.get_mut::<Inbox>(entity).unwrap().accept(visit, cmd)
}

impl Inbox {
    // A retransmission may fill a gap, never replace an accepted step.
    fn accept(&mut self, visit: RoomVisit, cmd: &Command) -> bool {
        use std::collections::btree_map::Entry;
        if cmd.visit == visit
            && cmd.number > self.through
            && let Entry::Vacant(slot) = self.queued.entry(cmd.number)
        {
            slot.insert(cmd.actions.clone());
            return true;
        }
        false
    }

    fn cross_room(&mut self) {
        self.queued.clear();
        self.through = 0;
        self.missing = 0;
        // The first batch in the new room arrives on step two. Keep the
        // held movement for that step without replaying the previous click.
        self.last.movement_only();
        self.last.cursor = None;
    }

    fn advance(&mut self) {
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
    mut players: Query<(&mut Inbox, &mut Controls, &mut Pointer, &Vitals)>,
) {
    for (mut inbox, mut input, mut pointer, stats) in &mut players {
        inbox.advance();
        pointer.0 = inbox.last.cursor;
        inbox.last.apply(&mut input);
        if stats.health <= 0. || story.input_blocked() {
            input.suppress_step();
        }
    }
}

fn finish_step(
    mut game: ResMut<Session>,
    visit: Res<RoomVisit>,
    mut clock: ResMut<Time<Virtual>>,
    mut players: Query<(&mut Inbox, &Vitals, &mut Surfaces)>,
) {
    game.tick += 1;
    let changed = game.visit != *visit;
    if changed {
        game.visit = *visit;
        game.collision = None;
    }
    let mut alive = false;
    for (mut inbox, stats, mut surfaces) in &mut players {
        alive |= stats.health > 0.;
        if changed {
            inbox.cross_room();
            *surfaces = default();
        }
    }
    if !alive {
        game.ended = true;
        clock.pause();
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
    pub actors: [Avatar; 2],
    map: Arc<Room>,
}

impl Snapshot {
    pub fn actor(&self, id: PlayerId) -> &Avatar {
        &self.actors[id.0 as usize]
    }
}

/// Sample after FixedLast. No snapshot work runs in solo play.
pub fn snapshot(world: &mut World) -> Arc<Snapshot> {
    world.run_system_cached(capture).unwrap()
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
    // Both clients reuse this map across acknowledgements and input replays.
    game.collision
        .take_if(|r| r.sight.revision != room.sight.revision);
    let map = game
        .collision
        .get_or_insert_with(|| Arc::new(room.clone()))
        .clone();
    let actors = game.seats.map(|seat| {
        let (actor, input, surfaces, bag, stats, focus, inbox) = players.get(seat).unwrap();
        Avatar {
            health: stats.health,
            loaded: bag.held().map_or(0, |id| bag.loaded(id)),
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
    });
    Arc::new(Snapshot {
        tick: game.tick,
        visit: game.visit,
        at: journey.at,
        ended: game.ended,
        actors,
        map,
    })
}

/// One independent local view. Prediction is deliberately restricted to
/// movement. Inventory, impacts, doors and rewards come from the authority.
pub struct Client {
    pub bindings: Bindings,
    pub pickups: crate::options::PickupFilter,
    seat: PlayerId,
    buttons: Pending,
    menu: bool,
    pending: VecDeque<Command>,
    current: Arc<Snapshot>,
    motion: Motor,
}

impl Client {
    pub fn new(seat: PlayerId, state: Arc<Snapshot>) -> Self {
        let avatar = state.actor(seat);
        let motion = avatar.motor.clone();
        Self {
            seat,
            buttons: default(),
            bindings: default(),
            pickups: avatar.motor.input.pickups,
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
    pub fn player(&self) -> &Player {
        &self.motion.actor
    }

    // A new room starts with a fresh sequence. Acknowledged steps and
    // the unsent/replayed tail always form one contiguous input stream.
    fn sent(&self) -> u64 {
        self.current.actor(self.seat).confirmed + self.pending.len() as u64
    }

    pub fn button(&mut self, button: InputButton, state: ButtonState, cursor: Option<Vec2>) {
        if !self.menu {
            let when = Duration::from_secs_f64(self.sent() as f64 * f64::from(STEP));
            self.buttons
                .button(button, state, &self.bindings, when, cursor);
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

    /// At 64 Hz send this pair and two preceding pairs. Acknowledged
    /// inputs have already left the queue.
    pub fn recent(&self) -> impl Iterator<Item = &Command> {
        self.pending
            .iter()
            .skip(self.pending.len().saturating_sub(HISTORY))
    }

    pub fn advance(&mut self, cursor: Option<Vec2>) -> &Command {
        let hover = self.bindings.separate_hover();
        let actions =
            self.buttons
                .take_step(if self.menu { None } else { cursor }, hover, self.pickups);
        self.motion.predict(&self.current.map, &actions);
        self.pending.push_back_mut(Command {
            visit: self.current.visit,
            number: self.sent() + 1,
            actions,
        })
    }

    pub fn receive(&mut self, update: Arc<Snapshot>) {
        if update.tick <= self.current.tick {
            return;
        }
        let changed = update.visit != self.current.visit;
        let own = update.actor(self.seat);
        if changed {
            self.pending.clear();
            self.buttons.cross_room();
            self.menu = false;
        } else {
            // Retire the prefix already included in the new position.
            let count = self
                .pending
                .partition_point(|cmd| cmd.number <= own.confirmed);
            self.pending.drain(..count);
        }
        self.motion.clone_from(&own.motor);
        for cmd in &self.pending {
            self.motion.predict(&update.map, &cmd.actions);
        }
        self.current = update;
    }
}
