//! Resolve object events only after the action that caused them succeeds.
use super::*;
use crate::{
    breakable::WallHit,
    pip_data::PipData,
    progression::{Ability, Progress},
    room::{Effect, Object},
};
use std::collections::VecDeque;

pub(super) mod heal;
mod horseshoes;
mod switches;
#[cfg(test)]
pub(super) use switches::tests::init_switch_world;
#[cfg(all(test, feature = "client"))]
pub(super) use switches::tests::switch_world;
pub(super) use switches::{AutoClose, auto_close, clear_transient_switches};

#[derive(Message)]
pub(crate) enum Trigger {
    Use(usize),
    Interact(usize, PlayerId),
    ExitArea(usize),
    CircuitNotice,
    ReopenCheckpoint(usize, PlayerId),
    Teleport(usize, PlayerId),
    Detonate(usize),
    Destroy(usize),
    Take(String, PlayerId),
    LimitPicked(String),
    Group(String, crate::story::GroupAction),
    SetOpen(usize, bool),
    ReleaseBarrier(usize),
    PushDoor(usize),
    Apply(Effect),
}

impl Object {
    // Scripts name a uid or use the owner's code for "this".
    pub(crate) fn is_script_target(&self, target: &str) -> bool {
        !target.is_empty() && (self.uid == target || self.code == target)
    }
}

impl Room {
    fn live_target(&self, id: &str, accepts: impl Fn(&Object) -> bool) -> Option<usize> {
        self.objects
            .iter()
            .position(|obj| obj.enabled && !obj.broken && obj.is_script_target(id) && accepts(obj))
    }
}

// A terminal forwards on/off to Interact. Its casing stays in the room.
// Areas and actors instead toggle presence in the simulation.
fn set_active(obj: &mut Object, on: bool) {
    if obj.kind == Kind::Terminal {
        obj.interactive = on;
    } else {
        obj.enabled = on;
    }
}

// Prefer the active room. Only its object indices refer to live entities.
fn target_mut<'a>(
    room: &'a mut Room,
    journey: &'a mut Journey,
    id: &str,
) -> Option<(Option<usize>, &'a mut Object)> {
    let local = room
        .objects
        .iter_mut()
        .enumerate()
        .map(|(index, obj)| (Some(index), obj));
    let away = journey
        .region
        .rooms
        .values_mut()
        .flat_map(|r| &mut r.objects)
        .map(|obj| (None, obj));
    local.chain(away).find(|(_, obj)| obj.is_script_target(id))
}

#[derive(Message)]
pub(super) struct AreaContact {
    index: usize,
    occupant: Option<Entity>,
    arrivals: Vec<(Entity, Vec2)>,
}

/// Only actors gated by a story flag or ability need this query. A perk
/// purchased inside the base takes effect before the next interaction.
#[derive(Component)]
pub(super) struct Conditional;

pub(super) fn availability(
    actors: Query<&Prop, (With<Conditional>, Without<crate::story::Intangible>)>,
    journey: Res<Journey>,
    story: Res<StoryState>,
    players: Query<&Vitals, With<Player>>,
    mut room: ResMut<Room>,
) {
    for prop in &actors {
        let obj = &room.objects[prop.0];
        let enabled = if obj.condition.is_empty() {
            let Some(present) = crate::story::actor_present(&obj.id, &journey) else {
                continue;
            };
            // NPCs can set their next-visit flag before turning and flying
            // away. Let the speaker's own script finish that departure.
            present || obj.enabled && story.running_for(&obj.code)
        } else {
            journey.triggers.contains(&obj.condition)
                || players
                    .iter()
                    .any(|stats| stats.bonuses.value(&obj.condition, 0.) > 0.)
        };
        if obj.enabled != enabled {
            room.objects[prop.0].enabled = enabled;
        }
    }
}

pub(super) fn scan_areas(
    room: Res<Room>,
    players: Query<(Entity, &PlayerId, &Player, Option<&Vitals>)>,
    units: Query<(Entity, &Prop, &Position, &Health), Without<crate::creature::Emergence>>,
    mut contacts: MessageWriter<AreaContact>,
    mut portals: Local<[Vec<(usize, Entity)>; 2]>,
) {
    let [previous, current] = &mut *portals;
    current.clear();
    let bodies = players
        .iter()
        .filter(|(.., stats)| !stats.is_some_and(|s| s.health <= 0.))
        .map(|(entity, &id, player, _)| (entity, id, player.bounds(&room)))
        .collect::<smallvec::SmallVec<[_; 2]>>();
    for (index, obj) in room.objects.iter().enumerate() {
        if !obj.enabled
            || !matches!(obj.kind, Kind::Area | Kind::Checkpoint | Kind::Bonus)
            || obj.kind == Kind::Bonus && obj.opened
        {
            continue;
        }
        let overlaps = |at: Vec2, body: Vec2| {
            (at - Vec2::from(obj.center))
                .abs()
                .cmplt((body + Vec2::from(obj.size)) * 0.5)
                .all()
        };
        let portal = obj.area.as_ref().and_then(|a| a.portal).map(Vec2::from);
        let mut arrivals = Vec::new();
        let occupant = if let Some(group) = obj.area.as_ref().and_then(|a| a.unit_group) {
            // Area.step latches one rising edge for the entire zone, even
            // when several matching units enter together. Use authored order.
            let first = units
                .iter()
                .filter(|(_, prop, at, hp)| {
                    let unit = &room.objects[prop.0];
                    unit.enabled
                        && hp.alive()
                        && unit.actor.as_ref().and_then(|a| a.area_group) == Some(group)
                        && overlaps(at.0, unit.size.into())
                })
                .min_by_key(|(_, prop, ..)| prop.0)
                .map(|(entity, ..)| entity);
            if let (Some(feet), Some(entity)) = (portal, first)
                && !obj.opened
            {
                arrivals.push((entity, feet));
            }
            first
        } else {
            bodies
                .iter()
                .filter(|(_, _, (at, size))| overlaps(*at, *size))
                .map(|&(entity, id, _)| {
                    // Scripts fire once for the zone, portals once per entrant.
                    if let Some(feet) = portal {
                        current.push((index, entity));
                        if !obj.opened || !previous.contains(&(index, entity)) {
                            arrivals.push((entity, feet));
                        }
                    }
                    (id, entity)
                })
                .min()
                .map(|(_, entity)| entity)
        };
        // An active area also needs the exit edge. Checkpoints latch until
        // a script or a later visit changes them.
        if occupant.is_some() || obj.kind == Kind::Area && obj.opened {
            contacts.write(AreaContact {
                index,
                occupant,
                arrivals,
            });
        }
    }
    std::mem::swap(previous, current);
}

#[test]
#[ignore = "requires the compiled graveyard and camp"]
fn hidden_checkpoint_keeps_spawn_contact_without_manual_reactivation() {
    use bevy::ecs::system::RunSystemOnce;
    let start = |id: &str| {
        let mut region = crate::content::test_land(id);
        region.rooms.remove(&region.start).unwrap()
    };
    let room = start("grave");
    let index = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Checkpoint)
        .unwrap();
    let point = &room.objects[index];
    assert!(point.enabled && !point.interactive && !point.visible_checkpoint());
    assert!(point.target_size(None, None).is_none());
    let mut world = World::new();
    world.spawn(Player::new(room.spawn_point().unwrap()));
    world.init_resource::<Messages<AreaContact>>();
    world.insert_resource(room);
    world.run_system_once(scan_areas).unwrap();
    assert!(
        world
            .resource_mut::<Messages<AreaContact>>()
            .drain()
            .any(|c| c.index == index && c.occupant.is_some())
    );
    let mut room = world.resource_mut::<Room>();
    let point = &mut room.objects[index];
    point.opened = true;
    let journey = Journey::default();
    assert!(point.checkpoint_is_old(&journey) && !point.offers_action(&journey));
    let camp = start("rbl");
    let main = camp
        .objects
        .iter()
        .find(|o| o.main && o.visible_checkpoint())
        .unwrap();
    let mut journey = Journey::default();
    journey.at = journey.region.start;
    assert!(main.checkpoint_destination(&journey).is_none() && !main.offers_action(&journey));
    journey.expedition = Some("random_plant".into());
    assert_eq!(main.checkpoint_destination(&journey), Some("random_plant"));
    assert!(main.offers_action(&journey));
}

#[test]
#[ignore = "requires compiled covert rooms"]
fn village_terminal_registers_the_return_room_without_replaying_activation_rewards() {
    let region = || crate::content::test_land("covert");
    let (mut journey, mut room) = Journey::enter(region(), None).unwrap();
    let (&key, _) = journey
        .region
        .rooms
        .iter()
        .find(|(_, r)| r.objects.iter().any(|o| o.main && o.visible_checkpoint()))
        .unwrap();
    let mut floor = journey.take_floor();
    journey.arrive_at(key, &mut room, &mut floor).unwrap();
    let terminal = room
        .objects
        .iter()
        .find(|o| o.main && o.visible_checkpoint())
        .unwrap();
    assert!(terminal.offers_action(&journey) && terminal.checkpoint_is_old(&journey));
    Checkpoint::remember(terminal, &mut journey, &mut Focus::default());
    assert!(!terminal.checkpoint_is_old(&journey));
    assert_eq!(journey.checkpoint, Some((key, terminal.checkpoint_feet())));
    #[cfg(feature = "client")]
    {
        let save = journey::JourneySave::snapshot_on_entry(
            &region(),
            &journey,
            &room,
            &vision::Vision::default(),
        )
        .unwrap();
        let (catalog, data) = crate::content::inventory_tables();
        let (again, _, _, _) = save.restore(region(), catalog, data).unwrap();
        assert_eq!(again.at, key);
        assert_eq!(again.checkpoint, journey.checkpoint);
    }
}

#[cfg(test)]
fn story_app(room: Room) -> App {
    use crate::content::{Pack, TEST_ROOT};
    let game = crate::content::test_game();
    let lang = Pack::language(TEST_ROOT, "zh").unwrap();
    let mut app = App::new();
    init_switch_world(app.world_mut(), game, room, Vec2::ZERO);
    crate::story::load(&mut app, game, &lang).unwrap();
    let world = app.world_mut();
    world.resource_mut::<crate::options::GameOptions>().dialogue = false;
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_secs_f64(1. / 30.));
    app
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires compiled Steel Rangers conversations"]
fn a_queued_conversation_can_only_offer_its_reward_once() {
    use bevy::ecs::system::RunSystemOnce;
    let base = crate::content::test_land("src");
    let (mut journey, room) = Journey::enter(base, None).unwrap();
    let npc = |id: &str| room.objects.iter().position(|o| o.id == id).unwrap();
    let vendor = npc("vendor_sr");
    let owner = room.objects[npc("steel")].code.clone();
    journey
        .triggers
        .extend(["dial_vendor_sr_hi".into(), "encl_armor".into()]);
    let mut app = story_app(room);
    let world = app.world_mut();
    world.insert_resource(journey);
    // The final line waits for a click but still allows player movement.
    world.write_message(StoryRequest::Script {
        id: "npc/steel/dialStorm2".into(),
        owner,
    });
    for _ in 0..10 {
        world.run_schedule(FixedUpdate);
    }
    let state = world.resource::<StoryState>();
    assert!(state.speaking() && !state.input_blocked());
    for _ in 0..2 {
        world.write_message(Trigger::Use(vendor));
        world.run_system_once(resolve).unwrap();
        world.run_schedule(FixedUpdate);
    }
    let requests = world.resource_mut::<Messages<StoryRequest>>().drain()
        .filter(|r| matches!(r, StoryRequest::Script { id, .. } if id == "npc/vendor_sr/vendor_sr_quest3"))
        .count();
    assert_eq!(requests, 1);
}

#[cfg(test)]
fn portal_world(room: Room, entry: Vec2) -> (World, Entity, Schedule) {
    let mut world = World::new();
    let player = world
        .spawn((
            Player::new(entry - Vec2::Y * room.player.height * 0.5),
            Position(entry),
            Inventory::default(),
        ))
        .id();
    world.insert_resource(room);
    let step = area_schedule(&mut world);
    (world, player, step)
}

#[cfg(test)]
fn area_schedule(world: &mut World) -> Schedule {
    world.init_resource::<Journey>();
    world.init_resource::<StoryState>();
    world.init_resource::<Messages<AreaContact>>();
    world.init_resource::<Messages<StoryRequest>>();
    world.init_resource::<Messages<Trigger>>();
    let mut step = Schedule::default();
    step.add_systems((scan_areas, areas).chain());
    step
}

#[test]
#[ignore = "requires compiled command center and dialogue"]
fn reentering_the_colonels_area_during_dialogue_grants_one_key() {
    let room = crate::content::test_land("comm")
        .rooms
        .remove(&[2, 0, 0])
        .unwrap();
    let floor = room.rows as f32 - 16.;
    let mut app = story_app(room);
    app.add_systems(FixedUpdate, commands.after(StoryStep));
    let world = app.world_mut();
    world.init_resource::<Time<Real>>();
    world.init_resource::<Messages<Cue>>();
    let mut step = area_schedule(world);
    let player = world
        .query_filtered::<Entity, With<Player>>()
        .single(world)
        .unwrap();
    world.entity_mut(player).insert(Position::default());
    world
        .get_mut::<Player>(player)
        .unwrap()
        .reshape(vec2(0., floor), true);

    // The 30 px rat enters commStory2 when its center passes x = 25 px.
    for x in [26., 24., 26.] {
        world.get_mut::<Player>(player).unwrap().feet = vec2(x / TILE, floor);
        step.run(world);
        world.run_schedule(FixedUpdate);
    }
    for _ in 0..20 {
        world.run_schedule(FixedUpdate);
    }
    let key = world.resource::<Catalog>().grant_id("key_encl").unwrap();
    assert_eq!(world.get::<Inventory>(player).unwrap().quantity(key), 1);
}

#[test]
#[ignore = "requires the compiled lift trial and inventory"]
fn lift_portal_resets_weapon_endpoints_without_stopping_the_player() {
    let (catalog, data) = crate::content::inventory_tables();
    let room = &crate::content::LIBRARIES["random_stable"]
        .templates
        .iter()
        .find(|t| t.name == "lift")
        .unwrap()
        .room;
    let (index, entry, exit) = room
        .objects
        .iter()
        .enumerate()
        .find_map(|(i, o)| {
            Some((
                i,
                Vec2::from(o.center),
                Vec2::from(o.area.as_ref()?.portal?),
            ))
        })
        .unwrap();
    let (mut world, player, mut step) = portal_world(room.clone(), entry);
    let start = world.get::<Player>(player).unwrap().feet;
    let guest = world
        .spawn((
            Player::new(start),
            PlayerId(1),
            crate::RemotePlayer,
            Position(entry),
            Inventory::default(),
        ))
        .id();
    let gun = catalog.find(GoodKind::Weapon, "zebr", 0).unwrap();
    let mut bag = world.get_mut::<Inventory>(player).unwrap();
    bag.take(catalog, gun, default()).unwrap();
    bag.finish_switch();
    assert_eq!(bag.held(), Some(gun));
    // Enter on the first shot of a three-round burst.
    let spec = data.sats_for(catalog.get(gun)).unwrap();
    let mut sats = world.get_mut::<sats::Sats>(player).unwrap();
    let initial = sats.available();
    sats.begin(gun);
    assert!(sats.select(None, entry, spec, 1.));
    sats.confirm();
    let order = sats.current_order().unwrap();
    sats.used(order, true);
    world.get_mut::<Player>(player).unwrap().velocity = -Vec2::Y;
    world.get_mut::<ranged::Aim>(player).unwrap().move_to(entry);
    world
        .get_mut::<swing::Swing>(player)
        .unwrap()
        .move_to(entry);
    step.run(&mut world);

    let actor = world.get::<Player>(player).unwrap();
    assert_eq!(actor.feet, exit);
    assert_eq!(actor.velocity, -Vec2::Y);
    let sats = world.get::<sats::Sats>(player).unwrap();
    assert_eq!(sats.queued(), 0);
    assert!((initial - sats.available() - spec.cost / 3.).abs() < 0.001);
    let center = world.get::<Position>(player).unwrap().0;
    let aim = world.get::<ranged::Aim>(player).unwrap().primary();
    let swing = world.get::<swing::Swing>(player).unwrap();
    assert_eq!(
        aim.origin,
        ranged::anchor(actor, room, center, false, false)
    );
    assert_eq!(
        swing.origin,
        ranged::anchor(actor, room, center, false, true)
    );
    assert_eq!(aim.previous, aim.origin);
    assert_eq!(swing.previous, swing.origin);
    assert_eq!(world.get::<Player>(guest).unwrap().feet, exit);

    // The guest stays in contact while the host leaves and re-enters.
    world.get_mut::<Player>(guest).unwrap().feet = start;
    step.run(&mut world);
    assert_eq!(world.get::<Player>(guest).unwrap().feet, start);
    assert_eq!(
        world
            .resource_mut::<Messages<Trigger>>()
            .drain()
            .filter(|t| matches!(t, Trigger::Interact(i, _) if *i == index))
            .count(),
        1
    );
    world.get_mut::<Player>(player).unwrap().feet = start;
    step.run(&mut world);
    assert_eq!(world.get::<Player>(player).unwrap().feet, exit);
    assert_eq!(world.get::<Player>(guest).unwrap().feet, start);
}

#[test]
#[ignore = "requires the compiled Ministry and camp"]
fn necromancer_portals_ignore_the_player_and_rearm_only_after_exit() {
    for land in ["minst", "rbl"] {
        let region = crate::content::test_land(land);
        let room = region
            .rooms
            .into_values()
            .find(|room| room.objects.iter().any(|o| o.id == "bossnecr"))
            .unwrap();
        let index = room
            .objects
            .iter()
            .position(|o| o.id == "bossnecr")
            .unwrap();
        let boss = &room.objects[index];
        let size = Vec2::from(boss.size);
        let group = boss.actor.as_ref().unwrap().area_group.unwrap();
        let mut gates = room.objects.iter().filter_map(|o| {
            let area = o.area.as_ref()?;
            (area.unit_group == Some(group))
                .then_some((Vec2::from(o.center), Vec2::from(area.portal?)))
        });
        assert_eq!(gates.clone().count(), 8);
        let (entry, exit) = gates.find(|(_, feet)| room.clear_for(*feet, size)).unwrap();
        let (mut world, player, mut step) = portal_world(room, entry);
        step.run(&mut world);
        assert_eq!(world.get::<Position>(player).unwrap().0, entry);
        let body = world.spawn((Prop(index), Position(entry), Health(1.))).id();
        let end = exit + Vec2::Y * size.y * 0.5;
        step.run(&mut world);
        assert_eq!(world.get::<Position>(body).unwrap().0, end);
        world.get_mut::<Position>(body).unwrap().0 = entry;
        step.run(&mut world);
        assert_eq!(world.get::<Position>(body).unwrap().0, entry);
        world.get_mut::<Position>(body).unwrap().0 = end;
        step.run(&mut world);
        world.get_mut::<Position>(body).unwrap().0 = entry;
        step.run(&mut world);
        assert_eq!(world.get::<Position>(body).unwrap().0, end);
    }
}

pub(super) fn areas(
    mut contacts: MessageReader<AreaContact>,
    state: Res<StoryState>,
    mut room: ResMut<Room>,
    mut journey: ResMut<Journey>,
    mut players: Query<(
        &mut Player,
        &mut Position,
        &mut Inventory,
        PlayerPortal,
        &PlayerId,
    )>,
    mut units: Query<
        (
            &Prop,
            &Health,
            &mut Position,
            Option<&mut crate::creature::Brain>,
        ),
        Without<Player>,
    >,
    mut triggers: MessageWriter<Trigger>,
    mut story: MessageWriter<StoryRequest>,
) {
    // During departure an actor can still settle onto a platform. Entering
    // a dialogue zone then would take control of the outgoing fade.
    if journey.travel.is_some() {
        contacts.clear();
        return;
    }
    for contact in contacts.read() {
        let index = contact.index;
        let occupant = contact.occupant;
        let obj = &room.objects[index];
        if let Some(entity) = occupant {
            if !obj.message.is_empty() {
                story.write(StoryRequest::Message {
                    id: obj.message.clone(),
                    down: obj.down,
                });
            }
            for &(entity, feet) in &contact.arrivals {
                if let Ok((mut actor, mut position, mut bag, mut portal, _)) =
                    players.get_mut(entity)
                {
                    if room.clear_for(feet, actor.size(&room)) {
                        portal.land(&room, feet, &mut actor, &mut position, &mut bag);
                    }
                } else if let Ok((prop, health, mut pos, brain)) = units.get_mut(entity) {
                    let size = Vec2::from(room.objects[prop.0].size);
                    if health.alive() && room.clear_for(feet, size) {
                        let destination = feet + Vec2::Y * size.y * 0.5;
                        if let Some(mut brain) = brain {
                            brain.move_with_weapon(pos.0, destination);
                        }
                        pos.0 = destination;
                    }
                }
            }
            if !obj.opened && (!obj.triggered || journey.triggers.insert(obj.uid.clone())) {
                if !obj.script.is_empty() && !state.owner_busy(&obj.code) {
                    story.write(StoryRequest::Script {
                        id: obj.script.clone(),
                        owner: obj.code.clone(),
                    });
                }
                let trigger = match players.get(entity) {
                    Ok((.., id)) => Trigger::Interact(index, *id),
                    Err(_) => Trigger::Use(index),
                };
                triggers.write(trigger);
            }
        } else if obj.opened && obj.area.as_ref().is_some_and(|a| !a.on_exit.is_empty()) {
            triggers.write(Trigger::ExitArea(index));
        }
        if obj.kind == Kind::Area {
            room.objects[index].opened = occupant.is_some();
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Checkpoint<'w> {
    coop: Option<Res<'w, super::coop::Session>>,
    #[cfg(feature = "client")]
    maps: Option<ResMut<'w, Messages<crate::pip::OpenMap>>>,
    #[cfg(feature = "client")]
    atlas: Option<Res<'w, super::save::Atlas>>,
    #[cfg(feature = "client")]
    trade: Option<ResMut<'w, Messages<crate::pip::OpenTrade>>>,
    story: Option<Res<'w, crate::story::Content>>,
    catalog: Res<'w, Catalog>,
    data: Res<'w, PipData>,
    numbers: MessageWriter<'w, CombatNumber>,
    quests: MessageWriter<'w, quests::Change>,
    experience: MessageWriter<'w, Experience>,
    time: Res<'w, Time<Fixed>>,
}

impl Checkpoint<'_> {
    // The same departure checks apply to a door and to a script that
    // credits a quest stage immediately before travelling.
    fn can_travel(
        &self,
        journey: &Journey,
        id: &str,
        (bag, stats): (&Inventory, &Vitals),
        focus: &mut Focus,
        story: &mut MessageWriter<StoryRequest>,
    ) -> bool {
        // The two-seat factory session has no campaign or save slot.
        if self.coop.is_some() {
            focus.notify("info/noPoss");
            return false;
        }
        #[cfg(feature = "client")]
        if self.atlas.as_ref().is_some_and(|a| !a.includes(id)) {
            focus.notify("info/noPoss");
            return false;
        }
        if let Some(key) = stats.departure_error(id, journey.base.as_deref(), || {
            bag.mass(&self.catalog, &self.data)
        }) {
            story.write(StoryRequest::Message {
                id: key.into(),
                down: false,
            });
            return false;
        }
        true
    }

    // A one-shot conversation can grant a reward immediately before travel.
    // Check departure before queuing any step, for both NPCs and objects.
    fn queue_script(
        &self,
        owner: &Object,
        id: &str,
        journey: &Journey,
        (bag, stats): (&Inventory, &Vitals),
        focus: &mut Focus,
        story: &mut MessageWriter<StoryRequest>,
    ) -> bool {
        if let Some(destination) = self.story.as_ref().and_then(|s| s.destination(id))
            && !self.can_travel(journey, destination, (bag, stats), focus, story)
        {
            return false;
        }
        story.write(StoryRequest::Script {
            id: id.into(),
            owner: owner.code.clone(),
        });
        true
    }

    fn activate(
        &mut self,
        room: &mut Room,
        index: usize,
        journey: &mut Journey,
        (actor, stats): (&Player, &mut Vitals),
        focus: &mut Focus,
    ) {
        let center = actor.center(room);
        let obj = &mut room.objects[index];
        if obj.main || obj.opened || obj.lock.level > 0 || obj.active_trap().is_some() {
            return;
        }
        let restored = stats.recover_magic(50.);
        if restored >= 0.5 {
            self.numbers.write(CombatNumber {
                kind: NumberKind::MagicHealth,
                center,
                amount: restored,
                time: self.time.elapsed_secs_f64(),
            });
        }
        // CheckPoint.activate grants XP independently of magic recovery.
        if obj.xp > 0 {
            self.experience.write(Experience {
                amount: obj.xp,
                center: None,
            });
        }
        obj.opened = true;
        obj.interactive = false;
        // After activation, save the state of the return vial in place
        // of the disarmed trap. The same point cannot be armed again.
        obj.trap = None;
        Self::remember(obj, journey, focus);
    }

    fn remember(obj: &Object, journey: &mut Journey, focus: &mut Focus) {
        journey.checkpoint = Some((journey.at, obj.checkpoint_feet()));
        focus.notify("info/checkPoint");
    }
}

pub(super) fn pending(triggers: Res<Messages<Trigger>>) -> bool {
    !triggers.is_empty()
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct ObjectFeedback<'w, 's> {
    commands: Commands<'w, 's>,
    occupants: Local<'s, Vec<Rect>>,
    props: interaction::Props<'w, 's>,
    walls: MessageWriter<'w, WallHit>,
    rolls: ResMut<'w, LootRolls>,
    spatial: MessageWriter<'w, SpatialCue>,
}

// A scripted terrain change uses the same wall damage queue as contact with
// a tile. This keeps collision, sight, debris and the saved tile state in sync.
pub(super) fn detonate(
    room: &mut Room,
    index: usize,
    pending: &mut VecDeque<Trigger>,
) -> Option<burst::Burst> {
    let obj = &mut room.objects[index];
    if obj.broken || !obj.enabled {
        return None;
    }
    let effect = obj.terrain.as_ref()?;
    obj.broken = true;
    obj.enabled = false;
    obj.interactive = false;
    obj.sign = false;
    let center = Vec2::from(obj.center);
    let radius = effect.radius;
    let damage = effect.damage;
    // UnitDamager uses separate damage values for actors and scenery.
    let blast = traps::explosion(center, radius, 250., damage, Periodic::Rival);
    let inside = |point: Vec2| point.distance_squared(center) < radius * radius;
    // Adjoining effects can reach each other. Mark each one broken before
    // visiting its neighbors so its sound and on_die actions only run once.
    for (index, other) in room.objects.iter().enumerate() {
        if other.terrain.is_some() && other.enabled && !other.broken && inside(other.center.into())
        {
            pending.push_back(Trigger::Detonate(index));
        }
    }
    Some(blast)
}

pub(super) fn damage_area(
    room: &Room,
    index: usize,
    damage: f32,
    walls: &mut MessageWriter<WallHit>,
) -> Option<Vec2> {
    let target = &room.objects[index];
    // Area.damTiles hits the complete authored rectangle,
    // independently of the radius of an explosion.
    let center = Vec2::from(target.center);
    let half = Vec2::from(target.size) * 0.5;
    let min = (center - half).as_ivec2();
    let max = (center + half).as_ivec2();
    demolition(room, min, max, damage, |hit| {
        walls.write(hit);
    })
}

// One sound source for the entire breach. Doors have their own break cue.
fn demolition(
    room: &Room,
    min: IVec2,
    max: IVec2,
    damage: f32,
    mut send: impl FnMut(WallHit),
) -> Option<Vec2> {
    let mut sum = Vec2::ZERO;
    let mut count = 0;
    for y in min.y..max.y {
        for x in min.x..max.x {
            let tile = room.tile(x, y);
            if tile.hp <= 0. {
                continue;
            }
            let hit = WallHit {
                impulse: bevy::prelude::Vec2::ZERO,
                decal: 9,
                audible: true,
                cell: ivec2(x, y),
                point: None,
                damage,
            };
            if tile.door_index().is_none()
                && hit.effective_damage(&tile).is_some_and(|d| d >= tile.hp)
            {
                sum += hit.cell.as_vec2() + Vec2::splat(0.5);
                count += 1;
            }
            send(hit);
        }
    }
    (count > 0).then(|| sum / count as f32)
}

#[test]
fn large_demolition_has_one_origin_and_no_replay_on_rubble() {
    let mut room = crate::creature::tests::arena();
    for tile in &mut room.tiles[..8] {
        tile.hp = 100.;
    }
    let mut hits = Vec::new();
    let end = ivec2(8, 1);
    assert_eq!(demolition(&room, IVec2::ZERO, end, 50., |_| {}), None);
    assert_eq!(
        demolition(&room, IVec2::ZERO, end, 100., |hit| hits.push(hit)),
        Some(vec2(4., 0.5))
    );
    assert_eq!(hits.len(), 8);
    for hit in hits {
        assert!(crate::breakable::apply_hit(&mut room, &hit));
    }
    assert_eq!(demolition(&room, IVec2::ZERO, end, 100., |_| {}), None);
}

// Land.itemScripts is a once-per-land event. Owning another copy does
// not mean the event has run. Both pickups and trial settlement use it.
pub(super) fn take_effects<'a>(
    land: &'a crate::room::Region,
    region: &str,
    id: &str,
    flags: &mut std::collections::BTreeSet<String>,
) -> Option<&'a Vec<Effect>> {
    let effects = land.on_take.get(id)?;
    flags
        .insert(format!("take/{region}/{id}"))
        .then_some(effects)
}

// The trigger queue has one consumer at two schedule boundaries. Drain
// it so a late contact cannot replay earlier interactions or pickups.
pub(super) fn resolve(
    mut triggers: ResMut<Messages<Trigger>>,
    mut room: ResMut<Room>,
    mut journey: ResMut<Journey>,
    mut feedback: ObjectFeedback,
    (mut story, mut state, mut commands): (
        MessageWriter<StoryRequest>,
        ResMut<StoryState>,
        MessageWriter<StoryCommand>,
    ),
    mut players: Query<(
        &PlayerId,
        &mut Player,
        &mut Vitals,
        &mut Inventory,
        &mut Focus,
    )>,
    mut checkpoint: Checkpoint,
    mut pending: Local<VecDeque<Trigger>>,
) {
    feedback.occupants.clear();
    feedback.occupants.extend(
        players
            .iter()
            .filter(|(_, _, stats, ..)| stats.health > 0.)
            .map(|(_, actor, ..)| actor.rect(&room)),
    );
    pending.extend(triggers.drain());
    while let Some(event) = pending.pop_front() {
        // Personal effects belong to the operator. Unowned room scripts
        // continue to use the host's campaign, difficulty and progress.
        let owner = match event {
            Trigger::Interact(_, id)
            | Trigger::ReopenCheckpoint(_, id)
            | Trigger::Teleport(_, id)
            | Trigger::Take(_, id) => id,
            _ => PlayerId::HOST,
        };
        let Some((_, mut actor, mut stats, mut inventory, mut focus)) =
            players.iter_mut().find(|(id, ..)| **id == owner)
        else {
            continue;
        };
        let focus = &mut *focus;
        let effects = match &event {
            Trigger::Use(index) | Trigger::Interact(index, _) => {
                let obj = &mut room.objects[*index];
                // Consuming the first topic can expose the travel menu
                // while this speaker still has dialogue or rewards pending.
                if obj.kind == Kind::Npc && state.owner_busy(&obj.code) {
                    continue;
                }
                if !matches!(obj.kind, Kind::Area | Kind::Checkpoint)
                    && !obj.script_on_touch
                    && !obj.script.is_empty()
                    && !checkpoint.queue_script(
                        obj,
                        &obj.script,
                        &journey,
                        (&inventory, &stats),
                        focus,
                        &mut story,
                    )
                {
                    continue;
                }
                match obj.kind {
                    Kind::Bonus => {
                        if let Some(reward) = horseshoes::take(&mut room, *index, &journey) {
                            checkpoint.experience.write(Experience {
                                amount: reward.xp,
                                center: Some(reward.center),
                            });
                            let sound = if reward.last { "bonus2" } else { "bonus1" };
                            sound_at(&mut feedback.spatial, reward.center, sound, 1.);
                            if reward.stealth > 0 {
                                checkpoint.experience.write(Experience {
                                    amount: reward.stealth,
                                    center: Some(actor.feet + Vec2::Y * 2.5),
                                });
                                focus.notify("info/sneakBonus");
                            }
                        }
                        continue;
                    }
                    Kind::Checkpoint => checkpoint.activate(
                        &mut room,
                        *index,
                        &mut journey,
                        (&actor, &mut stats),
                        focus,
                    ),
                    Kind::NextStage => {
                        if journey.boss_fight() {
                            focus.notify("info/noOutLoc");
                        } else if !state.can_travel() {
                            continue;
                        } else if !journey.runs.get(&room.region).is_some_and(|r| r.cleared) {
                            focus.notify("info/noPoss");
                        } else if checkpoint.can_travel(
                            &journey,
                            &room.region,
                            (&inventory, &stats),
                            focus,
                            &mut story,
                        ) {
                            journey.travel = Some((room.region.clone(), LandEntry::NextFloor));
                            state.depart();
                        }
                        continue;
                    }
                    Kind::Npc => {
                        if journey.room_locked() && obj.all_action == "travel" {
                            focus.notify("info/noOutLoc");
                            continue;
                        }
                        // A completed hold belongs to the original actor,
                        // even if the pointer now rests on someone else.
                        let speaker = feedback
                            .props
                            .iter()
                            .find(|(_, body, _)| body.prop.0 == *index);
                        if let Some(content) = &checkpoint.story
                            && let Some((entity, ref body, _)) = speaker
                        {
                            content.greet(
                                &obj.id,
                                actor.feet.x - body.position.0.x,
                                entity,
                                &mut feedback.commands,
                            );
                        }
                        // NPC.patient opens the eyes after recovery, not during treatment.
                        if obj.all_action == "patient" && journey.patient_recovered() {
                            obj.opened = true;
                        }
                        if let Some(content) = &checkpoint.story
                            && let Some(id) = content.conversation(
                                &obj.id,
                                &journey,
                                &stats.progress,
                                &inventory,
                                &checkpoint.catalog,
                            )
                        {
                            checkpoint.queue_script(
                                obj,
                                id,
                                &journey,
                                (&inventory, &stats),
                                focus,
                                &mut story,
                            );
                            continue;
                        }
                        // Repair is a story interaction. Only a working
                        // machine can request the clinic page.
                        if obj.all_action == "adoc" && !journey.autodoc_repaired() {
                            let Some(parts) = checkpoint.data.clinic_parts.get(&obj.id) else {
                                continue;
                            };
                            let (id, missing) = journey.autodoc_script(
                                &obj.id,
                                &stats.progress,
                                parts,
                                &inventory,
                                &checkpoint.catalog,
                            );
                            for (item, count) in missing {
                                let line = focus.notify("info/required");
                                line.item = Some(item);
                                line.value = Some(count);
                            }
                            story.write(StoryRequest::Script {
                                id,
                                owner: obj.code.clone(),
                            });
                            continue;
                        }
                        #[cfg(feature = "client")]
                        if obj.all_action == "travel"
                            && let Some(maps) = &mut checkpoint.maps
                        {
                            maps.write(crate::pip::OpenMap);
                            continue;
                        }
                        #[cfg(feature = "client")]
                        if let Some(shop) = obj.shop()
                            && let Some(trade) = &mut checkpoint.trade
                            && let Some((entity, ..)) = speaker
                        {
                            trade.write(crate::pip::OpenTrade(entity, shop));
                            continue;
                        }
                        // NPC.activate falls back to a "dial" remark. When a
                        // speaker has no such line, the conversation ends quietly.
                    }
                    Kind::Area | Kind::Fixture | Kind::Terminal | Kind::Container
                        if obj.device.is_some()
                            || obj.link.is_some()
                            || (!obj.group.is_empty() && !obj.all_action.is_empty()) =>
                    {
                        switches::activate(
                            &mut room,
                            *index,
                            (&mut actor, &mut stats),
                            &checkpoint.data,
                            &mut feedback,
                        );
                    }
                    Kind::Button => {
                        // Interact.command("dam") sets open on a target with no
                        // manual action. Further contacts, even in the same
                        // volley, must never cancel the solved condition.
                        if obj.impact.is_some() && !obj.interactive && obj.opened {
                            continue;
                        }
                        let open = !obj.opened;
                        feedback.button(*index, obj, open);
                        switches::activate(
                            &mut room,
                            *index,
                            (&mut actor, &mut stats),
                            &checkpoint.data,
                            &mut feedback,
                        );
                    }
                    _ => {}
                }
                room.objects[*index].actions.clone()
            }
            Trigger::PushDoor(index) => {
                if let Some(entity) = feedback.entity(*index) {
                    interaction::push_door(
                        &mut room,
                        *index,
                        entity,
                        &mut feedback.commands,
                        &mut feedback.spatial,
                    );
                }
                continue;
            }
            Trigger::ReleaseBarrier(index) => {
                switches::release_barrier(&mut room, *index, &mut feedback);
                continue;
            }
            Trigger::SetOpen(index, open) => {
                let obj = &mut room.objects[*index];
                if obj.broken {
                    continue;
                }
                // Interact.command sets a definite state, without looking
                // for a key or replaying the player's interaction script.
                let kind = obj.kind;
                match kind {
                    Kind::Door => feedback.door(&mut room, *index, *open),
                    Kind::Button if feedback.button(*index, obj, *open) => {
                        switches::activate(
                            &mut room,
                            *index,
                            (&mut actor, &mut stats),
                            &checkpoint.data,
                            &mut feedback,
                        );
                    }
                    _ => {}
                }
                continue;
            }
            Trigger::Group(group, action) => {
                switches::group(&mut room, group, *action, None, &mut feedback);
                continue;
            }
            Trigger::Apply(effect) => vec![effect.clone()],
            Trigger::CircuitNotice => {
                focus.notify(if room.electro_damage() > 0. {
                    "info/electroOn"
                } else {
                    "info/electroOff"
                });
                continue;
            }
            Trigger::ExitArea(index) => room.objects[*index]
                .area
                .as_ref()
                .expect("exit trigger from a scripted area")
                .on_exit
                .clone(),
            Trigger::ReopenCheckpoint(index, _) => {
                let point = &room.objects[*index];
                if point.kind == Kind::Checkpoint
                    && point.enabled
                    && point.lock.level == 0
                    && point.active_trap().is_none()
                    && point.checkpoint_is_old(&journey)
                {
                    Checkpoint::remember(point, &mut journey, focus);
                }
                continue;
            }
            Trigger::Teleport(index, _) => {
                if journey.boss_fight() {
                    focus.notify("info/noOutLoc");
                    continue;
                }
                if !state.can_travel() {
                    continue;
                }
                let point = &room.objects[*index];
                let Some(destination) = point.checkpoint_destination(&journey).map(str::to_owned)
                else {
                    continue;
                };
                vec![Effect::GoToLand(destination, None)]
            }
            Trigger::Detonate(index) => {
                if let Some(blast) = detonate(&mut room, *index, &mut pending) {
                    feedback.commands.write_message(blast);
                    pending.push_front(Trigger::Destroy(*index));
                }
                continue;
            }
            Trigger::Destroy(index) => {
                // A lethal blow can precede the caster's next control tick.
                switches::release_barrier(&mut room, *index, &mut feedback);
                // Unit.die creates the next generation before checking the
                // trial. A later creature tick would let the exit open early.
                crate::creature::nest::divide(
                    &mut room,
                    &journey,
                    &mut feedback.commands,
                    *index,
                    || {
                        feedback.props.iter().find_map(|(_, body, _)| {
                            (body.prop.0 == *index).then_some(body.position.0)
                        })
                    },
                );
                let obj = &room.objects[*index];
                if obj.actor.as_ref().is_some_and(|actor| actor.hero > 0) {
                    focus.notify("info/killHero").name = Some(format!("unit/{}", obj.label));
                }
                // A room may link the same defeat to a local door group
                // and a named campaign script. The story queue preserves
                // both in order even while another speaker has control.
                if obj.kind == Kind::Creature && !obj.script.is_empty() {
                    story.write(StoryRequest::Script {
                        id: obj.script.clone(),
                        owner: obj.code.clone(),
                    });
                }
                if let Some(actor) = &obj.actor
                    && !actor.dialogue.is_empty()
                    && actor.dialogue != obj.script
                {
                    story.write(StoryRequest::Script {
                        id: actor.dialogue.clone(),
                        owner: obj.code.clone(),
                    });
                }
                obj.on_die.clone()
            }
            Trigger::LimitPicked(name) => {
                journey::record_limited_pickup(&mut journey.triggers, name);
                continue;
            }
            Trigger::Take(id, _) => {
                let journey = &mut *journey;
                let Some(effects) =
                    take_effects(&journey.region, &room.region, id, &mut journey.triggers)
                else {
                    continue;
                };
                effects.clone()
            }
        };
        // Read goals after the current action (switch, pickup or death) has
        // changed its state, before running any secondary script commands.
        if let Trigger::Use(index) | Trigger::Interact(index, _) | Trigger::Destroy(index) = event {
            trials::check(
                &mut room,
                &mut journey,
                index,
                focus,
                &feedback.props,
                &mut feedback.spatial,
                &mut feedback.commands,
            );
        }
        // An exit's completion flag belongs to its own transfer. An unrelated
        // or refused request in this tick must not mark this land as passed.
        let mut transfer = None;
        let mut passed = false;
        for effect in effects {
            match effect {
                Effect::Platform(id, control) => {
                    if let Some(i) = room
                        .objects
                        .iter()
                        .position(|o| o.path.is_some() && o.is_script_target(&id))
                        && let Some(entity) = feedback.entity(i)
                    {
                        feedback
                            .commands
                            .write_message(platforms::Call::Control(entity, control));
                    }
                }
                Effect::ReturnGroup(id) => {
                    for (i, obj) in room.objects.iter().enumerate() {
                        if obj.group == id
                            && obj.path.is_some()
                            && let Some(entity) = feedback.entity(i)
                        {
                            feedback.commands.write_message(platforms::Call::Control(
                                entity,
                                crate::room::Motion::Return,
                            ));
                        }
                    }
                }
                Effect::Open(id) => {
                    if let Some(i) = room.objects.iter().position(|o| o.is_script_target(&id)) {
                        pending.push_back(Trigger::SetOpen(i, true));
                    }
                }
                Effect::Check(id) => {
                    if let Some(i) = room.objects.iter().position(|o| {
                        o.is_script_target(&id) && o.kind == Kind::Checkpoint && o.enabled
                    }) {
                        if room.objects[i].opened {
                            pending.push_back(Trigger::ReopenCheckpoint(i, owner));
                        } else {
                            checkpoint.activate(
                                &mut room,
                                i,
                                &mut journey,
                                (&actor, &mut stats),
                                focus,
                            );
                        }
                    }
                }
                Effect::Fraction(id, faction) => {
                    // Unit.command("fraction") changes allegiance, without
                    // forcing a sighting. The sentries resume their own
                    // species' faction when the escort is withdrawn.
                    if let Some(obj) = room.objects.iter_mut().find(|obj| {
                        obj.kind == Kind::Creature && obj.enabled && obj.is_script_target(&id)
                    }) && let Some(actor) = &mut obj.actor
                    {
                        actor.player_guard = faction == 100;
                    }
                }
                Effect::DisableTurret(id) => {
                    // UnitTurret.command("hack") calls hack(0). Only a player
                    // using a control console can take ownership and earn XP.
                    if let Some(i) = room.live_target(&id, Object::is_turret) {
                        room.objects[i].power_down_turret();
                    }
                }
                Effect::Break(id) => {
                    // Keep breakage in the same system as ordinary impacts so
                    // glass, collision, sound and persistent state agree.
                    if let Some(i) = room.live_target(&id, |_| true) {
                        let obj = &room.objects[i];
                        // Doors own tiles, not a Health component. One broken
                        // cell removes their entire span in the wall pass.
                        if obj.kind == Kind::Door {
                            if let Some(cell) = room.tiles.iter().position(|tile| {
                                tile.door_index() == Some(i) && tile.solid && tile.hp > 0.
                            }) {
                                feedback.walls.write(WallHit {
                                    cell: ivec2(
                                        cell as i32 % room.columns,
                                        cell as i32 / room.columns,
                                    ),
                                    damage: obj.hp.max(obj.threshold).ceil(),
                                    impulse: Vec2::ZERO,
                                    point: None,
                                    decal: 0,
                                    audible: false,
                                });
                            }
                        } else if let Some(entity) = feedback.entity(i) {
                            feedback.commands.write_message(strike::Blow {
                                target: strike::Impact::Container(entity, obj.center.into()),
                                force: obj.hp + obj.threshold,
                                damage: 0.,
                                impulse: Vec2::ZERO,
                                kind: 2,
                                audible: false,
                                effects: strike::HitEffects::plain(),
                            });
                        }
                    }
                }
                Effect::Unlock(id) => {
                    commands.write(StoryCommand::Unlock(id));
                }
                Effect::Damage(id, damage) => {
                    if let Some(index) = room.live_target(&id, |_| true) {
                        let target = &room.objects[index];
                        if target.terrain.is_some() {
                            pending.push_back(Trigger::Detonate(index));
                        } else if target.kind == Kind::Area && damage > 0. {
                            if let Some(origin) =
                                damage_area(&room, index, damage, &mut feedback.walls)
                            {
                                let (sample, reach) =
                                    TrapVisual::burst(0, room.wet(origin)).feedback();
                                sound_at(&mut feedback.spatial, origin, sample, 1.);
                                feedback
                                    .commands
                                    .write_message(crate::creature::Alarm::at(origin, reach));
                            }
                        } else if target.device.is_some() {
                            devices::trigger_payload(&mut room.objects[index]);
                        }
                    }
                }
                Effect::Enable(id, on) => {
                    if let Some((_, o)) = target_mut(&mut room, &mut journey, &id) {
                        set_active(o, on);
                    }
                }
                Effect::Shoot(id) => {
                    if let Some(index) = room.live_target(&id, Object::is_turret)
                        && let Some(entity) = feedback.entity(index)
                    {
                        feedback
                            .commands
                            .entity(entity)
                            .insert(crate::creature::ScriptedShot);
                    }
                }
                Effect::ToggleArea(id) => {
                    if let Some((_, o)) = target_mut(&mut room, &mut journey, &id)
                        && o.kind == Kind::Area
                    {
                        o.enabled = !o.enabled;
                    }
                }
                Effect::Sign(id, on) => {
                    // A tutorial area can fire every time it is entered.
                    // Repeating the same request must not re-arm a consumed
                    // hint. An explicit off/on cycle starts a new request.
                    let key = format!("hint/{}/{id}", room.region);
                    if !on {
                        journey.triggers.remove(&key);
                    } else if journey.triggers.contains(&key) {
                        continue;
                    }
                    if let Some((_, o)) = target_mut(&mut room, &mut journey, &id) {
                        o.sign = on && !o.broken && !o.opened;
                        if o.sign {
                            journey.triggers.insert(key);
                        }
                    }
                }
                Effect::Message { id, down } => {
                    story.write(StoryRequest::Message { id, down });
                }
                Effect::Dialog(id) => {
                    story.write(StoryRequest::Dialog(id));
                }
                Effect::Quest(id) => {
                    checkpoint.quests.write(quests::Change::Start(id));
                }
                Effect::Stage(id, stage) => {
                    checkpoint.quests.write(quests::Change::Stage(id, stage));
                }
                Effect::BeginWave => trials::waves::begin(&mut room),
                Effect::ActivateCells => {
                    traps::activate_cells(
                        &mut room,
                        &journey,
                        &mut feedback.commands,
                        &mut feedback.rolls.0,
                    );
                }
                Effect::ActivateTrial => {
                    if room.trial.as_ref().is_some_and(|trial| !trial.closed) {
                        trials::activate(&mut room);
                    }
                }
                Effect::Count(id) => {
                    checkpoint.quests.write(quests::Change::Count(id));
                }
                Effect::Script(id) => {
                    story.write(StoryRequest::Script {
                        id,
                        owner: String::new(),
                    });
                }
                Effect::Raise(id) => {
                    if let Some(index) = room.objects.iter().position(|o| o.is_script_target(&id))
                        && let Some(entity) = feedback.entity(index)
                    {
                        let target = actor.feet;
                        feedback
                            .commands
                            .entity(entity)
                            .entry::<crate::creature::Brain>()
                            .and_modify(move |mut brain| brain.raise(target));
                    }
                }
                Effect::Alarm => journey.signal(&room, &mut feedback.walls),
                Effect::GoToLand(id, at) => {
                    if checkpoint.can_travel(&journey, &id, (&inventory, &stats), focus, &mut story)
                    {
                        transfer = Some((id, at));
                    }
                }
                Effect::Passed => passed = true,
                Effect::Equip(name) => {
                    if let Some(id) = checkpoint.catalog.find(GoodKind::Weapon, &name, 0)
                        && inventory.selected() != Some(id)
                        && inventory.held() != Some(id)
                    {
                        let _ =
                            inventory.select(&checkpoint.catalog, id, SelectionRules::default());
                    }
                }
            }
        }
        if let Some((id, at)) = transfer {
            let via = if matches!(event, Trigger::Teleport(..)) {
                LandEntry::Checkpoint
            } else if passed {
                LandEntry::Exit(at)
            } else {
                LandEntry::Transfer(at)
            };
            journey.travel = Some((id, via));
            state.depart();
        }
    }
}

impl Focus {
    pub(super) fn withdrawn(&mut self, item: crate::catalog::Id, count: u32) {
        if count > 0 {
            let line = self.notify("info/withdraw");
            line.item = Some(item);
            line.value = Some(count);
        }
    }

    pub(crate) fn report_growth(
        &mut self,
        learned: impl IntoIterator<Item = crate::progression::Advancement>,
        sounds: &mut MessageWriter<Cue>,
    ) {
        use crate::progression::Advancement;
        for change in learned {
            match change {
                Advancement::Skill(id, rank) => {
                    self.reward("info/skill", format!("eff/{id}"), rank.into());
                }
                Advancement::ExtraPerks(count) => {
                    self.reward("info/perkPoint", String::new(), count.into());
                }
                Advancement::Perk(id, rank) => {
                    self.reward(
                        "info/perk",
                        format!("eff/{id}"),
                        if rank > 1 { rank.into() } else { 0 },
                    );
                    audible(sounds, "skill", 1.);
                }
            }
        }
    }

    /// Pers.addPerk applies the same rank cap and feedback to scripted
    /// rewards and paid upgrades. Only the latter need points and prerequisites.
    pub(crate) fn grant_perk(
        &mut self,
        progress: &mut Progress,
        perk: &Ability,
        sounds: &mut MessageWriter<Cue>,
    ) -> bool {
        let Some(change) = progress.add_perk(perk) else {
            self.reward("info/noPerk", String::new(), 0);
            return false;
        };
        self.report_growth([change], sounds);
        true
    }
}

pub(super) fn commands(
    (mut events, mut commands, mut requests): (
        MessageReader<StoryCommand>,
        Commands,
        MessageWriter<StoryRequest>,
    ),
    mut room: ResMut<Room>,
    mut journey: ResMut<Journey>,
    mut actors: Query<(&PlayerId, &Player, &mut Vitals, &mut Inventory, &mut Focus)>,
    mut checkpoint: Checkpoint,
    (mut story, props): (ResMut<StoryState>, Query<(Entity, &Prop)>),
    live: Query<ActiveProp>,
    (mut sounds, mut spatial, mut story_events): (
        MessageWriter<Cue>,
        MessageWriter<SpatialCue>,
        MessageWriter<ItemTaken>,
    ),
    clock: Res<Time<Real>>,
) {
    // UnitPlayer.controlOff interrupts all participants, including players
    // with a button still held. Campaign gifts belong to the campaign owner.
    if !story.control {
        for (_, _, _, _, mut focus) in &mut actors {
            focus.interrupt();
        }
    }
    if events.is_empty() {
        return;
    }
    let (_, actor, mut stats, mut bag, mut focus) = actors
        .iter_mut()
        .find(|(id, ..)| **id == PlayerId::HOST)
        .unwrap();
    for event in events.read() {
        match event {
            StoryCommand::SetActive(id, on) => {
                let Some((local, obj)) = target_mut(&mut room, &mut journey, id) else {
                    continue;
                };
                if *on
                    && obj.kind == Kind::Checkpoint
                    && let Some(index) = local
                {
                    checkpoint.activate(
                        &mut room,
                        index,
                        &mut journey,
                        (actor, &mut stats),
                        &mut focus,
                    );
                } else {
                    set_active(obj, *on);
                }
            }
            StoryCommand::Unlock(id) => {
                if let Some((local, obj)) = target_mut(&mut room, &mut journey, id) {
                    let entity =
                        local.and_then(|i| props.iter().find(|(_, p)| p.0 == i).map(|row| row.0));
                    obj.remote_unlock(entity, &mut commands);
                }
            }
            StoryCommand::PowerOff => {
                // Location.alloff changes the current room's lighting. It does
                // not disable doors or clear objectives in the rest of the map.
                journey.set_power(&mut room, crate::room::GridPower::Off);
            }
            StoryCommand::Quake(force) => {
                room.tremor = *force;
            }
            StoryCommand::Pull(id) => {
                if let Some((_, obj)) = target_mut(&mut room, &mut journey, id) {
                    obj.triggered = true;
                }
            }
            StoryCommand::PowerOn => {
                switches::power_on(&mut room, &mut journey, &props, &mut commands, &mut spatial);
            }
            StoryCommand::Group(group, action) => {
                commands.write_message(Trigger::Group(group.clone(), *action));
            }
            StoryCommand::Apply(effect) => {
                commands.write_message(Trigger::Apply(effect.clone()));
            }
            StoryCommand::GoTo(point) => {
                if !journey.go_to(*point) {
                    warn!("Missing room or spawn for story destination {point:?}");
                }
            }
            StoryCommand::TimedEffect(id, seconds) => {
                if let Some(rule) = checkpoint.data.timed_effects.get(id) {
                    let duration = if *seconds == 0 {
                        rule.seconds
                    } else {
                        f32::from(*seconds)
                    };
                    if stats.add_effect(&checkpoint.data, id, duration) {
                        focus.notify(format!("eff_start/{id}"));
                    }
                    if treatment::transforms_body(id) {
                        let center = actor.center(&room);
                        commands.write_message(PlayerEmission::Transform(center));
                    }
                } else {
                    warn!("Missing scripted effect {id}");
                }
            }
            StoryCommand::RemoveEffect(id) => {
                if stats.remove_effect(&checkpoint.data, id) {
                    let center = actor.center(&room);
                    if let Some(fx) =
                        focus.effect_ended(id, checkpoint.data.timed_effects[id].meal, center)
                    {
                        commands.write_message(fx);
                    }
                }
            }
            StoryCommand::MoveToEnd(id) => {
                if let Some((entity, _)) = props.iter().find(|(_, prop)| {
                    let obj = &room.objects[prop.0];
                    obj.path.is_some()
                        && obj.is_script_target(id)
                        && (obj.kind != Kind::Platform || !obj.opened)
                }) {
                    commands.write_message(platforms::Call::Once(entity));
                }
            }
            StoryCommand::SetOpen(id, open) => {
                let linked = |o: &Object| {
                    matches!(o.kind, Kind::Door | Kind::Button) && o.is_script_target(id)
                };
                if let Some(index) = room.objects.iter().position(linked) {
                    commands.write_message(Trigger::SetOpen(index, *open));
                } else if let Some((other, index)) =
                    journey.region.rooms.values_mut().find_map(|r| {
                        let index = r.objects.iter().position(linked)?;
                        Some((r, index))
                    })
                    && !other.objects[index].broken
                {
                    if other.objects[index].kind == Kind::Door {
                        other.set_door(index, *open);
                    } else {
                        other.objects[index].opened = *open;
                    }
                }
            }
            StoryCommand::Quest(id) => {
                checkpoint.quests.write(quests::Change::Start(id.clone()));
            }
            StoryCommand::Stage(id, n) => {
                checkpoint
                    .quests
                    .write(quests::Change::Stage(id.clone(), *n));
            }
            StoryCommand::ShowStage(id, n) => {
                checkpoint
                    .quests
                    .write(quests::Change::Show(id.clone(), *n));
            }
            StoryCommand::Trigger(key, value) => {
                journey.set_trigger(key, value);
            }
            StoryCommand::Take(name, n) | StoryCommand::Reward(name, n) => {
                let Some(id) = checkpoint.catalog.grant_id(name) else {
                    warn!("Unknown item {name} in dialogue");
                    continue;
                };
                let stack = checkpoint.catalog.get(id).role.kind() == GoodKind::Item;
                if *n < 0 && stack {
                    focus.withdrawn(id, bag.remove_up_to(id, n.unsigned_abs()));
                } else if *n > 0 {
                    let pickup = ItemTaken {
                        owner: PlayerId::HOST,
                        id,
                        count: if stack { *n as u32 } else { 1 },
                        feet: Some(actor.feet),
                    };
                    let source = if matches!(event, StoryCommand::Reward(..)) {
                        Acquisition::Reward
                    } else {
                        Acquisition::Gift
                    };
                    if pickup
                        .acquire(
                            (&checkpoint.catalog, &checkpoint.data),
                            (&stats, &mut bag),
                            clock.elapsed(),
                            &mut focus,
                            source,
                        )
                        .is_ok()
                    {
                        story_events.write(pickup);
                    }
                }
            }
            StoryCommand::Xp(amount) => {
                checkpoint.experience.write(Experience {
                    amount: *amount,
                    center: None,
                });
            }
            StoryCommand::Refill => {
                if journey.restock(
                    &room,
                    live,
                    &checkpoint.catalog,
                    &checkpoint.data,
                    &mut bag,
                    &stats,
                ) {
                    focus.notify("info/refill");
                }
            }
            StoryCommand::Note(id) => {
                if journey.triggers.insert(format!("note_{id}")) {
                    journey.notes.push(id.clone());
                }
            }
            StoryCommand::Perk(id) => {
                let Some(perk) = checkpoint.data.progression.find(id).filter(|a| a.perk) else {
                    warn!("Unknown story perk {id}");
                    continue;
                };
                if focus.grant_perk(&mut stats.progress, perk, &mut sounds) {
                    stats.recalculate(&checkpoint.data);
                }
            }
            StoryCommand::UpLand => {
                if journey.region.exit == Some(journey.at)
                    && let Some(run) = journey.runs.get_mut(&room.region)
                {
                    run.cleared = true;
                }
            }
            StoryCommand::Passed => {
                journey.triggers.insert(format!("passed_{}", room.region));
            }
            StoryCommand::GoToLand {
                id,
                quick,
                encounter,
                passed,
            } => {
                if checkpoint.can_travel(&journey, id, (&bag, &stats), &mut focus, &mut requests) {
                    let via = match encounter {
                        Some(flag) => LandEntry::Encounter {
                            flag: flag.clone(),
                            passed: *passed,
                        },
                        None if *passed => LandEntry::Exit(None),
                        None => LandEntry::Transfer(None),
                    };
                    journey.travel = Some((id.clone(), via));
                    if *quick {
                        story.depart_in_blackout();
                    } else {
                        story.depart();
                    }
                }
            }
            StoryCommand::OpenLand(id) => {
                journey.triggers.insert(format!("openland_{id}"));
            }
            StoryCommand::Sign(id, on) => {
                if let Some((_, obj)) = target_mut(&mut room, &mut journey, id) {
                    obj.sign = *on;
                }
            }
            StoryCommand::Actor(..)
            | StoryCommand::Tame(_)
            | StoryCommand::Alicorn(_)
            | StoryCommand::Armor(_)
            | StoryCommand::Music(..)
            | StoryCommand::Pip(..)
            | StoryCommand::Turn(_) => {}
        }
    }
}

#[test]
#[ignore = "requires the compiled graveyard checkpoint"]
fn scripted_unlock_and_checkpoint_rewards_belong_to_the_active_room() {
    use bevy::ecs::system::RunSystemOnce;
    let game = crate::content::test_game();
    let mut grave = crate::content::test_land("grave");
    let mut here = grave.rooms.remove(&grave.start).unwrap();
    here.objects.retain(|o| o.kind == Kind::Checkpoint);
    let point = &mut here.objects[0];
    point.uid = "shared".into();
    point.code = "here".into();
    point.lock.level = 1;
    point.main = false;
    point.opened = false;
    point.xp = 10;
    // The points share a UID and room slot but have distinct local codes.
    let mut away = here.clone();
    away.objects[0].code = "away".into();
    away.objects[0].enabled = false;
    let mut world = switches::tests::switch_world(game, here, Vec2::ZERO);
    world.init_resource::<Time<Real>>();
    world.init_resource::<Messages<Cue>>();
    world.init_resource::<Messages<RemoteUnlock>>();
    let local = world.spawn(Prop(0)).id();
    let other = [1, 0, 0];
    let mut journey = world.resource_mut::<Journey>();
    journey.region.rooms.insert(other, away);
    for event in [
        StoryCommand::Unlock("shared".into()),
        StoryCommand::SetActive("here".into(), true),
        StoryCommand::SetActive("here".into(), true),
        StoryCommand::Unlock("away".into()),
        StoryCommand::SetActive("away".into(), true),
    ] {
        world.write_message(event);
    }
    world.run_system_once(commands).unwrap();
    let unlocks: Vec<_> = world
        .resource_mut::<Messages<RemoteUnlock>>()
        .drain()
        .map(|e| e.0)
        .collect();
    assert_eq!(unlocks, [local]);
    assert!(world.resource::<Room>().objects[0].opened);
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
    let point = &world.resource::<Journey>().region.rooms[&other].objects[0];
    assert!(point.enabled && point.lock.level == 0 && !point.opened);
}
