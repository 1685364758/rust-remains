#![cfg(feature = "physics")]

use avian2d::prelude::*;
use bevy::{ecs::system::RunSystemOnce, prelude::*, time::TimeUpdateStrategy};
use rust_remains::{SIMULATION_HZ, SimulationPlugin, physics::Layer};
use std::time::Duration;

#[test]
fn actor_passes_through_a_grounded_container_but_sees_the_wall_behind_it() {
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
    let wall = world
        .spawn((
            Layer::solid(Collider::rectangle(1., 2.)),
            Position::from_xy(3.5, 1.),
        ))
        .id();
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

    // Same geometry, two independent questions: what can be interacted with,
    // and how far could a kinematic actor move before hitting solid terrain?
    let (first, obstacle) = app
        .world_mut()
        .run_system_once(|query: SpatialQuery| {
            let cast = |filter: SpatialQueryFilter| {
                query
                    .cast_shape(
                        &Collider::rectangle(0.5, 0.8),
                        vec2(-2., 0.5),
                        0.,
                        Dir2::X,
                        &ShapeCastConfig::default(),
                        &filter,
                    )
                    .unwrap()
                    .entity
            };
            (
                cast(SpatialQueryFilter::from_mask([
                    Layer::Solid,
                    Layer::Movable,
                ])),
                cast(Layer::Actor.sweep_filter()),
            )
        })
        .unwrap();
    assert_eq!((first, obstacle), (container, wall));

    app.world_mut()
        .entity_mut(player)
        .insert(LinearVelocity(vec2(4., 0.)));
    for step in 1..=SIMULATION_HZ {
        app.update();
        let x = app.world().get::<Position>(player).unwrap().x;
        let expected = -2.0 + (4.0 * step as f32 / SIMULATION_HZ as f32);
        assert!(
            (x - expected).abs() < 0.001,
            "actor lagged at {step}: {x} vs {expected}"
        );
        let pos = app.world().get::<Position>(container).unwrap().0;
        assert!(
            (pos - landed).length() < 0.02,
            "container moved on contact: {pos:?}"
        );
    }
    let end = app.world().get::<Position>(player).unwrap().0;
    assert!(
        end.abs_diff_eq(vec2(2., 0.5), 0.01),
        "unexpected actor position: {end:?}"
    );
}
