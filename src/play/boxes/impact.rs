//! One material sound and camera response per physical impact. Ground
//! support and the enemy hearing rules are handled independently.
use super::*;

#[derive(Clone, Copy, Default)]
pub(in crate::play) struct Impact {
    start: (Vec2, Rotation),
    normal: Vec2,
    surface: Option<Entity>,
    energy: f32,
    point: Vec2,
    quiet: [f32; 2],
    contacts: [bool; 2],
}

pub(super) struct Hit {
    pub point: Vec2,
    pub volume: f32,
    pub shake: f32,
    normal: Vec2,
    pub surface: Option<Entity>,
    damage: f32,
}

// Box.run only plays a landing sample above five source pixels per frame.
// Ignore small seating corrections, resting loads and tangential motion.
pub(super) const MIN_SPEED: f32 = 5. * SPEED_UNIT;

#[derive(Component, Default)]
pub(in crate::play) struct BarrelMotion {
    pub(super) velocity: Vec2,
    pub(super) spin: f32,
    pub(super) previous_base: Vec2,
}

pub(super) type Barrels<'w, 's> = Query<'w, 's, (&'static barrel::BarrelOf, &'static BarrelMotion)>;

// The Avian narrow phase can recycle a resting manifold. In that case it
// updates penetration but leaves normal_speed from the original impact.
// Capture the start pose and velocities after kicks, throws and explosions.
pub(in crate::play) fn capture(
    mut bodies: Query<(
        &Position,
        &Rotation,
        &LinearVelocity,
        &AngularVelocity,
        &mut Falling,
    )>,
    mut barrels: Query<(&LinearVelocity, &AngularVelocity, &mut BarrelMotion)>,
) {
    for (position, rotation, velocity, spin, mut fall) in &mut bodies {
        fall.impact.start = (position.0, *rotation);
        fall.approach = velocity.0;
        fall.approach_spin = spin.0;
        if velocity.x.abs() > MIN_SPEED || velocity.y > MIN_SPEED {
            fall.placing = false;
        }
    }
    for (velocity, spin, mut motion) in &mut barrels {
        motion.velocity = velocity.0;
        motion.spin = spin.0;
    }
}

impl Impact {
    // Only simultaneous new contacts need a sweep. Each impact spends
    // momentum, so resolve the earliest contact before mutating velocity.
    pub(super) fn player_order(
        &self,
        (shape, center, rotation): (&Collider, Vec2, Rotation),
        id: PlayerId,
        actor: &Player,
        size: Vec2,
    ) -> (bevy::math::FloatOrd, PlayerId) {
        use avian2d::parry::{
            math::Pose,
            query::{NonlinearRigidMotion, cast_shapes_nonlinear},
            shape::Cuboid,
        };
        let (from, angle) = self.start;
        let prop = NonlinearRigidMotion::new(
            Pose::new(from, angle.as_radians()),
            Vec2::ZERO,
            center - from,
            angle.angle_between(rotation),
        );
        let player = NonlinearRigidMotion::new(
            Pose::from_translation(actor.previous + Vec2::Y * size.y * 0.5),
            Vec2::ZERO,
            actor.feet - actor.previous,
            0.,
        );
        let time = cast_shapes_nonlinear(
            &prop,
            shape.shape().as_ref(),
            &player,
            &Cuboid::new(size * 0.5),
            0.,
            1.,
            true,
        )
        .expect("valid box and player shapes")
        .map_or(1., |hit| hit.time_of_impact);
        (bevy::math::FloatOrd(time), id)
    }

    pub(super) fn record(&mut self, energy: f32, point: Vec2, normal: Vec2, surface: Entity) {
        // A wall strike after landing is a separate impact even while
        // the floor manifold is still reporting the landing impulse.
        let axis = usize::from(normal.y.abs() > normal.x.abs());
        self.contacts[axis] = true;
        if self.quiet[axis] == 0. && energy > self.energy {
            self.energy = energy;
            self.normal = normal;
            self.surface = Some(surface);
            self.point = point;
        }
    }

    pub(super) fn take(&mut self, dt: f32) -> Option<Hit> {
        let energy = std::mem::take(&mut self.energy);
        for (quiet, contact) in self
            .quiet
            .iter_mut()
            .zip(std::mem::take(&mut self.contacts))
        {
            *quiet = if contact {
                2. * MIN_SPEED / GRAVITY
            } else {
                (*quiet - dt).max(0.)
            };
        }
        (energy > 0.).then(|| {
            // At unit mass this is the original speed in pixels per frame.
            let strength = energy.sqrt() / SPEED_UNIT;
            Hit {
                point: self.point,
                normal: self.normal,
                surface: self.surface.take(),
                damage: structural_damage(strength),
                volume: (strength / 15.).min(1.),
                shake: (strength - 5.).clamp(0., 15.) * 0.5,
            }
        })
    }
}

// Count a dynamic pair once. The approaching crate supplies the material
// even when it hits a heavier crate already resting on a shelf.
pub(super) fn collect(
    contacts: &Collisions,
    boxes: &mut Query<MovingBox>,
    pickups: &Query<(), With<Drop>>,
    barrels: &Barrels,
) {
    for pair in contacts.graph().iter_active_touching() {
        if pickups.contains(pair.collider1) || pickups.contains(pair.collider2) {
            continue;
        }
        // Contact anchors are local to each rigid body. Use the barrel's
        // own velocity at the tip, but keep one response for the whole gun.
        let motion = |entity| {
            if let Ok(body) = boxes.get(entity) {
                (entity, body.fall.approach, body.fall.approach_spin)
            } else if let Ok((mount, barrel)) = barrels.get(entity) {
                (mount.0, barrel.velocity, barrel.spin)
            } else {
                (entity, Vec2::ZERO, 0.)
            }
        };
        let (first, a, spin_a) = motion(pair.collider1);
        let (second, b, spin_b) = motion(pair.collider2);
        if first == second {
            continue;
        }
        for face in &pair.manifolds {
            let mut energy = 0.;
            let mut weighted = Vec2::ZERO;
            let mut bias = 0.;
            for p in &face.points {
                if p.normal_impulse <= 0. || p.normal_speed >= -MIN_SPEED {
                    continue;
                }
                let va = (a + spin_a * p.anchor1.perp()).dot(face.normal);
                let vb = (b + spin_b * p.anchor2.perp()).dot(-face.normal);
                let closing = (va + vb).min(-p.normal_speed);
                if closing <= MIN_SPEED {
                    continue;
                }
                let contribution = closing * p.normal_impulse;
                energy += contribution;
                weighted += p.point * contribution;
                bias += (va - vb) * contribution;
            }
            if energy <= 0. {
                continue;
            }
            let (entity, surface) = if bias >= 0. {
                (first, second)
            } else {
                (second, first)
            };
            if let Ok(mut body) = boxes.get_mut(entity) {
                body.fall.impact.record(
                    energy,
                    weighted / energy,
                    if bias >= 0. {
                        face.normal
                    } else {
                        -face.normal
                    },
                    surface,
                );
            }
        }
    }
}

// Unit mass at stomp speed breaks a plank. Even a heavy throw takes
// at least nine separate hits to break a 1000 HP wall.
fn structural_damage(strength: f32) -> f32 {
    if strength < 15. {
        return 0.;
    }
    (50. * (strength / 15.).powi(2)).min(120.)
}

impl Hit {
    // The solver has already stopped incoming travel. Let fracture work
    // consume up to half of the remaining normal rebound energy.
    pub fn absorb(&self, velocity: &mut Vec2, lost_hp: f32) {
        let rebound = velocity.dot(self.normal).min(0.);
        let retained = 1. - 0.5 * (lost_hp / self.damage).clamp(0., 1.);
        *velocity += self.normal * rebound * (retained.sqrt() - 1.);
    }

    pub fn wall_hit(&self, bounds: IRect) -> crate::breakable::WallHit {
        // Avian reports the midpoint between surfaces, sometimes just
        // outside the struck tile. Never spill over to a neighbour.
        crate::breakable::WallHit {
            impulse: bevy::prelude::Vec2::ZERO,
            cell: self
                .point
                .floor()
                .as_ivec2()
                .clamp(bounds.min, bounds.max - IVec2::ONE),
            damage: self.damage,
            point: Some(self.point),
            audible: false,
            decal: 4,
        }
    }
}

#[test]
fn structural_impacts_select_one_cell_and_respect_resistance() {
    let mut impact = Impact::default();
    let mut tile = crate::room::Tile {
        solid: true,
        hp: 40.,
        ..default()
    };
    let bounds = IRect::new(3, 4, 8, 5);
    for (speed, expected) in [(14., None), (16., Some(56.)), (100., Some(120.))] {
        impact.record(
            (speed * SPEED_UNIT).powi(2),
            vec2(5.3, 5.01),
            Vec2::Y,
            Entity::PLACEHOLDER,
        );
        let contact = impact.take(1.).unwrap();
        let hit = contact.wall_hit(bounds);
        if hit.damage > 0. {
            let mut v = vec2(4., -2.);
            contact.absorb(&mut v, hit.damage);
            assert_eq!(v.x, 4.);
            assert!((v.y * v.y - 2.).abs() < 1e-5);
            let mut incoming = Vec2::Y;
            contact.absorb(&mut incoming, hit.damage);
            assert_eq!(incoming, Vec2::Y);
        }
        assert_eq!(hit.cell, ivec2(5, 4));
        tile.threshold = 0.;
        assert_eq!(hit.effective_damage(&tile), expected);
        tile.threshold = 100.;
        assert_eq!(hit.effective_damage(&tile), expected.filter(|&v| v >= 100.));
        tile.threshold = 1200.;
        assert_eq!(hit.effective_damage(&tile), None);
        assert!(impact.take(1.).is_none());
    }
}

#[test]
fn a_box_spends_momentum_in_contact_order_regardless_of_player_order() {
    let impact = Impact::default();
    let shape = Collider::rectangle(1., 1.);
    let sweep = (&shape, Vec2::X, Rotation::IDENTITY);
    let first = |ids: [PlayerId; 2], tied: bool| {
        ids.into_iter()
            .min_by_key(|&id| {
                // The guest is further away at the end of the step, but
                // touched the moving box earlier while running away.
                let mut p = Player::new(vec2(1.1, -0.5));
                p.feet.x = 1.7;
                if !tied && id == PlayerId::HOST {
                    p.previous.x = 1.95;
                    p.feet.x = 1.35;
                }
                impact.player_order(sweep, id, &p, Vec2::ONE)
            })
            .unwrap()
    };
    let (a, b) = (PlayerId::HOST, PlayerId(1));
    for order in [[a, b], [b, a]] {
        assert_eq!(first(order, false), b);
        assert_eq!(first(order, true), a);
    }
}

#[test]
fn impact_strength_drives_sound_and_bounded_shake_once_per_hit() {
    let mut impact = Impact::default();
    let dt = 1. / crate::SIMULATION_HZ as f32;
    let energy = |speed: f32| (speed * SPEED_UNIT).powi(2);
    impact.record(energy(6.), Vec2::Y, Vec2::Y, Entity::PLACEHOLDER);
    let soft = impact.take(dt).unwrap();
    assert!(soft.shake < 1.);
    assert!(soft.volume > 0.);
    assert!(impact.take(dt).is_none());
    impact.record(energy(3.), Vec2::ZERO, Vec2::Y, Entity::PLACEHOLDER);
    assert!(impact.take(dt).is_none());
    assert!(impact.take(1.).is_none());
    impact.record(energy(10.), Vec2::X, Vec2::X, Entity::PLACEHOLDER);
    impact.record(energy(4.), Vec2::Y, Vec2::Y, Entity::PLACEHOLDER);
    let hard = impact.take(dt).unwrap();
    assert_eq!(hard.point, Vec2::X);
    assert!(hard.volume > soft.volume && hard.shake > soft.shake);
    assert!(impact.take(1.).is_none());
    impact.record(energy(100.), Vec2::X, Vec2::X, Entity::PLACEHOLDER);
    let capped = impact.take(dt).unwrap();
    assert_eq!(capped.volume, 1.);
    assert_eq!(capped.shake, 7.5);
}
