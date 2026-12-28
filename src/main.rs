#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use bevy::prelude::AppExit;
use rust_remains::client::Settings;
use std::{env, error::Error};

fn main() -> Result<AppExit, Box<dyn Error>> {
    let started = std::time::Instant::now();
    let probe = env::args().any(|arg| arg == "--check-startup");
    let exe = env::current_exe()?;
    let profile = if probe {
        env::temp_dir().join("rust-remains-startup")
    } else {
        exe.with_file_name("user")
    };
    // Windows release builds have no console. Keep the original hook for
    // stderr when the packager runs the same client with redirected output.
    let log = profile.join("last-panic.txt");
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        if let Some(dir) = log.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(
            &log,
            format!(
                "Rust Remains {}\n{panic}\n{}",
                rust_remains::VERSION_LABEL,
                std::backtrace::Backtrace::force_capture()
            ),
        );
        previous(panic);
    }));
    let skip_training = env::args().any(|arg| arg == "--skip-training");
    let training = !probe && (skip_training || env::args().any(|arg| arg == "--training"));
    let settings = if training || probe {
        Settings::default()
    } else {
        Settings::load(&profile)
    };
    let lang = env::args()
        .find_map(|s| rust_remains::content::language_code(s.strip_prefix("--")?))
        .unwrap_or(settings.language());
    let local = exe.with_file_name("data");
    let directory = if local.is_dir() {
        local
    } else {
        env::current_dir()?.join(".build/play")
    };
    let mut app =
        rust_remains::client::application_at(&directory, lang, !probe, training.then_some([4, 1]))?;
    if probe {
        eprintln!("application built at {:?}", started.elapsed());
    }
    if !training {
        rust_remains::play::save::enable(&mut app, profile.join("saves"));
        rust_remains::client::enable_title(&mut app, &directory, lang)?;
        if !probe {
            settings.enable(&mut app, &profile);
        }
    }
    if skip_training {
        app.insert_resource(rust_remains::play::Loadout::SkipTraining);
    }
    if probe {
        rust_remains::client::check_startup(
            &mut app,
            started,
            env::args().any(|arg| arg == "--skip-tutorial"),
            env::args().any(|arg| arg == "--debug-save"),
        );
    }
    Ok(app.run())
}
