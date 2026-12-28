//! The seat, shelf or cabinet keeps its authored origin. Extra solid
//! parts rotate about that same point, including on the far side of a door.
use super::*;
use crate::room::Object;

const WALL_MOUNT_RADIUS: f32 = 20. / TILE;

impl Object {
    // The trigger uses the authored size. The solid jaws of vismtrap
    // (frames 1 and 4, at 3x) share the same floor anchor.
    fn base_rect(&self) -> Rect {
        let size = Vec2::from(self.size);
        if self.kind != Kind::Snare {
            return Rect::from_center_size(Vec2::ZERO, size);
        }
        let jaws = if self.opened {
            vec2(21., 58.)
        } else {
            vec2(120., 15.)
        } / (3. * TILE);
        Rect::from_center_size(Vec2::Y * ((jaws.y - size.y) * 0.5), jaws)
    }

    pub(crate) fn body_density(&self, mass: f32) -> f32 {
        let extra = self.overhang.as_ref().map_or(0., |shape| shape.area);
        mass / (self.base_rect().size().element_product() + extra)
    }

    // visualTurret.osn.puha uses the feet as its origin. The solver uses
    // the center of the original damage rectangle, even after detachment.
    pub(crate) fn barrel_pivot(&self) -> Vec2 {
        let anchor = match self.id.as_str() {
            "turret2" => Vec2::Y * WALL_MOUNT_RADIUS,
            "turret0" | "turret4" => vec2(-0.35, 13.8) / TILE,
            _ => unreachable!("not a breakaway turret"),
        };
        anchor - Vec2::Y * (self.size[1] * 0.5)
    }

    fn bracket_outline(&self) -> [Vec2; 6] {
        let (left, right, bottom) = if self.id == "turret4" {
            (-10.2, 9.1, 2.9)
        } else {
            (-2.4, 2.1, 9.5)
        };
        [
            (-19.6, 32.5),
            (left, bottom),
            (right, bottom),
            (19.6, 32.5),
            (19.6, 40.),
            (-19.6, 40.),
        ]
        .map(|(x, y)| vec2(x, y) / TILE - Vec2::Y * (self.size[1] * 0.5))
    }

    fn housing(&self) -> (Position, Rotation, Collider) {
        let (offset, shape) = if self.id == "turret2" {
            (self.barrel_pivot(), Collider::circle(WALL_MOUNT_RADIUS))
        } else {
            (
                Vec2::ZERO,
                Collider::convex_hull(&self.bracket_outline()).expect("turret bracket"),
            )
        };
        (Position(offset), Rotation::IDENTITY, shape)
    }

    // Resting puha frames in local pixels, +X toward the muzzle. Keep
    // the breech behind the hinge. Bevel flat muzzle rims by less than
    // one pixel so a falling gun cannot balance on a broad end face.
    fn barrel_outline(&self) -> impl Iterator<Item = Vec2> {
        let breech = [(-13.9, 6.), (-15.1, 2.3), (-15.1, -2.5), (-13.8, -6.5)];
        let variant = self
            .actor
            .as_ref()
            .unwrap()
            .mount
            .unwrap()
            .variant
            .unwrap_or(1);
        let tube: &[(f32, f32)] = match variant {
            1 => &[
                (12.9, -6.5),
                (43.3, -1.7),
                (43.65, -0.3),
                (43.3, 1.1),
                (12.9, 6.),
            ],
            2 => &[
                (12.9, -6.5),
                (43., -3.9),
                (43.65, -0.3),
                (43., 3.3),
                (12.9, 6.),
            ],
            3 => &[(14.8, -12.4), (49.5, 0.), (21., 10.9)],
            4 => &[
                (14.8, -12.4),
                (41.7, -7.2),
                (51.4, -2.5),
                (51.8, -0.2),
                (51.4, 2.1),
                (41.6, 6.8),
                (21., 10.9),
            ],
            5 => &[(38.8, -8.4), (49.8, -0.6), (38.8, 8.4)],
            6 => &[
                (-9.6, -8.9),
                (9.5, -8.9),
                (34.3, -6.5),
                (43., -3.7),
                (43.65, -0.25),
                (43., 3.2),
                (34.3, 6.),
                (9.7, 8.8),
                (-9.9, 8.8),
            ],
            7 => &[(60.4, -7.25), (61.3, 0.), (60.4, 7.1), (26.8, 7.1)],
            10 => &[
                (2.7, -16.9),
                (7.8, -18.35),
                (41.8, -7.4),
                (42.7, -0.2),
                (41.8, 7.),
                (21., 10.9),
            ],
            _ => unreachable!("unregistered turret head"),
        };
        breech
            .into_iter()
            .chain(tube.iter().copied())
            .map(|(x, y)| vec2(x, y) / TILE)
    }

    pub(crate) fn barrel_collider(&self) -> Collider {
        Collider::convex_polyline(self.barrel_outline().collect()).expect("turret barrel")
    }

    /// Queries and placement validation need both parts at their saved angle.
    /// Keep the offset disk and the barrel as siblings in a flat compound.
    pub(crate) fn complete_collider(&self) -> Collider {
        if !self.severed() {
            return self.furniture_collider();
        }
        Collider::compound(vec![
            self.housing(),
            (
                Position(self.barrel_pivot()),
                Rotation::radians(self.barrel_angle()),
                self.barrel_collider(),
            ),
        ])
    }

    pub(crate) fn furniture_collider(&self) -> Collider {
        if self.breakaway_turret() {
            let mount = self.housing();
            return if mount.0 == Position::default() {
                mount.2
            } else {
                Collider::compound(vec![mount])
            };
        }
        let rect = self.base_rect();
        let base = Collider::rectangle(rect.width(), rect.height());
        if rect.center() != Vec2::ZERO {
            return Collider::compound(vec![(Position(rect.center()), Rotation::IDENTITY, base)]);
        }
        let Some(shape) = &self.overhang else {
            return base;
        };
        let mut parts = vec![(Position::default(), Rotation::IDENTITY, base)];
        for part in &shape.parts {
            let points = part.iter().copied().map(Vec2::from).collect();
            let cap = Collider::convex_polyline(points).expect("convex furniture outline");
            parts.push((Position::default(), Rotation::IDENTITY, cap));
        }
        Collider::compound(parts)
    }

    /// The character motor does not create solver contacts. Reuse the
    /// existing collider for impact checks on the protruding parts.
    pub(in crate::play) fn body_contact<'a>(
        &self,
        shape: impl FnOnce() -> &'a Collider,
        center: Vec2,
        rotation: Rotation,
        target: Vec2,
        size: Vec2,
    ) -> Option<Vec2> {
        use avian2d::collision::collider::contact_query::contact;
        if self.overhang.is_none() && !self.breakaway_turret() {
            let rect = self.base_rect();
            return rect_contact_normal(
                center + rotation * rect.center(),
                rect.size(),
                Some(&rotation),
                target,
                size,
            );
        }
        let target_bounds = Rect::from_center_size(target - center, size);
        if self
            .body_bounds(rotation)
            .intersect(target_bounds)
            .is_empty()
        {
            return None;
        }
        let assembly = self.severed().then(|| self.complete_collider());
        let hit = contact(
            match &assembly {
                Some(complete) => complete,
                None => shape(),
            },
            center,
            rotation,
            &Collider::rectangle(size.x, size.y),
            target,
            Rotation::IDENTITY,
            0.,
        )
        .ok()??;
        (hit.penetration > 0.).then_some(rotation * hit.local_normal1)
    }

    /// Local Y-up bounds relative to Position, which may differ from the
    /// center of the projected silhouette even at a right angle.
    pub(crate) fn body_bounds(&self, rotation: Rotation) -> Rect {
        if self.kind == Kind::Training {
            return training::bounds(self, rotation);
        }
        if self.breakaway_turret() {
            let pivot = rotation * self.barrel_pivot();
            let mut bounds = if self.id == "turret2" {
                Rect::from_center_half_size(pivot, Vec2::splat(WALL_MOUNT_RADIUS))
            } else {
                self.bracket_outline()
                    .into_iter()
                    .fold(Rect::EMPTY, |bounds, p| bounds.union_point(rotation * p))
            };
            if self.severed() {
                let angle = rotation * Rotation::radians(self.barrel_angle());
                for point in self.barrel_outline() {
                    bounds = bounds.union_point(pivot + angle * point);
                }
            }
            return bounds;
        }
        let rect = self.base_rect();
        let extent = rotated_size(rect.size(), Some(&rotation));
        let mut bounds = Rect::from_center_size(rotation * rect.center(), extent);
        if let Some(shape) = &self.overhang {
            for &v in shape.parts.iter().flat_map(|part| part.iter()) {
                let p = rotation * Vec2::from(v);
                bounds.min = bounds.min.min(p);
                bounds.max = bounds.max.max(p);
            }
        }
        bounds
    }

    /// Highest point in a vertical strip, including where the strip
    /// intersects a sloping edge between two vertices.
    pub(crate) fn body_top(&self, rotation: Rotation, dx: f32, width: f32) -> f32 {
        let rect = self.base_rect();
        let size = rect.size();
        let center = rotation * rect.center();
        let mut top = center.y + top_at(size, Some(&rotation), dx - center.x, width);
        let Some(shape) = &self.overhang else {
            return top;
        };
        if dx.abs() * 2. > rotated_size(size, Some(&rotation)).x + width {
            top = f32::NEG_INFINITY;
        }
        let (left, right) = (dx - width * 0.5, dx + width * 0.5);
        for part in &shape.parts {
            let mut a = rotation * Vec2::from(part[part.len() - 1]);
            for &v in part.iter() {
                let b = rotation * Vec2::from(v);
                if (left..=right).contains(&b.x) {
                    top = top.max(b.y);
                }
                for x in [left, right] {
                    if a.x.min(b.x) < x && x < a.x.max(b.x) {
                        top = top.max(a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x)));
                    }
                }
                a = b;
            }
        }
        top
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled turret encounters"]
fn wall_turret_rotates_its_offset_disk_independently_of_the_bore() {
    let books: std::collections::BTreeMap<String, crate::room::expedition::Library> =
        crate::content::test_game().decode("libraries").unwrap();
    let mut wall = books["random_plant"].encounters["turret0"].clone();
    wall.id = "turret2".into();
    wall.size = [38. / TILE, 28. / TILE];
    wall.actor.as_mut().unwrap().mount.as_mut().unwrap().variant = Some(7);
    wall.detach_turret();
    let housing = wall.furniture_collider().shape().compute_local_aabb();
    assert!(housing.mins.distance(vec2(-20., -14.) / TILE) < 1e-5);
    assert!(housing.maxs.distance(vec2(20., 26.) / TILE) < 1e-5);

    // Counter-rotate the barrel so the muzzle still points along world +X.
    let angle = 0.63;
    wall.set_barrel_angle(-angle);
    let rotation = Rotation::radians(angle);
    let pivot = rotation * vec2(0., 6. / TILE);
    let bounds = wall.body_bounds(rotation);
    assert!(bounds.min.distance(pivot - Vec2::splat(20. / TILE)) < 1e-5);
    assert!(bounds.max.distance(pivot + vec2(61.3, 20.) / TILE) < 1e-5);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled workshop"]
fn overturned_couch_rests_on_its_back_without_moving_the_pivot() {
    let lands: std::collections::BTreeMap<String, Vec<u8>> =
        crate::content::test_game().decode("lands").unwrap();
    let workshop: crate::room::Region = postcard::from_bytes(&lands["workshop"]).unwrap();
    let couch = workshop
        .rooms
        .values()
        .flat_map(|r| &r.objects)
        .find(|obj| obj.id == "couch" && obj.has_body())
        .unwrap();
    let collider = couch.furniture_collider();
    let bounds = collider.shape().compute_local_aabb();
    let mass = collider
        .shape()
        .mass_properties(couch.body_density(couch.mass))
        .mass();
    assert!((mass - couch.mass).abs() < 1e-4);
    assert!((bounds.mins.y * TILE + 10.).abs() < 0.01);
    assert!((bounds.maxs.y * TILE - 29.).abs() < 0.01);
    let flipped = Rotation::radians(std::f32::consts::PI);
    let contact = couch.body_contact(
        || &collider,
        Vec2::ZERO,
        flipped,
        vec2(0., -28. / TILE),
        Vec2::splat(4. / TILE),
    );
    assert!(contact.is_some_and(|n| n.y < -0.99));
    let feet = couch.target_feet(Vec2::ZERO, couch.size.into(), Some(&flipped));
    assert!((feet.y + bounds.maxs.y).abs() < 1e-5);
    assert!((couch.body_top(flipped, 0., 0.5) + bounds.mins.y).abs() < 1e-5);
    let side = couch.body_bounds(Rotation::radians(std::f32::consts::FRAC_PI_2));
    assert!((side.min.x + bounds.maxs.y).abs() < 1e-5);
    assert!((side.max.x + bounds.mins.y).abs() < 1e-5);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires a freshly compiled workshop"]
fn lab_glassware_does_not_extend_the_tabletop() {
    let lands: std::collections::BTreeMap<String, Vec<u8>> =
        crate::content::test_game().decode("lands").unwrap();
    let workshop: crate::room::Region = postcard::from_bytes(&lands["workshop"]).unwrap();
    let station = |action: &str| {
        workshop
            .rooms
            .values()
            .flat_map(|room| &room.objects)
            .find(|obj| obj.kind == Kind::Station && obj.all_action == action && obj.has_body())
            .unwrap()
    };
    let lab = station("lab");
    let half = vec2(40., 16.5) / TILE;
    assert!(lab.supports_rider(false));
    assert!(lab.overhang.is_none());
    let collider = lab.furniture_collider();
    assert_eq!(collider.shape().compute_local_aabb().maxs, half);
    assert_eq!(lab.body_top(Rotation::IDENTITY, 0., 0.5), half.y);
    let workbench = station("work");
    assert!(workbench.body_bounds(Rotation::IDENTITY).max.y > workbench.size[1] * 0.5);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled snare"]
fn snare_stack_follows_jaws_without_changing_mass_or_trigger() {
    let region: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let mut trap = region.encounters["mtrap"].clone();
    assert_eq!(trap.size, [0.5, 0.5]);
    for (closed, width, height) in [(false, 40., 5.), (true, 7., 58. / 3.)] {
        trap.opened = closed;
        let collider = trap.furniture_collider();
        let aabb = collider.shape().compute_local_aabb();
        let mass = collider
            .shape()
            .mass_properties(trap.body_density(trap.mass))
            .mass();
        assert!((mass - trap.mass).abs() < 1e-4);
        assert!((aabb.mins.y * TILE + 10.).abs() < 0.01);
        assert!((aabb.maxs.x * TILE * 2. - width).abs() < 0.01);
        let bounds = trap.body_bounds(Rotation::IDENTITY);
        assert!(((aabb.maxs.y - bounds.min.y) * TILE - height).abs() < 0.01);
        assert!((trap.body_top(Rotation::IDENTITY, 0., 0.1) - aabb.maxs.y).abs() < 1e-5);
    }
}
