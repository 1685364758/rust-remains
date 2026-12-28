//! Ordinary containers do not occupy a solid map tile. Closed doors and
//! solid terrain do. Interaction queries are independent of these body masks.
use avian2d::prelude::*;
use bevy::prelude::*;

#[derive(PhysicsLayer, Default, Clone, Copy)]
pub enum Layer {
    #[default]
    Solid,
    Actor,
    Movable,
    Target,
    Ledge,
    Boundary,
    Pickup,
}

impl Layer {
    pub fn layers(self) -> CollisionLayers {
        match self {
            Self::Solid => CollisionLayers::new(self, [Self::Actor, Self::Movable, Self::Pickup]),
            Self::Actor => CollisionLayers::new(self, Self::Solid),
            Self::Target => {
                let mut layers = Self::Movable.layers();
                layers.memberships.add(Self::Target);
                layers
            }
            Self::Movable => CollisionLayers::new(
                self,
                [
                    Self::Solid,
                    Self::Movable,
                    Self::Ledge,
                    Self::Boundary,
                    Self::Pickup,
                ],
            ),
            Self::Ledge | Self::Boundary => {
                CollisionLayers::new(self, [Self::Movable, Self::Pickup])
            }
            // Floor items can pile up without pushing one another apart.
            Self::Pickup => CollisionLayers::new(
                self,
                [Self::Solid, Self::Movable, Self::Ledge, Self::Boundary],
            ),
        }
    }

    /// A motor sweep must see the same obstacles as its physical body.
    pub fn sweep_filter(self) -> SpatialQueryFilter {
        SpatialQueryFilter::from_mask(self.layers().filters)
    }

    pub fn actor(collider: Collider) -> impl Bundle {
        // Player input must move a resting kinematic body on the very next step.
        (
            RigidBody::Kinematic,
            Self::Actor.layers(),
            LockedAxes::ROTATION_LOCKED,
            SleepingDisabled,
            collider,
        )
    }

    // Predict at most one quarter tile (the thinnest solid step). The
    // actual margin is computed by Avian from relative velocity and dt.
    pub(crate) const LOOSE_CCD: SpeculativeCcd = SpeculativeCcd::new(0.25);

    pub fn movable(collider: Collider) -> impl Bundle {
        // Avian 0.8 initializes MODIFY_CONTACTS when the collider proxy
        // is built. Inserting the flag later only updates FILTER_PAIRS.
        (
            RigidBody::Dynamic,
            Self::Movable.layers(),
            Self::LOOSE_CCD,
            ActiveCollisionHooks::MODIFY_CONTACTS,
            collider,
        )
    }

    /// A launched prop still strikes physical combat targets and terrain.
    /// Keep the movable membership so a target also accepts the contact.
    pub(crate) fn prop(target: bool, launched: bool) -> CollisionLayers {
        let mut layers = if target { Self::Target } else { Self::Movable }.layers();
        if launched {
            layers.filters.remove([Self::Movable, Self::Pickup]);
            layers.filters.add(Self::Target);
        }
        layers
    }

    pub(crate) fn carried() -> CollisionLayers {
        CollisionLayers::new(Self::Movable, [Self::Solid, Self::Boundary])
    }

    pub(crate) fn held_pickup() -> CollisionLayers {
        CollisionLayers::new(Self::Pickup, [Self::Solid, Self::Boundary])
    }

    pub(crate) fn ledge(collider: Collider) -> impl Bundle {
        (
            RigidBody::Static,
            Self::Ledge.layers(),
            Self::one_way(collider),
        )
    }

    pub(crate) fn moving_ledge(collider: Collider) -> impl Bundle {
        (
            RigidBody::Kinematic,
            Self::Ledge.layers(),
            Self::one_way(collider),
        )
    }

    fn one_way(collider: Collider) -> impl Bundle {
        (OneWay, ActiveCollisionHooks::MODIFY_CONTACTS, collider)
    }

    pub fn solid(collider: Collider) -> impl Bundle {
        Self::wall(collider, false)
    }

    pub(crate) fn wall(collider: Collider, permeable: bool) -> impl Bundle {
        let mut layers = Self::Solid.layers();
        // Loot.run only stops at phis=1. Free, attracted and held items
        // all belong to Pickup. Keep the grate solid for actors and crates.
        if permeable {
            layers.filters.remove(Self::Pickup);
        }
        (RigidBody::Static, layers, collider)
    }
}

#[derive(Component)]
struct OneWay;

/// A stackable load grips the deck, but vertical sides cannot support it.
#[derive(Component)]
pub(crate) struct SmoothSides;

/// Existing intersections can unwind naturally. A third body still collides
/// with either participant and never inherits their exemption.
#[derive(Component)]
pub(crate) struct Separating(pub Vec<Entity>);

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct PlatformHooks<'w, 's> {
    ledges: Query<'w, 's, (), With<OneWay>>,
    smooth: Query<'w, 's, (), With<SmoothSides>>,
    config: Res<'w, NarrowPhaseConfig>,
    time: Res<'w, Time<Physics>>,
    separating: Query<'w, 's, &'static Separating>,
    barrels: Query<'w, 's, &'static crate::play::BarrelOf>,
}

impl CollisionHooks for PlatformHooks<'_, '_> {
    fn modify_contacts(&self, pair: &mut ContactPair, _commands: &mut Commands) -> bool {
        let up = if self.ledges.contains(pair.collider1) {
            1.
        } else if self.ledges.contains(pair.collider2) {
            -1.
        } else {
            if self.smooth.contains(pair.collider1) || self.smooth.contains(pair.collider2) {
                for face in &mut pair.manifolds {
                    if face.normal.y.abs() <= 0.5 {
                        face.friction = 0.;
                    }
                }
            }
            if self.separating.is_empty() {
                return true;
            }
            // The two physical parts share a single release exception.
            let pair = [pair.collider1, pair.collider2];
            let [a, b] = if self.barrels.is_empty() {
                pair
            } else {
                pair.map(|id| self.barrels.get(id).map_or(id, |mount| mount.0))
            };
            let skip = |a, b| self.separating.get(a).is_ok_and(|list| list.0.contains(&b));
            return !skip(a, b) && !skip(b, a);
        };
        let resting = pair.is_touching();
        let dt = self.time.delta_secs();
        // A beam already cutting through the body cannot start supporting
        // it on a higher part of the same compound collider. Account for
        // the approach of each contact, including rotation and deck motion.
        if !resting
            && pair.manifolds.iter().any(|face| {
                face.points.iter().any(|p| {
                    p.penetration + p.normal_speed.min(0.) * dt > self.config.contact_tolerance
                })
            })
        {
            return false;
        }
        pair.manifolds.retain_mut(|m| {
            if m.normal.y * up <= 0.5 {
                return false;
            }
            // The receding corner of a spinning body must not veto the
            // opposite corner's first landing on a one-way beam.
            if !resting {
                m.points.retain(|point| point.normal_speed <= 0.);
            }
            !m.points.is_empty()
        });
        !pair.manifolds.is_empty()
    }
}

/// Width and height projected onto world axes, independent of the sprite pivot.
pub(crate) fn rotated_size(size: Vec2, rotation: Option<&Rotation>) -> Vec2 {
    rotation.map_or(size, |r| {
        size * r.cos.abs() + vec2(size.y, size.x) * r.sin.abs()
    })
}

/// Inverse-transform the sample, keeping the original inclusive edges.
pub(crate) fn inside_rect(offset: Vec2, size: Vec2, rotation: Option<&Rotation>) -> bool {
    rotation
        .map_or(offset, |r| r.inverse() * offset)
        .abs()
        .cmple(size * 0.5)
        .all()
}

/// Clip a horizontal probe to both local axes of a rotated rectangle.
/// Its parameter stays in world units, so the closest hit still wins.
pub(crate) fn horizontal_hit(
    offset: Vec2,
    size: Vec2,
    rotation: Option<&Rotation>,
    dir: f32,
    mut near: f32,
    mut far: f32,
) -> Option<f32> {
    let inverse = rotation.copied().unwrap_or_default().inverse();
    let start = inverse * offset;
    let step = inverse * (Vec2::X * dir);
    let half = size * 0.5;
    for i in 0..2 {
        if step[i] == 0. {
            if start[i].abs() > half[i] {
                return None;
            }
            continue;
        }
        let a = (-half[i] - start[i]) / step[i];
        let b = (half[i] - start[i]) / step[i];
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far).then_some(near)
}

/// A rotating body against an axis-aligned door or character. Test the two
/// axes of each rectangle so empty corners of a tilted box don't register.
pub(crate) fn overlaps_rect(
    center: Vec2,
    size: Vec2,
    rotation: Option<&Rotation>,
    other: Vec2,
    bounds: Vec2,
) -> bool {
    rect_contact_normal(center, size, rotation, other, bounds).is_some()
}

/// Shortest separating axis from the movable body toward the actor. This
/// keeps a glancing blow on a tipped corner from acting like a direct hit.
pub(crate) fn rect_contact_normal(
    center: Vec2,
    size: Vec2,
    rotation: Option<&Rotation>,
    other: Vec2,
    bounds: Vec2,
) -> Option<Vec2> {
    let delta = other - center;
    let world = rotated_size(size, rotation) + bounds - delta.abs() * 2.;
    if world.min_element() <= 0. {
        return None;
    }
    let axis = |depth: Vec2| if depth.x < depth.y { Vec2::X } else { Vec2::Y };
    let mut normal = axis(world);
    if let Some(r) = rotation {
        let local = size + rotated_size(bounds, rotation) - (r.inverse() * delta).abs() * 2.;
        if local.min_element() <= 0. {
            return None;
        }
        if local.min_element() < world.min_element() {
            normal = *r * axis(local);
        }
    }
    Some(normal * normal.dot(delta).signum())
}

#[cfg(test)]
pub(crate) fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, crate::SimulationPlugin))
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs(1) / crate::SIMULATION_HZ,
        ))
        .insert_resource(Gravity(Vec2::NEG_Y * crate::motor::GRAVITY));
    app
}

#[test]
fn beam_catches_slows_and_tips_boxes_by_their_actual_contact() {
    let mut app = crate::physics::test_app();
    app.finish();
    app.cleanup();
    let world = app.world_mut();
    world.spawn((
        Layer::ledge(Collider::rectangle(7., 0.5)),
        Position::from_xy(-3.5, -0.25),
    ));
    let mut spawn = |x, y, velocity| {
        world
            .spawn((
                Layer::movable(Collider::rectangle(1., 1.)),
                Position::from_xy(x, y),
                LinearVelocity(velocity),
            ))
            .id()
    };
    let sliding = spawn(-5., 0.6, vec2(1.5, 0.));
    let rising = spawn(-2., -1.5, vec2(0., 12.));
    let tipping = spawn(0.28, 0.6, Vec2::ZERO);
    let mut turned = false;
    for _ in 0..3 * crate::SIMULATION_HZ {
        app.update();
        turned |= app.world().get::<Rotation>(tipping).unwrap().sin.abs() > 0.25;
    }
    let position = |id| app.world().get::<Position>(id).unwrap().0;
    assert!(turned && position(tipping).y < -1.);
    assert!(position(sliding).x > -5. && position(sliding).x < -4.);
    for id in [sliding, rising] {
        assert!((position(id).y - 0.5).abs() < 0.02, "{:?}", position(id));
        assert!(app.world().get::<Sleeping>(id).is_some());
    }
}

#[test]
fn cargo_slides_down_even_when_pressed_into_a_wall() {
    let mut app = crate::physics::test_app();
    app.finish();
    app.cleanup();
    app.world_mut().spawn((
        Layer::solid(Collider::rectangle(1., 10.)),
        Position::from_xy(1., 0.),
    ));
    let id = app
        .world_mut()
        .spawn((
            Layer::movable(Collider::rectangle(1., 1.)),
            Position::from_xy(0., 2.),
            LockedAxes::ROTATION_LOCKED,
            SmoothSides,
            LinearVelocity::default(),
        ))
        .id();
    for _ in 0..crate::SIMULATION_HZ / 3 {
        app.world_mut().get_mut::<LinearVelocity>(id).unwrap().x = 5.;
        app.update();
    }
    let pos = app.world().get::<Position>(id).unwrap().0;
    assert!(pos.x.abs() < 0.05 && pos.y < 1.2, "{pos:?}");
}
