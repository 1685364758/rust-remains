// Link Bevy and Avian once for all public simulation tests.
#[cfg(feature = "coop")]
mod coop;
mod input;
mod interaction;
mod inventory;
mod motion;
mod physics;

use rust_remains::{catalog::Catalog, content::Pack};
use std::sync::LazyLock;

static GAME: LazyLock<Pack> =
    LazyLock::new(|| Pack::game(concat!(env!("CARGO_MANIFEST_DIR"), "/.build/play")).unwrap());

fn compiled_catalog() -> Catalog {
    Catalog::decode(&GAME.read("inventory").unwrap()).unwrap()
}

#[cfg(feature = "physics")]
fn simulation() -> bevy::prelude::App {
    use bevy::{input::InputPlugin, prelude::*, time::TimeUpdateStrategy};
    use rust_remains::{
        SIMULATION_HZ, SimulationPlugin, creature::CreatureData, pip_data::PipData,
        pulse::PulseData,
    };
    use std::time::Duration;

    let mut app = App::new();
    app.insert_resource(compiled_catalog())
        .insert_resource(GAME.decode::<PipData>("pip").unwrap())
        .insert_resource(GAME.decode::<PulseData>("pulse").unwrap())
        .insert_resource(GAME.decode::<CreatureData>("creatures").unwrap())
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs(1) / SIMULATION_HZ,
        ))
        .add_plugins((
            MinimalPlugins,
            InputPlugin,
            TransformPlugin,
            SimulationPlugin,
        ));
    app
}
