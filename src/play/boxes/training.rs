//! Physical contacts and direct hits share the same compound shape and pivot.
use super::*;
use crate::room::Object;

/// Shares the prop collision layer but has no free motion or lift state.
#[derive(Component)]
pub(in crate::play) struct Anchored;

/// Native pixels relative to the center of the vector canvas, Y up.
/// Keep the neck and the recess behind the head open when the target tips.
#[rustfmt::skip]
const PARTS: &[&[(f32, f32)]] = &[
    // Back, flank and rump. Split the tail where it curves inwards.
    &[(-31.7, 0.), (-29.1, -11.), (5.9, -11.), (5.9, 6.9), (-3., 7.),
      (-9.4, 10.4), (-14.2, 10.8), (-22.5, 10.6), (-27.8, 8.8), (-30.3, 6.)],
    &[(-32.3, -23.2), (-29., -22.8), (-25.5, -20.), (-25.5, -11.), (-29., -14.), (-29.6, -18.)],
    // Hind legs and front legs. The gaps between the hooves are open.
    &[(-26.1, -20.), (-29.1, -11.), (-9., -11.), (-12., -20.)],
    &[(-26.1, -20.), (-27.1, -30.), (-27., -35.), (-26.3, -37.7),
      (-24., -39.3), (-16., -39.3), (-14., -38.), (-12., -20.)],
    &[(-15., -36.), (-10., -36.), (-10., -32.5), (-12., -27.), (-13.9, -32.)],
    &[(-7., -11.), (-9.6, -20.), (-10.1, -30.), (-9.4, -38.), (-6., -40.9),
      (1.3, -40.9), (3.9, -39.4), (5.9, -11.)],
    &[(3.5, -37.), (11.6, -36.7), (11.3, -34.7), (8.2, -27.), (6., -15.), (5.9, -11.)],
    // Chest, neck, muzzle and ears.
    &[(5.9, -9.1), (9.8, -5.), (11.4, -1.), (12.2, 4.5), (11.5, 11.),
      (-1.5, 11.), (-2., 6.9), (5.9, 6.9)],
    &[(-1.5, 11.), (18.3, 10.2), (25.3, 11.8), (29.2, 14.8), (30.4, 17.3),
      (29.1, 28.7), (27.3, 34.3), (25., 37.3), (19.4, 41.), (-2.4, 41.), (-1.2, 17.)],
    &[(-2.2, 28.), (-4.6, 36.8), (-4., 41.), (-2.4, 44.8), (-0.4, 46.7), (3.7, 41.7), (6., 40.8)],
    &[(8.7, 41.), (19.4, 41.), (17.8, 44.8), (14.8, 47.4), (13., 45.), (12.4, 43.2)],
];

fn scale(left: bool) -> Vec2 {
    vec2(if left { -1. } else { 1. }, 1.) / TILE
}

fn build(left: bool) -> Collider {
    let scale = scale(left);
    let parts = PARTS.iter().map(|part| {
        let points: Vec<_> = part.iter().map(|&(x, y)| vec2(x, y) * scale).collect();
        let hull = Collider::convex_hull(&points).expect("nondegenerate training part");
        (Position::default(), Rotation::IDENTITY, hull)
    });
    Collider::compound(parts.collect())
}

pub(in crate::play) fn collider(obj: &Object) -> &'static Collider {
    use std::sync::LazyLock;
    static RIGHT: LazyLock<Collider> = LazyLock::new(|| build(false));
    static LEFT: LazyLock<Collider> = LazyLock::new(|| build(true));
    if obj.actor.as_ref().is_some_and(|a| a.facing < 0) {
        &LEFT
    } else {
        &RIGHT
    }
}

/// Rotating the bounding rectangle would support the target on empty
/// corners. Project each vertex around the same pivot as the sprite.
pub(super) fn bounds(obj: &Object, rotation: Rotation) -> Rect {
    let scale = scale(obj.actor.as_ref().is_some_and(|a| a.facing < 0));
    let mut bounds = Rect::EMPTY;
    for &(x, y) in PARTS.iter().flat_map(|part| part.iter()) {
        let point = rotation * (vec2(x, y) * scale);
        bounds.min = bounds.min.min(point);
        bounds.max = bounds.max.max(point);
    }
    bounds
}

#[test]
fn releasing_a_compound_body_inside_a_beam_cannot_catch_it_by_the_chest() {
    let mut app = crate::physics::test_app();
    app.finish();
    app.cleanup();
    let world = app.world_mut();
    world.spawn((
        Layer::ledge(Collider::rectangle(32., 0.5)),
        Position::from_xy(0., -0.25),
    ));
    let targets = [
        (-0.1, 0., false),
        (0., 0., false),
        (0.25, -0.5, false),
        (0.3, 0., false),
        (0.5, 0.4, false),
        (1.5, 0., true),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (height, angle, lands))| {
        let x = (i as f32 - 2.5) * 5.;
        let id = world
            .spawn((
                Layer::movable(build(false)),
                Position::from_xy(x, height),
                Rotation::radians(angle),
                GravityScale(0.),
            ))
            .insert(Layer::carried())
            .id();
        (id, height, lands)
    })
    .collect::<Vec<_>>();
    app.update();
    app.update();
    for &(id, ..) in &targets {
        app.world_mut()
            .entity_mut(id)
            .insert((Layer::Target.layers(), GravityScale(1.)));
    }
    for _ in 0..crate::SIMULATION_HZ / 2 {
        app.update();
    }
    for (id, height, lands) in targets {
        let y = app.world().get::<Position>(id).unwrap().y;
        if lands {
            assert!((0.9..1.2).contains(&y), "landed at {y}");
        } else {
            assert!(y < -1., "released at {height}, ended at {y}");
        }
    }
}
