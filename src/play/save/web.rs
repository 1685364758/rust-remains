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
    #[wasm_bindgen(catch, js_namespace = rrSaves, js_name = committed)]
    fn acknowledged() -> Result<bool, JsValue>;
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

pub(super) const DEFERRED: bool = true;

pub(super) fn committed() -> io::Result<bool> {
    acknowledged().map_err(error)
}

// Warnings and failures already go to the browser console.
pub(crate) fn log(_: &World, _: &str) {}

impl Storage {
    pub(super) fn log_failure(&self, _: &str) {}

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

// The browser owns download destinations and their overwrite prompts.
pub(super) fn export_exists(_: &Path) -> io::Result<bool> {
    Ok(false)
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
    _: usize,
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
    let names = file::SaveNames::new(name, level);
    let label = format!(
        "{}\nRemains 1.04: {}",
        language.0["pip/savefile"].0, names.flash
    );
    filename(&label, &names.native)
        .map_err(error)?
        .map(|name| file::with_extension(name.into(), Some(1)))
        .transpose()
}

impl SaveTarget {
    pub(crate) fn selected() -> io::Result<Option<Self>> {
        selected()
            .map(|name| name.map(|s| Self::File(s.into())))
            .map_err(error)
    }
}
