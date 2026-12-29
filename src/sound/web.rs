//! Open CPAL's Web Audio context in a real user gesture. Keep the score
//! compressed and let the browser stream it independently of frame time.
use super::*;
use rodio::{DeviceSinkBuilder, MixerDeviceSink, mixer::Mixer};
use std::sync::{Arc, OnceLock};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = rrAudio, js_name = unlock)]
    fn unlock(open: JsValue);
    #[wasm_bindgen(js_namespace = rrAudio, js_name = music)]
    fn play(bytes: &[u8], volume: f32, plays: u16) -> Player;
    type Player;
    #[wasm_bindgen(method, setter)]
    fn set_volume(this: &Player, volume: f32);
    #[wasm_bindgen(method)]
    fn stop(this: &Player);
}

#[derive(Resource, Default)]
pub(super) struct Output(Arc<OnceLock<MixerDeviceSink>>);

impl Output {
    pub(super) fn mixer(&self) -> Option<&Mixer> {
        self.0.get().map(MixerDeviceSink::mixer)
    }
}

pub(super) fn install(app: &mut App) {
    let output = Output::default();
    let device = output.0.clone();
    unlock(Closure::once_into_js(
        move || match DeviceSinkBuilder::open_default_sink() {
            Ok(stream) => device.set(stream).expect("one browser audio device"),
            Err(error) => warn!("Web Audio unavailable: {error}"),
        },
    ));
    app.insert_resource(output)
        .add_systems(PostUpdate, stream.after(levels));
}

#[derive(Component)]
struct Pending(Handle<AudioSource>);

pub(super) fn song(server: &AssetServer, id: &str) -> impl Component {
    // AudioLoader loads raw bytes. Never hand the Opus data to the WAV decoder.
    Pending(server.load(format!("music/{id}.opus")))
}

#[derive(Component)]
pub(super) struct Stream(Player);

impl Drop for Stream {
    fn drop(&mut self) {
        self.0.stop();
    }
}

// The memorial uses the regular WAV sink.
pub(super) type Playing = Or<(With<AudioSink>, With<Stream>)>;

fn stream(
    mut commands: Commands,
    sources: Res<Assets<AudioSource>>,
    global: Res<GlobalVolume>,
    pending: Query<(Entity, &Pending, &Track, &PlaybackSettings)>,
    playing: Query<(&Stream, Ref<PlaybackSettings>)>,
) {
    let gain = |settings: &PlaybackSettings| (settings.volume * global.volume).to_linear().min(1.);
    for (entity, pending, track, settings) in &pending {
        let Some(source) = sources.get(&pending.0) else {
            continue;
        };
        let plays = track.plays.map_or(0, NonZeroU16::get);
        let player = play(&source.bytes, gain(settings), plays);
        // The blob owns an independent copy. Release the loaded asset now.
        commands
            .entity(entity)
            .remove::<Pending>()
            .insert(Stream(player));
    }
    for (stream, settings) in &playing {
        if global.is_changed() || settings.is_changed() {
            stream.0.set_volume(gain(&settings));
        }
    }
}
