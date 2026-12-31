//! Sample the gameplay pivot once, before tracks and physics advance.
//! A body may have several independent sprites (including a world-space shadow).
use super::*;
use crate::play::{BarrelOf, Falling, platforms::Travel, toss::Toss};

#[derive(Component, Default)]
pub(crate) struct PreviousPose(Option<(Vec2, Rotation)>);

pub(super) fn install(app: &mut App) {
    app.register_required_components::<Falling, PreviousPose>()
        .register_required_components::<Travel, PreviousPose>()
        .register_required_components::<Drop, PreviousPose>()
        .register_required_components::<Toss, PreviousPose>()
        .register_required_components::<crate::creature::Turret, PreviousPose>()
        .register_required_components::<BarrelOf, PreviousPose>()
        .add_systems(FixedPreUpdate, capture);
}

fn capture(
    mut bodies: Query<(&Position, Option<&Rotation>, &mut PreviousPose), Without<Toss>>,
    mut charges: Query<(&Toss, &mut PreviousPose)>,
) {
    for (position, rotation, mut prev) in &mut bodies {
        prev.0 = Some((position.0, rotation.copied().unwrap_or_default()));
    }
    // A thrown item's physical anchor may be at the support, not its drawing pivot.
    for (charge, mut prev) in &mut charges {
        let (at, angle) = charge.pose();
        prev.0 = Some((at, Rotation::radians(angle)));
    }
}

impl PreviousPose {
    pub(crate) fn center(
        previous: Option<&Self>,
        brain: Option<&crate::creature::Brain>,
        at: Vec2,
        t: f32,
    ) -> Vec2 {
        match brain {
            Some(unit) => unit.display_center(at, t),
            None => Self::position(previous, at, t),
        }
    }

    // Newly spawned bodies, including arrivals in another room, have no
    // previous coordinates until their first full simulation step.
    pub(crate) fn position(previous: Option<&Self>, at: Vec2, t: f32) -> Vec2 {
        match previous.and_then(|p| p.0) {
            Some((from, _)) if from != at => from.lerp(at, t),
            _ => at,
        }
    }

    pub(crate) fn rotation(previous: Option<&Self>, rotation: Rotation, t: f32) -> Rotation {
        match previous.and_then(|p| p.0) {
            Some((_, from)) if from != rotation => from.slerp(rotation, t),
            _ => rotation,
        }
    }

    pub(crate) fn sample(
        previous: Option<&Self>,
        at: Vec2,
        rotation: Rotation,
        t: f32,
    ) -> (Vec2, Rotation) {
        (
            Self::position(previous, at, t),
            Self::rotation(previous, rotation, t),
        )
    }
}

#[test]
fn prop_motion_starts_at_arrival_and_interpolates_only_the_last_step() {
    let mut app = App::new();
    install(&mut app);
    let world = app.world_mut();
    let body = world
        .spawn((
            Falling::default(),
            Position(Vec2::X),
            Rotation::degrees(179.),
        ))
        .id();
    let current = vec2(2., 3.);
    let angle = Rotation::degrees(-179.);
    let sample = |world: &World| PreviousPose::sample(world.get(body), current, angle, 0.5);
    assert_eq!(sample(world), (current, angle));
    world.run_schedule(FixedPreUpdate);
    world.entity_mut(body).insert((Position(current), angle));
    let (at, turn) = sample(world);
    assert_eq!(at, vec2(1.5, 1.5));
    assert!((turn.cos + 1.).abs() < 1e-5);
    world.run_schedule(FixedPreUpdate);
    assert_eq!(sample(world), (current, angle));
}
