//! Unit.checkShelf. Sample the physical boards once after the solver.
//! Their top face supports feet. Sides never interrupt a chase.
use super::*;
use crate::play::{AnchoredStorage, Falling, platforms::Travel};
use avian2d::prelude::Rotation;
use bevy::ecs::system::SystemParam;

type Boards<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Prop,
        &'static Position,
        Option<&'static Rotation>,
        Option<&'static Travel>,
    ),
    (
        Or<(With<Falling>, With<Travel>, With<AnchoredStorage>)>,
        Without<Brain>,
        Without<Turret>,
        Without<EnemyLift>,
    ),
>;

#[derive(SystemParam)]
pub(crate) struct Shelves<'w, 's> {
    sources: Boards<'w, 's>,
    loads: Query<'w, 's, &'static mut Falling, Without<Turret>>,
    boards: Local<'s, Vec<Board>>,
}

#[derive(Clone, Copy)]
pub(crate) struct Ride {
    // A direct return can recreate the support with a different entity ID.
    index: usize,
    x: f32,
}

impl Brain {
    pub(crate) fn rides(&self, index: usize) -> bool {
        self.ride.is_some_and(|ride| ride.index == index)
    }
}

pub(super) struct Landing {
    pub ride: Ride,
    pub span: Vec2,
    pub material: u8,
    pub center_y: f32,
}

pub(crate) struct Board {
    id: Option<Entity>,
    index: usize,
    center: Vec2,
    previous_y: Option<f32>,
    surface: Surface,
    rotation: Option<Rotation>,
    span: Vec2,
    mat: u8,
}

enum Surface {
    Rect(Vec2),
    Furniture,
}

impl Board {
    pub(crate) fn sample(
        obj: &crate::room::Object,
        index: usize,
        center: Vec2,
        rotation: Option<Rotation>,
        previous_y: Option<f32>,
        id: Option<Entity>,
    ) -> Option<Self> {
        if !obj.supports_rider(previous_y.is_some()) {
            return None;
        }
        let bounds = obj.body_bounds(rotation.unwrap_or_default());
        Some(Self {
            id,
            index,
            center,
            previous_y,
            surface: if obj.overhang.is_some() {
                Surface::Furniture
            } else {
                Surface::Rect(obj.size.into())
            },
            rotation,
            span: vec2(bounds.min.x, bounds.max.x),
            mat: obj.mat,
        })
    }

    fn top(&self, room: &Room, x: f32, width: f32) -> Option<f32> {
        let offset = x - self.center.x;
        if offset + width * 0.5 < self.span.x || offset - width * 0.5 > self.span.y {
            return None;
        }
        let height = match self.surface {
            Surface::Rect(size) => {
                crate::play::shelf_top(size, self.rotation.as_ref(), offset, width)
            }
            Surface::Furniture => {
                room.objects[self.index].body_top(self.rotation.unwrap_or_default(), offset, width)
            }
        };
        height.is_finite().then_some(self.center.y + height)
    }

    fn carry(&self, body: &mut Body, previous_x: f32, dt: f32) -> bool {
        let dx = self.center.x - previous_x;
        // Unit.forces drops support moving faster than ten source pixels
        // per reference frame. Always test the destination against terrain.
        let limit = 10. * SPEED * dt;
        if dx.abs() > limit {
            return false;
        }
        let x = body.room.horizontal_for(body.feet, body.size, dx).clamp(
            body.feet.x.min(body.feet.x + dx),
            body.feet.x.max(body.feet.x + dx),
        );
        let Some(y) = self.top(body.room, x, body.size.x) else {
            return false;
        };
        if (y - body.feet.y).abs() > limit || !body.room.clear_for(vec2(x, y), body.size) {
            return false;
        }
        body.feet = vec2(x, y);
        true
    }
}

pub(crate) trait ShelfSource {
    fn boards(&self) -> &[Board];
    fn load(&mut self, index: usize, entity: Option<Entity>, mass: f32, speed: f32);
}

impl ShelfSource for Shelves<'_, '_> {
    fn boards(&self) -> &[Board] {
        &self.boards
    }

    fn load(&mut self, _: usize, entity: Option<Entity>, mass: f32, speed: f32) {
        if let Some(entity) = entity
            && let Ok(mut falling) = self.loads.get_mut(entity)
        {
            falling.load(mass, speed);
        }
    }
}

impl dyn ShelfSource + '_ {
    /// Pitch and height correction from the motor's highest contact
    /// to the centre of a flat base laid across this support.
    pub(crate) fn incline(
        &self,
        room: &Room,
        ride: Ride,
        x: f32,
        width: f32,
    ) -> Option<(f32, f32)> {
        let board = self.boards().iter().find(|b| b.index == ride.index)?;
        let left = board.top(room, x - width * 0.5, 0.)?;
        let right = board.top(room, x + width * 0.5, 0.)?;
        let top = board.top(room, x, width)?;
        if top > left.max(right) + f32::EPSILON {
            return None; // A ridge under the base is not a flat support.
        }
        Some(((right - left).atan2(width), (left + right) * 0.5 - top))
    }
}

impl Shelves<'_, '_> {
    pub(crate) fn sample(&mut self, room: &Room, carried: Option<Entity>) {
        self.boards.clear();
        for (id, prop, center, rotation, travel) in &self.sources {
            if Some(id) == carried {
                continue;
            }
            let obj = &room.objects[prop.0];
            self.boards.extend(Board::sample(
                obj,
                prop.0,
                center.0,
                rotation.copied(),
                travel.map(|t| t.previous_y),
                Some(id),
            ));
        }
    }

    pub(super) fn advance(
        &mut self,
        brain: &mut Brain,
        stats: &Stats,
        body: Body,
        dt: f32,
    ) -> (Vec2, Contacts) {
        (self as &mut dyn ShelfSource).move_on_boards(brain, stats, body, dt, Brain::integrate)
    }
}

impl dyn ShelfSource + '_ {
    pub(super) fn move_on_boards(
        &mut self,
        brain: &mut Brain,
        stats: &Stats,
        mut body: Body,
        dt: f32,
        step: impl FnOnce(&mut Brain, &Stats, &Body, f32) -> (Vec2, Contacts),
    ) -> (Vec2, Contacts) {
        let prior = brain.ride.take().filter(|_| brain.ground.is_some());
        let pass = body.lifted
            || brain.thrown > 0
            || brain.through
            || brain.flight.is_some()
            || brain.combat.climbing()
            || brain.soaring()
            || brain.velocity.y > 0.
            || (body.wet && !stats.rig.robot_guard() && stats.rig != Rig::Msp);
        let carried = self.carry(&mut body, prior.filter(|_| !pass), dt);
        if prior.is_some() && carried.is_none() {
            brain.ground = None;
        }
        let down = -brain.velocity.y;
        let (mut center, contacts) = step(brain, stats, &body, dt);
        let half = body.size.y * 0.5;
        if pass || center.y > body.feet.y + half {
            return (center, contacts);
        }

        if let Some(hit) = self.land(
            &body,
            center,
            carried,
            brain.ground.is_some(),
            stats.mass / 50.,
            down,
        ) {
            brain.ride = Some(hit.ride);
            brain.ground = Some(hit.span);
            brain.ground_mat = hit.material;
            brain.velocity.y = 0.;
            brain.slope = 0;
            center.y = hit.center_y;
        }
        (center, contacts)
    }

    pub(super) fn carry(&self, body: &mut Body, prior: Option<Ride>, dt: f32) -> Option<usize> {
        let ride = prior?;
        let board = self.boards().iter().find(|b| b.index == ride.index)?;
        board.carry(body, ride.x, dt).then_some(board.index)
    }

    pub(super) fn land(
        &mut self,
        body: &Body,
        center: Vec2,
        carried: Option<usize>,
        grounded: bool,
        mass: f32,
        down: f32,
    ) -> Option<Landing> {
        let half = body.size.y * 0.5;
        // The highest crossed face wins. Prefer the old support on ties,
        // then stable room order, independently of ECS iteration order.
        let mut contact: Option<(&Board, f32)> = None;
        for board in self.boards() {
            let Some(y) = board.top(body.room, center.x, body.size.x) else {
                continue;
            };
            let retained = carried == Some(board.index);
            let from = board.previous_y.map_or(y, |old| old + (y - board.center.y));
            if (!retained && body.feet.y + f32::EPSILON * body.feet.y.abs().max(1.) < from)
                || center.y > y + half
                || (center.y == y + half && grounded)
                || !body.room.clear_for(vec2(center.x, y), body.size)
            {
                continue;
            }
            if contact.is_none_or(|(old, top)| {
                y > top
                    || y == top
                        && (retained || carried != Some(old.index) && board.index < old.index)
            }) {
                contact = Some((board, y));
            }
        }
        let (board, y) = contact?;
        let hit = Landing {
            ride: Ride {
                index: board.index,
                x: board.center.x,
            },
            span: board.center.x + board.span,
            material: board.mat,
            center_y: y + half,
        };
        self.load(
            board.index,
            board.id,
            mass,
            if carried.is_some() { 0. } else { down.max(0.) },
        );
        Some(hit)
    }
}

#[cfg(test)]
impl<const N: usize> ShelfSource for [Board; N] {
    fn boards(&self) -> &[Board] {
        self
    }
    fn load(&mut self, _: usize, _: Option<Entity>, _: f32, _: f32) {}
}

#[test]
fn deployed_mine_settles_on_rotating_crates_and_falls_when_lifted() {
    use bevy::ecs::system::SystemState;
    let room = super::tests::arena();
    let mut world = World::new();
    let id = world.spawn(Falling::default()).id();
    let replacement = world.spawn(Falling::default()).id();
    let mut state = SystemState::<Shelves>::new(&mut world);
    let mut shelves = state.get_mut(&mut world).unwrap();
    shelves.boards.push(Board {
        id: Some(id),
        index: 0,
        center: vec2(3., 2.),
        previous_y: None,
        surface: Surface::Rect(vec2(2., 1.)),
        span: vec2(-1., 1.),
        mat: 1,
        rotation: None,
    });
    let mut mine = passive::Motion::default();
    let dt = 1. / crate::SIMULATION_HZ as f32;
    let step = |mine: &mut passive::Motion, shelves: &mut Shelves, center: Vec2| {
        let (center, fallen) = mine.mine(
            &room,
            center,
            vec2(0.75, 0.5),
            false,
            dt,
            Some((shelves, 0.05)),
        );
        assert!(!fallen);
        center
    };
    let mut center = vec2(3., 4.);
    for _ in 0..crate::SIMULATION_HZ {
        center = step(&mut mine, &mut shelves, center);
        assert!(mine.velocity.y <= 0.);
    }
    assert_eq!(center, vec2(3., 2.75));
    assert!(mine.ride.is_some());

    // The ECS entity changes on re-entry. Only the room slot survives.
    let board = &mut shelves.boards[0];
    board.id = Some(replacement);
    board.center.x += 0.03;
    board.rotation = Some(Rotation::radians(0.05));
    let top = board.top(&room, board.center.x, 0.75).unwrap();
    center = step(&mut mine, &mut shelves, center);
    assert!(center.abs_diff_eq(vec2(3.03, top + 0.25), 1e-5));
    assert!(center.y > 2.75);
    let (tilt, correction) = (&shelves as &dyn ShelfSource)
        .incline(&room, mine.ride.unwrap(), center.x, 0.75)
        .unwrap();
    assert!((tilt - 0.05).abs() < 1e-5);
    assert!(correction < 0.);
    // A held crate leaves the board sample immediately.
    shelves.boards.clear();
    for _ in 0..crate::SIMULATION_HZ {
        center = step(&mut mine, &mut shelves, center);
    }
    assert_eq!(center.y, 1.25);
    assert!(mine.grounded && mine.ride.is_none());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled Canterlot rooms"]
fn shelf_transmitter_rides_a_slow_crate_then_falls_when_it_is_lifted() {
    use bevy::ecs::system::SystemState;
    let game = crate::content::test_game();
    let books: BTreeMap<String, crate::room::expedition::Library> =
        game.decode("libraries").unwrap();
    let book = &books["random_canter"];
    let data: CreatureData = game.decode("creatures").unwrap();
    let stats = &data.entries["transmitter"].stats;
    let mut room = crate::creature::tests::arena();
    let mut shelf = book
        .templates
        .iter()
        .find_map(|t| {
            t.population
                .transmitters
                .first()
                .map(|&i| t.room.objects[i].clone())
        })
        .unwrap();
    assert!(shelf.body && shelf.size[0] >= 1.);
    shelf.center = [3., 1. + shelf.size[1] * 0.5];
    let center = Vec2::from(shelf.center);
    let top = center + Vec2::Y * shelf.size[1] * 0.5;
    room.objects.push(shelf);
    let mut world = World::new();
    let board = world
        .spawn((
            Prop(0),
            Position(center),
            Rotation::default(),
            crate::play::Falling::default(),
        ))
        .id();
    let mut state = SystemState::<Shelves>::new(&mut world);
    let mut brain = Brain {
        field: Some(field::Field::Transmitter { gain: 0. }),
        ..default()
    };
    let size = Vec2::from(book.encounters["transmitter"].size);
    let mut advance = |world: &mut World, feet, carried| {
        let body = Body {
            room: &room,
            feet,
            size,
            wet: false,
            lifted: false,
        };
        let mut shelves = state.get_mut(world).unwrap();
        shelves.sample(&room, carried);
        let at = shelves
            .advance(&mut brain, stats, body, 1. / crate::SIMULATION_HZ as f32)
            .0;
        Brain::feet_at(at, size)
    };
    let at = advance(&mut world, top, None);
    assert_eq!(at, top);
    world.get_mut::<Position>(board).unwrap().0.x += 1. / TILE;
    let moved = advance(&mut world, at, None);
    assert!((moved.x - at.x - 1. / TILE).abs() < 1e-5);
    assert!(advance(&mut world, moved, Some(board)).y < moved.y);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature stats"]
fn a_patrol_catches_a_rising_lift_and_can_drop_through_its_deck() {
    use bevy::ecs::system::SystemState;
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let stats = &data.entries["rat"].stats;
    let room = super::tests::arena();
    let mut body = Body {
        room: &room,
        feet: vec2(3., 2.),
        size: vec2(1., 0.5),
        wet: false,
        lifted: false,
    };
    let mut brain = Brain::default();
    let dt = 1. / crate::SIMULATION_HZ as f32;
    let mut world = World::new();
    let id = world.spawn_empty().id();
    let mut state = SystemState::<Shelves>::new(&mut world);
    let mut shelves = state.get_mut(&mut world).unwrap();
    shelves.boards.push(Board {
        id: Some(id),
        index: 0,
        center: vec2(3., 1.9),
        previous_y: Some(1.85),
        surface: Surface::Rect(vec2(2., 0.25)),
        span: vec2(-1., 1.),
        mat: 1,
        rotation: None,
    });
    body.feet = Brain::feet_at(shelves.advance(&mut brain, stats, body, dt).0, body.size);
    assert!(brain.rides(0));
    assert_eq!(brain.ground_mat, 1);
    assert!((body.feet.y - 2.025).abs() < 1e-5);
    let offset = vec2(1., 1.) / TILE;
    let before = body.feet;
    shelves.boards[0].previous_y = Some(1.9);
    shelves.boards[0].center += offset;
    body.feet = Brain::feet_at(shelves.advance(&mut brain, stats, body, dt).0, body.size);
    assert!(body.feet.distance(before + offset) < 1e-5);
    brain.through = true;
    let released = Brain::feet_at(shelves.advance(&mut brain, stats, body, dt).0, body.size);
    assert!(released.y < body.feet.y && !brain.rides(0) && !brain.standing());
    brain.through = false;
    body.feet.y = 1.5;
    let below = Brain::feet_at(shelves.advance(&mut brain, stats, body, dt).0, body.size);
    assert!(below.y < body.feet.y && !brain.rides(0));
}
