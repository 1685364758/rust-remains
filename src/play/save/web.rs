//! The JS host opens IndexedDB before constructing the client. Slots use the
//! same framed bytes as native saves. External files never name internal slots.
use super::*;
use js_sys::{Date, Uint8Array};
use std::path::Path;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_namespace = rrSaves)]
    fn read(name: &str) -> Result<Option<Uint8Array>, JsValue>;
    #[wasm_bindgen(catch, js_namespace = rrSaves)]
    fn write(name: &str, bytes: &[u8], backup: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_namespace = rrSaves)]
    fn committed() -> Result<bool, JsValue>;
    #[wasm_bindgen(catch, js_namespace = rrSaves, js_name = choose)]
    fn pick(label: &str, limit: u32) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_namespace = rrSaves)]
    fn selected() -> Result<Option<String>, JsValue>;
    #[wasm_bindgen(catch, js_namespace = rrSaves)]
    fn filename(label: &str, name: &str) -> Result<Option<String>, JsValue>;
    #[wasm_bindgen(catch, js_namespace = rrSaves)]
    fn download(name: &str, bytes: &[u8]) -> Result<(), JsValue>;
}

fn error(value: JsValue) -> io::Error {
    io::Error::other(format!("{value:?}"))
}

fn name(path: &Path) -> io::Result<&str> {
    path.file_name()
        .and_then(|n| n.to_str())
        .ok_or(io::ErrorKind::InvalidInput.into())
}

impl Storage {
    pub(super) fn numbered_slot(&self, _: &Path) -> Option<usize> {
        None
    }

    pub(super) fn is_backup(&self, _: &Path, _: usize) -> io::Result<bool> {
        Ok(false)
    }
}

pub(super) fn date(ms: u64) -> Option<String> {
    let local = Date::new(&JsValue::from_f64(ms as f64));
    local.get_time().is_finite().then(|| {
        format!(
            "{:04}.{:02}.{:02}  {}:{:02}",
            local.get_full_year(),
            local.get_month() + 1,
            local.get_date(),
            local.get_hours(),
            local.get_minutes()
        )
    })
}

pub(super) fn exists(path: &Path) -> io::Result<bool> {
    Ok(read(name(path)?).map_err(error)?.is_some())
}

pub(super) fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let bytes = read(name(path)?)
        .map_err(error)?
        .ok_or(io::ErrorKind::NotFound)?;
    if u64::from(bytes.length()) > file::MAX_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "save too large"));
    }
    Ok(bytes.to_vec())
}

pub(super) fn publish(
    path: &Path,
    chunks: &[&[u8]],
    verified: impl FnOnce(&[u8]) -> bool,
) -> io::Result<()> {
    let key = name(path)?;
    let backup = match read(key).map_err(error)? {
        Some(bytes)
            if u64::from(bytes.length()) > file::MAX_BYTES || !verified(&bytes.to_vec()) =>
        {
            format!("backup/{key}-{:016x}.invalid", fastrand::u64(..))
        }
        _ => format!("backup/{key}"),
    };
    write(key, &chunks.concat(), &backup).map_err(error)
}

pub(super) fn replace(path: &Path, chunks: &[&[u8]]) -> io::Result<()> {
    download(name(path)?, &chunks.concat()).map_err(error)
}

pub(super) fn choose(
    character: Option<(&str, u32)>,
    language: &Language,
) -> io::Result<Option<PathBuf>> {
    let Some((name, level)) = character else {
        pick(&language.0["pip/loadfile"].0, file::MAX_BYTES as u32).map_err(error)?;
        return Ok(None);
    };
    let names = native::SaveNames::new(name, level);
    let label = format!(
        "{}\nRemains 1.04: {}",
        language.0["pip/savefile"].0, names.flash
    );
    filename(&label, &names.native)
        .map_err(error)?
        .map(|name| native::with_extension(name.into(), Some(1)))
        .transpose()
}

impl LoadSource {
    pub(crate) fn selected() -> io::Result<Option<Self>> {
        selected()
            .map(|name| name.map(|s| Self::File(s.into())))
            .map_err(error)
    }
}

pub(super) enum Pending {
    Save { update: SlotUpdate, requested: bool },
    Switch { slot: usize, preview: Slot },
    Memorial(usize),
}

impl Session<'_, '_> {
    // A paused menu keeps its request while IndexedDB is writing. Autosaves
    // leave input alone and use the location captured when the write started.
    pub(super) fn resume(
        &mut self,
        storage: &mut Storage,
        menu: &mut Menu,
        opening: &mut Opening,
        focus: &mut Focus,
        levels: &mut MessageReader<LevelUp>,
    ) -> Option<bool> {
        let now = self.real.elapsed_secs_f64();
        if storage.pending.is_none() {
            if !opening.active && menu.browsing_saves() {
                match LoadSource::selected() {
                    Ok(Some(source)) => {
                        menu.saves.as_mut()?.request = Some(SaveRequest::Load(source));
                    }
                    Err(error) => {
                        warn!("Read browser file: {error}");
                        menu.report("info/noLoadGame", now);
                    }
                    Ok(None) => {}
                }
            }
            return Some(false);
        }
        let result = match committed() {
            Ok(false) => {
                if let Some(browser) = &mut menu.saves {
                    browser.auto_requested |= levels.read().count() != 0;
                }
                return None;
            }
            Ok(true) => Ok(()),
            Err(error) => Err(format!("{error:?}")),
        };
        let browser = menu.saves.as_mut()?;
        match storage.pending.take()? {
            Pending::Memorial(slot) => {
                self.memorial(storage, menu, opening, slot, result);
                None
            }
            Pending::Switch { slot, preview } => {
                if let Err(error) = result {
                    browser.request = None;
                    storage.report_failure("single-life", Some(slot), &self.room, &error);
                    menu.report("info/noSaveGame", now);
                    return None;
                }
                browser.slots[slot] = preview;
                Some(true)
            }
            Pending::Save { update, requested } => {
                let manual = update.manual;
                if manual {
                    browser.request = None;
                }
                if let Err(error) = result {
                    // Retain a failed level-up request across the retry cooldown.
                    browser.auto_requested |= requested;
                    if manual {
                        storage.report_failure("save", Some(update.index), &self.room, &error);
                        menu.report("info/noSaveGame", now);
                    } else {
                        self.autosave_failed(storage, focus, Some(update.index), error);
                    }
                } else {
                    update.commit(storage, browser);
                    if manual {
                        menu.report("info/SaveGame", now);
                    }
                    menu.refresh_saves(&self.data);
                }
                Some(false)
            }
        }
    }
}
