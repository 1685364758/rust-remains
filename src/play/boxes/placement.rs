//! Authored cells specify where to place a body, often with clearance
//! above a shelf or a shorter box. Resolve that gap before the first tick.
use super::*;

struct Support {
    left: f32,
    right: f32,
    authored_top: f32,
    top: f32,
    /// Non-flat surfaces need the contact height under the actual footprint.
    profile: Option<usize>,
}

struct Placement {
    index: usize,
    shaped: bool,
    authored: Rect,
    bottom_offset: f32,
    top_offset: f32,
    buoyancy: f32,
    ceiling: f32,
}

impl Placement {
    fn height(&self) -> f32 {
        self.top_offset - self.bottom_offset
    }

    fn columns(&self) -> std::ops::Range<i32> {
        self.authored.min.x.floor() as i32..self.authored.max.x.ceil() as i32
    }
}

// A flooded lower crate cannot rise all the way to the roof if it would
// push another crate through it. Pass the free space down the stack first.
fn reserve_headroom(room: &Room, bodies: &mut [Placement], epsilon: f32) {
    for i in (0..bodies.len()).rev() {
        let (lower, higher) = bodies.split_at_mut(i + 1);
        let body = &mut lower[i];
        let span = body.authored;
        // Shelves are one-way. Only a solid tile blocks upward movement.
        let mut ceiling = (span.max.y.floor() as i32..room.rows)
            .find(|&y| body.columns().any(|x| room.tile(x, y).solid))
            .unwrap_or(room.rows) as f32;
        for above in higher {
            if span.max.y <= above.authored.min.y + epsilon
                && span.min.x + epsilon < above.authored.max.x
                && span.max.x > above.authored.min.x + epsilon
            {
                ceiling = ceiling.min(above.ceiling - above.height());
            }
        }
        body.ceiling = ceiling;
    }
}

fn column_top(
    room: &Room,
    x: i32,
    bottom: f32,
    solid: impl Fn(crate::room::Tile) -> bool,
) -> Option<f32> {
    for y in (0..bottom.ceil() as i32).rev() {
        let tile = room.tile(x, y);
        let top = tile.surface_y(y);
        if (solid(tile) || tile.shelf) && top <= bottom {
            return Some(top);
        }
    }
    None
}

/// Generated pickups and their supporting furniture share the actual floor.
#[cfg(feature = "client")]
pub(in crate::play) fn pickup_support(room: &Room, feet: Vec2, size: Vec2) -> Option<f32> {
    let mut floor = column_top(room, feet.x.floor() as i32, feet.y, |tile| {
        room.blocks_ray(tile)
    });
    let mut obstacle = f32::NEG_INFINITY;
    let positions = rest_positions(room, &default());
    for (obj, center) in room.objects.iter().zip(positions) {
        if !(obj.has_body() || obj.anchored_storage() || obj.kind == Kind::Platform && obj.enabled)
            || !obj.spawns_entity()
            || obj.kind == Kind::Training
        {
            continue;
        }
        let rotation = Rotation::radians(obj.angle);
        let bounds = obj.body_bounds(rotation);
        let dx = feet.x - center.x;
        let top = center.y + obj.body_top(rotation, dx, size.x);
        if bounds.min.x < dx && dx < bounds.max.x && top <= feet.y {
            floor = Some(floor.map_or(top, |old| old.max(top)));
        } else if (dx - bounds.center().x).abs() < (bounds.width() + size.x) * 0.5
            && center.y + bounds.min.y < feet.y + size.y
        {
            // An adjacent edge can obstruct the drop, unless another
            // support holds it above that edge. Object order is immaterial.
            obstacle = obstacle.max(top);
        }
    }
    floor.filter(|&y| y >= obstacle && room.clear_for_pickup(vec2(feet.x, y), size))
}

pub(in crate::play) fn rest_positions(room: &Room, motion: &journey::RoomMotion) -> Vec<Vec2> {
    let mut positions = Vec::with_capacity(room.objects.len());
    let mut bodies = Vec::new();
    let mut supports = Vec::new();
    for (index, obj) in room.objects.iter().enumerate() {
        let (pos, _) = platforms::parked_pose(obj, motion.tracks.get(&index));
        let platform = obj.kind == Kind::Platform && obj.path.is_some();
        positions.push(pos);
        if !obj.spawns_entity() || platform && !obj.enabled {
            continue;
        }
        let half = Vec2::from(obj.size) * 0.5;
        if platform || obj.anchored_storage() {
            supports.push(Support {
                left: pos.x - half.x,
                right: pos.x + half.x,
                authored_top: pos.y + half.y,
                top: pos.y + half.y,
                profile: None,
            });
        } else if (obj.has_body() || obj.kind == Kind::Training)
            && obj.angle == 0.
            && matches!(obj.placement, BodyPlacement::Original)
            && !motion.boxes.contains_key(&index)
        {
            let bounds = obj.body_bounds(Rotation::IDENTITY);
            let bottom = pos.y - half.y;
            bodies.push(Placement {
                index,
                shaped: obj.kind == Kind::Mine || obj.overhang.is_some(),
                authored: Rect {
                    min: vec2(pos.x + bounds.min.x, bottom),
                    max: vec2(pos.x + bounds.max.x, bottom + obj.size[1]),
                },
                bottom_offset: bounds.min.y,
                top_offset: bounds.max.y,
                buoyancy: obj.buoyancy,
                ceiling: f32::INFINITY,
            });
        }
    }
    settle(room, bodies, supports, &mut positions);
    positions
}

fn settle(
    room: &Room,
    mut bodies: Vec<Placement>,
    mut supports: Vec<Support>,
    positions: &mut [Vec2],
) {
    bodies.sort_unstable_by(|a, b| a.authored.min.y.total_cmp(&b.authored.min.y));
    let epsilon = f32::EPSILON * room.columns.max(room.rows) as f32;
    if let Some(first) = bodies
        .iter()
        .position(|body| body.buoyancy < 0. && room.wet(body.authored.min))
    {
        reserve_headroom(room, &mut bodies[first..], epsilon);
    }

    // Bottom up: a body supports its neighbours at the new height, but
    // only if the original placements did not intentionally overlap.
    for body in bodies {
        let pos = &mut positions[body.index];
        let bottom = body.authored.min.y;
        let left = body.authored.min.x;
        let right = body.authored.max.x;
        let columns = body.columns();
        let mut floor = f32::NEG_INFINITY;
        let mut footprint = (f32::INFINITY, f32::NEG_INFINITY);
        let mut support_at = |top: f32, start: f32, end: f32| {
            if top > floor + epsilon {
                floor = top;
                footprint = (start, end);
            } else if top >= floor - epsilon {
                footprint.0 = footprint.0.min(start);
                footprint.1 = footprint.1.max(end);
                floor = floor.max(top);
            }
        };
        for x in columns.clone() {
            if let Some(y) = column_top(room, x, bottom + epsilon, |tile| tile.solid) {
                support_at(y, x as f32, (x + 1) as f32);
            }
        }
        for support in &supports {
            if support.left + epsilon < right
                && support.right > left + epsilon
                && support.authored_top <= bottom + epsilon
            {
                let mut top = support.top;
                if let Some(index) = support.profile {
                    let base = &room.objects[index];
                    let dx = (left + right - support.left - support.right) * 0.5;
                    let rise = if base.kind == Kind::Mine {
                        let Some(rise) = toss::shell(&base.id).top(dx, right - left) else {
                            continue;
                        };
                        rise
                    } else {
                        base.body_top(Rotation::IDENTITY, dx, right - left)
                    };
                    top += rise - base.body_bounds(Rotation::IDENTITY).max.y;
                }
                support_at(top, support.left, support.right);
            }
        }
        let bearing = floor;
        if body.buoyancy < 0. {
            let afloat = water::resting_bottom(
                room,
                columns,
                bottom,
                floor,
                body.authored.height(),
                body.buoyancy,
            );
            floor = floor.max(afloat.min(body.ceiling - body.height()));
        }
        let mut shift = 0.;
        if floor.is_finite() {
            pos.y = floor - body.bottom_offset;
            // Grid placement can put the pivot exactly on a ledge. Give it
            // one source pixel of purchase, only on this first placement.
            // Deliberate overhangs and poses left by the player stay intact.
            if floor == bearing && (pos.x - body.authored.center().x).abs() < epsilon {
                let dx = if (pos.x - footprint.0).abs() <= epsilon {
                    1. / TILE
                } else if (pos.x - footprint.1).abs() <= epsilon {
                    -1. / TILE
                } else {
                    0.
                };
                if dx != 0.
                    && room.clear_for(vec2(pos.x + dx, floor), vec2(right - left, body.height()))
                {
                    pos.x += dx;
                    shift = dx;
                }
            }
        }
        supports.push(Support {
            left: left + shift,
            right: right + shift,
            authored_top: body.authored.max.y,
            top: pos.y + body.top_offset,
            profile: body.shaped.then_some(body.index),
        });
    }
}

#[test]
fn balanced_ledge_has_support_on_both_sides_of_the_initial_pivot() {
    let mut room = crate::creature::tests::arena();
    room.tiles[..4].fill(default());
    let body = Placement {
        index: 0,
        shaped: false,
        authored: Rect::new(3.25, 1., 4.75, 2.5),
        bottom_offset: -0.75,
        top_offset: 0.75,
        buoyancy: 1.,
        ceiling: f32::INFINITY,
    };
    let mut positions = [vec2(4., 1.75)];
    settle(&room, vec![body], vec![], &mut positions);
    assert_eq!(positions[0], vec2(4. + 1. / TILE, 1.75));
}

#[test]
fn flooded_stack_reserves_headroom_without_separating_authored_overlaps() {
    let mut room = crate::creature::tests::arena();
    room.tiles[4 * room.columns as usize + 2].solid = true;
    let stack = |room: &Room| {
        let item = |index, y, buoyancy| Placement {
            index,
            shaped: false,
            authored: Rect::new(2., y, 3., y + 0.75),
            bottom_offset: -0.375,
            top_offset: 0.375,
            buoyancy,
            ceiling: f32::INFINITY,
        };
        // Two coincident cases in the middle occupy just one layer.
        let bodies = vec![
            item(0, 3., -1.),
            item(1, 2., 1.),
            item(2, 2., 1.),
            item(3, 1., -0.5),
        ];
        let mut positions = [Vec2::ZERO; 4];
        settle(room, bodies, vec![], &mut positions);
        positions.map(|p| p.y)
    };
    assert_eq!(stack(&room), [2.875, 2.125, 2.125, 1.375]);
    for tile in &mut room.tiles {
        tile.water = true;
    }
    assert_eq!(stack(&room), [3.625, 2.875, 2.875, 2.125]);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled tutorial"]
fn authored_stack_starts_in_contact_but_returning_velocity_is_preserved() {
    let region: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let room = &region.rooms[&[3, 0, 0]];
    let mut stack: Vec<_> = room
        .objects
        .iter()
        .enumerate()
        .filter(|(_, obj)| obj.id == "woodbox" && obj.center[0] == 44.)
        .collect();
    stack.sort_by(|a, b| a.1.center[1].total_cmp(&b.1.center[1]));
    let [(lo, lower), (hi, upper)] = stack[..] else {
        panic!("missing tutorial stack")
    };
    let rest = rest_positions(room, &default());
    assert_eq!(
        rest[hi].y - rest[lo].y,
        (lower.size[1] + upper.size[1]) * 0.5
    );
    let mut returning = journey::RoomMotion::default();
    returning
        .boxes
        .insert(hi, (LinearVelocity(Vec2::Y), default(), default()));
    let resumed = rest_positions(room, &returning);
    assert_eq!(resumed[hi], Vec2::from(upper.center));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled camp"]
fn storage_vault_is_a_fixed_support_not_a_movable_box() {
    let lands: std::collections::BTreeMap<String, Vec<u8>> =
        crate::content::test_game().decode("lands").unwrap();
    let camp: crate::room::Region = postcard::from_bytes(&lands["rbl"]).unwrap();
    let mut vault = camp
        .rooms
        .values()
        .flat_map(|room| &room.objects)
        .find(|obj| obj.id == "vault")
        .unwrap()
        .clone();
    vault.center = [3., 2.]; // A fixed prop does not settle to the arena floor.
    assert!(!vault.has_body());
    assert!(vault.supports_rider(false));
    let mut terminal = vault.clone();
    terminal.all_action.clear();
    terminal.center = [6., 2.];
    assert!(!terminal.supports_rider(false));

    let mut room = crate::creature::tests::arena();
    let center = Vec2::from(vault.center);
    let half = Vec2::from(vault.size) * 0.5;
    room.objects = vec![vault, terminal];
    assert_eq!(
        pickup_support(&room, center + Vec2::Y * (half.y + 0.25), Vec2::splat(0.25)),
        Some(center.y + half.y)
    );

    let mut world = World::new();
    spawn_environment(&mut world.commands(), &room, &Journey::default(), default());
    world.flush();
    let (prop, position, body, collider, layers, falling) = world
        .query_filtered::<(
            &Prop,
            &Position,
            &RigidBody,
            &Collider,
            &CollisionLayers,
            Has<Falling>,
        ), With<AnchoredStorage>>()
        .single(&world)
        .unwrap();
    assert_eq!(prop.0, 0);
    assert_eq!(position.0, center);
    assert_eq!(*body, RigidBody::Static);
    assert_eq!(*layers, Layer::Movable.layers());
    assert_eq!(collider.shape().compute_local_aabb().maxs, half);
    assert!(!falling);
    assert!(
        world
            .query::<(&Prop, &Collider)>()
            .iter(&world)
            .all(|(prop, _)| prop.0 != 1)
    );
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled tutorial and workshop"]
fn returning_deck_supports_a_broken_chest_without_reopening_it() {
    let game = crate::content::test_game();
    let tutorial: crate::room::Region = game.decode("region").unwrap();
    let lands: std::collections::BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let workshop: crate::room::Region = postcard::from_bytes(&lands["workshop"]).unwrap();
    let mut deck = workshop
        .rooms
        .values()
        .flat_map(|r| &r.objects)
        .find(|o| o.kind == Kind::Platform && o.path.is_some_and(|path| path.shuttle))
        .unwrap()
        .clone();
    let mut chest = tutorial.rooms[&[3, 0, 0]]
        .objects
        .iter()
        .find(|o| o.id == "chest")
        .unwrap()
        .clone();
    chest.opened = true;
    chest.broken = true;
    chest.hp = 0.;
    chest.center = [3., 4.];
    assert_eq!(
        chest.target_size(Some(&Health(0.)), None),
        Some(chest.size.into())
    );
    assert!(!chest.offers_action(&Journey::default()));
    assert!(chest.supports_rider(false));
    let mut small = chest.clone();
    small.size = [36. / TILE, 27. / TILE]; // ammobox
    small.cover = None;
    small.angle = 0.25;
    assert!(rotated_size(small.size.into(), Some(&Rotation::radians(small.angle))).x > 1.);
    assert!(!small.supports_rider(false));

    let center = vec2(3., 2.);
    let top = center.y + deck.size[1] * 0.5;
    let track = platforms::Travel::placed(center, deck.path.unwrap());
    deck.center = [7., 2.];
    let mut room = crate::creature::tests::arena();
    room.objects = vec![deck, chest];
    let mut returning = journey::ResidentsAtRest::default();
    returning
        .motion
        .tracks
        .insert(0, track.for_return(center).unwrap());
    let mut world = World::new();
    spawn_environment(&mut world.commands(), &room, &Journey::default(), returning);
    world.flush();
    let (support, position) = world
        .query::<(&platforms::Deck, &Position)>()
        .single(&world)
        .unwrap();
    assert_eq!(position.0, center);
    assert_eq!(world.get::<Position>(support.0).unwrap().0, center);
    let item = world
        .query_filtered::<&Position, With<Falling>>()
        .single(&world)
        .unwrap();
    assert!((item.y - room.objects[1].size[1] * 0.5 - top).abs() < 1e-5);
}
