//! A dry run must notice any repair without publishing it as a live event.
use super::*;
use std::{cell::Cell, fmt};

pub(crate) const REPAIR: &str = "rust_remains::save::repair";
pub(crate) const TRAVEL: &str = "rust_remains::save::travel_failed";

thread_local! {
    // Reconstruction is synchronous. Keep probes isolated from other ECS workers.
    static CHECK: Cell<Option<bool>> = const { Cell::new(None) };
}

pub(super) fn clean(check: impl FnOnce() -> bool) -> bool {
    struct Reset(Option<bool>);
    impl std::ops::Drop for Reset {
        fn drop(&mut self) {
            CHECK.set(self.0);
        }
    }
    let _guard = Reset(CHECK.replace(Some(true)));
    check() && CHECK.get() == Some(true)
}

pub(crate) fn warn(message: fmt::Arguments<'_>) {
    if CHECK.get().is_some() {
        CHECK.set(Some(false));
    } else {
        bevy::log::warn!(target: REPAIR, "{message}");
    }
}

pub(crate) fn travel_failed(message: fmt::Arguments<'_>) {
    bevy::log::warn!(target: TRAVEL, "{message}");
}

// Browser warnings already go to the developer console.
#[cfg(target_arch = "wasm32")]
pub(crate) fn log(_: &World, _: &str) {}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn log(world: &World, details: &str) {
    use std::io::Write;
    let Some(storage) = world.get_resource::<Storage>() else {
        return;
    };
    let save = || -> io::Result<()> {
        let path = storage.folder.join("recovery.log");
        std::fs::create_dir_all(&storage.folder)?;
        if path.metadata().is_ok_and(|m| m.len() >= 64 * 1024) {
            std::fs::rename(&path, path.with_extension("old.log"))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        writeln!(file, "[{}] {details}", now.as_secs())
    };
    if let Err(error) = save() {
        bevy::log::warn!("Could not record save diagnostics: {error}");
    }
}
