//! Spell-created bodies have no room placement, loot roll or experience.
//! Fields and ghost tiles expire on room exit. The pet follows its owner.
use super::health::DirectHit;
use super::*;
use crate::{
    creature::{LowProfile, entry_fraction},
    pip_data::SpellSpec,
};

mod attack;
mod orders;
pub(crate) mod pet;
pub(crate) mod wild;
pub(crate) use pet::Companion;
#[cfg(feature = "client")]
mod view;

pub(super) fn install(app: &mut App) {
    app.add_systems(
        FixedLast,
        wild::update
            .before(quests::resolve)
            .run_if(any_with_component::<wild::Wild>.or_eager(on_message::<StoryCommand>)),
    )
    .add_observer(pet::call)
    .add_systems(
        FixedLast,
        pet::enter
            .after(journey::cross)
            .run_if(any_with_component::<pet::Pet>),
    )
    .add_systems(
        FixedUpdate,
        (
            expire
                .after(burst::resolve)
                .run_if(any_with_component::<Wall>),
            pet::sync.after(AttackStep).before(strike::hit),
            pet::advance
                .after(pet::sync)
                .before(strike::hit)
                .run_if(any_with_component::<pet::Pet>),
        ),
    );
    #[cfg(feature = "client")]
    view::install(app);
}

#[derive(Component)]
pub(crate) struct Wall {
    center: Vec2,
    age: f32,
    lifetime: Option<f32>,
}

#[derive(Component)]
pub(crate) struct Ghost(pub Vec2);

#[derive(Component)]
pub(crate) struct Shield {
    center: Vec2,
    half: Vec2,
    power: Option<f32>,
}

impl Shield {
    fn active(&self, room: &Room, stats: &Vitals, pet: Option<&pet::Pet>) -> bool {
        if let Some(pet) = pet {
            !room.pet_off && pet.room.is_some() && stats.pets.active(pet.kind)
        } else {
            self.power.is_some_and(|hp| hp > 0.)
        }
    }

    pub(crate) fn wall(center: Vec2, hp: f32) -> Self {
        Self {
            center,
            half: vec2(20., 60.) / TILE,
            power: Some(hp),
        }
    }

    fn hurt_wall(&mut self, room: &Room, mut hit: DirectHit) {
        // UnitMWall has mechanical resistances, except that necromantic
        // damage still hurts it. Immune projectiles still hit the barrier.
        if hit.raw <= 0. || matches!(hit.kind, 7 | 8 | 12 | 13) {
            return;
        }
        let Some(hp) = &mut self.power else { return };
        // A fixed barrier is always suspended. Its three-tile body uses
        // both water probes from Unit.checkWater for electric damage.
        let quarter = Vec2::Y * (self.half.y * 0.5);
        if hit.kind == 9 && !room.wet(self.center - quarter) && !room.wet(self.center + quarter) {
            hit.raw *= 0.5;
        }
        *hp -= hit.raw * hit.critical.unwrap_or(1.);
    }
}

type Occupant = (
    &'static Prop,
    (&'static Position, Option<&'static LowProfile>),
    Option<&'static Rotation>,
    Option<&'static Health>,
);

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Occupied<'w, 's> {
    props: Query<'w, 's, Occupant>,
    walls: Query<'w, 's, &'static Wall>,
}

impl Occupied<'_, '_> {
    fn free(&self, room: &Room, center: Vec2) -> bool {
        let cell = center.floor().as_ivec2();
        let tile = room.tile(cell.x, cell.y);
        // Location.testTile checks unit bodies. Mines, pets, the caster
        // and corpses pass through ghost tiles. Scenery never occupies one.
        !tile.solid
            && !tile.water
            && tile.ladder == 0
            && tile.door.is_none()
            && !self
                .walls
                .iter()
                .any(|wall| wall.lifetime.is_some() && wall.center == center)
            && !self.props.iter().any(|(prop, pose, rotation, hp)| {
                let obj = &room.objects[prop.0];
                let unit = matches!(
                    obj.kind,
                    Kind::Creature | Kind::Training | Kind::Snare | Kind::Captive
                ) || obj.is_turret()
                    || obj.device.is_some()
                    || obj.kind == Kind::Npc && obj.enabled;
                unit && obj.impact_bounds(pose, hp, None).is_some_and(|(at, size)| {
                    crate::physics::overlaps_rect(at, size, rotation, center, Vec2::ONE)
                })
            })
    }
}

pub(super) fn cast(
    commands: &mut Commands,
    room: &Room,
    spec: &SpellSpec,
    power: f32,
    target: Vec2,
    occupied: &Occupied,
) -> bool {
    let hp = spec.hp * power;
    match spec.id.as_str() {
        "sp_mwall" => {
            commands.spawn((
                Terrain,
                Wall {
                    center: target,
                    age: 0.,
                    lifetime: None,
                },
                Shield::wall(target, hp),
            ));
            true
        }
        "sp_gwall" => {
            let mut placed = false;
            let lifetime = (spec.dam * power).round() * REFERENCE_HZ;
            for y in [1., 0., -1.] {
                let center = target.floor() + vec2(0.5, y + 0.5);
                // Spell.gwall emits even when the cell failed testTile.
                #[cfg(feature = "client")]
                view::flash(commands, center);
                if occupied.free(room, center) {
                    commands.spawn((
                        Terrain,
                        Ghost(center),
                        Wall {
                            center,
                            age: 0.,
                            lifetime: Some(lifetime),
                        },
                        Health(hp.round()),
                    ));
                    placed = true;
                }
            }
            placed
        }
        "sp_moon" => {
            commands.trigger(pet::Call);
            true
        }
        _ => false,
    }
}

fn expire(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    mut walls: Query<(Entity, &mut Wall, Option<&mut Shield>, Option<&Health>)>,
) {
    let dt = time.delta_secs() * REFERENCE_HZ;
    for (entity, mut wall, shield, hp) in &mut walls {
        wall.age += dt;
        if let Some(mut field) = shield {
            let hp = field.power.expect("wall durability");
            if hp <= 0. {
                #[cfg(feature = "client")]
                commands.write_message(crate::creature::view::SummonBurst::Field {
                    center: wall.center,
                    size: field.half * 2.,
                });
            }
            let remaining = hp - 0.2 * dt;
            field.power = Some(remaining);
            if remaining > 0. {
                continue;
            }
        } else if wall.lifetime.is_some_and(|end| wall.age < end) && hp.is_some_and(Health::alive) {
            continue;
        }
        commands.entity(entity).despawn();
    }
}

type GhostTiles<'w, 's> = Query<
    'w,
    's,
    (&'static Ghost, &'static mut Health),
    (Without<Prop>, Without<toss::Toss>, Without<wild::Wild>),
>;

/// Bullet.explDestroy uses the tile's center and flat terrain damage.
/// Bullet.explBlast tests magic shields and companions as units instead.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct AreaTargets<'w, 's> {
    fields: Defenses<'w, 's>,
    tiles: GhostTiles<'w, 's>,
}

impl AreaTargets<'_, '_> {
    pub(super) fn affect(
        &mut self,
        room: &Room,
        stats: &mut Vitals,
        area: burst::Burst,
        effects: &HitEffects,
        wave: &burst::Wave,
    ) {
        if area.force >= 1. {
            for (tile, mut hp) in &mut self.tiles {
                if tile.0.distance_squared(area.center) < area.radius * area.radius {
                    hp.hurt(area.force.trunc());
                }
            }
        }
        if area.damage <= 0. {
            return;
        }
        for (entity, mut body, pet) in &mut self.fields.targets {
            if !body.active(room, stats, pet.as_deref()) {
                continue;
            }
            let exposure = wave.contact(area, room, body.center, body.half * 2., false);
            if exposure.scale <= 0. {
                continue;
            }
            let hit = DirectHit::projectile(
                crate::creature::damage_roll(area.damage * exposure.scale),
                area.kind,
                *effects,
            );
            if let Some(mut pet) = pet {
                pet.hurt(
                    &mut self.fields.commands,
                    (entity, body.center),
                    (room, &body),
                    stats,
                    hit,
                    exposure.impulse / SPEED_UNIT,
                );
            } else {
                body.hurt_wall(room, hit);
            }
        }
    }
}

/// Hostile projectiles intersect friendly magic just as they intersect a
/// friendly unit. They pass through ghost tiles. Use only the first contact.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct Defenses<'w, 's> {
    targets: Query<'w, 's, (Entity, &'static mut Shield, Option<&'static mut pet::Pet>)>,
    commands: Commands<'w, 's>,
}

impl Defenses<'_, '_> {
    pub(crate) fn contact(
        &self,
        room: &Room,
        stats: &Vitals,
        from: Vec2,
        to: Vec2,
    ) -> Option<(f32, Entity)> {
        self.targets
            .iter()
            .filter_map(|(entity, body, pet)| {
                if !body.active(room, stats, pet) {
                    return None;
                }
                let t = entry_fraction(from - body.center, to - from, body.half)?;
                Some((t, entity))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
    }

    pub(crate) fn absorb(
        &mut self,
        room: &Room,
        stats: &mut Vitals,
        (entity, at): (Entity, Vec2),
        hit: DirectHit,
        impulse: Vec2,
    ) {
        let Ok((_, mut target, pet)) = self.targets.get_mut(entity) else {
            return;
        };
        if !target.active(room, stats, pet.as_deref()) {
            return;
        }
        if let Some(mut pet) = pet {
            pet.hurt(
                &mut self.commands,
                (entity, at),
                (room, &target),
                stats,
                hit,
                impulse,
            );
        } else {
            target.hurt_wall(room, hit);
        }
    }
}

#[test]
fn summoned_walls_have_distinct_collision_rules_and_no_xp_placement() {
    use bevy::ecs::system::RunSystemOnce;
    let mut room = Room::test_grid(6, 5);
    room.tiles[6 + 2].water = true;
    room.tiles[18 + 2].ladder = 1;
    let mut world = World::new();
    world.insert_resource(room);
    let ghost = |mut commands: Commands, room: Res<Room>, occupied: Occupied| {
        let spec = SpellSpec {
            id: "sp_gwall".into(),
            hp: 100.,
            dam: 10.,
            magic: 0.,
            mana: 0.,
            cooldown: 0.,
            distance: 0.,
            radius: 0.,
            line: true,
            tele: false,
            attack: true,
            sustain: false,
            sound: String::new(),
        };
        cast(&mut commands, &room, &spec, 1., vec2(2.8, 2.4), &occupied)
    };
    assert!(world.run_system_once(ghost).unwrap());
    assert!(!world.run_system_once(ghost).unwrap());
    let wall = world.query::<&Ghost>().single(&world).unwrap();
    assert_eq!(wall.0, vec2(2.5, 2.5));
    world.spawn(Vitals::new(default()));
    let ray = |room: Res<Room>, mut defenses: Defenses, mut stats: Single<&mut Vitals>| {
        let from = vec2(0.5, 2.5);
        let to = vec2(5.5, 2.5);
        let (t, entity) = defenses.contact(&room, &stats, from, to)?;
        let contact = from.lerp(to, t);
        defenses.absorb(
            &room,
            &mut stats,
            (entity, contact),
            DirectHit::new(100., 1),
            Vec2::ZERO,
        );
        Some(contact)
    };
    assert_eq!(world.run_system_once(ray).unwrap(), None);
    let mut wall = Shield::wall(vec2(3.5, 2.5), 100.);
    let room = world.resource::<Room>();
    for kind in [7, 8, 12, 13] {
        wall.hurt_wall(room, DirectHit::new(100., kind));
    }
    assert_eq!(wall.power, Some(100.));
    wall.hurt_wall(room, DirectHit::new(20., 9));
    assert_eq!(wall.power, Some(90.));
    wall.hurt_wall(room, DirectHit::new(10., 16));
    assert_eq!(wall.power, Some(80.));
    world.resource_mut::<Room>().tiles[18 + 3].water = true;
    wall.hurt_wall(world.resource::<Room>(), DirectHit::new(20., 9));
    assert_eq!(wall.power, Some(60.));
    world.spawn(wall);
    assert_eq!(world.run_system_once(ray).unwrap(), Some(vec2(3., 2.5)));
    assert_eq!(world.run_system_once(ray).unwrap(), None);
    // Bullets crossed the ghost tile. Splash now deals flat terrain
    // damage there, and separately destroys an adjacent magic shield.
    let field = world.spawn(Shield::wall(vec2(3.5, 2.5), 10.)).id();
    let blast = |room: Res<Room>, mut targets: AreaTargets, mut stats: Single<&mut Vitals>| {
        let area = traps::explosion(vec2(2.5, 2.5), 2., 100., 60., strike::Periodic::Discharge);
        targets.affect(
            &room,
            &mut stats,
            area,
            &area.effects,
            &burst::Wave::default(),
        );
    };
    world.run_system_once(blast).unwrap();
    assert!(world.get::<Shield>(field).unwrap().power.unwrap() <= 0.);
    let durability = world
        .query_filtered::<&Health, With<Ghost>>()
        .single(&world)
        .unwrap();
    assert_eq!(durability.0, 40.);
    world.run_system_once(blast).unwrap();
    assert!(
        !world
            .query_filtered::<&Health, With<Ghost>>()
            .single(&world)
            .unwrap()
            .alive()
    );
    assert_eq!(world.query::<&Prop>().iter(&world).count(), 0);
    assert!(world.resource::<Room>().objects.is_empty());
}

#[test]
fn summoned_moon_waits_outside_restricted_rooms_without_taking_hits() {
    use bevy::ecs::system::RunSystemOnce;
    let mut world = World::new();
    world.init_resource::<Journey>();
    world.init_resource::<Focus>();
    let mut room = Room::test_grid(6, 5);
    room.pet_off = true;
    world.insert_resource(room);
    let feet = vec2(3., 1.);
    let player = world
        .spawn((Player::new(feet), Vitals::new(default())))
        .id();
    world.init_resource::<Time<Fixed>>();
    world.init_resource::<Messages<CombatNumber>>();
    world.add_observer(pet::call);
    world.trigger(pet::Call);
    world.flush();
    assert_eq!(world.query::<&Shield>().iter(&world).count(), 0);

    world.resource_mut::<Room>().pet_off = false;
    world.trigger(pet::Call);
    world.flush();
    world.run_system_once(pet::sync).unwrap();
    let (pet, _) = world.query::<(Entity, &Shield)>().single(&world).unwrap();
    let health = |w: &World| {
        w.get::<Vitals>(player)
            .unwrap()
            .pet_stats(pet::Kind::Moon)
            .hp
    };
    let initial = health(&world);
    world
        .run_system_once(
            |room: Res<Room>, mut pet: Companion, mut stats: Single<&mut Vitals>| {
                pet.discharge(&room, &mut stats, vec2(3., 2.), Vec2::ONE, 4.);
            },
        )
        .unwrap();
    let hp = health(&world);
    assert!((initial - hp - 2.).abs() < 0.001);
    let ray = |room: Res<Room>, mut defenses: Defenses, mut stats: Single<&mut Vitals>| {
        let from = vec2(1., 2.);
        let to = vec2(5., 2.);
        let (t, entity) = defenses.contact(&room, &stats, from, to)?;
        defenses.absorb(
            &room,
            &mut stats,
            (entity, from.lerp(to, t)),
            DirectHit::new(1., 1),
            Vec2::X,
        );
        Some(entity)
    };
    let touch = |room: Res<Room>, mut target: Companion, mut stats: Single<&mut Vitals>| {
        target.contact(&room, &mut stats, vec2(3., 2.), Vec2::ONE, 1, |_| 5.);
        target.aim(&room, &stats)
    };
    assert!(world.run_system_once(ray).unwrap().is_some());
    assert!(world.run_system_once(touch).unwrap().is_some());
    assert!(world.run_system_once(touch).unwrap().is_some());
    assert_eq!(health(&world), hp - 6.);
    world.resource_mut::<Room>().pet_off = true;
    world.resource_mut::<Journey>().at = [1, 0, 0];
    world.run_system_once(pet::enter).unwrap();
    assert_eq!(world.run_system_once(ray).unwrap(), None);
    assert_eq!(world.run_system_once(touch).unwrap(), None);
    let blast = |room: Res<Room>, mut targets: AreaTargets, mut stats: Single<&mut Vitals>| {
        let area = traps::explosion(vec2(3., 2.), 2., 100., 0., strike::Periodic::Discharge);
        targets.affect(
            &room,
            &mut stats,
            area,
            &area.effects,
            &burst::Wave::default(),
        );
    };
    world.run_system_once(blast).unwrap();
    assert_eq!(health(&world), hp - 6.);
    let notices = world.resource::<Focus>().notices.len();
    world.resource_mut::<Journey>().at = [2, 0, 0];
    world.run_system_once(pet::enter).unwrap();
    assert_eq!(world.resource::<Focus>().notices.len(), notices);

    // A second cast heals the existing pet. Returning to the same room
    // must still place it by its owner, even after multiple forbidden rooms.
    world.trigger(pet::Call);
    world.flush();
    world.resource_mut::<Room>().pet_off = false;
    world.resource_mut::<Journey>().at = [0, 0, 0];
    world.get_mut::<Player>(player).unwrap().feet.x = 4.;
    world.run_system_once(pet::enter).unwrap();
    let body = world.get::<Shield>(pet).unwrap();
    assert_eq!((health(&world), body.center.x), (initial, 4.));
    assert_eq!(
        world.get::<pet::Pet>(pet).unwrap().previous_center,
        body.center
    );
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled player data"]
fn rival_swing_damages_a_present_companion_only() {
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, mut step, _, pos) = strike::mortal_target();
    world.resource_mut::<Room>().pet_off = false;
    world.add_observer(pet::call);
    world.trigger(pet::Call);
    world.flush();
    world.run_system_once(pet::sync).unwrap();
    let id = world
        .query_filtered::<Entity, With<pet::Pet>>()
        .single(&world)
        .unwrap();
    let player = world
        .query_filtered::<Entity, With<Player>>()
        .single(&world)
        .unwrap();
    let hp = |world: &World| {
        world
            .get::<Vitals>(player)
            .unwrap()
            .pet_stats(pet::Kind::Moon)
            .hp
    };
    let initial = hp(&world);
    let mut effects = HitEffects::plain().rival();
    effects.critical = strike::Critical {
        chance: 1.,
        multiplier: 2.,
    };
    for restricted in [false, true] {
        world.resource_mut::<Room>().pet_off = restricted;
        strike::support_impact(
            &mut world.commands(),
            id,
            pos,
            Vec2::X,
            (2., 1),
            0.,
            effects,
        );
        world.flush();
        step.run(&mut world);
        assert_eq!(hp(&world), initial - 4.);
    }
    let mut messages = world.resource_mut::<Messages<CombatNumber>>();
    let mut numbers = messages.drain();
    let number = numbers.next().unwrap();
    assert_eq!(
        number.kind,
        NumberKind::Creature {
            target: id,
            critical: true,
            sneak: false
        }
    );
    assert_eq!((number.center, number.amount), (pos, 4.));
    assert!(numbers.next().is_none());
}
