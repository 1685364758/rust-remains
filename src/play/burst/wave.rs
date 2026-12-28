//! One pressure field per detonation. A hole opened by this blast absorbs
//! energy for this blast alone. The next charge sees an ordinary opening.
use super::*;
use crate::breakable::WallHit;
use std::collections::HashMap;

#[derive(Default)]
pub(in crate::play) struct Wave {
    cells: HashMap<IVec2, f32>,
    doors: HashMap<usize, f32>,
}

#[derive(Clone, Copy, Default)]
pub(in crate::play) struct Exposure {
    pub scale: f32,
    pub impulse: Vec2,
}

pub(in crate::play) enum Splash {
    Switch(Vec2),
    Container(Vec2),
    Unit(Vec2),
}

impl Wave {
    fn velocity(&self, burst: Burst, room: &Room, center: Vec2, bounds: Rect, mass: f32) -> Vec2 {
        // A very light pickup can approach the wave's speed but never exceed
        // it from a single impulse. Use the same mass units as a held crate.
        self.contact(burst, room, center + bounds.center(), bounds.size(), true)
            .impulse
            / (1. + mass)
    }

    fn push_drop(&self, burst: Burst, room: &Room, center: Vec2, item: &mut Drop) -> Vec2 {
        if !item.selectable() {
            return Vec2::ZERO;
        }
        let delta = self.velocity(burst, room, center, item.limits(), Drop::LIFT_MASS);
        if delta != Vec2::ZERO {
            item.grounded = false;
            item.velocity += delta;
        }
        delta
    }

    fn body_impulse(
        &self,
        burst: Burst,
        room: &Room,
        obj: &crate::room::Object,
        live_pose: Option<(Vec2, Rotation)>,
    ) -> Option<Vec2> {
        if !obj.has_body() {
            return None;
        }
        let (center, rotation) =
            live_pose.unwrap_or_else(|| (obj.center.into(), Rotation::radians(obj.angle)));
        let delta = self.velocity(burst, room, center, obj.body_bounds(rotation), obj.mass);
        (delta != Vec2::ZERO).then_some(delta)
    }

    pub(in crate::play) fn push_cached(
        &self,
        burst: Burst,
        room: &Room,
        motion: &mut journey::RoomMotion,
        drops: &mut [Drop],
    ) {
        if !burst.displaces(room) {
            return;
        }
        for item in drops {
            self.push_drop(burst, room, item.center(), item);
        }
        for (index, object) in room.objects.iter().enumerate() {
            if object.spawns_entity()
                && let Some(delta) = self.body_impulse(burst, room, object, None)
            {
                motion.resting.remove(&index);
                let (velocity, _, fall) = motion.boxes.entry(index).or_default();
                velocity.0 += delta;
                fall.grounded = false;
            }
        }
    }

    pub(in crate::play) fn detonate(
        burst: Burst,
        room: &mut Room,
        mut strike: impl FnMut(&mut Room, WallHit) -> bool,
    ) -> Self {
        let mut wave = Self::default();
        let force = burst.force.trunc();
        if force < 1. || room.camp_base() {
            return wave;
        }
        // Bullet.explDestroy hits each tile independently. Cover attenuates
        // the impulse carried through a breach and the blast reaching bodies.
        burst.wall_contacts(ivec2(room.columns, room.rows), |cell, point| {
            let tile = room.tile(cell.x, cell.y);
            if !tile.solid || tile.hp <= 0. {
                return;
            }
            let hit = WallHit {
                impulse: burst.impulse(room, point, 0.)
                    * wave.transmission(room, burst, point, Some(cell)),
                decal: burst.effects.decal,
                audible: false,
                cell,
                point: Some(point),
                damage: force,
            };
            let blocks = room.blocks_ray(tile);
            if strike(room, hit) && blocks {
                if let Some(door) = tile.door_index() {
                    wave.doors.insert(door, tile.hp);
                } else {
                    wave.cells.insert(cell, tile.hp);
                }
            }
        });
        wave
    }

    fn transmission(&self, room: &Room, burst: Burst, to: Vec2, target: Option<IVec2>) -> f32 {
        let from = burst.center;
        let mut spent = 0.;
        let mut previous_door = None;
        for span in crate::terrain::cells(from, to) {
            if Some(span.cell) == target {
                break;
            }
            let tile = room.tile(span.cell.x, span.cell.y);
            if !span.crosses_solid(from, to, tile.cut) {
                continue;
            }
            if room.blocks_ray(tile) {
                return 0.;
            }
            let door = tile.door_index();
            if let Some(id) = door {
                if door != previous_door {
                    spent += self.doors.get(&id).copied().unwrap_or_default();
                }
            } else if tile.broken {
                spent += self.cells.get(&span.cell).copied().unwrap_or_default();
            }
            previous_door = door;
        }
        if spent == 0. {
            1.
        } else {
            (1. - spent / burst.force.trunc()).max(0.)
        }
    }

    pub(in crate::play) fn contact(
        &self,
        burst: Burst,
        room: &Room,
        at: Vec2,
        size: Vec2,
        standing: bool,
    ) -> Exposure {
        let strength = burst.strength(room, at, size, standing);
        if strength <= 0. || burst.cloud() {
            return Exposure {
                scale: strength,
                impulse: Vec2::ZERO,
            };
        }
        let ray = |point| self.transmission(room, burst, point, None);
        // Center and the midpoints of both exposed halves. Parallel cover
        // shades a fraction of the body without random misses at the edge.
        let side = (at - burst.center).normalize_or_zero().perp() * size * 0.25;
        let transmission = (2. * ray(at) + ray(at + side) + ray(at - side)) * 0.25;
        Exposure {
            scale: strength * transmission,
            impulse: burst.impulse(room, at, size.x) * transmission,
        }
    }

    // All rooms use the same pressure and one damage roll per object.
    // A switch takes priority even if its owner also has health.
    pub(in crate::play) fn strike(
        &self,
        hit: Burst,
        room: &Room,
        index: usize,
        switch: bool,
        bounds: impl FnOnce() -> Option<(Vec2, Vec2)>,
        standing: impl FnOnce() -> bool,
    ) -> Option<(Splash, Exposure)> {
        let obj = &room.objects[index];
        if !obj.enabled || obj.broken || obj.absent_body() {
            return None;
        }
        if obj.sticky_target {
            // Only the initial pulse of the attached charge reaches the joint.
            return (hit.attached == Some(index) && !hit.repeat && bounds().is_some()).then_some((
                Splash::Container(hit.center),
                Exposure {
                    scale: 1.,
                    impulse: Vec2::ZERO,
                },
            ));
        }
        let unit = obj.combat_target();
        if hit.cloud() && !unit {
            return None;
        }
        let target = if switch {
            Splash::Switch
        } else if unit {
            Splash::Unit
        } else if obj.kind == Kind::Container && !obj.opened && !obj.prize {
            Splash::Container
        } else {
            return None;
        };
        let (at, size) = bounds()?;
        let mut exposure = self.contact(hit, room, at, size, !hit.residue() || standing());
        // Dynamic bodies have already been pushed at their rotated bounds.
        if obj.has_body() {
            exposure.impulse = Vec2::ZERO;
        }
        exposure.scale = hit.hit_effects().blast_scale(exposure.scale);
        (exposure.scale > 0.).then_some((target(at), exposure))
    }
}

impl Burst {
    pub(super) fn displaces(self, room: &Room) -> bool {
        !room.levit_off && self.knock > 0. && !self.cloud()
    }

    fn impulse(self, room: &Room, at: Vec2, width: f32) -> Vec2 {
        let delta = at - self.center;
        delta.try_normalize().unwrap_or(Vec2::Y) * self.speed(room, at, width)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Loose<'w, 's> {
    props: Query<
        'w,
        's,
        (
            &'static Prop,
            &'static Position,
            &'static Rotation,
            &'static mut LinearVelocity,
            &'static mut Falling,
        ),
    >,
    pickups: Query<
        'w,
        's,
        (
            &'static Position,
            &'static mut LinearVelocity,
            &'static mut Drop,
        ),
        Without<Falling>,
    >,
}

impl Loose<'_, '_> {
    pub(super) fn apply(&mut self, wave: &Wave, burst: Burst, room: &Room) {
        if !burst.displaces(room) {
            return;
        }
        for (position, mut velocity, mut item) in &mut self.pickups {
            let delta = wave.push_drop(burst, room, position.0, &mut item);
            if delta != Vec2::ZERO {
                velocity.0 += delta;
            }
        }
        for (prop, position, rotation, mut velocity, mut fall) in &mut self.props {
            let pose = (position.0, *rotation);
            if let Some(delta) = wave.body_impulse(burst, room, &room.objects[prop.0], Some(pose)) {
                velocity.0 += delta;
                fall.grounded = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::creature::tests::arena;
    use crate::room::{LootSpec, Quantity, Tile};

    fn charge(origin: Vec2) -> Burst {
        traps::explosion(origin, 8., 100., 80., Periodic::Discharge)
    }

    fn brick(hp: f32) -> Tile {
        Tile {
            solid: true,
            hp,
            threshold: 5.,
            ..default()
        }
    }

    fn fire(room: &mut Room, hit: Burst) -> Wave {
        Wave::detonate(hit, room, |room, hit| {
            crate::breakable::apply_hit(room, &hit)
        })
    }

    #[test]
    fn blast_breaks_each_tile_at_full_force_but_spends_pressure_on_each_breach() {
        let hit = charge(vec2(5.5, 2.5));
        let at = vec2(1.5, 2.5);
        let sample = |room: &Room, wave: &Wave| wave.contact(hit, room, at, Vec2::ONE, true);
        for (hp, at_second, behind_both) in [(20., 0.75, 0.5), (60., 0.25, 0.)] {
            let mut room = arena();
            let full = sample(&room, &Wave::default());
            room.tiles[18] = brick(hp);
            room.tiles[19] = brick(hp);
            let wave = Wave::detonate(hit, &mut room, |room, strike| {
                if strike.cell == ivec2(2, 2) {
                    assert_eq!(
                        strike.impulse,
                        hit.impulse(room, vec2(2.5, 2.5), 0.) * at_second
                    );
                }
                crate::breakable::apply_hit(room, &strike)
            });
            assert!(room.tiles[18].broken && room.tiles[19].broken);
            let exposed = sample(&room, &wave);
            assert_eq!(exposed.scale, full.scale * behind_both);
            assert_eq!(exposed.impulse, full.impulse * behind_both);
            let next = fire(&mut room, hit);
            assert_eq!(sample(&room, &next).scale, full.scale);
        }
    }

    #[test]
    fn partial_cover_and_unbreakable_cover_filter_the_same_wave() {
        let mut room = arena();
        let hit = charge(vec2(1.5, 2.9));
        let at = vec2(5.5, 2.9);
        room.tiles[19] = brick(0.);
        room.tiles[20] = brick(10.);
        let wave = fire(&mut room, hit);
        assert!(room.tiles[20].broken);
        let exposed = wave.contact(hit, &room, at, vec2(1., 2.), true);
        assert_eq!(exposed.scale, 0.25);
        assert_eq!(exposed.impulse.x, hit.speed(&room, at, 1.) * 0.25);
        room.tiles[27] = brick(0.);
        assert_eq!(wave.contact(hit, &room, at, vec2(1., 2.), true).scale, 0.);
    }

    #[test]
    #[ignore = "requires compiled furniture profiles"]
    fn blast_wakes_sleeping_crates_and_pickups_with_the_same_push_as_cached_rooms() {
        use bevy::ecs::system::RunSystemOnce;
        let region: crate::room::Region = crate::content::test_game().decode("region").unwrap();
        let mut chest = region
            .rooms
            .values()
            .flat_map(|r| &r.objects)
            .find(|o| o.kind == Kind::Container && o.has_body() && o.spawns_entity())
            .unwrap()
            .clone();
        chest.center = [4., 2.];
        chest.angle = 0.;
        chest.opened = false;
        chest.prize = false;
        chest.sticky_target = false;
        let mut room = arena();
        room.objects.push(chest);
        let mut item = Drop::discarded(
            LootSpec {
                origin: Default::default(),
                kind: GoodKind::Item,
                id: "apple".into(),
                variant: 0,
                quantity: Quantity::Fixed(1),
                size: [0.5, 0.25],
                fall_sound: String::new(),
            },
            vec2(5., 2.),
            &mut fastrand::Rng::with_seed(0),
        );
        item.grounded = true;
        item.velocity = Vec2::ZERO;
        item.angular_velocity = 0.;
        let mut app = crate::physics::test_app();
        app.insert_resource(Gravity(Vec2::ZERO));
        app.finish();
        app.cleanup();
        let world = app.world_mut();
        let prop = world
            .spawn((
                Prop(0),
                Position(vec2(4., 2.)),
                Layer::movable(Collider::rectangle(1., 1.)),
                Falling {
                    grounded: true,
                    ..default()
                },
            ))
            .id();
        let loot = world.spawn((loot::body(&item), item.clone())).id();
        for _ in 0..2 * crate::SIMULATION_HZ {
            app.update();
        }
        let world = app.world_mut();
        for entity in [prop, loot] {
            assert!(world.get::<Sleeping>(entity).is_some());
        }
        let mut motion = journey::RoomMotion::default();
        let hit = charge(vec2(2., 1.2));
        let wave = fire(&mut room, hit);
        let bounds = (vec2(4., 2.), Vec2::from(room.objects[0].size));
        let (_, exposure) = wave
            .strike(hit, &room, 0, false, || Some(bounds), || false)
            .unwrap();
        assert!(exposure.scale > 0.);
        assert_eq!(
            exposure.impulse,
            Vec2::ZERO,
            "the wound must not push the crate twice"
        );
        wave.push_cached(hit, &room, &mut motion, std::slice::from_mut(&mut item));
        world.insert_resource(room);
        world
            .run_system_once(move |mut loose: Loose, room: Res<Room>| {
                loose.apply(&wave, hit, &room)
            })
            .unwrap();
        let speed = motion.boxes[&0].0.0;
        assert!(speed.x > 0. && speed.y > 0. && item.velocity.x > 0.);
        assert_eq!(world.get::<LinearVelocity>(prop).unwrap().0, speed);
        assert_eq!(world.get::<LinearVelocity>(loot).unwrap().0, item.velocity);
        assert!(!world.get::<Falling>(prop).unwrap().grounded);
        assert!(!world.get::<Drop>(loot).unwrap().grounded);
        // Avian wakes the island before integrating the next active step.
        app.update();
        for entity in [prop, loot] {
            assert!(app.world().get::<Sleeping>(entity).is_none());
        }
        app.update();
        for (entity, start) in [(prop, 4.), (loot, 5.)] {
            let moved = app.world().get::<Position>(entity).unwrap().x - start;
            let actual = app.world().get::<LinearVelocity>(entity).unwrap().x;
            assert!(
                moved > 0. && actual > 0.,
                "{entity:?} moved {moved} with vx={actual}"
            );
        }
    }
}
