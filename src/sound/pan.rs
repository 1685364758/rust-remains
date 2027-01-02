//! Snd.ps positions a sound horizontally once, without a distance rolloff.
//! Decode from the shared WAV buffer and scale samples as the mixer requests them.
use super::*;
use crate::{
    pip_data::{PipData, WeaponLoop},
    play::{MotorCue, RoomVisit, SpatialCue, platforms::Travel, ranged::Aim, swing::Swing},
};
use avian2d::prelude::Position;
use bevy::audio::{ChannelCount, Decodable, SampleRate, Source};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

pub(super) fn install(app: &mut App) {
    app.add_systems(
        PostUpdate,
        (platform_audio, queue)
            .run_if(not(resource_exists::<Title>))
            .before(resolve),
    );
}

#[derive(Component)]
pub(super) struct Pending {
    sample: Sample,
    pan: f32,
    voice: Voice,
    offset: Duration,
}

impl Pending {
    pub(super) fn new(sample: Sample, x: f32, camera: &Transform, voice: Voice) -> Self {
        // Snd.centrX is the camera center. widthX stays at 2,000 source pixels.
        let pan = ((x - camera.translation.x) * TILE / 2000.).clamp(-1., 1.);
        Self {
            sample,
            pan,
            voice,
            offset: Duration::ZERO,
        }
    }
}

#[derive(Component)]
pub(super) struct PlatformMotor(Entity);

// Interact.sound cuts the running motor on arrival and plays only the
// braking tail of the same sample. Each lift has an independent channel.
fn platform_audio(
    stage: Stage,
    platforms: Query<(Entity, &Travel, &Position)>,
    motors: Query<(Entity, &PlatformMotor)>,
) {
    play_platforms(
        stage,
        platforms
            .iter()
            .map(|(id, travel, pos)| (id, travel.moving(), pos.x)),
        motors,
    );
}

pub(super) fn play_platforms(
    Stage {
        mut commands,
        server,
        mut sounds,
        camera,
        mut variation,
    }: Stage,
    platforms: impl Iterator<Item = (Entity, bool, f32)>,
    motors: Query<(Entity, &PlatformMotor)>,
) {
    for (entity, moving, x) in platforms {
        let active = motors.iter().find(|(_, motor)| motor.0 == entity);
        if active.is_some() == moving {
            continue;
        }
        let mut pending = Pending::new(
            sounds.effect(&server, "move"),
            x,
            &camera,
            Voice(Channel::Effects, effect_gain(1., &mut variation)),
        );
        if let Some((id, _)) = active {
            commands.entity(id).despawn();
            pending.offset = Duration::from_millis(5500);
            commands.spawn((crate::play::Terrain, Effect, pending));
        } else {
            commands.spawn((crate::play::Terrain, Effect, pending, PlatformMotor(entity)));
        }
    }
}

// Snd.pshum keeps a single centered loop per sound. The loudest emitter
// wins for five source frames, then leaves a short tail if nobody renews it.
const HUMS: [&str; 3] = ["vortex", "transmitter", "drone"];

struct Hum {
    peak: f32,
    next: f64,
}

impl Hum {
    const PERIOD: f64 = 5. / REFERENCE_HZ as f64;

    fn new(level: f32, now: f64) -> Self {
        Self {
            peak: (level - 0.2).max(0.),
            next: now + Self::PERIOD,
        }
    }

    fn sample(&mut self, now: f64, level: f32) -> Option<f32> {
        self.peak = self.peak.max(level);
        if now < self.next {
            return None;
        }
        let gain = self.peak;
        self.peak = (gain - 0.2).max(0.);
        self.next += Self::PERIOD;
        Some(gain)
    }
}

#[test]
fn hum_selects_the_loudest_emitter_and_decays_on_a_shared_clock() {
    let mut hum = Hum::new(0.2, 0.);
    assert_eq!(hum.sample(0.05, 0.8), None);
    assert_eq!(hum.sample(0.1, 0.4), None);
    assert_eq!(hum.sample(Hum::PERIOD, 0.), Some(0.8));
    assert!((hum.sample(Hum::PERIOD * 2., 0.).unwrap() - 0.6).abs() < 0.001);
    assert_eq!(hum.sample(Hum::PERIOD * 3., 0.9), Some(0.9));
}

#[derive(Component)]
pub(super) struct Stream {
    key: String,
    last: f64,
    mode: StreamMode,
}

enum StreamMode {
    Hum(Hum),
    Weapon(Option<PlayerId>, Trigger),
}

// A room can reuse another room's entity indices. Stop its machines and
// pending one-shots before accepting requests from the new scene.
#[cfg(feature = "coop")]
pub(super) fn disconnect(
    mut commands: Commands,
    time: Res<Time<Real>>,
    listener: Res<client::Listener>,
    voices: Query<(Entity, Option<&Stream>, Has<Voice>), Or<(With<Effect>, With<ActionSound>)>>,
) {
    for (entity, stream, audible) in &voices {
        match stream.map(|stream| &stream.mode) {
            Some(StreamMode::Weapon(Some(id), _)) if listener.preparing(*id) => continue,
            Some(StreamMode::Hum(_)) if audible => {
                commands
                    .entity(entity)
                    .remove::<Stream>()
                    .insert(Fading(time.elapsed_secs_f64(), true));
            }
            _ => {
                commands.entity(entity).despawn();
            }
        }
    }
}

impl WeaponLoop {
    // When the two Flash trims consume the whole loop, play the
    // original sustain region and crossfade its seam at the sample rate.
    fn needs_blend(self) -> bool {
        self.t1 != 0 && self.t2.saturating_sub(self.t1) <= 500
    }

    fn sustain_start(self) -> Duration {
        let skip = if self.needs_blend() { 0 } else { 200 };
        Duration::from_millis(u64::from(self.t1) + skip)
    }

    // A press starts at t_prep * 30 ms. A missing stream may restart
    // at sustain, but a one-shot BFG charge must not repeat.
    fn offset(self, start_charge: Option<f32>) -> Option<Duration> {
        match start_charge {
            Some(frames) => Some(Duration::from_millis(frames as u64 * 30)),
            None if self.t1 != 0 => Some(self.sustain_start()),
            None => None,
        }
    }
}

// Pause freezes the sample cursor independently of physical mouse input.
#[repr(u8)]
enum TriggerState {
    Held,
    Paused,
    Released,
}

/// Loop boundaries are handled at the WAV sample rate, independently of
/// Bevy's render schedule. Each voice has its own mixer control.
#[derive(Clone)]
struct Trigger {
    markers: WeaponLoop,
    state: Arc<AtomicU8>,
}

impl Trigger {
    fn new(markers: WeaponLoop) -> Self {
        Self {
            markers,
            state: Arc::new(AtomicU8::new(TriggerState::Held as u8)),
        }
    }

    fn pause(&self, paused: bool) {
        let state = if paused {
            TriggerState::Paused
        } else {
            TriggerState::Held
        };
        self.state.store(state as u8, Ordering::Relaxed);
    }

    fn release(&self) {
        self.state
            .store(TriggerState::Released as u8, Ordering::Relaxed);
    }
}

struct Sustain {
    state: Arc<AtomicU8>,
    position: u64,
    start_frame: u64,
    end_frame: u64,
    tail_before: u64,
    start: Duration,
    tail: Duration,
    done: bool,
}

impl Sustain {
    fn new(trigger: &Trigger, rate: u32, offset: Duration) -> Self {
        // Weapon.actions skips the attack transient on subsequent passes.
        let frames = |ms: u64| ms * u64::from(rate) / 1000;
        let WeaponLoop { t1, t2 } = trigger.markers;
        let start = trigger.markers.sustain_start();
        let end = u64::from(t2)
            - if trigger.markers.needs_blend() {
                0
            } else {
                300
            };
        let start_frame = frames(start.as_millis() as u64);
        Self {
            state: trigger.state.clone(),
            position: frames(offset.as_millis() as u64),
            start_frame,
            end_frame: if t1 == 0 { u64::MAX } else { frames(end) },
            tail_before: frames(u64::from(t2) - 400),
            start,
            tail: Duration::from_millis(u64::from(t2) + 100),
            done: false,
        }
    }

    fn paused(&self) -> bool {
        self.state.load(Ordering::Relaxed) == TriggerState::Paused as u8
    }

    /// Called once per interleaved frame, never between left and right.
    fn advance(&mut self) -> Option<Duration> {
        if self.done {
            return None;
        }
        let state = self.state.load(Ordering::Relaxed);
        if state == TriggerState::Released as u8 {
            self.done = true;
            // If already close to deceleration, let the WAV finish naturally.
            return (self.position < self.tail_before).then_some(self.tail);
        }
        if state == TriggerState::Held as u8 && self.position >= self.end_frame {
            self.position = self.start_frame + 1;
            return Some(self.start);
        }
        self.position += 1;
        None
    }
}

#[test]
fn paused_barrel_resumes_without_another_spinup() {
    let markers = WeaponLoop { t1: 1030, t2: 3060 };
    assert_eq!(markers.offset(Some(1.)), Some(Duration::from_millis(30)));
    let barrel = Trigger::new(markers);
    let mut channel = Sustain::new(&barrel, 1000, Duration::from_millis(2760));
    barrel.pause(true);
    assert!(channel.paused());
    barrel.pause(false);
    assert_eq!(channel.advance(), Some(Duration::from_millis(1230)));
    assert_eq!(markers.offset(None), Some(Duration::from_millis(1230)));
    barrel.release();
    assert_eq!(channel.advance(), Some(Duration::from_millis(3160)));
    assert!(channel.advance().is_none());
    let charge = WeaponLoop { t1: 0, t2: 950 };
    assert!(charge.offset(None).is_none());
}

#[derive(Clone, Copy)]
struct Request {
    x: f32,
    level: f32,
    start_charge: Option<f32>,
}

// SpatialCue has no emitter ID. Coalesce ticks for one sample per render frame.
type Ambient = HashMap<String, Option<Request>>;

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Incoming<'w, 's> {
    cues: MessageReader<'w, 's, SpatialCue>,
    preparations: MessageReader<'w, 's, MotorCue>,
    loaded: MessageReader<'w, 's, Loaded>,
    mix: Res<'w, Mix>,
    clock: Res<'w, Time<Virtual>>,
    requests: Local<'s, Ambient>,
    active: Query<'w, 's, (Entity, &'static mut Stream, Option<&'static mut Voice>)>,
}

fn queue(
    stage: Stage,
    incoming: Incoming,
    players: Query<(&PlayerId, &Aim, &Swing)>,
    visit: Res<RoomVisit>,
    data: Res<PipData>,
) {
    play_streams(
        stage,
        incoming,
        players
            .iter()
            .map(|(&id, aim, swing)| (id, aim.preparing() || swing.spinning)),
        &data.weapon_loops,
        data.is_changed(),
        visit.is_changed(),
    );
}

pub(super) fn play_streams(
    Stage {
        mut commands,
        server,
        mut sounds,
        camera,
        variation: mut noise,
    }: Stage,
    Incoming {
        mut cues,
        mut preparations,
        mut loaded,
        mix,
        clock,
        mut requests,
        mut active,
    }: Incoming,
    players: impl Iterator<Item = (PlayerId, bool)>,
    loops: &std::collections::BTreeMap<String, WeaponLoop>,
    changed: bool,
    entering: bool,
) {
    if changed {
        *requests = loops
            .keys()
            .map(|sample| (sample.clone(), None))
            .chain(HUMS.map(|id| (id.to_owned(), None)))
            .collect();
    }
    let muted = mix.effects == 0;
    let reset = loaded.read().count() > 0 || muted;
    let paused = clock.is_paused();
    // The weapon follows the player. A one-shot charge has no sustain
    // sample to restart if the old room takes its channel away.
    let stop_ambient = reset || paused || entering;
    let now = clock.elapsed_secs_f64();
    let spatial = cues.read().map(|SpatialCue(Cue(key, level), at)| {
        (
            key,
            Request {
                x: at.x,
                level: *level,
                start_charge: Some(0.),
            },
        )
    });
    // A fresh press takes precedence over sustain ticks in the same frame,
    // independently for each trigger, even with identical weapons.
    let mut prepared = players
        .map(|(id, spinning)| (id, spinning, None::<&MotorCue>))
        .collect::<smallvec::SmallVec<[_; 2]>>();
    for cue in preparations.read() {
        if !reset
            && let Some((_, true, pending)) = prepared.iter_mut().find(|(id, ..)| *id == cue.owner)
            && (cue.start_charge.is_some() || !paused && pending.is_none())
        {
            *pending = Some(cue);
        }
    }
    for (key, mut request) in spatial {
        if muted || key.is_empty() || !request.level.is_finite() || request.level <= 0. {
            continue;
        }
        if let Some(slot) = requests.get_mut(key) {
            if !stop_ambient {
                if HUMS.contains(&key.as_str()) {
                    request.x = camera.translation.x;
                    if let Some(old) = slot {
                        request.level = old.level.max(request.level);
                    }
                }
                *slot = Some(request);
            }
            continue;
        }
        commands.spawn((
            Effect,
            Pending::new(
                sounds.effect(&server, key),
                request.x,
                &camera,
                Voice(Channel::Effects, effect_gain(request.level, &mut noise)),
            ),
        ));
    }
    // A stream receives one cue per reference tick. Allow for the fixed
    // simulation and rendering sampling those ticks at different offsets.
    let grace = 2. / f64::from(REFERENCE_HZ);
    for (entity, mut stream, voice) in &mut active {
        let player = matches!(stream.mode, StreamMode::Weapon(Some(_), _));
        let request = if let StreamMode::Weapon(Some(owner), trigger) = &stream.mode {
            // Even a short release is significant. A new press starts
            // from residual spin while the previous channel plays its tail.
            if !reset
                && let Some((_, spinning, pending)) =
                    prepared.iter_mut().find(|(id, ..)| id == owner)
                && (paused
                    || *spinning
                        && pending.is_none_or(|cue| {
                            cue.start_charge.is_none() && cue.sample == stream.key
                        }))
            {
                trigger.pause(paused);
                *pending = None;
                continue;
            }
            None
        } else {
            requests.get_mut(&stream.key).and_then(Option::take)
        };
        if reset || stop_ambient && !player {
            commands.entity(entity).despawn();
        } else if let StreamMode::Hum(hum) = &mut stream.mode {
            let level = request.map_or(0., |r| r.level);
            if let Some(gain) = hum.sample(now, level) {
                if gain <= 0. {
                    commands.entity(entity).despawn();
                } else if let Some(mut voice) = voice
                    && voice.1 != gain
                {
                    voice.1 = gain;
                }
            }
        } else if request.is_some() {
            stream.last = now;
        } else if (player || now - stream.last >= grace)
            && let StreamMode::Weapon(_, trigger) = &stream.mode
        {
            if voice.is_some() {
                trigger.release();
                // The sink owns the remaining tail and despawns at EOF. A
                // new trigger must not renew a voice that has spun down.
                commands.entity(entity).remove::<Stream>();
            } else {
                // Never start a pending sample after the weapon went idle.
                commands.entity(entity).despawn();
            }
        }
    }
    let ambient = requests
        .iter_mut()
        .filter_map(|(key, slot)| Some((key, slot.take()?, None)));
    let held = prepared
        .into_iter()
        .filter_map(|(_, _, cue)| cue)
        .map(|cue| {
            (
                &cue.sample,
                Request {
                    x: cue.position.x,
                    level: 1.,
                    start_charge: cue.start_charge,
                },
                Some(cue.owner),
            )
        });
    for (key, request, owner) in ambient.chain(held) {
        let Request {
            x,
            level,
            start_charge,
        } = request;
        let (mode, gain, offset) = if HUMS.contains(&key.as_str()) {
            (StreamMode::Hum(Hum::new(level, now)), level, Duration::ZERO)
        } else {
            let Some(&markers) = loops.get(key) else {
                continue;
            };
            let Some(offset) = markers.offset(start_charge) else {
                continue;
            };
            let trigger = Trigger::new(markers);
            if owner.is_some() {
                trigger.pause(paused);
            }
            (
                StreamMode::Weapon(owner, trigger),
                effect_gain(level, &mut noise),
                offset,
            )
        };
        let mut pending = Pending::new(
            sounds.effect(&server, key),
            x,
            &camera,
            Voice(Channel::Effects, gain),
        );
        pending.offset = offset;
        commands.spawn((
            Effect,
            Stream {
                key: key.clone(),
                last: now,
                mode,
            },
            pending,
        ));
    }
}

#[test]
fn releasing_one_of_two_identical_weapons_preserves_the_other_motor() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_resource::<RoomVisit>()
        .init_resource::<Mix>()
        .init_resource::<PipData>()
        .init_resource::<Sounds>()
        .add_message::<SpatialCue>()
        .add_message::<MotorCue>()
        .add_message::<Loaded>()
        .add_systems(Update, queue);
    let world = app.world_mut();
    world.spawn(Camera2d);
    // Leave the voices pending. No file or audio device is needed.
    let sample = "barrel";
    world
        .resource_mut::<Sounds>()
        .effects
        .insert(sample.into(), default());
    world
        .resource_mut::<PipData>()
        .weapon_loops
        .insert(sample.into(), WeaponLoop { t1: 1030, t2: 3060 });
    let [host, _] = [PlayerId::HOST, PlayerId(1)].map(|owner| {
        let actor = world.spawn(owner).id();
        world.get_mut::<Swing>(actor).unwrap().spinning = true;
        world.write_message(MotorCue {
            owner,
            position: Vec2::ZERO,
            sample: sample.into(),
            start_charge: Some(0.),
        });
        actor
    });
    app.update();
    let world = app.world_mut();
    let mut streams = world.query::<(Entity, &Stream)>();
    assert_eq!(streams.iter(world).count(), 2);
    let other = streams
        .iter(world)
        .find(|(_, stream)| matches!(stream.mode, StreamMode::Weapon(Some(PlayerId(1)), _)))
        .unwrap()
        .0;
    world.get_mut::<Swing>(host).unwrap().spinning = false;
    app.update();
    assert_eq!(streams.single(app.world()).unwrap().0, other);
}

type PendingVoice = (
    Entity,
    &'static Pending,
    Has<ActionSound>,
    Option<&'static Stream>,
    Has<PlatformMotor>,
);

pub(super) fn resolve(
    mut commands: Commands,
    pending: Query<PendingVoice>,
    sources: Res<Assets<AudioSource>>,
    mut tracks: ResMut<Assets<Stereo>>,
    server: Res<AssetServer>,
) {
    for (entity, request, action, stream, motor) in &pending {
        if let Some(source) = sources.get(&request.sample) {
            let mode = stream.map(|s| &s.mode);
            let handle = tracks.add(Stereo {
                source: source.clone(),
                pan: request.pan,
                offset: request.offset,
                trigger: match mode {
                    Some(StreamMode::Weapon(_, trigger)) => Some(trigger.clone()),
                    _ => None,
                },
            });
            commands.entity(entity).remove::<Pending>().insert((
                AudioPlayer(handle),
                if matches!(mode, Some(StreamMode::Hum(_))) {
                    PlaybackSettings::LOOP
                } else if action || motor {
                    PlaybackSettings::ONCE
                } else {
                    PlaybackSettings::DESPAWN
                },
                request.voice,
            ));
        } else if server.load_state(request.sample.id()).is_failed() {
            commands.entity(entity).despawn();
        }
    }
}

type SilentEffect = (With<AudioPlayer<Stereo>>, With<Effect>, Without<AudioSink>);

pub(super) fn discard_unplayable(mut commands: Commands, pending: Query<Entity, SilentEffect>) {
    for entity in &pending {
        commands.entity(entity).despawn();
    }
}

#[derive(Asset, TypePath)]
pub(super) struct Stereo {
    source: AudioSource,
    pan: f32,
    offset: Duration,
    trigger: Option<Trigger>,
}

/// Store just the 10 ms after the loop end. When the decoder jumps
/// back, mix that continuation into the new pass without a second voice.
struct LoopBlend {
    tail: Box<[[f32; 2]]>,
    cursor: usize,
}

impl LoopBlend {
    fn new(audio: &AudioSource, markers: WeaponLoop) -> Option<Self> {
        if !markers.needs_blend() {
            return None;
        }
        let mut source = audio.decoder();
        source
            .try_seek(Duration::from_millis(u64::from(markers.t2)))
            .ok()?;
        let mono = source.channels().get() == 1;
        let len = (source.sample_rate().get() / 100) as usize;
        let tail: Box<[[f32; 2]]> = std::iter::from_fn(|| {
            let left = source.next()?;
            Some([left, if mono { left } else { source.next()? }])
        })
        .take(len)
        .collect();
        Some(Self {
            cursor: tail.len(),
            tail,
        })
    }

    fn mix(&mut self, frame: &mut [f32; 2]) {
        if let Some(old) = self.tail.get(self.cursor) {
            let t = self.cursor as f32 / self.tail.len() as f32;
            let gain = t * t * (3. - 2. * t);
            for (new, old) in frame.iter_mut().zip(old) {
                *new = old + (*new - old) * gain;
            }
            self.cursor += 1;
        }
    }
}

pub(super) struct Channels {
    source: <AudioSource as Decodable>::Decoder,
    gain: [f32; 2],
    right: Option<f32>,
    mono: bool,
    sustain: Option<Sustain>,
    blend: Option<LoopBlend>,
}

impl Decodable for Stereo {
    type Decoder = Channels;
    fn decoder(&self) -> Channels {
        let mut source = self.source.decoder();
        let offset = if !self.offset.is_zero() && source.try_seek(self.offset).is_ok() {
            self.offset
        } else {
            Duration::ZERO
        };
        Channels {
            mono: source.channels().get() == 1,
            blend: self
                .trigger
                .as_ref()
                .and_then(|t| LoopBlend::new(&self.source, t.markers)),
            sustain: self
                .trigger
                .as_ref()
                .map(|t| Sustain::new(t, source.sample_rate().get(), offset)),
            source,
            gain: [(1. - self.pan).sqrt(), (1. + self.pan).sqrt()],
            right: None,
        }
    }
}

impl Iterator for Channels {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if let Some(right) = self.right.take() {
            return Some(right);
        }
        if self.sustain.as_ref().is_some_and(Sustain::paused) {
            self.right = Some(0.);
            return Some(0.);
        }
        if let Some(sustain) = &mut self.sustain
            && let Some(position) = sustain.advance()
        {
            if self.source.try_seek(position).is_err() {
                // Never retry a non-seekable custom sample on every frame.
                sustain.done = true;
            } else if let Some(blend) = &mut self.blend {
                blend.cursor = if sustain.done { blend.tail.len() } else { 0 };
            }
        }
        let left = self.source.next()?;
        let right = if self.mono { left } else { self.source.next()? };
        let mut frame = [left, right];
        if let Some(blend) = &mut self.blend {
            blend.mix(&mut frame);
        }
        self.right = Some(frame[1] * self.gain[1]);
        Some(frame[0] * self.gain[0])
    }
}

impl Source for Channels {
    // Each named effect is one WAV span with a fixed sample rate.
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(2).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        self.source.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        if self.sustain.is_some() {
            None
        } else {
            self.source.total_duration()
        }
    }
}

#[cfg(test)]
fn loop_sample(id: &str) -> (Stereo, Trigger) {
    use crate::content::{AUDIO, PIP, Pack, TEST_ROOT};
    let pack = Pack::open(std::path::Path::new(TEST_ROOT).join(AUDIO)).unwrap();
    let trigger = Trigger::new(PIP.weapon_loops[id]);
    let stereo = Stereo {
        source: AudioSource {
            bytes: pack.read(&format!("sounds/{id}.wav")).unwrap().into(),
        },
        pan: 0.,
        offset: Duration::ZERO,
        trigger: Some(trigger.clone()),
    };
    (stereo, trigger)
}

#[test]
#[ignore = "requires compiled weapon loops and audio"]
fn minigun_sustains_without_replaying_spinup_and_finishes_its_tail() {
    let (stereo, trigger) = loop_sample("minigun_s");
    let mut playback = stereo.decoder();
    let rate = playback.sample_rate().get() as usize;
    let samples = |ms: usize| (rate * ms / 1000) * 2;
    // Two complete passes over the authored 1,230–2,760 ms region.
    let prefix: Vec<_> = playback.by_ref().take(samples(2760)).collect();
    let looped = &prefix[samples(1230)..];
    trigger.pause(true);
    assert!(
        playback
            .by_ref()
            .take(samples(4000))
            .eq(std::iter::repeat_n(0., samples(4000)))
    );
    trigger.pause(false);
    for _ in 0..2 {
        assert!(
            playback
                .by_ref()
                .take(looped.len())
                .eq(looped.iter().copied())
        );
    }
    // Stop early in the next pass, so the cursor jumps over the remaining
    // fire rather than playing one more complete interval.
    assert_eq!(playback.by_ref().take(samples(50)).count(), samples(50));
    trigger.release();
    let mut expected = stereo.source.decoder();
    expected.try_seek(Duration::from_millis(3160)).unwrap();
    let tail: Vec<_> = expected.flat_map(|v| [v, v]).collect();
    assert!(!tail.is_empty());
    assert!(playback.eq(tail));

    // Re-press after six ticks off a fully spun-up barrel (42 - 6).
    let resumed = Stereo {
        offset: Duration::from_millis(36 * 30),
        trigger: Some(Trigger::new(trigger.markers)),
        ..stereo
    };
    let remaining = &prefix[samples(1080)..];
    assert!(
        resumed
            .decoder()
            .take(remaining.len() + looped.len())
            .eq(remaining.iter().chain(looped).copied())
    );

    let bfg = Trigger::new(crate::content::PIP.weapon_loops["bfg_p"]);
    let mut charge = Sustain::new(&bfg, 1000, Duration::ZERO);
    assert!((0..1000).all(|_| charge.advance().is_none()));
    let mut cancelled = Sustain::new(&bfg, 1000, Duration::ZERO);
    bfg.release();
    assert_eq!(cancelled.advance(), Some(Duration::from_millis(1050)));
}

#[test]
#[ignore = "requires compiled weapon loops and audio"]
fn sustained_ray_plays_a_continuous_waveform_and_releases() {
    let (clip, trigger) = loop_sample("mray");
    let mut playback = clip.decoder();
    let rate = playback.sample_rate().get() as usize;
    let samples = |ms: usize| (rate * ms / 1000) * 2;
    let intro: Vec<_> = playback.by_ref().take(samples(3040)).collect();
    assert_eq!(intro.len(), samples(3040));
    let segment = &intro[samples(2540)..];
    let peak_step = |s: &[f32]| s.windows(3).map(|v| (v[2] - v[0]).abs()).fold(0., f32::max);
    let natural = peak_step(segment);
    let mut previous = *intro.last().unwrap();
    for _ in 0..3 {
        let pass: Vec<_> = playback.by_ref().take(segment.len()).collect();
        assert_eq!(&pass[samples(10)..], &segment[samples(10)..]);
        assert!((pass[0] - previous).abs() <= natural && peak_step(&pass) <= natural + 1e-5);
        previous = *pass.last().unwrap();
    }
    trigger.release();
    let tail = playback.take(samples(2000)).count();
    assert!(tail > 0 && tail < samples(2000));
}
