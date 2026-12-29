//! Device-independent Rodio playback. Only the output stream and Opus
//! decoder differ between Windows and the browser.
use super::{output::Output, *};
use bevy::audio::{AudioLoader, Decodable, PlaybackMode, Source};
use rodio::Player;

pub(super) fn install(app: &mut App) {
    app.init_resource::<GlobalVolume>()
        .init_asset::<AudioSource>()
        .init_asset_loader::<AudioLoader>()
        .init_asset::<pan::Stereo>()
        .add_systems(
            PostUpdate,
            (start::<AudioSource>, start::<pan::Stereo>).after(levels),
        )
        .add_systems(Last, finished);
}

pub(super) trait Playback: Asset + Decodable {
    fn stream_for(&self, _track: Option<&Track>) -> Self::Decoder {
        self.decoder()
    }
}

impl Playback for AudioSource {}
impl Playback for pan::Stereo {}

pub(super) fn start<A: Playback>(
    mut commands: Commands,
    output: Res<Output>,
    sources: Res<Assets<A>>,
    volume: Res<GlobalVolume>,
    pending: Query<
        (Entity, &AudioPlayer<A>, &PlaybackSettings, Option<&Track>),
        Without<AudioSink>,
    >,
) {
    let Some(mixer) = output.mixer() else { return };
    for (entity, audio, settings, track) in &pending {
        let Some(source) = sources.get(&audio.0) else {
            continue;
        };
        let player = Player::connect_new(mixer);
        player.set_volume((settings.volume * volume.volume).to_linear());
        let decoder = source.stream_for(track);
        // Infinite streams loop at packet boundaries. Rodio repeat_infinite
        // buffers the whole decoded source, so reserve it for finite clips.
        if matches!(settings.mode, PlaybackMode::Loop) && decoder.total_duration().is_some() {
            player.append(decoder.repeat_infinite());
        } else {
            player.append(decoder);
        }
        commands.entity(entity).insert(AudioSink::new(player));
    }
}

pub(super) fn finished(
    mut commands: Commands,
    voices: Query<(Entity, &AudioSink, &PlaybackSettings)>,
) {
    for (entity, sink, settings) in &voices {
        if matches!(settings.mode, PlaybackMode::Despawn) && sink.empty() {
            commands.entity(entity).despawn();
        }
    }
}
