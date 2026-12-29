#![cfg(feature = "physics")]

use avian2d::prelude::*;
use bevy::{prelude::*, time::TimeUpdateStrategy};
use rust_remains::{SIMULATION_HZ, SimulationPlugin, physics::Layer};
use std::time::Duration;

#[test]
fn crossing_a_grounded_container_does_not_push_it() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, SimulationPlugin))
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs(1) / SIMULATION_HZ,
        ));
    app.finish();
    app.cleanup();
    let world = app.world_mut();
    world.spawn((
        Layer::solid(Collider::rectangle(12., 1.)),
        Position::from_xy(0., -0.5),
    ));
    let container = world
        .spawn((
            Layer::movable(Collider::rectangle(1., 1.)),
            Position::from_xy(0., 2.),
        ))
        .id();
    let player = world
        .spawn((
            Layer::actor(Collider::rectangle(0.5, 0.8)),
            Position::from_xy(-2., 0.5),
        ))
        .id();
    app.update();
    for _ in 0..SIMULATION_HZ {
        app.update();
    }
    let landed = app.world().get::<Position>(container).unwrap().0;
    assert!(
        (landed.y - 0.5).abs() < 0.02,
        "container did not land: {landed:?}"
    );

    app.world_mut()
        .entity_mut(player)
        .insert(LinearVelocity(vec2(4., 0.)));
    for _ in 0..SIMULATION_HZ {
        app.update();
    }
    let after = app.world().get::<Position>(container).unwrap().0;
    assert!(after.abs_diff_eq(landed, 0.02));
    let end = app.world().get::<Position>(player).unwrap().0;
    assert!(
        end.abs_diff_eq(vec2(2., 0.5), 0.01),
        "unexpected actor position: {end:?}"
    );
}
