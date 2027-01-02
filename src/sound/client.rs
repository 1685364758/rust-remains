//! One speaker mix for the local windows. Each simulation room keeps just
//! this step's sounds. Only the room being heard feeds the display frame.
use super::*;
use crate::{
    pip_data::{PipData, WeaponLoop},
    play::{
        MotorCue, RoomTransition, RoomVisit, SpatialCue, platforms::Travel, ranged::Aim,
        swing::Swing,
    },
};
use avian2d::prelude::Position;
use bevy::ecs::world::WorldId;
use smallvec::SmallVec;
use std::collections::BTreeMap;

pub(crate) fn install_room(app: &mut App) {
    app.init_resource::<Recorder>().add_systems(
        FixedLast,
        (crate::magazine::feedback, record)
            .chain()
            .after(crate::play::RoomEffects)
            .before(RoomTransition),
    );
}

pub(crate) fn install_client(app: &mut App) {
    speakers(app);
    app.init_resource::<Listener>()
        .add_message::<MotionEvent>()
        .add_message::<Kick>()
        .add_message::<Cue>()
        .add_message::<SpatialCue>()
        .add_message::<MotorCue>()
        .add_message::<Loaded>()
        .add_systems(
            PostUpdate,
            (score, work, platforms, streams)
                .before(pan::resolve)
                .run_if(resource_exists::<WeaponSounds>),
        );
}

#[derive(Default)]
struct Events {
    motions: Vec<MotionEvent>,
    cues: Vec<Cue>,
    spatial: Vec<SpatialCue>,
    motors: Vec<MotorCue>,
}

impl Events {
    fn clear(&mut self) {
        self.motions.clear();
        self.cues.clear();
        self.spatial.clear();
        self.motors.clear();
    }

    fn append(&mut self, step: &mut Self) {
        self.motions.append(&mut step.motions);
        self.cues.append(&mut step.cues);
        self.spatial.append(&mut step.spatial);
        self.motors.append(&mut step.motors);
    }
}

#[derive(Resource, Default)]
struct Recorder {
    visit: RoomVisit,
    audience: u32,
    events: Events,
    script: Option<Track>,
}

// Resolve entity-based sounds before anyone leaves. Motion and strike
// messages have other readers. Only the three audio-only queues can drain.
fn record(
    mut tape: ResMut<Recorder>,
    visit: Res<RoomVisit>,
    players: Query<(&PlayerId, &Player)>,
    mut motions: MessageReader<MotionEvent>,
    mut kicks: MessageReader<Kick>,
    mut cues: ResMut<Messages<Cue>>,
    mut spatial: ResMut<Messages<SpatialCue>>,
    mut motors: ResMut<Messages<MotorCue>>,
    mut music: MessageReader<StoryCommand>,
    mut loaded: MessageReader<Loaded>,
    mut noise: Local<Variation>,
) {
    if loaded.read().count() != 0 || tape.visit != *visit {
        tape.visit = *visit;
        tape.script = None;
    }
    for event in music.read() {
        if let StoryCommand::Music(id, plays) = event {
            tape.script = Some(Track {
                id: id.clone(),
                plays: *plays,
            });
        }
    }
    tape.audience = players.iter().fold(0, |bits, (id, _)| bits | 1 << id.0);
    let step = &mut tape.events;
    step.clear();
    step.motions.extend(motions.read().copied());
    step.cues.extend(cues.drain());
    step.spatial.extend(spatial.drain());
    step.motors.extend(motors.drain());
    for &Kick(owner, strike) in kicks.read() {
        if let Ok((_, player)) = players.get(owner) {
            let (key, volume) = kick(strike.rear(), &mut noise);
            step.spatial
                .push(SpatialCue(Cue(key.to_owned(), volume), player.feet));
        }
    }
}

#[derive(Default)]
struct Activity {
    players: SmallVec<[(PlayerId, bool); 2]>,
    work: Actions,
    platforms: SmallVec<[(Entity, bool, f32); 4]>,
}

fn activity(
    work: Work,
    players: Query<(&PlayerId, &Aim, &Swing)>,
    platforms: Query<(Entity, &Travel, &Position)>,
) -> Activity {
    Activity {
        players: players
            .iter()
            .map(|(&id, aim, swing)| (id, aim.preparing() || swing.spinning))
            .collect(),
        work: work.collect(),
        platforms: platforms
            .iter()
            .map(|(id, travel, pos)| (id, travel.moving(), pos.x))
            .collect(),
    }
}

#[derive(Resource)]
struct WeaponSounds(BTreeMap<String, WeaponLoop>);

#[derive(Resource, Default)]
pub(super) struct Listener {
    source: Option<(WorldId, RoomVisit)>,
    changed: bool,
    pending: Events,
    activity: Activity,
    music: String,
    plays: Option<NonZeroU16>,
    combat: bool,
    memorial: bool,
}

impl Listener {
    pub(super) fn preparing(&self, player: PlayerId) -> bool {
        self.activity.players.contains(&(player, true))
    }
}

/// Called after handover, once per fixed step. A new room invalidates any
/// earlier sounds not yet played, even if two crossings fit into one frame.
pub(crate) fn collect(shell: &mut World, room: &mut World, listener: PlayerId) {
    let visit = *room.resource::<RoomVisit>();
    let scene = (room.id(), visit);
    let mut output = shell.resource_mut::<Listener>();
    if output.source != Some(scene) {
        output.source = Some(scene);
        output.changed = true;
        output.pending.clear();
    }
    let mut tape = room.resource_mut::<Recorder>();
    if tape.visit == visit && tape.audience & (1 << listener.0) != 0 {
        output.pending.append(&mut tape.events);
    }
    // Room entry, rewards and UI can also issue sounds after FixedLast's
    // checkpoint. Move these once, including on a frame with no fixed step.
    output
        .pending
        .cues
        .extend(room.resource_mut::<Messages<Cue>>().drain());
    output
        .pending
        .spatial
        .extend(room.resource_mut::<Messages<SpatialCue>>().drain());
    output
        .pending
        .motors
        .extend(room.resource_mut::<Messages<MotorCue>>().drain());
}

/// Run once after selecting the primary window's observer and before
/// PostUpdate. The playback entities and all audio assets stay in the shell.
pub(crate) fn listen(shell: &mut World, room: &mut World, listener: PlayerId) {
    collect(shell, room, listener);
    if !shell.contains_resource::<WeaponSounds>() {
        shell.insert_resource(WeaponSounds(
            room.resource::<PipData>().weapon_loops.clone(),
        ));
    }
    let changed = shell.resource_scope(|shell, mut output: Mut<Listener>| {
        output.activity = room.run_system_cached(activity).unwrap();
        let tape = room.resource::<Recorder>();
        let journey = room.resource::<Journey>();
        let region = &room.resource::<crate::room::Room>().region;
        let fixed = room
            .resource::<crate::creature::CreatureData>()
            .fixed_music
            .contains(region);
        let combat = journey.scene.score.track(fixed);
        output.memorial = room.resource::<crate::story::StoryState>().memorial;
        output.combat = !output.memorial && combat.is_some();
        let (id, plays) = if output.memorial {
            ("harddie", Some(NonZeroU16::MIN))
        } else if let Some(id) = combat {
            (id, None)
        } else if tape.visit == *room.resource::<RoomVisit>()
            && let Some(track) = &tape.script
        {
            (track.id.as_str(), track.plays)
        } else {
            (shell.resource::<Music>().for_room(journey), None)
        };
        if output.music != id {
            output.music.clear();
            output.music.push_str(id);
        }
        output.plays = plays;
        let events = &mut output.pending;
        shell.write_message_batch(events.motions.drain(..));
        shell.write_message_batch(events.cues.drain(..));
        shell.write_message_batch(events.spatial.drain(..));
        shell.write_message_batch(events.motors.drain(..));
        std::mem::take(&mut output.changed)
    });
    if changed {
        shell.run_system_cached(pan::disconnect).unwrap();
    }
}

fn score(output: Res<Listener>, player: MusicPlayer) {
    select_track(
        player,
        &output.music,
        output.plays,
        output.combat,
        output.memorial,
    );
}

fn work(mut output: ResMut<Listener>, stage: Stage, playing: Query<(Entity, &ActionSound)>) {
    play_work(stage, std::mem::take(&mut output.activity.work), playing);
}

fn platforms(output: Res<Listener>, stage: Stage, motors: Query<(Entity, &pan::PlatformMotor)>) {
    pan::play_platforms(stage, output.activity.platforms.iter().copied(), motors);
}

fn streams(
    output: Res<Listener>,
    stage: Stage,
    incoming: pan::Incoming,
    sounds: Res<WeaponSounds>,
) {
    pan::play_streams(
        stage,
        incoming,
        output.activity.players.iter().copied(),
        &sounds.0,
        sounds.is_changed(),
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{Catalog, Role},
        room::Room,
    };

    const SEAT: PlayerId = PlayerId(3);

    fn room() -> App {
        let mut app = App::new();
        app.insert_resource(Room::test_grid(10, 8))
            .insert_resource(Catalog::fixture(&[("pin", Role::Stack)]))
            .init_resource::<RoomVisit>()
            .init_resource::<PipData>()
            .init_resource::<Journey>()
            .init_resource::<crate::creature::CreatureData>()
            .init_resource::<crate::story::StoryState>()
            .add_message::<StoryCommand>()
            .add_message::<Loaded>()
            .add_message::<MotionEvent>()
            .add_message::<Kick>()
            .add_message::<Cue>()
            .add_message::<SpatialCue>()
            .add_message::<MotorCue>();
        install_room(&mut app);
        app.world_mut().spawn((SEAT, Player::new(Vec2::ONE)));
        app
    }

    fn shell() -> App {
        let mut app = App::new();
        app.insert_resource(Music(String::new()))
            .init_resource::<Listener>()
            .init_resource::<Time<Real>>()
            .add_message::<MotionEvent>()
            .add_message::<Cue>()
            .add_message::<SpatialCue>()
            .add_message::<MotorCue>()
            .add_message::<Loaded>();
        app
    }

    #[test]
    fn one_listener_collects_each_step_once_including_projected_neighbour_sounds() {
        let mut sim = room();
        let mut client = shell();
        let shell = client.world_mut();
        let room = sim.world_mut();
        for count in [0, 1, 4, 8, 0] {
            for _ in 0..count {
                room.run_schedule(First);
                room.write_message(MotionEvent::Water { x: 3., vy: 1. });
                room.write_message(SpatialCue(Cue("impact".into(), 0.35), vec2(-4., 2.)));
                room.run_schedule(FixedLast);
                collect(shell, room, SEAT);
            }
            room.write_message(Cue("ui".into(), 1.));
            listen(shell, room, SEAT);
            let mut spatial = shell.resource_mut::<Messages<SpatialCue>>();
            let sounds: Vec<_> = spatial
                .drain()
                .map(|SpatialCue(Cue(_, volume), pos)| (pos.x, volume))
                .collect();
            assert_eq!(sounds, vec![(-4., 0.35); count]);
            assert_eq!(
                shell
                    .resource_mut::<Messages<MotionEvent>>()
                    .drain()
                    .count(),
                count
            );
            assert_eq!(shell.resource_mut::<Messages<Cue>>().drain().count(), 1);
        }
    }

    #[test]
    fn a_world_change_or_a_new_visit_drops_pending_shots_but_keeps_the_door() {
        let mut first = room();
        let mut next = room();
        let mut client = shell();
        let shell = client.world_mut();
        let first = first.world_mut();
        let next = next.world_mut();
        // Another player is already in the destination. The arriving seat
        // cannot hear a shot made there just before the handover.
        *next.query::<&mut PlayerId>().single_mut(next).unwrap() = PlayerId::HOST;
        next.write_message(Cue("before_arrival".into(), 1.));
        next.run_schedule(FixedLast);
        next.spawn((SEAT, Player::new(Vec2::X)));
        for reuse in [false, true] {
            let room = if reuse { &mut *next } else { &mut *first };
            room.write_message(Cue("old_gun".into(), 1.));
            room.run_schedule(FixedLast);
            collect(shell, room, SEAT);
            if reuse {
                next.resource_mut::<RoomVisit>().0 += 1;
            }
            next.write_message(Cue("door".into(), 1.));
            listen(shell, next, SEAT);
            let cues: Vec<_> = shell
                .resource_mut::<Messages<Cue>>()
                .drain()
                .map(|c| c.0)
                .collect();
            assert_eq!(cues, ["door"]);
        }
    }

    #[test]
    fn only_a_still_held_weapon_survives_a_listener_crossing() {
        let mut first = room();
        let mut second = room();
        let mut client = shell();
        client
            .add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_resource::<Mix>()
            .init_resource::<Sounds>()
            .add_systems(Update, streams);
        let shell = client.world_mut();
        shell.spawn(Camera2d);
        shell
            .resource_mut::<Sounds>()
            .effects
            .insert("spin".into(), default());
        let prepare = |room: &mut World, spinning| {
            room.query::<&mut Swing>()
                .single_mut(room)
                .unwrap()
                .spinning = spinning;
        };
        let first = first.world_mut();
        first
            .resource_mut::<PipData>()
            .weapon_loops
            .insert("spin".into(), WeaponLoop { t1: 1030, t2: 3060 });
        prepare(first, true);
        first.write_message(MotorCue {
            owner: SEAT,
            sample: "spin".into(),
            x: 0.,
            start_charge: Some(0.),
        });
        listen(shell, first, SEAT);
        shell.run_schedule(Update);
        let mut channels = shell.query_filtered::<Entity, With<pan::Stream>>();
        let motor = channels.single(shell).unwrap();
        let old_shot = shell.spawn(Effect).id();
        let second = second.world_mut();
        prepare(second, true);
        listen(shell, second, SEAT);
        shell.run_schedule(Update);
        assert_eq!(channels.single(shell).unwrap(), motor);
        assert!(shell.get_entity(old_shot).is_err());
        prepare(second, false);
        listen(shell, second, SEAT);
        shell.run_schedule(Update);
        assert_eq!(channels.iter(shell).count(), 0);
    }
}
