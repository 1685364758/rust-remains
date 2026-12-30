//! The simulation progresses independently of render frames.
use bevy::prelude::*;

#[cfg(feature = "physics")]
pub mod breakable;
pub mod catalog;
pub mod content;
#[cfg(feature = "physics")]
pub mod creature;
#[cfg(feature = "client")]
mod cursor;
#[cfg(feature = "client")]
mod equipped;
#[cfg(feature = "client")]
mod held;
pub mod input;
pub mod inventory;
#[cfg(feature = "physics")]
pub mod magazine;
#[cfg(feature = "physics")]
mod motion;
#[cfg(feature = "physics")]
pub mod physics;
#[cfg(feature = "client")]
mod pip;
pub mod pip_data;
#[cfg(feature = "client")]
mod profile;
pub mod progression;
#[cfg(feature = "physics")]
pub mod pulse;

pub const VERSION_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"));
pub const SIMULATION_HZ: u32 = 128;

/// Both visible and neighbouring rooms use the same simulation units,
/// collision hooks and pose authority. Sprites never move a rigid body.
#[cfg(feature = "physics")]
pub(crate) struct BodyPhysics;

#[cfg(feature = "physics")]
impl Plugin for BodyPhysics {
    fn build(&self, app: &mut App) {
        use avian2d::physics_transform::PhysicsTransformConfig;
        app.insert_resource(PhysicsTransformConfig {
            transform_to_position: false,
            transform_to_collider_scale: false,
            propagate_before_physics: false,
            ..default()
        })
        .add_plugins(
            avian2d::prelude::PhysicsPlugins::default()
                .with_collision_hooks::<physics::PlatformHooks>(),
        );
    }
}

pub struct SimulationPlugin;

// Small, mostly dependent systems are faster without a worker handoff
// per system. Keep Avian's parallel work and rendering independent.
fn fixed_executor(schedule: &mut Schedule) {
    schedule.set_executor(bevy::ecs::schedule::SingleThreadedExecutor::new());
}

impl Plugin for SimulationPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(feature = "physics")]
        app.add_plugins(BodyPhysics);

        app.edit_schedule(FixedFirst, fixed_executor)
            .edit_schedule(FixedPreUpdate, fixed_executor)
            .edit_schedule(FixedUpdate, fixed_executor)
            .edit_schedule(FixedPostUpdate, fixed_executor)
            .edit_schedule(FixedLast, fixed_executor);
        app.add_plugins(input::ControlsPlugin)
            .insert_resource(Time::<Fixed>::from_hz(f64::from(SIMULATION_HZ)))
            .add_systems(FixedUpdate, inventory::advance_switches);
    }
}
#[cfg(feature = "client")]
pub mod checkpoint;
#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "client")]
mod hud;
pub mod motor;
#[cfg(feature = "physics")]
pub mod options;
#[cfg(feature = "physics")]
pub mod play;
pub mod room;
#[cfg(feature = "client")]
pub mod sound;
#[cfg(feature = "physics")]
pub mod story;
pub mod terrain;
#[cfg(feature = "client")]
pub mod vector;

#[cfg(feature = "client")]
#[test]
fn gameplay_schedules_initialize_without_access_conflicts() {
    use bevy::{
        ecs::schedule::Schedules,
        shader::{Shader, ShaderLoader},
    };

    // Validate Bevy's actual system parameters and ordering edges. Don't
    // create a window, run a frame, load a region or touch player saves.
    let mut app = App::new();
    // Pip-Buck registers an embedded UI shader for the display stand.
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Shader>()
        .init_asset_loader::<ShaderLoader>();
    app.add_plugins((
        SimulationPlugin,
        play::PlayPlugin,
        creature::CreaturePlugin,
        story::StoryPlugin,
        checkpoint::CheckpointPlugin,
        hud::HudPlugin,
        pip::PipPlugin { watch_focus: false },
    ));
    let world = app.world_mut();
    let labels: Vec<_> = world
        .resource::<Schedules>()
        .iter()
        .map(|(_, schedule)| schedule.label())
        .collect();
    for label in labels {
        world.schedule_scope(label, |world, schedule| {
            schedule.initialize(world).unwrap();
        });
    }
}
