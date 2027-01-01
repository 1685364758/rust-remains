//! UnitPlayer.throwTele. Targeting ends even if the character can only let go.
//! Aim follows the actual body, independently of where the cursor moved next.
use super::*;
use crate::creature::{Brain, Resistance, Turret};
mod guard;
mod turn;
pub(crate) use guard::TeleGuard;
pub(super) use turn::{Grip, TeleKey, Turn};

/// UnitPlayer.run steers all suspended bodies toward celX/Y. Selection,
/// interaction, and a teleport preview still read the actual pointer.
#[derive(QueryData)]
pub(crate) struct LiftAim {
    orders: &'static sats::Sats,
    pub(super) input: &'static Controls,
    pointer: &'static Pointer,
}

impl LiftAimItem<'_, '_> {
    pub(crate) fn point(&self) -> Option<Vec2> {
        self.orders
            .aiming_at()
            .or_else(|| self.input.compulsion.map(|attack| attack.aim))
            .or(self.pointer.0)
    }
}

/// UnitPlayer's per-axis guidance in tiles per second. Read the skill
/// curves once for the held entity, regardless of its body type.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Guidance {
    acceleration: f32,
    speed: f32,
    travel: f32,
    precise: bool,
}

impl Default for Guidance {
    fn default() -> Self {
        Self {
            acceleration: SPEED_UNIT,
            speed: 8. * SPEED_UNIT,
            travel: 0.,
            precise: false,
        }
    }
}

impl Guidance {
    pub(crate) fn new(actor: &Player, stats: &Vitals, input: &Controls, dt: f32) -> Self {
        // Only inherit realized horizontal locomotion. Hitting a wall,
        // repositioning the player or dodging cannot fling a held object.
        let travel = if dt > 0. && !actor.evading() {
            let vx = actor.velocity.x;
            ((actor.feet.x - actor.previous.x) / dt).clamp(vx.min(0.), vx.max(0.))
        } else {
            0.
        };
        Self {
            acceleration: stats.bonuses.value("teleAccel", 1.) * SPEED_UNIT,
            speed: stats.bonuses.value("teleSpeed", 8.) * SPEED_UNIT,
            travel,
            // The run modifier belongs to movement even during sprint startup.
            precise: input.held(Action::Run)
                && !actor.walking
                && !actor.evading()
                && !actor.boosting_flight(),
        }
    }

    // Scene bodies steer in world space. Only inventory items inherit travel.
    pub(super) fn world_space(self) -> Self {
        Self { travel: 0., ..self }
    }

    // Aim at the actual cursor. Clamping it first would create the whole
    // 15 px steering dead zone *inside* the room. Only constrain how far
    // the hull may travel in this step; contacts still belong to Avian.
    pub(super) fn carry_within(
        &self,
        velocity: &mut Vec2,
        at: Vec2,
        cursor: Vec2,
        centers: Rect,
        frames: f32,
        retention: f32,
    ) {
        self.carry(velocity, cursor - at, frames, retention);
        if frames > 0. {
            let rate = REFERENCE_HZ / frames;
            *velocity = velocity.clamp(
                (centers.min - at).min(Vec2::ZERO) * rate,
                (centers.max - at).max(Vec2::ZERO) * rate,
            );
        }
    }

    pub(crate) fn carry(&self, velocity: &mut Vec2, delta: Vec2, frames: f32, d: f32) {
        if self.precise {
            let dt = frames / REFERENCE_HZ;
            if dt > 0. {
                // Discrete critically damped spring for the velocity-first integrator.
                // Both poles decay at the same rate, independent of the physics tick.
                let decay = (-12. * dt).exp();
                let next = *velocity * (decay * decay) + delta * ((1. - decay).powi(2) / dt);
                *velocity = next.clamp_length_max(self.speed * 0.25);
            }
            return;
        }
        const DEAD_ZONE: f32 = 15. / TILE;
        // Keep pace inside the original dead zone. Pulling the object
        // against the player's travel must immediately get the full pull.
        let base = if delta.x * self.travel.signum() < -DEAD_ZONE {
            Vec2::ZERO
        } else {
            Vec2::X * self.travel
        };
        let relative = *velocity - base;
        let mut acceleration = Vec2::ZERO;
        for axis in 0..2 {
            let sign = delta[axis].signum();
            if delta[axis].abs() > DEAD_ZONE && relative[axis] * sign < self.speed {
                acceleration[axis] = sign * self.acceleration;
            }
        }
        // Interpolate v' = d * (v + a) about its fixed point, once per
        // body. Returning to world velocity here also preserves throws.
        let retention = d.powf(frames);
        *velocity = base + relative * retention + acceleration * (d * (1. - retention) / (1. - d));
    }
}

#[test]
fn guidance_precision_centers_without_overshoot_and_keeps_rotation_bindings() {
    let actor = Player::new(Vec2::ZERO);
    let stats = Vitals::new(default());
    for hz in [30, 64, 128, 256] {
        let dt = 1. / hz as f32;
        for turn in [Action::Telekinesis, Action::Interact] {
            let keys = Controls::holding(&[Action::Run, turn]);
            let guide = Guidance::new(&actor, &stats, &keys, dt);
            let mut v = Vec2::ZERO;
            let mut delta = vec2(3., -2.) / TILE;
            for _ in 0..hz {
                guide.carry(&mut v, delta, dt * REFERENCE_HZ, 0.8);
                let next = delta - v * dt;
                assert!(next.dot(delta) >= 0. && next.length() < delta.length());
                delta = next;
            }
            assert!(delta.length() * TILE < 0.01);
            guide.carry(&mut v, Vec2::splat(20.), dt * REFERENCE_HZ, 0.8);
            assert!(v.length() <= guide.speed * 0.25 + 1e-6);
        }
    }
}

#[test]
fn guidance_run_keeps_normal_pull_and_releasing_shift_restores_dead_zone() {
    let mut actor = Player::new(Vec2::ZERO);
    let stats = Vitals::new(default());
    let dt = 1. / 128.;
    let shifted = Controls::holding(&[Action::Run]);
    let normal = Controls::default();
    let pull = |actor: &Player, input: &Controls, delta| {
        let mut v = Vec2::ZERO;
        Guidance::new(actor, &stats, input, dt).carry(&mut v, delta, dt * REFERENCE_HZ, 0.8);
        v
    };
    let near = Vec2::X / TILE;
    assert!(pull(&actor, &shifted, near).x > 0.);
    assert_eq!(pull(&actor, &normal, near), Vec2::ZERO);
    actor.walking = true;
    actor.velocity.x = 6.;
    actor.feet = actor.velocity * dt;
    for delta in [near, Vec2::X, -Vec2::X] {
        assert_eq!(pull(&actor, &shifted, delta), pull(&actor, &normal, delta));
    }
}

#[test]
fn guidance_follows_actual_running_without_lifting_or_fighting_reverse_drag() {
    let stats = Vitals::new(default());
    let mut actor = Player::new(Vec2::ZERO);
    let dt = 1. / 128.;
    actor.velocity = vec2(6., 10.);
    actor.feet = actor.velocity * dt;
    let guide = Guidance::new(&actor, &stats, &Controls::default(), dt);
    let mut velocity = Vec2::X * actor.velocity.x;
    guide.carry(&mut velocity, Vec2::ZERO, 1., 0.8);
    assert_eq!(velocity, Vec2::X * 6.);
    let mut prop = Vec2::ZERO;
    guide.world_space().carry(&mut prop, Vec2::ZERO, 1., 0.8);
    assert_eq!(prop, Vec2::ZERO);
    guide.world_space().carry(&mut prop, Vec2::X, 1., 0.8);
    assert!(prop.abs_diff_eq(Vec2::X * 0.8 * SPEED_UNIT, 1e-6));
    velocity = Vec2::ZERO;
    guide.carry(&mut velocity, -Vec2::X, 1., 0.8);
    assert!(velocity.abs_diff_eq(-Vec2::X * 0.8 * SPEED_UNIT, 1e-6));
    // A blocked move and a teleport both leave zero realized displacement.
    actor.previous = actor.feet;
    assert_eq!(
        Guidance::new(&actor, &stats, &Controls::default(), dt).travel,
        0.
    );
}

#[test]
fn guidance_skill_changes_acceleration_and_speed_without_tick_rate_drift() {
    use crate::progression::{Contribution, Operation, Step};
    let mut stats = Vitals::new(default());
    for (target, value) in [("teleAccel", 2.), ("teleSpeed", 15.5)] {
        stats.bonuses.add_effect(Contribution {
            #[cfg(feature = "client")]
            source: "tele",
            target,
            step: Step(Operation::Set, value),
        });
    }
    let guide = Guidance::new(
        &Player::new(Vec2::ZERO),
        &stats,
        &Controls::default(),
        1. / 128.,
    );
    let mut velocity = Vec2::X * 9. * SPEED_UNIT;
    guide.carry(&mut velocity, Vec2::ONE, 1., 0.8);
    assert!(velocity.abs_diff_eq(vec2(11., 2.) * 0.8 * SPEED_UNIT, 1e-6));
    let mut split = Vec2::X * 9. * SPEED_UNIT;
    for _ in 0..4 {
        guide.carry(&mut split, Vec2::ONE, 0.25, 0.8);
    }
    assert!(velocity.abs_diff_eq(split, 1e-5));
}

#[derive(Message)]
pub(super) struct Release {
    pub actor: Entity,
    pub target: Entity,
}

/// World-space launch after paying mana. The simulation applies the impulse
/// once. The release trail follows the sum of that impulse and prior motion.
#[derive(Message, Debug, Clone, Copy)]
pub struct TeleThrow {
    pub owner: PlayerId,
    pub entity: Entity,
    pub center: Vec2,
    pub impulse: Vec2,
    pub velocity: Vec2,
}

pub struct ThrowAim {
    pub direction: Vec2,
    pub ratio: f32,
    force: f32,
    cost: f32,
}

impl ThrowAim {
    pub fn impulse(&self) -> Vec2 {
        // Obj.norma limits the length. At point blank the object only
        // gains the distance to the player per reference frame.
        self.direction
            .clamp_length_max(self.force * self.ratio / TILE)
            * REFERENCE_HZ
    }
}

pub fn throw_aim(
    player: &Player,
    stats: &Vitals,
    room: &Room,
    center: Vec2,
    mass: f32,
) -> Option<ThrowAim> {
    let force = stats.bonuses.value("throwForce", 0.);
    if force <= 0. || spell::Cost::disabled(stats) || stats.mana <= 0. {
        return None;
    }
    let cost = mass * stats.bonuses.value("throwDmagic", 200.) * stats.mana_cost();
    let ratio = if cost > stats.mana {
        stats.mana / cost
    } else {
        1.
    };
    let origin = player.feet + Vec2::Y * (player.height(room) * 0.5 - 10. / TILE);
    Some(ThrowAim {
        direction: center - origin,
        ratio,
        force,
        cost: cost.min(stats.mana),
    })
}

#[derive(bevy::ecs::system::SystemParam)]
struct LaunchTargets<'w, 's> {
    contacts: strike::Contacts<'w, 's>,
    shapes: overlap::Shapes<'w, 's>,
    commands: Commands<'w, 's>,
}

impl LaunchTargets<'_, '_> {
    // Instead of giving nearby units blanket invulnerability, suppress only
    // pairs starting with the throwing point inside the target. A glancing
    // overlap is a valid hit, even on the first step.
    fn begin(
        &mut self,
        room: &Room,
        source: Entity,
        center: Vec2,
        fall: &mut Falling,
        owner: PlayerId,
    ) {
        fall.begin_throw(Lifter::Player(owner));
        let mut separating = Vec::new();
        for target in &self.contacts {
            let obj = &room.objects[target.prop.0];
            if target.entity == source || !(obj.combat_target() || target.remains.is_some()) {
                continue;
            }
            if let Some(inside) = self.shapes.contains_point(target.entity, center) {
                if inside {
                    separating.push(target.entity);
                }
            } else if target
                .sample(obj, strike::HitArea::Body, center, center)
                .is_some()
            {
                fall.launch_overlaps.push(target.prop.0);
            }
        }
        if !separating.is_empty() {
            self.commands
                .entity(source)
                .insert(crate::physics::Separating(separating));
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled tutorial"]
fn launch_overlaps_use_the_center_and_respect_rotated_colliders() {
    use bevy::ecs::system::RunSystemOnce;

    let mut region: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let mut room = region.rooms.remove(&[3, 0, 0]).unwrap();
    let mut unit = room
        .objects
        .iter()
        .find(|obj| obj.kind == Kind::Creature)
        .unwrap()
        .clone();
    unit.size = [1., 1.];
    unit.enabled = true;
    room.objects = vec![unit; 3];
    let mut world = World::new();
    let source = world.spawn_empty().id();
    world.spawn((Prop(0), Position(Vec2::ZERO), Health(10.)));
    world.spawn((Prop(1), Position(Vec2::X * 0.75), Health(10.)));
    let tilted = world
        .spawn((
            Prop(2),
            Position(Vec2::Y * 0.6),
            Health(10.),
            Rotation::radians(std::f32::consts::FRAC_PI_2),
            Collider::rectangle(2., 0.4),
        ))
        .id();
    world
        .run_system_once(move |mut targets: LaunchTargets| {
            let mut fall = Falling::default();
            targets.begin(&room, source, Vec2::X * 0.75, &mut fall, PlayerId::HOST);
            assert_eq!(fall.launch_overlaps, [1]);
            targets.begin(&room, source, Vec2::ZERO, &mut fall, PlayerId::HOST);
            assert_eq!(fall.launch_overlaps, [0]);
        })
        .unwrap();
    assert_eq!(
        world.get::<crate::physics::Separating>(source).unwrap().0,
        [tilted]
    );
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Bodies<'w, 's> {
    props: Query<'w, 's, TargetBody>,
    targets: LaunchTargets<'w, 's>,
    boxes: Query<
        'w,
        's,
        (
            &'static Prop,
            &'static mut LinearVelocity,
            &'static mut Falling,
        ),
    >,
    resistance: Query<'w, 's, &'static Resistance>,
    creatures: Query<'w, 's, &'static Brain>,
    turrets: Query<'w, 's, &'static Turret>,
    drops: Query<'w, 's, (&'static mut Drop, &'static mut LinearVelocity), Without<Falling>>,
    flying: Query<'w, 's, &'static mut toss::Toss>,
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled creature and player definitions"]
fn crouched_throw_uses_the_visible_center_without_moving_the_feet() {
    use crate::progression::{Contribution, Operation, Step};
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, _, target, pos) = strike::mortal_target();
    let height = world.resource::<Room>().objects[0].size[1];
    let center = pos - Vec2::Y * (height * 0.25);
    world
        .entity_mut(target)
        .insert(crate::creature::LowProfile(height * 0.5));
    let (actor, mut player, mut stats) = world
        .query::<(Entity, &mut Player, &mut Vitals)>()
        .single_mut(&mut world)
        .unwrap();
    player.feet = center - vec2(2., 1.);
    stats.bonuses.add_effect(Contribution {
        source: "test",
        target: "throwForce",
        step: Step(Operation::Set, 30.),
    });
    world.init_resource::<Messages<Release>>();
    world.init_resource::<Messages<TeleThrow>>();
    world.write_message(Release { actor, target });
    world.run_system_once(release).unwrap();
    let shot = world
        .resource::<Messages<TeleThrow>>()
        .iter_current_update_messages()
        .next()
        .unwrap();
    assert_eq!(shot.center, center);
    assert_eq!(world.get::<Position>(target).unwrap().0, pos);
}

pub(super) fn release(
    mut releases: MessageReader<Release>,
    mut launches: MessageWriter<TeleThrow>,
    mut sounds: MessageWriter<SpatialCue>,
    room: Res<Room>,
    mut bodies: Bodies,
    mut players: Query<(&PlayerId, &Player, &mut Vitals)>,
) {
    for &Release {
        actor,
        target: entity,
    } in releases.read()
    {
        let Ok((&owner, actor, mut stats)) = players.get_mut(actor) else {
            continue;
        };
        let (center, feet, mass) = if let Ok(body) = bodies.props.get(entity) {
            let obj = &room.objects[body.prop.0];
            let Some(pose) = body.pose(obj) else {
                continue;
            };
            let mass = bodies
                .resistance
                .get(entity)
                .map_or(obj.mass, |unit| unit.mass);
            (pose.center, pose.feet, mass)
        } else if let Ok(item) = bodies.flying.get(entity) {
            (item.center(), item.foot(), item.mass())
        } else if let Ok((drop, _)) = bodies.drops.get(entity) {
            (drop.center(), drop.feet, drop.mass)
        } else {
            continue;
        };
        let Some(aim) = throw_aim(actor, &stats, &room, center, mass) else {
            continue;
        };
        let impulse = aim.impulse();
        let velocity = if let Ok((prop, mut speed, mut body)) = bodies.boxes.get_mut(entity) {
            let object = &room.objects[prop.0];
            bodies
                .targets
                .begin(&room, entity, center, &mut body, owner);
            if object.movable_unit().is_some() || object.severed() {
                body.through_ledges = 45. / REFERENCE_HZ;
            }
            speed.0 += impulse;
            speed.0
        } else if let Ok(mut item) = bodies.flying.get_mut(entity) {
            item.push(impulse)
        } else if let Ok((mut drop, mut speed)) = bodies.drops.get_mut(entity) {
            drop.grounded = false;
            speed.0 += impulse;
            drop.velocity = speed.0;
            speed.0
        } else if let Ok(turret) = bodies.turrets.get(entity) {
            // UnitPlayer.throwTele still spends mana and plays the cue
            // when a fixed support absorbs the impulse.
            turret.free_velocity().unwrap_or_default() + impulse
        } else if let Ok(brain) = bodies.creatures.get(entity) {
            // The creature motor consumes TeleThrow before it integrates.
            brain.velocity() + impulse
        } else {
            continue;
        };
        stats.mana -= aim.cost;
        if !room.practice() {
            // Pers.throwDmanaMult. The continuous recovery tick runs in sustain.
            stats.strain(aim.cost * 0.05, 0., false);
        }
        sound_at(&mut sounds, feet, "dash", 1.);
        launches.write(TeleThrow {
            owner,
            entity,
            center,
            impulse,
            velocity,
        });
    }
}
