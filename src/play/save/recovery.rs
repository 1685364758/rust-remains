//! A dry run must notice any repair without publishing it as a live event.
pub(crate) use super::platform::log;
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
