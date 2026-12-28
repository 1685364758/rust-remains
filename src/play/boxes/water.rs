//! Displaced area and its horizontal first moment in world axes, measured
//! relative to the centre of the moving body. No per-tick heap allocation.
use super::*;

// A flooded room stores water even inside unbroken walls. Their wet flags
// become relevant after excavation. Solver contact slop alone cannot splash.
pub(super) fn exposed(room: &Room, x: i32, y: i32) -> bool {
    let tile = room.tile(x, y);
    tile.water && (!tile.solid || tile.cut > 0)
}

// Start upright boxes at their equilibrium draft on a level pool. Uneven
// shorelines and tipping are then handled by the live displacement solver.
pub(super) fn resting_bottom(
    room: &Room,
    columns: std::ops::Range<i32>,
    bottom: f32,
    floor: f32,
    height: f32,
    plav: f32,
) -> f32 {
    let wet = |y| columns.clone().all(|x| exposed(room, x, y));
    let Some(mut row) = ((floor.max(0.).floor() as i32)..=bottom.floor() as i32)
        .rev()
        .find(|&y| wet(y))
    else {
        return floor;
    };
    while row + 1 < room.rows && wet(row + 1) {
        row += 1;
    }
    let draft = height / (1. - plav);
    let equilibrium = row as f32 + 1. - draft;
    if equilibrium <= floor || !((equilibrium.floor() as i32)..=row).all(wet) {
        return floor;
    }
    // In a flooded tunnel a buoyant body presses on the ceiling instead.
    let top = bottom + height;
    if equilibrium > bottom
        && let Some(ceiling) = (top.floor() as i32..(equilibrium + height).ceil() as i32)
            .find(|&y| columns.clone().any(|x| room.tile(x, y).solid))
    {
        return floor.max(ceiling as f32 - height);
    }
    equilibrium
}

#[derive(Default)]
pub(super) struct Immersion {
    pub(super) fraction: f32,
    moment: f32,
}

pub(super) struct Load {
    pub(super) gravity: f32,
    pub(super) angular_acceleration: f32,
}

impl Immersion {
    pub(super) fn load(&self, plav: f32, rider_share: f32, size: Vec2) -> Load {
        // Box.plav is *net* gravity when fully submerged. Riders add mass
        // without displacing more water. For a rectangle I/m = (w²+h²)/12.
        let lift = (1. - plav) * (1. - rider_share);
        Load {
            gravity: 1. - lift * self.fraction,
            angular_acceleration: GRAVITY * lift * self.moment * 12. / size.length_squared(),
        }
    }
}

pub(super) fn measure(
    center: Vec2,
    size: Vec2,
    rotation: Rotation,
    extent: Vec2,
    wet: impl Fn(i32, i32) -> bool,
) -> Immersion {
    let half = size * 0.5;
    let corner = vec2(half.x, -half.y);
    polygon::<8>(
        center,
        extent,
        rotation,
        &[-half, corner, half, -corner],
        size.x * size.y,
        wet,
    )
}

pub(in crate::play) fn pickup_immersion(
    room: &Room,
    center: Vec2,
    size: Vec2,
    rotation: Rotation,
    outline: Option<(&[Vec2], f32)>,
) -> f32 {
    // The art compiler bounds each convex outline to twelve vertices
    // inside the artwork. Its pivot need not be the centre of the hull.
    const MAX: usize = 12;
    let extent = rotated_size(size, Some(&rotation));
    let wet = |x, y| exposed(room, x, y);
    let Some((vertices, area)) = outline.filter(|(points, _)| points.len() <= MAX) else {
        return measure(center, size, rotation, extent, wet).fraction;
    };
    polygon::<{ MAX + 4 }>(center, extent, rotation, vertices, area, wet).fraction
}

fn polygon<const N: usize>(
    center: Vec2,
    extent: Vec2,
    rotation: Rotation,
    vertices: &[Vec2],
    area: f32,
    wet: impl Fn(i32, i32) -> bool,
) -> Immersion {
    let min = (center - extent * 0.5).floor().as_ivec2();
    let max = (center + extent * 0.5).ceil().as_ivec2();
    let first = wet(min.x, min.y);
    if (min.y..max.y).all(|y| (min.x..max.x).all(|x| wet(x, y) == first)) {
        return Immersion {
            fraction: if first { 1. } else { 0. },
            moment: 0.,
        };
    }
    // Dry and fully flooded bounds never need a transformed outline.
    let mut rotated = [Vec2::ZERO; N];
    for (to, &v) in rotated.iter_mut().zip(vertices) {
        *to = rotation * v;
    }
    let hull = &rotated[..vertices.len()];
    let mut twice_area = 0.;
    let mut six_moment = 0.;
    // Join adjacent wet cells so a flat waterline is one cut per row.
    for y in min.y..max.y {
        let mut x = min.x;
        while x < max.x {
            if !wet(x, y) {
                x += 1;
                continue;
            }
            let left = x as f32 - center.x;
            x += 1;
            while x < max.x && wet(x, y) {
                x += 1;
            }
            let bottom = y as f32 - center.y;
            // Each clipping plane adds at most one vertex to a convex hull.
            let mut p = [Vec2::ZERO; N];
            let mut q = p;
            let n = clip(hull, &mut q, |v| v.x - left);
            let n = clip(&q[..n], &mut p, |v| x as f32 - center.x - v.x);
            let n = clip(&p[..n], &mut q, |v| v.y - bottom);
            let n = clip(&q[..n], &mut p, |v| bottom + 1. - v.y);
            if n < 3 {
                continue;
            }
            let mut prev = p[n - 1];
            for &v in &p[..n] {
                let cross = prev.perp_dot(v);
                twice_area += cross;
                six_moment += (v.x + prev.x) * cross;
                prev = v;
            }
        }
    }
    Immersion {
        fraction: (twice_area / (2. * area)).clamp(0., 1.),
        moment: six_moment / (6. * area),
    }
}

fn clip(vertices: &[Vec2], out: &mut [Vec2], distance: impl Fn(Vec2) -> f32) -> usize {
    let Some(mut prev) = vertices.last().copied() else {
        return 0;
    };
    let mut from = distance(prev);
    let mut n = 0;
    for &v in vertices {
        let to = distance(v);
        if (from < 0. && to > 0.) || (from > 0. && to < 0.) {
            out[n] = prev.lerp(v, from / (from - to));
            n += 1;
        }
        if to >= 0. {
            out[n] = v;
            n += 1;
        }
        prev = v;
        from = to;
    }
    n
}

#[test]
fn displacement_tracks_waterline_and_rights_a_tilted_plank() {
    let size = vec2(4., 1.);
    let sample = |y: f32, angle: f32| {
        let rotation = Rotation::radians(angle);
        measure(
            vec2(30., 10. + y),
            size,
            rotation,
            rotated_size(size, Some(&rotation)),
            |_, row| row < 10,
        )
    };
    let left = sample(0., 0.3);
    let right = sample(0., -0.3);
    assert!((left.fraction - 0.5).abs() < 1e-5);
    assert!(left.load(-0.5, 0., size).angular_acceleration < 0.);
    assert!((left.moment + right.moment).abs() < 1e-5);
    assert_eq!(sample(-2., 0.3).moment, 0.);
    assert_eq!(sample(0.25, 0.).fraction, 0.25);
    assert_eq!(sample(0.5, 0.).fraction, 0.);
}

#[test]
fn pickup_drag_tracks_the_rotated_outline_at_a_shore() {
    let mut room = crate::creature::tests::arena();
    for row in room.tiles.chunks_exact_mut(room.columns as usize) {
        for tile in &mut row[..4] {
            tile.water = true;
        }
    }
    let hull = [vec2(-2., -0.5), vec2(2., 0.), vec2(-2., 0.5)];
    let wet = |x, angle| {
        pickup_immersion(
            &room,
            vec2(x, 2.),
            vec2(4., 1.),
            Rotation::radians(angle),
            Some((&hull, 2.)),
        )
    };
    assert_eq!(wet(2., 0.), 1.);
    assert_eq!(wet(6., 0.), 0.);
    assert!((wet(4., 0.) - 0.75).abs() < 1e-5);
    assert!((wet(4., std::f32::consts::PI) - 0.25).abs() < 1e-5);
}
