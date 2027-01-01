// Link Bevy and Avian once for all public simulation tests.
mod coop;
mod input;
mod interaction;
mod inventory;
mod motion;
mod physics;

#[cfg(feature = "physics")]
fn simulation(pack: &rust_remains::content::Pack) -> bevy::prelude::App {
    use bevy::{input::InputPlugin, prelude::*, time::TimeUpdateStrategy};
    use rust_remains::{
        SIMULATION_HZ, SimulationPlugin, catalog::Catalog, creature::CreatureData,
        pip_data::PipData, pulse::PulseData,
    };
    use std::time::Duration;

    let mut app = App::new();
    app.insert_resource(Catalog::decode(&pack.read("inventory").unwrap()).unwrap())
        .insert_resource(pack.decode::<PipData>("pip").unwrap())
        .insert_resource(pack.decode::<PulseData>("pulse").unwrap())
        .insert_resource(pack.decode::<CreatureData>("creatures").unwrap())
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
