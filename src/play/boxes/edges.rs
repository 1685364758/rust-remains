//! Real surfaces belong to Avian. Physical props stay in their own room;
//! an unsupported bottom opening is a pit, not a passage.
use super::*;
use crate::pip_data::PipData;

pub(in crate::play) fn boundaries(commands: &mut Commands, room: &Room) {
    let w = room.columns as f32;
    let h = room.rows as f32;
    // There is no bottom frame. The artificial top is a velocity limit,
    // not a collider: it must not generate friction, torque or impact cues.
    for x in [-0.5, w + 0.5] {
        commands.spawn((
            Terrain,
            RigidBody::Static,
            Layer::Boundary.layers(),
            Position::from_xy(x, h * 0.5),
            Collider::rectangle(1., h),
        ));
    }
}

/// Allow one source pixel of solver slop at either edge of the footprint.
fn footprint(center: f32, diameter: f32) -> std::ops::Range<i32> {
    let radius = diameter * 0.5;
    let span = radius - (1. / TILE).min(radius * 0.5);
    (center - span).floor() as i32..(center + span).ceil() as i32
}

/// An unconnected beam is a floor, never a bottomless pit.
pub(in crate::play) fn above_pit(room: &Room, center: Vec2, size: Vec2) -> bool {
    footprint(center.x, size.x).all(|i| !room.tile(i, 0).shelf)
}

pub(in crate::play) fn opening(room: &Room, center: Vec2, size: Vec2, outward: IVec2) -> bool {
    let horizontal = outward.x != 0;
    let axis = usize::from(horizontal);
    footprint(center[axis], size[axis]).all(|i| {
        if horizontal {
            let tile = room.tile(if outward.x < 0 { 0 } else { room.columns - 1 }, i);
            let top = i as f32 + 1. - f32::from(tile.cut) * 0.25;
            !(tile.solid || tile.shelf || tile.slope != 0)
                || center.y - size.y * 0.5 + (1. / TILE).min(size.y * 0.25) >= top
        } else {
            let tile = room.tile(i, if outward.y < 0 { 0 } else { room.rows - 1 });
            // A beam is a one-way contact, not a seal across both rooms.
            // The solver stops bodies falling onto it from above.
            !tile.solid && tile.slope == 0
        }
    })
}

/// Reached only at the lower rim. A one-way beam would have caught
/// an ordinary fall earlier, but cannot hold a body below its surface.
pub(crate) fn physical_pit(room: &Room, hull: Rect) -> bool {
    opening(room, hull.center(), hull.size(), IVec2::NEG_Y)
}

/// Project a solved body into its room, leaving a real fall for the caller
/// to settle. Position and velocity must use the same origin as `bounds`.
pub(in crate::play) fn confine(
    room: &Room,
    pos: &mut Vec2,
    velocity: &mut Vec2,
    bounds: Rect,
    can_fall: bool,
) -> bool {
    let low = -bounds.min;
    let high = (vec2(room.columns as f32, room.rows as f32) - bounds.max).max(low);
    // Resolve the side first so a body clipping a corner probes the floor in
    // this room, not the imaginary solid tiles outside its columns.
    let x = pos.x.clamp(low.x, high.x);
    if pos.x <= low.x && velocity.x < 0. || pos.x >= high.x && velocity.x > 0. {
        velocity.x = 0.;
    }
    pos.x = x;
    if pos.y <= low.y
        && can_fall
        && velocity.y < 0.
        && physical_pit(
            room,
            Rect::from_corners(*pos + bounds.min, *pos + bounds.max),
        )
    {
        return true;
    }
    if pos.y <= low.y && velocity.y < 0. || pos.y >= high.y && velocity.y > 0. {
        velocity.y = 0.;
    }
    pos.y = pos.y.clamp(low.y, high.y);
    false
}

type EdgeBody<'a> = (
    Entity,
    &'a Prop,
    &'a Rotation,
    &'a mut Position,
    &'a mut LinearVelocity,
    &'a CollisionLayers,
    &'a Falling,
    Option<&'a Health>,
);

pub(in crate::play) fn room_edges(
    mut commands: Commands,
    mut room: ResMut<Room>,
    mut journey: ResMut<Journey>,
    mut receipts: loot::Receipts,
    (data, catalog, mut rolls): (Res<PipData>, Res<Catalog>, ResMut<LootRolls>),
    mut player: Single<(&Player, &Vitals, &mut Inventory)>,
    mut bodies: Query<EdgeBody, Without<Sleeping>>,
) {
    for (entity, prop, rotation, mut pos, mut velocity, layers, fall, health) in &mut bodies {
        let bounds = room.objects[prop.0].body_bounds(*rotation);
        let (mut at, mut speed) = (pos.0, velocity.0);
        if confine(
            &room,
            &mut at,
            &mut speed,
            bounds,
            !fall.grounded && *layers != Layer::carried(),
        ) {
            if let Some(health) = health {
                room.objects[prop.0].hp = health.0;
            }
            let scale = (journey.room_difficulty(&room, &data), journey.loot_limit());
            let (actor, stats, bag) = &mut *player;
            receipts.lose_object(
                &mut room,
                prop.0,
                scale,
                &mut journey.book_drops,
                &mut loot::Collector {
                    rolls: &mut rolls,
                    data: &data,
                    catalog: &catalog,
                    stats,
                    feet: actor.feet,
                },
                bag,
            );
            receipts.focus.forget(entity);
            commands.entity(entity).despawn();
        } else {
            pos.set_if_neq(Position(at));
            velocity.set_if_neq(LinearVelocity(speed));
        }
    }
}

#[test]
fn a_physical_pit_requires_a_clear_footprint_below_any_one_way_support() {
    let mut room = crate::creature::tests::arena();
    room.tiles[2] = default();
    let p = vec2(2.5, 0.5);
    let hull = Rect::from_center_size(p, Vec2::ONE);
    assert!(physical_pit(&room, hull));
    assert!(!physical_pit(
        &room,
        Rect::from_center_size(p, vec2(1.5, 1.))
    ));
    room.tiles[2].shelf = true;
    assert!(physical_pit(&room, hull));
    assert!(!above_pit(&room, p, Vec2::ONE));
    room.tiles[2].shelf = false;
    room.tiles[2].slope = 1;
    assert!(!physical_pit(&room, hull));
}

#[test]
fn the_physical_top_only_cancels_upward_velocity() {
    let mut room = crate::creature::tests::arena();
    room.open_sky = true;
    let bounds = Rect::from_corners(vec2(-0.75, -0.25), vec2(0.5, 0.75));
    let mut at = vec2(3., 5.);
    let mut velocity = vec2(2., 4.);
    assert!(!confine(&room, &mut at, &mut velocity, bounds, true));
    assert_eq!(at, vec2(3., 4.25));
    assert_eq!(velocity, vec2(2., 0.));
    velocity.y = -1.;
    assert!(!confine(&room, &mut at, &mut velocity, bounds, true));
    assert_eq!(velocity, vec2(2., -1.));
}
