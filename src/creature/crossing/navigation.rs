//! Cached waypoints for crossing a room. Steering never writes positions:
//! jumps, falls, door strikes and transfers still require real contacts.
use super::*;
use std::collections::VecDeque;

#[derive(Clone)]
pub(super) struct Route {
    exit: Vec2,
    arrival: Vec2,
    points: Vec<Vec2>,
}

#[derive(Default)]
struct RouteMotion {
    flight: bool,
    climb: bool,
    walls: bool,
    rise: i32,
}

impl Route {
    fn plan(
        room: &Room,
        feet: Vec2,
        size: Vec2,
        exit: Vec2,
        mobility: RouteMotion,
        pass_door: impl Fn(crate::room::Tile) -> bool,
    ) -> Option<Self> {
        let w = size.x.ceil() as i32;
        let h = size.y.ceil() as i32;
        let cols = room.columns - w + 1;
        let rows = room.rows - h + 1;
        if cols <= 0 || rows <= 0 {
            return None;
        }
        let anchor = vec2(w as f32 * 0.5, 0.);
        let cell = |p: Vec2| {
            (p - anchor)
                .round()
                .as_ivec2()
                .clamp(IVec2::ZERO, ivec2(cols - 1, rows - 1))
        };
        // A side crossing gives us the player's centre. A taller unit
        // needs to stand on the lip rather than aim its feet inside it.
        let floor = |p: IVec2| {
            (p.x..p.x + w)
                .filter_map(|x| {
                    let tile = room.tile(x, p.y);
                    (tile.solid || tile.shelf).then(|| tile.surface_y(p.y))
                })
                .reduce(f32::max)
        };
        let mut start = cell(feet);
        if start.y + 1 < rows && floor(start).is_some_and(|y| y <= feet.y + 0.001) {
            start.y += 1;
        }
        let mut end = cell(exit - Vec2::Y * size.y * 0.5);
        let side = exit.x <= 0. || exit.x >= room.columns as f32;
        let mut arrival = exit;
        if !side {
            // The player's centre can graze the jamb of a shaft too
            // tightly for a wider pursuer. Aim within that same aperture.
            let clear = |x: i32| {
                (x..x + w).all(|col| (end.y..end.y + h).all(|row| !room.tile(col, row).solid))
            };
            if !clear(end.x) {
                end.x = (0..cols)
                    .filter(|&x| {
                        let offset = (x as f32 + anchor.x - exit.x).abs();
                        offset <= anchor.x && clear(x)
                    })
                    .min_by_key(|x| (*x - end.x).abs())?;
            }
            let left = end.x as f32 + size.x * 0.5;
            let right = (end.x + w) as f32 - size.x * 0.5;
            arrival.x = arrival.x.clamp(left, right);
        }
        if side && end.y + 1 < rows && floor(end).is_some_and(|y| y <= exit.y) {
            end.y += 1;
        }
        // Never project through a floor into another exit.
        let mut low = end.y;
        if !mobility.flight && side {
            while low > 0
                && (end.x..end.x + w).all(|x| {
                    let tile = room.tile(x, low - 1);
                    !tile.solid && !tile.shelf
                })
            {
                low -= 1;
            }
        }
        let index = |p: IVec2| (p.y * cols + p.x) as usize;
        let mut prev = vec![IVec2::NEG_ONE; (cols * rows) as usize];
        prev[index(start)] = start;
        let mut queue = VecDeque::from([start]);
        while let Some(at) = queue.pop_front() {
            if at.x == end.x && (low..=end.y).contains(&at.y) {
                let mut points = Vec::new();
                let mut p = at;
                while p != start {
                    let feet_y = floor(p - IVec2::Y).unwrap_or(p.y as f32);
                    points.push(vec2(p.x as f32 + anchor.x, feet_y + size.y * 0.5));
                    p = prev[index(p)];
                }
                return Some(Self {
                    exit,
                    arrival,
                    points,
                });
            }
            let support = |y| {
                (at.x..at.x + w).any(|x| {
                    let t = room.tile(x, y);
                    t.solid || t.shelf
                })
            };
            let climb = mobility.climb
                && ((at.x..at.x + w).any(|x| room.tile(x, at.y).ladder != 0)
                    || mobility.walls
                        && [at.x - 1, at.x + w]
                            .into_iter()
                            .any(|x| (0..room.columns).contains(&x) && room.tile(x, at.y).solid));
            for dir in [IVec2::X, IVec2::NEG_X, IVec2::NEG_Y, IVec2::Y] {
                let p = at + dir;
                if p.x < 0
                    || p.y < 0
                    || p.x >= cols
                    || p.y >= rows
                    || prev[index(p)] != IVec2::NEG_ONE
                {
                    continue;
                }
                if dir.y > 0
                    && !mobility.flight
                    && !climb
                    && !(0..mobility.rise).any(|d| support(at.y - 1 - d))
                {
                    continue;
                }
                let blocked = (p.x..p.x + w).any(|x| {
                    (p.y..p.y + h).any(|y| {
                        let tile = room.tile(x, y);
                        tile.solid && tile.slope == 0 && !(tile.door.is_some() && pass_door(tile))
                    })
                });
                if blocked {
                    continue;
                }
                prev[index(p)] = at;
                queue.push_back(p);
            }
        }
        None
    }
}

fn direction(diff: Vec2) -> IVec2 {
    if diff.x.abs() > 0.5 {
        ivec2(diff.x.signum() as i32, 0)
    } else {
        ivec2(0, diff.y.signum() as i32)
    }
}

impl Brain {
    pub(in crate::creature) fn advance_route(
        &mut self,
        body: &Body,
        stats: &Stats,
        at: RoomKey,
        dt: f32,
        damage: f32,
    ) -> IVec2 {
        if self.stun != 0
            || self.shock != 0
            || self.thrown != 0
            || self.shove != Vec2::ZERO
            || body.lifted
        {
            return IVec2::ZERO;
        }
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        if self.inactive.closing {
            // Locally visible prey needs the same acceleration as a pursuit,
            // but never grants permission to leave the room.
            self.approach_point(
                body,
                stats,
                self.target,
                direction(self.target - center),
                dt,
            );
            return IVec2::ZERO;
        }
        let Some(trail) = self.following() else {
            return IVec2::ZERO;
        };
        let dir = self.pursuit_direction(at);
        // A grounded winged pursuer can still take off to reach a shaft.
        let flight =
            self.flight.is_some() || self.wings.is_some() || body.wet && stats.rig == Rig::Fish;
        if self
            .inactive
            .route
            .as_ref()
            .is_none_or(|r| r.exit != trail.exit)
        {
            let rise = ((stats.jump * SPEED).powi(2) / (2. * GRAVITY)).floor() as i32;
            let route = Route::plan(
                body.room,
                body.feet,
                body.size,
                trail.exit,
                RouteMotion {
                    flight,
                    rise,
                    climb: stats.climb_speed() > 0.,
                    walls: stats.grips_walls(),
                },
                |tile| {
                    let door = &body.room.objects[tile.door_index().unwrap()];
                    door.lock.kind != 4
                        && (door.interactive
                            && door.lock.level == 0
                            && (stats.raider() || stats.rig.robot_guard())
                            || tile.hp > 0. && damage > 0. && damage >= tile.threshold)
                },
            );
            let Some(route) = route else {
                self.rest_pursuit();
                return IVec2::ZERO;
            };
            self.inactive.route = Some(route);
        }
        let route = self.inactive.route.as_mut().unwrap();
        while route
            .points
            .last()
            .is_some_and(|p| (*p - center).abs().max_element() <= 0.5)
        {
            route.points.pop();
        }
        let goal = route.points.last().copied().unwrap_or_else(|| {
            if !flight && dir.x != 0 {
                vec2(trail.exit.x, center.y)
            } else {
                route.arrival
            }
        });
        let step = if route.points.is_empty() {
            dir
        } else {
            direction(goal - center)
        };
        if step.y != 0
            && let Some(wings) = &mut self.wings
        {
            wings.start_airborne();
        }
        self.approach_point(body, stats, goal, step, dt);
        dir
    }
}

#[test]
fn responders_detour_around_a_sealed_door_or_give_up() {
    let mut room = crate::creature::tests::arena();
    let plan = |room: &Room, can_break: bool| {
        Route::plan(
            room,
            vec2(1.5, 1.),
            Vec2::ONE,
            vec2(8., 1.5),
            RouteMotion {
                flight: true,
                ..default()
            },
            |_| can_break,
        )
    };
    for y in 1..4 {
        let t = &mut room.tiles[8 * y + 4];
        t.solid = true;
        t.door = std::num::NonZeroU16::new(1);
    }
    assert!(plan(&room, false).unwrap().points.iter().any(|p| p.y > 4.));
    assert!(plan(&room, true).unwrap().points.iter().all(|p| p.y == 1.5));
    room.tiles[36].solid = true;
    assert!(plan(&room, false).is_none());
}

#[test]
fn side_exit_does_not_project_through_another_floor() {
    let mut room = crate::creature::tests::arena();
    let plan = |room: &Room| {
        Route::plan(
            room,
            vec2(2., 1.),
            vec2(0.75, 0.375),
            vec2(8., 3.25),
            RouteMotion::default(),
            |_| false,
        )
    };
    assert!(plan(&room).is_some());
    room.tiles[2 * 8 + 7].solid = true;
    assert!(plan(&room).is_none());
}
