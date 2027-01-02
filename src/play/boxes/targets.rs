//! Box.attDrop also visits units without a creature AI. Avian already
//! resolves anchored as well as movable bodies. Only nonphysical targets
//! need the manual impact response.
use super::*;
use crate::creature::{Ailments, Turret, box_damage, box_impact};

type Device<'a> = (
    Entity,
    &'a Prop,
    &'a Position,
    &'a Health,
    Option<&'a mut Turret>,
    Has<Collider>,
    Option<&'a barrel::GunBarrel>,
);
type Devices = (
    Without<Brain>,
    Or<(With<Turret>, With<Ailments>, With<hazards::Clock>)>,
);

#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::play) struct Targets<'w, 's> {
    terrain: Query<'w, 's, &'static CollisionLayers, Without<Falling>>,
    devices: Query<'w, 's, Device<'static>, Devices>,
    charges: Query<'w, 's, (Entity, &'static Health, &'static mut toss::Toss), Without<Prop>>,
    recovering: Local<'s, Vec<(Entity, f64)>>,
}

// A moving trap hitting a stationary box has no incoming box energy.
// Only count solved contacts, and never add the target's speed to a hit.
fn collision_speed(pair: &ContactPair, source: Entity, approach: Vec2) -> f32 {
    let mut speed = 0_f32;
    for (face, normal) in contact_faces(pair, source) {
        let incoming = approach.dot(normal);
        for point in &face.points {
            if point.normal_impulse > 0. {
                speed = speed.max(incoming.min(-point.normal_speed));
            }
        }
    }
    speed / SPEED_UNIT
}

impl Targets<'_, '_> {
    pub(super) fn bounds(&self, index: usize, unit: &crate::room::Object) -> Option<(Vec2, Vec2)> {
        self.devices
            .iter()
            .find_map(|(_, prop, pos, hp, _, physical, _)| {
                (prop.0 == index && !physical && hp.alive()).then_some((pos.0, unit.size.into()))
            })
    }

    // A detached mount uses Avian instead of the unit motor. Read the incoming
    // velocity before rebound, independently of landing audio and its cooldown.
    pub(super) fn thrown_mount(
        &self,
        body: &mut MovingBoxItem,
        obj: &crate::room::Object,
        data: &CreatureData,
        contacts: &Collisions,
        commands: &mut Commands,
    ) {
        let Ok((_, _, _, _, Some(gun), ..)) = self.devices.get(body.entity) else {
            return;
        };
        let velocity = body.fall.approach;
        let mut speed = 0_f32;
        for part in body.parts() {
            for pair in contacts.collisions_with(part) {
                let other = if pair.collider1 == part {
                    pair.collider2
                } else {
                    pair.collider1
                };
                if self
                    .terrain
                    .get(other)
                    .is_ok_and(|layers| layers.memberships == Layer::Solid.layers().memberships)
                {
                    speed = speed.max(collision_speed(pair, part, velocity));
                }
            }
        }
        if let Some(damage) = crate::motor::thrown_unit_damage(
            velocity,
            speed * SPEED_UNIT,
            gun.wall_damage(data, obj),
        ) {
            body.fall.through_ledges = 0.;
            HitEffects::thrown_by(body.fall.lifter.and_then(Lifter::player)).wall_impact(
                commands,
                body.entity,
                body.position.0,
                damage,
            );
        }
    }

    pub(super) fn hit(
        &mut self,
        body: &mut MovingBoxItem<'_, '_>,
        room: &Room,
        data: &CreatureData,
        contacts: &Collisions,
        (speed2, now, owner): (f32, f64, &mut Option<Lifter>),
        commands: &mut Commands,
    ) {
        let source = &room.objects[body.object.0];
        let mass = source.mass;
        let faction = owner.map(Lifter::faction);
        let origin = body.position.0;
        let contact =
            |at, size| source.body_contact(|| body.collider, origin, *body.rotation, at, size);
        let solved_damage = |body: &MovingBoxItem, entity, barrel: Option<&GunBarrel>| {
            // A hinged gun can touch with either part, but takes or deals one hit.
            let mut speed = 0_f32;
            for part in body.parts() {
                for target in std::iter::once(entity).chain(barrel.map(GunBarrel::entity)) {
                    if let Some(pair) = contacts.get(part, target) {
                        speed = speed.max(collision_speed(pair, part, body.fall.approach));
                    }
                }
            }
            box_damage(mass, speed * speed)
        };
        self.recovering.retain(|&(_, until)| now < until);
        let mut wound =
            |recovering: &mut Vec<_>, entity, center, damage, owner: Option<PlayerId>| {
                recovering.push((entity, now + 20. / f64::from(REFERENCE_HZ)));
                // Preserve the fixed collision damage even when the throw earns loot.
                let mut impact = Periodic::Discharge.effects();
                impact.owner = owner.unwrap_or_default();
                impact.silent_damage(commands, entity, center, damage, 2);
            };
        for (entity, prop, pos, hp, mut gun, physical, barrel) in &mut self.devices {
            let unit = &room.objects[prop.0];
            if entity == body.entity
                || !hp.alive()
                || !unit.combat_target()
                || body.fall.launch_overlaps.contains(&prop.0)
            {
                continue;
            }
            let side = if unit.is_turret() {
                unit.turret_faction()
            } else {
                Some(unit.movable_unit().map_or(1, |(side, _)| side))
            };
            if faction.is_some() && faction == side
                || self.recovering.iter().any(|&(id, _)| id == entity)
            {
                continue;
            }
            let raw = if physical {
                solved_damage(body, entity, barrel)
            } else {
                let Some(normal) = contact(pos.0, unit.size.into()) else {
                    continue;
                };
                // Only motion into the surface can damage a mount. An
                // object sliding along it keeps its tangential momentum.
                let approach = body.velocity.dot(normal);
                if approach <= 0. {
                    continue;
                }
                if let Some(velocity) = gun.as_deref_mut().and_then(Turret::free_velocity_mut) {
                    let spec = &data.turrets[&unit.id];
                    let kg = if unit.turret_loose() {
                        spec.mass
                    } else {
                        spec.mount_mass
                    };
                    box_impact(
                        mass,
                        &mut body.velocity.0,
                        kg / 50.,
                        spec.knocked,
                        velocity,
                        normal,
                    )
                    .unwrap_or_default()
                } else {
                    let raw = box_damage(mass, (approach / SPEED_UNIT).powi(2));
                    if raw > 0. {
                        body.velocity.0 -= normal * (approach * 0.5);
                    }
                    raw
                }
            };
            if raw > 0. {
                let thrower = owner.take().and_then(Lifter::player);
                if let Some(player) = thrower
                    && side.is_some()
                    && let Some(gun) = gun.as_deref_mut()
                {
                    gun.provoke_player(player);
                }
                body.fall.finish_impact();
                wound(&mut self.recovering, entity, pos.0, raw, thrower);
            }
        }
        if faction == Some(hazards::proximity::PLAYER) {
            return;
        }
        for (entity, hp, mut mine) in &mut self.charges {
            if !hp.alive() || self.recovering.iter().any(|&(id, _)| id == entity) {
                continue;
            }
            let bounds = mine.bounds();
            let raw = if mine.rigid() {
                solved_damage(body, entity, None)
            } else if speed2 > crate::creature::BOX_DAMAGE_SPEED2
                && contact(bounds.center(), bounds.size()).is_some()
            {
                mine.box_contact(mass, speed2, &mut body.velocity.0)
            } else {
                continue;
            };
            if raw > 0. {
                wound(&mut self.recovering, entity, bounds.center(), raw, None);
            }
        }
    }
}

#[test]
#[ignore = "requires the compiled training room"]
fn training_targets_use_solved_contacts_for_fixed_and_free_bodies() {
    use crate::play::strike::{Blow, Impact};
    let mut region = crate::content::test_land("rbl");
    let mut room = region.rooms.remove(&[1, 0, 0]).unwrap();
    let wood = room
        .objects
        .iter()
        .find(|o| o.id == "woodbox")
        .unwrap()
        .clone();
    room.objects.retain(|o| o.kind == Kind::Training);
    let mut app = crate::physics::test_app();
    app.insert_resource(Gravity(Vec2::ZERO))
        .init_resource::<Messages<Blow>>()
        .add_systems(
            FixedPostUpdate,
            (|room: Res<Room>,
              mut targets: Targets,
              mut bodies: Query<MovingBox>,
              contacts: Collisions,
              mut commands: Commands| {
                let data = CreatureData::default();
                for mut body in &mut bodies {
                    if room.objects[body.object.0].kind != Kind::Movable {
                        continue;
                    }
                    let speed2 = body.velocity.length_squared() / SPEED_UNIT.powi(2);
                    let mut owner = body.fall.lifter;
                    targets.hit(
                        &mut body,
                        &room,
                        &data,
                        &contacts,
                        (speed2, 0., &mut owner),
                        &mut commands,
                    );
                }
            })
            .after(PhysicsSystems::Last),
        );
    app.finish();
    app.cleanup();
    let world = app.world_mut();
    spawn_environment(&mut world.commands(), &room, &Journey::default(), default());
    world.flush();
    let mut expected = Vec::new();
    let speed = Vec2::X * (20. * SPEED_UNIT);
    let index = room.objects.len();
    for (entity, prop, pos) in world.query::<(Entity, &Prop, &Position)>().iter(world) {
        let obj = &room.objects[prop.0];
        let floor = obj.center[1].floor();
        let bounds = training::bounds(obj, Rotation::IDENTITY);
        assert!((pos.y + bounds.min.y - floor).abs() < 1e-4);
        if obj.id != "training" {
            continue;
        }
        let shape = obj.hit_shape(obj.size.into());
        let side = if obj.actor.as_ref().unwrap().facing < 0 {
            -1.
        } else {
            1.
        };
        for rot in [Rotation::IDENTITY, Rotation::radians(1.1)] {
            let pixel = |x: f32, y: f32| pos.0 + rot * (vec2(x * side, y) / TILE);
            // Empty space under the muzzle, between the legs and between the ears.
            for (start, end) in [
                (pixel(28., 0.), pixel(18., 0.)),
                (pixel(-10.8, -28.), pixel(-10.8, -20.)),
                (pixel(7., 48.), pixel(7., 42.)),
            ] {
                assert!(shape.contact(pos.0, Some(&rot), start, end).is_none());
            }
            let at = shape
                .contact(pos.0, Some(&rot), pixel(14.8, 50.), pixel(14.8, 39.))
                .unwrap();
            assert!(at.distance(pixel(14.8, 47.4)) * TILE < 0.1);
        }
        expected.push((entity, pos.0, obj.body));
    }
    assert_eq!(expected.len(), 3);
    room.objects.push(wood);
    for &(_, center, _) in &expected {
        world.spawn((
            Prop(index),
            Falling {
                approach: speed,
                lifter: Some(Lifter::Player(PlayerId(1))),
                ..default()
            },
            Position(center - Vec2::X * 2.),
            Layer::movable(Collider::rectangle(0.5, 0.5)),
            LinearVelocity(speed),
            ColliderDensity(1.),
            GravityScale(1.),
            LinearDamping(0.),
            AngularDamping(0.),
        ));
    }
    world.insert_resource(room);
    for _ in 0..24 {
        app.update();
    }
    let world = app.world_mut();
    let hits: Vec<_> = world.resource_mut::<Messages<Blow>>().drain().collect();
    assert_eq!(hits.len(), expected.len());
    assert!(
        hits.iter().all(|hit| hit.effects.owner == PlayerId(1)
            && hit.effects.periodic == Some(Periodic::Discharge))
    );
    for (target, before, free) in expected {
        assert!(
            hits.iter().any(
                |hit| matches!(hit.target, Impact::Creature { entity, .. } if entity == target)
            )
        );
        let pos = world.get::<Position>(target).unwrap().0;
        assert_eq!(pos != before, free);
    }
}

#[test]
#[ignore = "requires compiled turret profiles"]
fn thrown_ceiling_mount_hits_a_solid_wall_once() {
    use crate::play::strike::Blow;
    let game = crate::content::test_game();
    let data: CreatureData = game.decode("creatures").unwrap();
    let mut obj = crate::content::LIBRARIES["random_plant"].encounters["turret0"].clone();
    obj.detach_turret();
    obj.center = [2., 2.];
    obj.set_barrel_angle(0.);
    let spec = &data.turrets[&obj.id];
    let gun = Turret::mounted(&obj, spec, "", obj.hp);
    let velocity = Vec2::X * 25. * SPEED_UNIT;
    let expected = gun.wall_damage(&data, &obj) * 25. / 24.;
    let mut room = crate::creature::tests::arena();
    room.objects = vec![obj.clone()];
    let mut app = crate::physics::test_app();
    super::install(&mut app);
    app.insert_resource(Gravity(Vec2::ZERO))
        .insert_resource(room)
        .insert_resource(data)
        .init_resource::<Messages<Blow>>()
        .add_systems(
            FixedPostUpdate,
            (|room: Res<Room>,
              data: Res<CreatureData>,
              targets: Targets,
              mut bodies: Query<MovingBox>,
              contacts: Collisions,
              mut commands: Commands| {
                for mut body in &mut bodies {
                    if body.fall.through_ledges > 0. {
                        targets.thrown_mount(
                            &mut body,
                            &room.objects[0],
                            &data,
                            &contacts,
                            &mut commands,
                        );
                    }
                }
            })
            .after(PhysicsSystems::Last),
        );
    app.finish();
    app.cleanup();
    let world = app.world_mut();
    // Leave a quarter tile in front of the muzzle. Only the barrel can
    // reach the wall in the first four ticks at this speed.
    let wall = obj.center[0] + obj.body_bounds(Rotation::IDENTITY).max.x + 0.25;
    world.spawn((
        Position(vec2(wall + 0.5, 2.)),
        Layer::solid(Collider::rectangle(1., 5.)),
    ));
    let fall = Falling {
        approach: velocity,
        lifter: Some(Lifter::Player(PlayerId(1))),
        through_ledges: 45. / REFERENCE_HZ,
        ..default()
    };
    spawn_prop_physics(
        &mut world
            .commands()
            .spawn((Prop(0), Health(100.), gun, Position(obj.center.into()))),
        &obj,
        Some((LinearVelocity(velocity), AngularVelocity(0.), fall)),
        Rotation::IDENTITY,
    );
    world.flush();
    for _ in 0..4 {
        app.update();
    }
    assert_eq!(app.world().resource::<Messages<Blow>>().len(), 1);
    for _ in 4..20 {
        app.update();
    }
    let hits: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<Blow>>()
        .drain()
        .collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].effects.owner, PlayerId(1));
    assert!((hits[0].damage - expected).abs() < 0.001);
}
