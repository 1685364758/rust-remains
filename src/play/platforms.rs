//! Interact.move uses a shared track for the one-stop call and the shuttle.
//! The latter waits at both ends. Repeated starts do not reset its clock.
use super::*;
use crate::room::{Motion, PathMotion};

#[derive(Message, Clone, Copy)]
pub(super) enum Call {
    Once(Entity),
    Control(Entity, Motion),
}

#[derive(Clone, PartialEq, Eq)]
enum Mode {
    Idle,
    Once,
    Shuttle,
    Paused,
    Return,
}

#[derive(Component, Clone)]
pub(crate) struct Travel {
    mode: Mode,
    elapsed: f32,
    returning: bool,
    pub(crate) previous_y: f32,
}

// The player motor reads the destination before the solver runs. Avian
// needs a kinematic surface moving *towards* that destination during the
// step so loose objects can ride it without teleporting or falling through.
#[derive(Component)]
pub(super) struct Deck(pub(super) Entity);

// Idle platforms keep their stop in opened, without a running track.
// Placement and rider contact must see the same deck at either end.
pub(super) fn parked_pose(
    obj: &crate::room::Object,
    saved: Option<&(Vec2, Travel)>,
) -> (Vec2, Option<f32>) {
    if let Some((center, track)) = saved {
        return (*center, Some(track.previous_y));
    }
    let mut center = Vec2::from(obj.center);
    if obj.kind == Kind::Platform
        && obj.opened
        && let Some(path) = obj.path
    {
        center += Vec2::from(path.delta);
    }
    (center, obj.path.map(|_| center.y))
}

impl Travel {
    pub(super) fn at(center: Vec2) -> Self {
        Self {
            mode: Mode::Idle,
            elapsed: 0.,
            returning: false,
            previous_y: center.y,
        }
    }

    pub(super) fn placed(center: Vec2, path: PathMotion) -> Self {
        let mut travel = Self::at(center);
        if path.shuttle {
            travel.mode = Mode::Shuttle;
            travel.elapsed = -path.wait;
        }
        travel
    }

    pub(super) fn for_return(&self, center: Vec2) -> Option<(Vec2, Self)> {
        if self.mode == Mode::Idle {
            return None;
        }
        // The first sample in the next visit starts at the suspended
        // position, not one tick behind it. Paused paths keep their phase.
        let mut state = self.clone();
        state.previous_y = center.y;
        Some((center, state))
    }

    // A platform saves its last stop in opened. A moving switch needs
    // opened for its independent activation and auto-close timer.
    fn returning(&self, object: &crate::room::Object) -> bool {
        if object.kind == Kind::Platform {
            object.opened
        } else {
            self.returning
        }
    }

    pub(super) fn active(&self) -> bool {
        !matches!(self.mode, Mode::Idle | Mode::Paused)
    }

    // Sample before advancing. The last tick into a stop still moves the
    // deck, while a wait ending at exactly zero leaves it at the endpoint.
    pub(super) fn moves_this_step(&self, dt: f32) -> bool {
        self.active() && self.elapsed + dt > 0.
    }

    // A stop freezes the clock even mid-track. A subsequent pop or move
    // resumes the remaining leg, including an unfinished endpoint wait.
    fn start(&mut self, call: Call, path: PathMotion, returning: bool) {
        match call {
            Call::Once(_) => {
                self.mode = Mode::Once;
                self.elapsed = self.elapsed.max(0.);
            }
            Call::Control(_, Motion::Stop) => {
                if self.active() {
                    self.mode = Mode::Paused;
                }
            }
            Call::Control(_, Motion::Toggle) if self.active() => self.mode = Mode::Paused,
            Call::Control(_, Motion::Toggle | Motion::Start) => {
                if self.mode == Mode::Idle {
                    self.elapsed = -path.wait;
                }
                self.mode = Mode::Shuttle;
            }
            Call::Control(_, Motion::Return) => {
                // Interact.moveTo(2) finishes an outward trip, waits at the
                // far end, then goes home. It never jumps to another phase.
                if !returning && self.elapsed <= 0. {
                    self.mode = Mode::Idle;
                    self.elapsed = 0.;
                } else {
                    self.mode = Mode::Return;
                    self.elapsed = self.elapsed.max(0.);
                }
            }
        }
    }

    #[cfg(any(feature = "client", test))]
    pub(crate) fn moving(&self) -> bool {
        self.active() && self.elapsed >= 0.
    }

    // A checkpoint saves the last stop. An ordinary room change keeps
    // the exact phase, including sub-tick overshoot at each reversal.
    pub(super) fn advance(&mut self, room: &mut Room, index: usize, pos: &mut Vec2, dt: f32) {
        self.previous_y = pos.y;
        if !self.active() {
            return;
        }
        let carry = self.mode == Mode::Once && room.stacking_trial();
        let object = &mut room.objects[index];
        let Some(path) = object.path else {
            return;
        };
        let returning = self.returning(object);
        let (mut progress, arrived) = self.step(path, dt, returning);
        if carry {
            progress = cargo_progress(progress);
        }
        let returning = returning ^ arrived;
        let fraction = if returning { 1. - progress } else { progress };
        *pos = Vec2::from(object.center) + Vec2::from(path.delta) * fraction;
        if arrived {
            if object.kind == Kind::Platform {
                object.opened = returning;
            } else if path.shuttle {
                self.returning = returning;
            } else {
                object.center = pos.to_array();
                object.path = None;
            }
        }
    }

    fn step(&mut self, path: PathMotion, dt: f32, returning: bool) -> (f32, bool) {
        self.elapsed += dt;
        let arrived = self.elapsed >= path.travel;
        if arrived {
            if self.mode == Mode::Once || self.mode == Mode::Return && returning {
                self.mode = Mode::Idle;
                self.elapsed = 0.;
            } else {
                self.elapsed -= path.wait + path.travel;
            }
        }
        let progress = self.elapsed.max(0.) / path.travel;
        (progress, arrived)
    }
}

// Horizontal calls start and finish at rest without changing the arrival tick.
fn cargo_progress(t: f32) -> f32 {
    // Equal acceleration and braking quarters keep peak speed at 4/3
    // of cruise average, below the loose-body rider release threshold.
    let ramp = 0.25;
    let edge = t.min(1. - t);
    let distance = if edge < ramp {
        edge * edge / (2. * ramp)
    } else {
        edge - ramp * 0.5
    };
    let fraction = distance / (1. - ramp);
    if t < 0.5 { fraction } else { 1. - fraction }
}

pub(super) fn advance(
    time: Res<Time<Fixed>>,
    mut calls: MessageReader<Call>,
    mut platforms: Query<(&Prop, &mut Travel, &mut Position), Without<Deck>>,
    mut decks: Query<(&Deck, &Position, &mut LinearVelocity)>,
    mut room: ResMut<Room>,
) {
    for &call in calls.read() {
        let (Call::Once(entity) | Call::Control(entity, _)) = call;
        if let Ok((prop, mut travel, _)) = platforms.get_mut(entity)
            && room.objects[prop.0].enabled
            && let Some(path) = room.objects[prop.0].path
        {
            let returning = travel.returning(&room.objects[prop.0]);
            travel.start(call, path, returning);
        }
    }
    for (prop, mut travel, mut pos) in &mut platforms {
        travel.advance(&mut room, prop.0, &mut pos.0, time.delta_secs());
    }
    for (deck, pos, mut velocity) in &mut decks {
        if let Ok((_, _, destination)) = platforms.get(deck.0)
            && time.delta_secs() > 0.
        {
            let target = (destination.0 - pos.0) / time.delta_secs();
            if velocity.0 != target {
                velocity.0 = target;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires compiled trial rooms"]
    fn stacking_trials_reset_and_carry_a_full_tower() {
        use crate::room::expedition::Library;
        use std::collections::BTreeMap;
        let books: BTreeMap<String, Library> =
            crate::content::test_game().decode("libraries").unwrap();
        let template = |name: &str| {
            books
                .values()
                .flat_map(|b| b.templates.iter())
                .find(|t| t.name == name)
                .unwrap()
                .room
                .clone()
        };
        for id in ["tower1", "tower2"] {
            let mut room = template(id);
            let index = room
                .objects
                .iter()
                .position(|o| o.kind == Kind::Movable)
                .unwrap();
            let obj = &mut room.objects[index];
            obj.enabled = false;
            room.reset_stack();
            assert!(room.objects[index].enabled);
            room.objects[index].fall_in_pit();
            room.reset_stack();
            assert!(room.objects[index].spawns_entity());
            room.objects[index].placement = crate::room::BodyPlacement::Fallen;
            room.reset_stack();
            assert!(!room.objects[index].spawns_entity());
        }
        let mut room = template("tower2");
        let (index, deck) = room
            .objects
            .iter()
            .enumerate()
            .find(|(_, o)| o.kind == Kind::Platform)
            .unwrap();
        let path = deck.path.unwrap();
        // The button brings the empty platform to the loading bay first.
        let start = Vec2::from(deck.center) + Vec2::from(path.delta);
        let mut app = crate::physics::test_app();
        app.add_message::<Call>().add_systems(FixedUpdate, advance);
        #[cfg(feature = "client")]
        app.add_message::<crate::creature::view::Fleck>()
            .add_systems(
                FixedPostUpdate,
                boxes::sliding_sparks.after(PhysicsSystems::Last),
            );
        app.finish();
        app.cleanup();
        let world = app.world_mut();
        let track = world
            .spawn((Prop(index), Position(start), Travel::at(start)))
            .id();
        world.spawn((
            Deck(track),
            Position(start),
            Layer::moving_ledge(Collider::rectangle(deck.size[0], deck.size[1])),
        ));
        let mut crates: Vec<_> = room
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind == Kind::Movable)
            .collect();
        crates.sort_by(|a, b| b.1.mass.total_cmp(&a.1.mass));
        assert_eq!(crates.len(), 8);
        let mut top = start.y + deck.size[1] * 0.5;
        let mut stack = vec![];
        for (i, o) in crates {
            let point = vec2(start.x, top + o.size[1] * 0.5);
            top += o.size[1];
            let mut commands = world.commands();
            let mut e = commands.spawn((Prop(i), Position(point)));
            attach_body(&mut e, &room, i, point, &mut default());
            stack.push((e.id(), point));
        }
        room.objects[index].opened = true;
        spawn_static_terrain(&mut world.commands(), &room);
        world.insert_resource(room);
        world.flush();
        for _ in 0..crate::SIMULATION_HZ {
            app.update();
        }
        let (id, point) = *stack.last().unwrap();
        let mut actor = Player::new(vec2(point.x, top));
        let mut surfaces = Surfaces::default();
        surfaces.shelves.push(Shelf {
            id,
            top: actor.feet,
            width: 1.5,
            previous_top: None,
            mat: 1,
        });
        actor.riding = Some((id, actor.feet));
        actor.support = Some(crate::terrain::Support::Shelf);
        let dt = 1. / crate::SIMULATION_HZ as f32;
        let idle = Controls::default();
        let jump = Controls::pressing(&[KeyCode::KeyA, KeyCode::Space]);
        let hold = Controls::holding(&[Action::Left, Action::Jump]);
        let mut jumping = false;
        let mut landed = false;
        app.world_mut().write_message(Call::Once(track));
        for _ in 0..((path.travel + 3.) * crate::SIMULATION_HZ as f32) as usize {
            app.update();
            if landed {
                continue;
            }
            let world = app.world();
            let room = world.resource::<Room>();
            surfaces.shelves[0].top =
                world.get::<Position>(id).unwrap().0 + Vec2::Y * (top - point.y);
            let input = if jumping {
                &hold
            } else if actor.feet.x < 8.5 {
                &jump
            } else {
                &idle
            };
            actor.begin_step(room, input, dt, &surfaces, false);
            if !jumping {
                assert!(actor.riding.is_some(), "lost support at {:?}", actor.feet);
                #[cfg(feature = "client")]
                assert!(
                    world
                        .resource::<Messages<crate::creature::view::Fleck>>()
                        .is_empty()
                );
                for &(body, initial) in &stack {
                    let actual = world.get::<Position>(body).unwrap().0;
                    let deck_pos = world.get::<Position>(track).unwrap().0;
                    assert!(actual.distance(initial + (deck_pos - start)) < 0.5);
                }
            }
            jumping |= input.pressed(Action::Jump);
            actor.move_body(room, input, dt, &surfaces, |_| {});
            landed = jumping && actor.support.is_some() && actor.feet.y >= 20.;
        }
        assert!(landed, "missed exit ledge at {:?}", actor.feet);
        // The deck passes under the wall. Without a floor in this gap,
        // all eight crates must slide off, including the ones above it.
        for (id, _) in stack {
            let p = app.world().get::<Position>(id).unwrap().0;
            assert!(p.y < 0., "crate caught on wall at {p:?}");
        }
    }

    #[test]
    fn shuttle_preserves_phase_and_zero_wait_reverses_without_stopping() {
        let path = PathMotion {
            delta: [0., 11.],
            travel: 2.,
            wait: 1.,
            shuttle: false,
        };
        let mut travel = Travel::at(Vec2::ZERO);
        let start = Call::Control(Entity::PLACEHOLDER, Motion::Start);
        travel.start(start, path, false);
        assert!(!travel.moves_this_step(1.));
        assert!(travel.moves_this_step(1.25));
        assert_eq!(travel.step(path, 0.5, false), (0., false));
        assert!(!travel.moving());
        travel.start(start, path, false);
        assert_eq!(travel.step(path, 1.5, false), (0.5, false));
        assert!(travel.moving());
        assert_eq!(travel.step(path, 1.25, false), (0., true));
        assert_eq!(travel.step(path, 0.75, true), (0., false));
        assert!(travel.moving());
        let path = PathMotion { wait: 0., ..path };
        let mut nonstop = Travel::at(Vec2::ZERO);
        nonstop.start(start, path, false);
        assert_eq!(nonstop.step(path, 2.25, false), (0.125, true));
        assert!(nonstop.moving());
    }

    #[test]
    fn shuttle_pause_and_return_keep_the_original_direction_and_delay() {
        let path = PathMotion {
            delta: [5., 0.],
            travel: 2.,
            wait: 1.,
            shuttle: true,
        };
        let mut travel = Travel::placed(Vec2::ZERO, path);
        let control = |mode| Call::Control(Entity::PLACEHOLDER, mode);
        assert_eq!(travel.step(path, 1.5, false), (0.25, false));
        travel.start(control(Motion::Stop), path, false);
        let center = vec2(1.25, 2.);
        let (position, mut travel) = travel.for_return(center).unwrap();
        assert_eq!((position, travel.previous_y), (center, center.y));
        assert!(!travel.active());
        assert!(!travel.moves_this_step(0.5));
        travel.start(control(Motion::Toggle), path, false);
        assert!(travel.moves_this_step(0.5));
        assert_eq!(travel.step(path, 0.5, false), (0.5, false));
        travel.start(control(Motion::Return), path, false);
        assert_eq!(travel.step(path, 1.5, false), (0., true));
        assert!(travel.active() && !travel.moving());
        assert_eq!(travel.step(path, 1.5, true), (0.5, false));
        assert!(travel.moves_this_step(1.));
        assert_eq!(travel.step(path, 1., true), (0., true));
        assert!(!travel.active());
        assert!(!travel.moves_this_step(1.));
        assert!(travel.for_return(Vec2::ZERO).is_none());
        travel.start(control(Motion::Return), path, false);
        assert!(!travel.active());
    }
}
