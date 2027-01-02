//! Portable preferences shared by characters. Save slots have their own lifetime.
use crate::{
    client::title::{Files, Title},
    content::{LANGUAGES, language_code},
    input::Bindings,
    options::GameOptions,
    pip::Menu,
    play::Focus,
    room::Appearance,
    sound::Mix,
};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

const FILE: &str = "settings.pc";
const VERSION: u8 = 1;
// Even two custom buttons on every control fit in 4 KiB.
const LIMIT: usize = 4096;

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
            && settings.game.pickups.valid()
            && settings.audio.valid())
        .then_some(settings)
    }

    pub fn load(user: &Path) -> Self {
        let path = user.join(FILE);
        match store::read(&path) {
            Ok(bytes) => {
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

    fn write(&self, path: &Path) -> io::Result<()> {
        let bytes = postcard::to_allocvec(&(VERSION, self, self.game.frame_rate))
            .map_err(io::Error::other)?;
        store::write(path, &bytes)
    }

    pub fn enable(mut self, app: &mut App, user: &Path) {
        let path = user.join(FILE);
        app.insert_resource(self.bindings.clone())
            .insert_resource(self.game)
            .insert_resource(self.audio);
        if let Some(mut menu) = app.world_mut().get_resource_mut::<Menu>() {
            menu.new_game_appearance = self.appearance;
        }
        // A command-line language only lasts for this run. Persist actual menu choices.
        let mut active = app
            .world()
            .get_resource::<Files>()
            .map(|f| f.language.clone());
        app.add_systems(
            Last,
            move |mut commands: Commands,
                  files: Option<Res<Files>>,
                  menu: Option<Res<Menu>>,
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
                if (quitting || menu.as_ref().is_none_or(|m| !m.open)) && self.game != *game {
                    self.game = *game;
                    changed = true;
                }
                if (quitting || menu.as_ref().is_none_or(|m| !m.adjusting()))
                    && self.audio != *audio
                {
                    self.audio = *audio;
                    changed = true;
                }
                if let Some(menu) = &menu
                    && self.appearance != menu.new_game_appearance
                {
                    self.appearance = menu.new_game_appearance;
                    changed = true;
                }
                if changed && let Err(error) = self.write(&path) {
                    warn!("Unable to write {}: {error}", path.display());
                    if menu.is_some() {
                        commands.queue(report_write_failure);
                    }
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
        world
            .query_filtered::<&mut Focus, Without<crate::RemotePlayer>>()
            .single_mut(world)
            .unwrap()
            .notify(key);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod store {
    use super::{LIMIT, Path, io};
    use std::{
        fs::{self, File},
        io::{Read, Write},
    };

    pub(super) fn read(path: &Path) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    pub(super) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
        replace(path, &[bytes])
    }

    /// Publish only after the complete file has reached disk. Temporary files
    /// stay in the destination folder so a rename never crosses volumes.
    pub(crate) fn replace(path: &Path, chunks: &[&[u8]]) -> io::Result<()> {
        replace_with(path, |file| {
            for chunk in chunks {
                file.write_all(chunk)?;
            }
            Ok(())
        })
    }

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
}

#[cfg(target_arch = "wasm32")]
mod store {
    use super::{Path, io};

    #[wasm_bindgen::prelude::wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(catch, js_name = readSettings)]
        fn read_settings() -> Result<Option<js_sys::Uint8Array>, wasm_bindgen::JsValue>;
        #[wasm_bindgen(catch, js_name = writeSettings)]
        fn write_settings(data: &[u8]) -> Result<(), wasm_bindgen::JsValue>;
    }

    pub(super) fn read(_: &Path) -> io::Result<Vec<u8>> {
        read_settings()
            .map_err(|e| io::Error::other(format!("{e:?}")))?
            .map(|bytes| bytes.to_vec())
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    pub(super) fn write(_: &Path, bytes: &[u8]) -> io::Result<()> {
        write_settings(bytes).map_err(|e| io::Error::other(format!("{e:?}")))
    }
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
