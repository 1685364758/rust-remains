//! Rebuild native Avian sleep across room changes. Recreating a rigid body
//! clears its island and timer, even if it was spawned with Sleeping.
use super::*;
use avian2d::dynamics::solver::islands::{BodyIslandNode, PhysicsIslands};
use std::collections::BTreeMap;

#[derive(Component, Clone, Copy)]
pub(in crate::play) struct Pose(pub Position, pub Rotation);

// Match real supports across entity replacement. A tilted cabinet can
// be wedged by its sides without a single downward-facing floor contact.
#[derive(PartialEq)]
enum Contact {
    Surface(ColliderAabb),
    Box(usize),
}

#[derive(Component)]
pub(in crate::play) struct Supports(Vec<Contact>);

#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::play) struct Surfaces<'w, 's> {
    graph: Res<'w, ContactGraph>,
    bodies: Query<
        'w,
        's,
        (
            &'static RigidBody,
            &'static ColliderAabb,
            Option<&'static Prop>,
        ),
    >,
}

impl Surfaces<'_, '_> {
    fn touching(&self, entity: Entity) -> impl Iterator<Item = (Contact, bool)> {
        self.graph
            .contact_pairs_with(entity)
            .filter_map(move |pair| {
                if !pair.is_touching() || !pair.generates_constraints() {
                    return None;
                }
                let other = if pair.collider1 == entity {
                    pair.collider2
                } else {
                    pair.collider1
                };
                let (body, bounds, prop) = self.bodies.get(other).ok()?;
                let face = if body.is_static() {
                    Contact::Surface(*bounds)
                } else {
                    Contact::Box(prop?.0)
                };
                Some((face, pair.total_normal_impulse_magnitude() > 0.))
            })
    }

    pub(in crate::play) fn loaded(&self, entity: Entity) -> Supports {
        Supports(
            self.touching(entity)
                .filter_map(|(face, loaded)| loaded.then_some(face))
                .collect(),
        )
    }
}

pub(in crate::play) fn install(app: &mut App) {
    app.add_systems(
        PhysicsSchedule,
        resume
            .after(PhysicsStepSystems::Sleeping)
            .before(PhysicsStepSystems::Finalize)
            .run_if(any_with_component::<Pose>),
    );
}

// Let Avian rebuild the contact graph once. A missing support, a new moving
// neighbor, or input on the first tick must keep the entire island awake.
// Otherwise discard just this first solver correction before writeback.
fn resume(
    mut commands: Commands,
    islands: Res<PhysicsIslands>,
    surfaces: Surfaces,
    saved: Query<&Supports>,
    mut bodies: Query<(
        Entity,
        &Pose,
        &BodyIslandNode,
        &SleepTimer,
        &GravityScale,
        Option<&Falling>,
        &mut Position,
        &mut Rotation,
        &mut LinearVelocity,
        &mut AngularVelocity,
    )>,
) {
    let mut quiet = BTreeMap::<_, (u32, bool)>::new();
    for (entity, _, node, timer, gravity, fall, ..) in &bodies {
        commands.entity(entity).remove::<(Pose, Supports)>();
        if timer.0 == 0.
            || gravity.0 != 1.
            || fall.is_some_and(|f| f.wet || f.approach != Vec2::ZERO || f.approach_spin != 0.)
        {
            continue;
        }
        let (count, anchored) = quiet.entry(node.island_id()).or_default();
        // An island still touching the ground elsewhere must wake if a
        // supporting crate, beam or tile was removed while it was away.
        if let Ok(prior) = saved.get(entity)
            && !prior
                .0
                .iter()
                .all(|old| surfaces.touching(entity).any(|(face, _)| face == *old))
        {
            continue;
        }
        *count += 1;
        *anchored |= surfaces
            .touching(entity)
            .any(|(face, loaded)| loaded && matches!(face, Contact::Surface(_)));
    }
    quiet.retain(|&id, (count, anchored)| {
        *anchored && islands.get(id).is_some_and(|i| i.body_count() == *count)
    });
    if quiet.is_empty() {
        return;
    }
    for (_, pose, node, _, _, _, mut pos, mut rotation, mut velocity, mut spin) in &mut bodies {
        if quiet.contains_key(&node.island_id()) {
            *pos = pose.0;
            *rotation = pose.1;
            velocity.0 = Vec2::ZERO;
            spin.0 = 0.;
        }
    }
    commands.queue(SleepIslands(quiet.into_keys().collect()));
}

#[test]
fn reentered_stack_stays_asleep_until_support_is_removed() {
    let mut app = crate::physics::test_app();
    install(&mut app);
    app.finish();
    app.cleanup();
    let floor = app
        .world_mut()
        .spawn((
            Layer::solid(Collider::rectangle(12., 1.)),
            Position::from_xy(6., 0.5),
        ))
        .id();
    let body = |pose: Pose| {
        (
            Layer::movable(Collider::rectangle(3., 2.)),
            pose.0,
            pose.1,
            GravityScale(1.),
            Falling::default(),
        )
    };
    let mut stack = [2., 4.].map(|y| {
        app.world_mut()
            .spawn(body(Pose(Position::from_xy(5., y), Rotation::IDENTITY)))
            .id()
    });
    for _ in 0..2 * crate::SIMULATION_HZ {
        app.update();
    }
    let settled = stack.map(|id| {
        let entity = app.world().entity(id);
        assert!(entity.contains::<Sleeping>());
        Pose(
            *entity.get::<Position>().unwrap(),
            *entity.get::<Rotation>().unwrap(),
        )
    });
    for _ in 0..5 {
        for id in stack {
            app.world_mut().despawn(id);
        }
        stack = settled.map(|pose| app.world_mut().spawn((body(pose), pose)).id());
        for _ in 0..2 {
            app.update();
            for (id, pose) in stack.into_iter().zip(settled) {
                let entity = app.world().entity(id);
                assert!(entity.contains::<Sleeping>());
                assert_eq!(entity.get::<Position>(), Some(&pose.0));
                assert_eq!(entity.get::<Rotation>(), Some(&pose.1));
            }
        }
    }
    app.world_mut().despawn(floor);
    for _ in 0..4 {
        app.update();
    }
    for (id, pose) in stack.into_iter().zip(settled) {
        let entity = app.world().entity(id);
        assert!(!entity.contains::<Sleeping>());
        assert!(entity.get::<Position>().unwrap().y < pose.0.y);
    }
}
