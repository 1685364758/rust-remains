//! Portable preferences shared by characters. Save slots have their own lifetime.
use crate::{
    client::title::{Files, Title},
    content::{LANGUAGES, language_code},
    input::Bindings,
    options::{GameOptions, PickupRule},
    pip::Menu,
    play::Focus,
    room::Appearance,
    sound::Mix,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::{self, File},
    io::{Read, Write},
};
use std::{io, path::Path};

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = readSettings)]
    fn read_settings() -> Result<Option<js_sys::Uint8Array>, wasm_bindgen::JsValue>;
    #[wasm_bindgen(catch, js_name = writeSettings)]
    fn write_settings(data: &[u8]) -> Result<(), wasm_bindgen::JsValue>;
}

const FILE: &str = "settings.pc";
const VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
pub struct Settings {
    language: String,
    appearance: Appearance,
    game: GameOptions,
    pub audio: Mix,
    pub bindings: Bindings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: LANGUAGES[0].into(),
            appearance: default(),
            game: default(),
            audio: default(),
            bindings: default(),
        }
    }
}

impl Settings {
    pub fn language(&self) -> &str {
        &self.language
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (&VERSION, payload) = bytes.split_first()? else {
            return None;
        };
        let (mut settings, mut rest) = postcard::take_from_bytes::<Self>(payload).ok()?;
        if !rest.is_empty() {
            (settings.game.frame_rate, rest) = postcard::take_from_bytes(rest).ok()?;
        }
        (rest.is_empty()
            && language_code(&settings.language).is_some()
            && settings.appearance.valid()
            && settings.game.disabled_pickups >> PickupRule::ALL.len() == 0
            && settings.audio.valid())
        .then_some(settings)
    }

    pub fn load(user: &Path) -> Self {
        let path = user.join(FILE);
        // Even two custom buttons on every control fit in 4 KiB.
        const LIMIT: usize = 4096;
        #[cfg(not(target_arch = "wasm32"))]
        let data = File::open(&path).and_then(|file| {
            let mut bytes = Vec::new();
            file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
            Ok(Some(bytes))
        });
        #[cfg(target_arch = "wasm32")]
        let data = read_settings()
            .map(|bytes| bytes.map(|b| b.to_vec()))
            .map_err(|e| io::Error::other(format!("{e:?}")));
        match data {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                if bytes.len() <= LIMIT
                    && let Some(settings) = Self::decode(&bytes)
                {
                    return settings;
                }
                warn!("Invalid settings in {}", path.display());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => warn!("Unable to read {}: {e}", path.display()),
        }
        default()
    }

    fn write(&self, _path: &Path) -> io::Result<()> {
        let bytes = postcard::to_allocvec(&(VERSION, self, self.game.frame_rate))
            .map_err(io::Error::other)?;
        #[cfg(not(target_arch = "wasm32"))]
        return replace(_path, &[&bytes]);
        #[cfg(target_arch = "wasm32")]
        {
            write_settings(&bytes).map_err(|e| io::Error::other(format!("{e:?}")))
        }
    }

    pub fn enable(mut self, app: &mut App, user: &Path) {
        let path = user.join(FILE);
        app.insert_resource(self.bindings.clone())
            .insert_resource(self.game)
            .insert_resource(self.audio);
        app.world_mut().resource_mut::<Menu>().new_game_appearance = self.appearance;
        // A command-line language only lasts for this run. Persist actual menu choices.
        let mut active = app
            .world()
            .get_resource::<Files>()
            .map(|f| f.language.clone());
        app.add_systems(
            Last,
            move |mut commands: Commands,
                  files: Option<Res<Files>>,
                  menu: Res<Menu>,
                  bindings: Res<Bindings>,
                  game: Res<GameOptions>,
                  audio: Res<Mix>,
                  mut exit: MessageReader<AppExit>| {
                let quitting = exit.read().next().is_some();
                let mut changed = false;
                if let (Some(active), Some(files)) = (&mut active, files)
                    && *active != files.language
                {
                    active.clone_from(&files.language);
                    self.language.clone_from(active);
                    changed = true;
                }
                if bindings.is_changed() && *bindings != self.bindings {
                    self.bindings.clone_from(&bindings);
                    changed = true;
                }
                if (quitting || !menu.open) && self.game != *game {
                    self.game = *game;
                    changed = true;
                }
                if (quitting || !menu.adjusting()) && self.audio != *audio {
                    self.audio = *audio;
                    changed = true;
                }
                if self.appearance != menu.new_game_appearance {
                    self.appearance = menu.new_game_appearance;
                    changed = true;
                }
                if changed && let Err(error) = self.write(&path) {
                    warn!("Unable to write {}: {error}", path.display());
                    commands.queue(report_write_failure);
                }
            },
        );
    }
}

fn report_write_failure(world: &mut World) {
    let key = "info/settingsWriteFailed";
    if world.resource::<Menu>().open {
        let now = world.resource::<Time<Real>>().elapsed_secs_f64();
        world.resource_mut::<Menu>().report(key, now);
    } else if let Some(mut title) = world.get_resource_mut::<Title>() {
        title.report(key);
    } else {
        world.resource_mut::<Focus>().notify(key);
    }
}

/// Publish only after the complete file has reached disk. Temporary files
/// stay in the destination folder so a rename never crosses volumes.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn replace(path: &Path, chunks: &[&[u8]]) -> io::Result<()> {
    replace_with(path, |file| {
        for chunk in chunks {
            file.write_all(chunk)?;
        }
        Ok(())
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn replace_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let temp = path.with_extension(format!("{}.tmp", fastrand::u64(..)));
    let mut file = File::create_new(&temp)?;
    let result = (move || {
        write(&mut file)?;
        file.sync_all()
    })()
    .and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[test]
fn settings_reject_unknown_versions_incomplete_records_and_invalid_values() {
    let mut settings = Settings::default();
    let mut data = postcard::to_allocvec(&(VERSION, &settings)).unwrap();
    assert_eq!(
        Settings::decode(&data).unwrap().game.frame_rate,
        crate::options::FrameRate::VSync
    );
    assert!(Settings::decode(&data[..data.len() - 1]).is_none());
    data.push(u8::MAX);
    assert!(Settings::decode(&data).is_none());
    data.pop();
    data[0] = VERSION + 1;
    assert!(Settings::decode(&data).is_none());
    settings.appearance.hair = 0;
    assert!(Settings::decode(&postcard::to_allocvec(&(VERSION, settings)).unwrap()).is_none());
}
