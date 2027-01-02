//! A remote charge is a loose body. Its fuse belongs to Toss, including
//! while the same contact solver runs in an unoccupied room.
use super::*;

impl Toss {
    pub(in crate::play) fn rigid(&self) -> bool {
        self.path.motion == TossMotion::Remote
    }

    pub(in crate::play) fn needs_solver(&self) -> bool {
        self.rigid() && (!self.path.resting() || self.angular_speed != 0.)
    }
}

type Drive<'a> = (
    &'a mut LinearVelocity,
    &'a mut AngularVelocity,
    &'a mut GravityScale,
    &'a mut AngularDamping,
    &'a CollisionLayers,
    Has<Sleeping>,
);

pub(in crate::play) fn prepare(
    mut commands: Commands,
    room: Res<Room>,
    time: Res<Time<Fixed>>,
    players: Query<(&Focus, LiftAim)>,
    mut charges: Query<(
        Entity,
        &Toss,
        Option<Drive>,
        Option<(&Position, &Rotation, Has<ColliderDisabled>)>,
    )>,
) {
    let dt = time.delta_secs();
    for (entity, item, drive, pose) in &mut charges {
        let Some(shell) = item.path.shell else {
            continue;
        };
        let grip = players.iter().find(|(f, _)| f.carried == Some(entity));
        if !item.rigid() {
            shell.support(
                &mut commands,
                entity,
                pose,
                (grip.is_none() && item.path.resting()).then(|| item.pose()),
            );
            continue;
        }
        let body = &item.path.body;
        let rotation = Rotation::radians(item.angle);
        let at = item.center();
        let wet = room.wet(at);
        let mut velocity = body.velocity;
        let mut layers = Layer::Target.layers();
        let mut gravity = boxes::fall_gravity(velocity.y, dt);
        let mut damping = boxes::rolling_drag(0., body.grounded);
        if let Some((focus, aim)) = &grip {
            let limit = vec2(room.columns as f32, room.rows as f32);
            focus.guide.carry_within(
                &mut velocity,
                at,
                aim.point().unwrap_or(at),
                Drop::center_limits(shell.bounds(rotation), limit),
                dt * REFERENCE_HZ,
                if wet { 0.64 } else { 0.8 },
            );
            layers = Layer::carried();
            gravity = 0.;
            damping = 0.;
        } else {
            if body.thrown > 0. {
                layers.filters.remove(Layer::Ledge);
            }
            if wet {
                water_drag(&mut velocity, 1., dt * REFERENCE_HZ);
                gravity = 0.;
                damping = -0.8_f32.ln() * REFERENCE_HZ;
            }
        }
        if let Some((mut v, mut spin, mut g, mut drag, old, sleeping)) = drive {
            if sleeping && grip.is_none() && *old == layers && !item.needs_solver() {
                continue;
            }
            v.set_if_neq(LinearVelocity(velocity));
            spin.set_if_neq(AngularVelocity(item.angular_speed));
            g.set_if_neq(GravityScale(gravity));
            drag.set_if_neq(AngularDamping(damping));
            if *old != layers {
                let mut e = commands.entity(entity);
                e.insert(layers);
                if grip.is_some() {
                    e.remove::<crate::physics::Separating>();
                } else if *old == Layer::carried() {
                    e.insert(overlap::CheckOverlap::Release);
                }
            }
        } else {
            commands
                .entity(entity)
                .insert((
                    Layer::movable(shell.collider()),
                    Position(at),
                    rotation,
                    Mass(item.mass()),
                    LinearVelocity(velocity),
                    AngularVelocity(item.angular_speed),
                    GravityScale(gravity),
                    AngularDamping(damping),
                    Restitution::new(0.12),
                    overlap::CheckOverlap::Placement,
                ))
                .insert(layers);
        }
    }
}

pub(in crate::play) fn finish(
    room: Res<Room>,
    time: Res<Time<Fixed>>,
    contacts: Collisions,
    mut sounds: MessageWriter<SpatialCue>,
    mut splashes: Option<MessageWriter<MotionEvent>>,
    mut charges: Query<(
        Entity,
        &mut Toss,
        &mut Position,
        &Rotation,
        &mut LinearVelocity,
        &AngularVelocity,
        &CollisionLayers,
        Has<Sleeping>,
    )>,
) {
    for (entity, mut item, mut pos, &rotation, mut velocity, spin, layers, sleeping) in &mut charges
    {
        if !item.rigid() {
            continue;
        }
        let held = *layers == Layer::carried();
        let old = item.center();
        let grounded =
            !held && (sleeping || boxes::support(entity, &contacts, velocity.0, spin.0).is_some());
        let bounds = item.path.shell.unwrap().bounds(rotation);
        let (mut at, mut speed) = (pos.0, velocity.0);
        let fell = boxes::confine(
            &room,
            &mut at,
            &mut speed,
            bounds,
            (!held && !grounded).then_some(Layer::Movable),
        );
        if fell {
            at.y = -bounds.min.y;
        }
        pos.set_if_neq(Position(at));
        velocity.set_if_neq(LinearVelocity(speed));
        item.path.pos = at;
        item.path.body.grounded = grounded;
        item.path.body.velocity = if sleeping { Vec2::ZERO } else { speed };
        item.path.body.thrown = (item.path.body.thrown - time.delta_secs() * REFERENCE_HZ).max(0.);
        item.angle = rotation.as_radians();
        item.angular_speed = if sleeping { 0. } else { spin.0 };
        if fell {
            item.exit = Some(Exit {
                outward: IVec2::NEG_Y,
                velocity: speed,
            });
        } else if let Some(speed) = item.water_entry(&room, old) {
            sound_at(&mut sounds, at, "fall_item_water", speed / 10.);
            if let Some(events) = &mut splashes {
                events.write(MotionEvent::Splash {
                    position: at,
                    width: 0.,
                    speed,
                    count: 5,
                });
            }
        }
    }
}
