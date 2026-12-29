//! Keep device discovery and WASAPI stream creation off the frame thread.
//! Bevy's stock audio output opens only once, even when startup has no device.
use super::*;
use bevy::audio::PlaybackMode;
use rodio::{
    DeviceSinkBuilder,
    cpal::{
        self,
        traits::{DeviceTrait, HostTrait},
    },
    mixer::Mixer,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

#[derive(Resource, Default)]
pub(super) struct Output(Option<Mixer>);

impl Output {
    pub(super) fn mixer(&self) -> Option<&Mixer> {
        self.0.as_ref()
    }
}

pub(super) type Playing = With<AudioSink>;

pub(super) fn song(server: &AssetServer, id: &str) -> impl Component {
    AudioPlayer::<music_stream::Song>(server.load(format!("music/{id}.opus")))
}

impl mixer::Playback for music_stream::Song {
    fn stream_for(&self, track: Option<&Track>) -> Self::Decoder {
        self.stream(track.and_then(|t| t.plays))
    }
}

#[derive(Resource)]
struct Devices {
    changes: Mutex<mpsc::Receiver<Option<Mixer>>>,
    // Dropping the app disconnects the worker, even without an output device.
    _lifetime: mpsc::Sender<()>,
}

pub(super) fn install(app: &mut App) {
    let (tx, rx) = mpsc::channel();
    let (stop, shutdown) = mpsc::channel();
    std::thread::Builder::new()
        .name("audio-output".into())
        .spawn(move || {
            let host = cpal::default_host();
            let mut live = None;
            loop {
                let device = host.default_output_device();
                let id = device.as_ref().and_then(|d| d.id().ok());
                let healthy =
                    live.as_ref()
                        .is_some_and(|(key, failed, _): &(_, Arc<AtomicBool>, _)| {
                            key == &id && !failed.load(Ordering::Relaxed)
                        });
                if !healthy {
                    let previous = live.take();
                    if let Some(device) = device {
                        let failed = Arc::new(AtomicBool::new(false));
                        let error = failed.clone();
                        if let Ok(mut stream) =
                            DeviceSinkBuilder::from_device(device).and_then(|builder| {
                                builder
                                    .with_error_callback(move |_| {
                                        error.store(true, Ordering::Relaxed);
                                    })
                                    .open_sink_or_fallback()
                            })
                        {
                            stream.log_on_drop(false);
                            if tx.send(Some(stream.mixer().clone())).is_err() {
                                break;
                            }
                            live = Some((id, failed, stream));
                        }
                    }
                    if live.is_none() && previous.is_some() && tx.send(None).is_err() {
                        break;
                    }
                }
                if !matches!(
                    shutdown.recv_timeout(Duration::from_secs(1)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        })
        .expect("audio device monitor");
    app.insert_resource(Devices {
        changes: Mutex::new(rx),
        _lifetime: stop,
    })
    .init_resource::<Output>()
    .init_asset::<music_stream::Song>()
    .init_asset_loader::<music_stream::Loader>()
    .add_systems(First, reconnect)
    .add_systems(PostUpdate, mixer::start::<music_stream::Song>.after(levels));
}

fn reconnect(
    mut commands: Commands,
    devices: Res<Devices>,
    mut output: ResMut<Output>,
    voices: Query<(Entity, &PlaybackSettings), With<AudioSink>>,
) {
    let Some(next) = devices.changes.lock().unwrap().try_iter().last() else {
        return;
    };
    output.0 = next;
    for (entity, settings) in &voices {
        // Only persistent loops start again. Never replay old gunshots.
        if matches!(settings.mode, PlaybackMode::Loop) {
            commands.entity(entity).remove::<AudioSink>();
        } else if matches!(settings.mode, PlaybackMode::Despawn) {
            commands.entity(entity).despawn();
        }
    }
}

#[test]
#[ignore = "requires compiled gameplay.rrpack"]
fn exhausted_music_keeps_its_channel_across_pause_and_resume() {
    use bevy::audio::{ChannelCount, SampleRate};
    use rodio::Player;
    let (journey, room) = Journey::enter(crate::content::test_land("surf"), None).unwrap();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .insert_resource(journey)
        .insert_resource(room)
        .insert_resource(Music(String::new()))
        .init_resource::<Mix>()
        .init_resource::<crate::creature::CreatureData>()
        .init_resource::<crate::story::StoryState>()
        .add_message::<Loaded>()
        .add_message::<StoryCommand>()
        .add_systems(Update, music)
        .add_systems(Last, mixer::finished);
    // An exhausted player on a private mixer needs no hardware or audio file.
    let (mixer, _output) = rodio::mixer::mixer(
        ChannelCount::new(2).unwrap(),
        SampleRate::new(48_000).unwrap(),
    );
    let plays = NonZeroU16::new(1);
    let id = "test_score".to_owned();
    let entity = app
        .world_mut()
        .spawn((
            Track {
                id: id.clone(),
                plays,
            },
            PlaybackSettings::ONCE,
            AudioSink::new(Player::connect_new(&mixer)),
        ))
        .id();
    app.world_mut()
        .write_message(StoryCommand::Music(id, plays));
    for paused in [false, true, true, false] {
        let mut time = app.world_mut().resource_mut::<Time<Virtual>>();
        if paused {
            time.pause();
        } else {
            time.unpause();
        }
        app.update();
        let world = app.world();
        assert!(world.get::<AudioSink>(entity).unwrap().empty());
        assert!(world.get::<Fading>(entity).is_none());
    }
}
