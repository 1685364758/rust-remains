//! Use a single outline for Avian, passive charge motion and initial placement.
use super::*;

impl Path {
    fn floor_pitch(&self, room: &Room) -> f32 {
        let slope = self.body.slope;
        if slope == 0 {
            return 0.;
        }
        let feet = self.pos - Vec2::Y * (self.size().y * 0.5);
        let tile = room.tile(feet.x.floor() as i32, feet.y.floor() as i32);
        (f32::from(slope) * (1. - f32::from(tile.cut) * 0.25)).atan()
    }

    pub(super) fn incline(&self, room: &Room, shelves: Option<&dyn ShelfSource>) -> (f32, f32) {
        if let Some((shelves, ride)) = shelves.zip(self.body.ride) {
            return shelves
                .incline(room, ride, self.pos.x, self.size().x)
                .unwrap_or_default();
        }
        (self.floor_pitch(room), 0.)
    }
}

impl Shell {
    pub(super) fn bounds(&self, rotation: Rotation) -> Rect {
        self.vertices().fold(Rect::EMPTY, |bounds, point| {
            bounds.union_point(rotation * point)
        })
    }

    pub(crate) fn collider(&self) -> Collider {
        Collider::convex_hull(&self.vertices().collect::<Vec<_>>()).expect("convex mine shell")
    }

    // Vertices follow the convex outline counterclockwise in Y-up coordinates.
    pub(super) fn contains_local(&self, point: Vec2) -> bool {
        let mut vertices = self.vertices();
        let first = vertices.next().unwrap();
        let mut a = first;
        for b in vertices.chain([first]) {
            if (b - a).perp_dot(point - a) < 0. {
                return false;
            }
            a = b;
        }
        true
    }

    /// A proximity mine still moves through Unit's passive motor. Once it
    /// rests, expose its top to Avian bodies falling onto it from above.
    /// Flight sprites place the entity's transform at the clip origin.
    pub(super) fn support(
        &self,
        commands: &mut Commands,
        entity: Entity,
        attached: Option<(&Position, &Rotation, bool)>,
        pose: Option<(Vec2, f32)>,
    ) {
        match (attached, pose) {
            (None, Some((at, angle))) => {
                let hull = Collider::compound(vec![(
                    Position(-self.origin),
                    Rotation::IDENTITY,
                    self.collider(),
                )]);
                commands.entity(entity).insert((
                    Layer::ledge(hull),
                    Position(at),
                    Rotation::radians(angle),
                ));
            }
            (Some((_, _, false)), None) => {
                commands.entity(entity).insert(ColliderDisabled);
            }
            (Some((pos, rot, disabled)), Some((at, angle)))
                if disabled || pos.0 != at || *rot != Rotation::radians(angle) =>
            {
                commands
                    .entity(entity)
                    .remove::<ColliderDisabled>()
                    .insert((Position(at), Rotation::radians(angle)));
            }
            _ => {}
        }
    }

    /// Highest point under the next base. A tilted shell can present a
    /// side as its top, so include every edge in the clipped outline.
    pub(crate) fn top(&self, offset: f32, width: f32) -> Option<f32> {
        self.top_at(Rotation::IDENTITY, offset, width)
    }

    fn top_at(&self, rotation: Rotation, offset: f32, width: f32) -> Option<f32> {
        let span = rotation.cos.abs() * self.size.x + rotation.sin.abs() * self.size.y;
        if offset.abs() * 2. >= span + width {
            return None;
        }
        let left = offset - width * 0.5;
        let right = offset + width * 0.5;
        let mut cap = self.vertices().map(|v| rotation * v);
        let first = cap.next()?;
        let mut a = first;
        let mut y = f32::NEG_INFINITY;
        for b in cap.chain([first]) {
            if left < b.x && b.x < right {
                y = y.max(b.y);
            }
            for x in [left, right] {
                if a.x.min(b.x) <= x && x <= a.x.max(b.x) && a.x != b.x {
                    y = y.max(a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x)));
                }
            }
            a = b;
        }
        y.is_finite().then_some(y)
    }
}

/// The passive charge motor uses shelves, while room mines collide in
/// Avian. Sample both sources before moving any charges this tick.
#[derive(Default)]
pub(in crate::play) struct Supports(Vec<(Vec2, Rotation, &'static Shell)>);

impl Supports {
    pub(super) fn sample(
        &mut self,
        room: &Room,
        carried: impl Fn(Entity) -> bool,
        props: &Query<(Entity, &Prop, &Position, Option<&Rotation>)>,
        charges: &Query<(Entity, &mut Toss, Option<&Health>)>,
    ) {
        self.charges(
            charges
                .iter()
                .filter_map(|(entity, item, hp)| (!carried(entity)).then_some((item, hp))),
        );
        for (entity, prop, pos, rotation) in props {
            if !carried(entity) {
                self.prop(&room.objects[prop.0], pos.0, rotation.copied());
            }
        }
    }

    pub(in crate::play) fn charges<'a>(
        &mut self,
        items: impl Iterator<Item = (&'a Toss, Option<&'a Health>)>,
    ) {
        self.0.clear();
        self.0.extend(items.filter_map(|(item, hp)| {
            let body = item.path.shell?;
            (hp.is_some_and(Health::alive) && item.path.resting()).then(|| {
                let (center, orientation) = item.shell_pose(body);
                (center, orientation, body)
            })
        }));
    }

    pub(in crate::play) fn prop(
        &mut self,
        obj: &crate::room::Object,
        center: Vec2,
        rotation: Option<Rotation>,
    ) {
        if obj.kind == Kind::Mine && obj.has_body() && obj.enabled {
            self.0
                .push((center, rotation.unwrap_or_default(), shell(&obj.id)));
        }
    }

    pub(super) fn land(&self, path: &mut Path, old: Vec2, room: &Room) {
        let size = path.size();
        let half = size.y * 0.5;
        let ceiling = old.y + f32::EPSILON * old.y.abs().max(1.);
        for &(at, rotation, body) in &self.0 {
            let Some(y) = body.top_at(rotation, path.pos.x - at.x, size.x) else {
                continue;
            };
            let floor = at.y + y;
            if floor + half > ceiling
                || floor + half < path.pos.y
                || !room.clear_for(vec2(path.pos.x, floor), size)
            {
                continue;
            }
            path.pos.y = floor + half;
            path.body.grounded = true;
            path.body.velocity.y = 0.;
            path.body.ride = None;
            path.body.slope = 0;
        }
    }
}

#[test]
fn stacked_mines_touch_the_same_cap_in_avian_and_the_charge_motor() {
    use avian2d::collision::collider::contact_query::contact;
    let room = crate::creature::tests::arena();
    let upper = shell("hmine");
    for id in ["mine", "hmine", "impmine", "balemine", "x37"] {
        let lower = shell(id);
        let at = vec2(3.5, 1. + lower.size.y * 0.5);
        for (dx, tilt) in [(0., 0.), (0.54, 0.), (0.15, -0.32), (-0.2, 0.36)] {
            let rotation = Rotation::radians(tilt);
            let supports = Supports(vec![(at, rotation, lower)]);
            let mut path = Path {
                pos: vec2(at.x + dx, 1. + upper.size.y * 0.5),
                body: default(),
                left: 10.,
                motion: TossMotion::Proximity,
                shell: Some(upper),
            };
            supports.land(&mut path, vec2(at.x + dx, 3.), &room);
            assert!(path.body.grounded);
            let touch = contact(
                &lower.collider(),
                at,
                rotation,
                &upper.collider(),
                path.pos,
                Rotation::IDENTITY,
                0.001,
            )
            .unwrap()
            .expect("the two physical shells should touch");
            assert!(touch.penetration.abs() < 1e-4, "{id} offset {dx}");
        }
    }
}
