//! A floor drawing is shared by every instance of the same variant.
//! The artwork origin stays put even when its center of mass is offset.
use super::*;
use std::{collections::HashMap, sync::Arc};

pub(super) struct Profile {
    pub collider: Collider,
    pub area: f32,
    pub(super) vertices: Vec<Vec2>,
}

impl Profile {
    fn new(outline: &[[f32; 2]], size: Vec2) -> Option<Self> {
        let vertices: Vec<_> = outline
            .iter()
            .map(|&point| Vec2::from(point) * size)
            .collect();
        let collider = Collider::convex_hull(&vertices)?;
        let area = vertices
            .iter()
            .zip(vertices.iter().cycle().skip(1))
            .map(|(&a, &b)| a.perp_dot(b))
            .sum::<f32>()
            * 0.5;
        (area > 0.).then_some(Self {
            collider,
            area,
            vertices,
        })
    }
    pub fn project(&self, r: Rotation) -> Rect {
        let mut bounds = Rect::EMPTY;
        for &v in &self.vertices {
            let p = r * v;
            bounds.min = bounds.min.min(p);
            bounds.max = bounds.max.max(p);
        }
        bounds
    }
}

#[derive(Default)]
pub(in crate::play) struct Profiles(HashMap<String, Arc<Profile>>);

impl Profiles {
    pub(super) fn bind(&mut self, drop: &Drop, data: Option<&PipData>) -> Option<Arc<Profile>> {
        let name = drop.art_name();
        if let Some(profile) = self.0.get(&name) {
            return Some(profile.clone());
        }
        let shape = Profile::new(data?.loot_shapes.get(&name)?, drop.size)?;
        let shared = Arc::new(shape);
        self.0.insert(name, shared.clone());
        Some(shared)
    }
}

/// Loot's one-tile inset keeps a new throw off the exits. Its drawing origin
/// can still be clear while the muzzle or stock starts inside a wall.
pub(super) fn clear_spawn(room: &Room, feet: Vec2, hull: Rect) -> (Vec2, bool) {
    let size = vec2(room.columns as f32, room.rows as f32);
    let edge = (size.x * 0.5).min(1.);
    let max = size - vec2(edge.max(hull.max.x), hull.height());
    let min = vec2(edge.max(-hull.min.x), max.y.clamp(0., 1.));
    let start = feet.clamp(min, max.max(min));
    let epsilon = size.max_element() * f32::EPSILON;
    let clear = |p: Vec2| {
        room.clear_for_pickup(
            p + vec2(hull.center().x, epsilon),
            hull.size() - Vec2::splat(2. * epsilon),
        )
    };
    if clear(start) {
        return (start, true);
    }

    // Only test faces cutting through this footprint. Include pairs of
    // perpendicular faces for corners, without searching past a solid wall.
    let mut xs = vec![start.x];
    let mut ys = vec![start.y];
    for x in (start.x + hull.min.x).floor() as i32..(start.x + hull.max.x).ceil() as i32 {
        for y in start.y.floor() as i32..(start.y + hull.height()).ceil() as i32 {
            let cell = room.tile(x, y);
            let top = cell.surface_y(y);
            if !room.blocks_ray(cell) || top <= start.y {
                continue;
            }
            let left = x as f32;
            if start.x < left + 1. {
                xs.push(left - hull.max.x);
            }
            if start.x > left {
                xs.push(left + 1. - hull.min.x);
            }
            ys.push(y as f32 - hull.height());
            if start.y > y as f32 {
                ys.push(top);
            }
        }
    }
    let mut best = start;
    let mut distance = f32::INFINITY;
    for x in xs {
        for &y in &ys {
            let p = vec2(x, y);
            let d = p.distance_squared(start);
            if d < distance && p.cmpge(min).all() && p.cmple(max).all() && clear(p) {
                best = p;
                distance = d;
            }
        }
    }
    (best, distance.is_finite())
}

#[test]
fn new_loot_clears_corners_once_without_losing_its_throw() {
    let mut room = crate::creature::tests::arena();
    room.rows = 6;
    room.tiles.resize(8 * 6, default());
    let mut item = Drop::discarded(
        LootSpec {
            origin: Default::default(),
            id: "gun".into(),
            kind: GoodKind::Weapon,
            variant: 0,
            quantity: Quantity::Pristine,
            size: [4., 0.25],
            fall_sound: String::new(),
        },
        Vec2::ZERO,
        &mut fastrand::Rng::with_seed(1),
    );
    let outline = [[-0.45, -0.4], [0.3, -0.4], [0.3, 0.5], [-0.45, 0.5]];
    item.shape = Some(Arc::new(Profile::new(&outline, item.size).unwrap()));
    let mut upright = item.clone();
    let mut corner = item.clone();
    let mut narrow = item.clone();
    let motion = (item.velocity, item.angular_velocity);
    item.place_ejection(&room);
    assert_eq!(item.feet, vec2(1.8, 1.));
    assert_eq!((item.velocity, item.angular_velocity), motion);

    upright.feet = vec2(8., 6.);
    upright.rotation = Rotation::radians(std::f32::consts::FRAC_PI_2);
    upright.place_ejection(&room);
    assert!(upright.feet.abs_diff_eq(vec2(7., 3.), 1e-5));
    assert!((upright.center().y + upright.limits().max.y - 6.).abs() < 1e-5);
    upright.feet = vec2(0.25, 0.25);
    upright.place_ejection(&room);
    assert_eq!(upright.feet, vec2(0.25, 0.25));

    for tile in room.tiles.iter_mut().step_by(8) {
        tile.solid = true;
    }
    for tile in &mut room.tiles[5 * 8..] {
        tile.solid = true;
    }
    corner.feet = vec2(0., 6.);
    corner.place_ejection(&room);
    let bounds = corner.limits();
    assert!((corner.center().x + bounds.min.x - 1.).abs() < 1e-5);
    assert!((corner.center().y + bounds.max.y - 5.).abs() < 1e-5);
    assert_eq!((corner.velocity, corner.angular_velocity), motion);

    // A three-tile rifle dropped between pillars cannot start sideways.
    for row in room.tiles.chunks_exact_mut(room.columns as usize) {
        row[2].solid = true;
        row[5].solid = true;
    }
    narrow.feet = vec2(4., 1.);
    narrow.place_ejection(&room);
    assert!(narrow.rotation.sin.abs() > 0.99);
    let bounds = narrow.limits();
    assert!(narrow.center().x + bounds.min.x >= 3.);
    assert!(narrow.center().x + bounds.max.x <= 5.);
    assert_eq!((narrow.velocity, narrow.angular_velocity), motion);
}

#[test]
fn restoring_floor_bundles_keeps_the_profile_and_inserts_each_collider_once() {
    #[derive(Resource, Default)]
    struct Attached(usize);
    let mut world = World::new();
    world.init_resource::<Attached>();
    world.add_observer(stack_drop);
    world.add_observer(|_: On<Insert<Collider>>, mut count: ResMut<Attached>| count.0 += 1);
    let size = vec2(1., 0.5);
    let outline = [[-0.5, -0.4], [0.5, -0.4], [0.2, 0.5], [-0.2, 0.5]];
    let shape = Arc::new(Profile::new(&outline, size).unwrap());
    let mut drop = Drop::placed(
        LootSpec {
            origin: Default::default(),
            kind: GoodKind::Item,
            id: "book".into(),
            variant: 0,
            quantity: Quantity::Fixed(1),
            size: size.into(),
            fall_sound: String::new(),
        },
        vec2(2., 1.),
        PickupPolicy::Automatic,
    );
    drop.shape = Some(shape.clone());
    drop.rotation = Rotation::radians(0.4);
    for visit in 1..=3 {
        let previous = drop.stack;
        drop.foreground = true;
        restore_floor(&mut world.commands(), vec![drop]);
        world.flush();
        let (entity, item, at, rotation) = world
            .query::<(Entity, &Drop, &Position, &Rotation)>()
            .single(&world)
            .unwrap();
        assert_eq!(world.resource::<Attached>().0, visit);
        assert!(!item.foreground);
        assert!(Arc::ptr_eq(item.shape.as_ref().unwrap(), &shape));
        assert_eq!((item.center(), item.rotation), (at.0, *rotation));
        assert!(item.stack > previous);
        drop = item.clone();
        world.despawn(entity);
    }

    // Settled, moving, fresh and settled again. Batching by archetype must
    // never reorder the next pickup or draw a new charge under an old one.
    drop.grounded = true;
    let mut moving = drop.clone();
    moving.velocity = Vec2::Y;
    let mut fresh = moving.clone();
    fresh.stack = 0;
    restore_floor(
        &mut world.commands(),
        vec![drop.clone(), moving, fresh, drop],
    );
    world.flush();
    let mut rows: Vec<_> = world
        .query::<(&Drop, Has<boxes::rest::Pose>)>()
        .iter(&world)
        .map(|(item, pose)| (item.stack, pose, item.velocity))
        .collect();
    rows.sort_by_key(|row| row.0);
    assert_eq!(
        rows,
        [
            (4, true, Vec2::ZERO),
            (5, false, Vec2::Y),
            (6, false, Vec2::Y),
            (7, true, Vec2::ZERO)
        ]
    );
    assert_eq!(world.resource::<Attached>().0, 7);
}

#[test]
fn pickup_outline_rotates_about_the_drawing_origin() {
    let outline = [[-0.5, -0.4], [0.5, -0.4], [0.2, 0.5], [-0.2, 0.5]];
    let profile = Profile::new(&outline, vec2(1., 2.)).unwrap();
    assert!((profile.area - 1.26).abs() < 1e-5);
    let at_rest = profile.project(Rotation::IDENTITY);
    assert_eq!(at_rest.min, vec2(-0.5, -0.8));
    let side = profile.project(Rotation::radians(std::f32::consts::FRAC_PI_2));
    assert!(side.min.abs_diff_eq(vec2(-1., -0.5), 1e-5));
    assert!(
        !profile
            .collider
            .contains_point(Vec2::ZERO, Rotation::IDENTITY, vec2(0.45, 0.95))
    );
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled pickup drawings"]
fn pickup_outline_uses_the_bottle_without_the_screen_glow() {
    let pip: PipData = crate::content::test_game().decode("pip").unwrap();
    for id in ["potHP", "potMP"] {
        let size = Vec2::from(pip.floor[id]);
        let profile = Profile::new(&pip.loot_shapes[id], size).unwrap();
        let upright = profile.project(Rotation::IDENTITY).size() * TILE;
        let sideways = profile
            .project(Rotation::radians(std::f32::consts::FRAC_PI_2))
            .size()
            * TILE;
        assert!(
            upright.abs_diff_eq(vec2(19.6, 36.4), 1.),
            "{id} {upright:?}"
        );
        assert!(sideways.abs_diff_eq(vec2(upright.y, upright.x), 1e-4));
    }
}
