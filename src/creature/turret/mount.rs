//! Unit.levit_r and UnitTurret.otryv. An installed turret can be pulled
//! without translating. Portable models keep their guns when moved.
use super::*;
use crate::creature::passive::Motion;
use crate::play::{Experience, Focus, LiftAim, TeleThrow, platforms::Travel};
use crate::room::Object;

#[derive(Clone, Default)]
pub(super) struct Chassis {
    pub(super) held: bool,
    conducting: bool,
    slow_frames: u8,
    pub(super) rigid: bool,
    motion: Option<Motion>,
    thrower: Option<PlayerId>,
}

impl Chassis {
    pub(super) fn new(spec: &TurretSpec, obj: &Object) -> Self {
        Self {
            rigid: obj.severed(),
            motion: (!obj.breakaway_turret() && (!spec.fixed || obj.turret_loose()))
                .then(Motion::default),
            ..default()
        }
    }
}

impl TurretSpec {
    pub(crate) fn loose_mass(&self) -> f32 {
        self.mass / 50.
    }

    pub(crate) fn resistance(&self, obj: &Object) -> Resistance {
        let mount = obj.actor.as_ref().unwrap().mount.unwrap();
        Resistance {
            mass: if obj.turret_loose() {
                self.loose_mass()
            } else {
                self.mount_mass / 50.
            },
            enabled: mount.concealment == 0 && self.body != 5,
            strain: 0,
            exhausted: false,
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled turret and encounter tables"]
fn ceiling_mount_resists_then_loses_power_while_a_floor_gun_stays_operational() {
    let data = &crate::content::CREATURES;
    let spawn = |id: &str| {
        let obj = crate::content::LIBRARIES["random_plant"].encounters[id].clone();
        let spec = &data.turrets[id];
        let mut turret = Turret::mounted(&obj, spec, "", obj.hp);
        turret.set_held(&obj, Some((PlayerId::HOST, Vec2::ZERO)));
        let load = spec.resistance(&obj);
        (obj, spec, turret, load)
    };
    let (mut obj, spec, mut turret, mut load) = spawn("turret0");
    let xp = obj.defeat_xp();
    assert!(obj.tearable_mount());
    assert!(turret.hostility.player(crate::play::PlayerId::HOST) && turret.in_combat());
    assert!(xp > 0 && load.available_for_lift());
    for _ in 0..75 {
        assert!(!turret.pull(&obj, spec, &mut load));
    }
    assert!(turret.shaking() && turret.free_velocity().is_none());
    turret.chassis.held = false;
    turret.pull(&obj, spec, &mut load);
    assert_eq!(load.strain, 59);
    turret.chassis.held = true;
    for _ in 59..75 {
        assert!(!turret.pull(&obj, spec, &mut load));
    }
    assert!(turret.pull(&obj, spec, &mut load));
    let upright = avian2d::prelude::Rotation::IDENTITY;
    assert_eq!(turret.wall_damage(data, &obj), 0.);
    turret.previous_angle = -175_f32.to_radians();
    turret.angle = 175_f32.to_radians();
    let bearing = turret.display_angle(1.);
    assert_eq!(turret.detach(&mut obj), Some(xp));
    assert!(!turret.in_combat() && !turret.hostility.player(crate::play::PlayerId::HOST));
    assert!(obj.combat_target() && Group::of(&obj).is_none());
    assert!((-PI..=PI).contains(&obj.barrel_angle()));
    assert!(angle_delta(bearing, obj.barrel_angle()).abs() < 1e-6);
    turret.sleep();
    assert_eq!(turret.display_angle(0.), obj.barrel_angle());
    assert_eq!(
        turret.wall_damage(data, &obj),
        25. * (1. + turret.level * 0.04)
    );
    for &variant in data.turret_shots.keys() {
        let mut gun = obj.clone();
        gun.actor.as_mut().unwrap().mount.as_mut().unwrap().variant = Some(variant as u8);
        let collider = gun.complete_collider();
        let bounds = collider.shape().compute_local_aabb();
        let outline = gun.body_bounds(upright);
        assert!(outline.min.distance(bounds.mins) < 0.001);
        assert!(outline.max.distance(bounds.maxs) < 0.001);
    }
    assert!(obj.severed() && obj.turret_sleeping() && obj.turret_xp_claimed());
    assert!(Experience::defeat(&obj, None).is_none());
    assert!(!turret.shaking() && turret.detached() && obj.body);
    assert!(turret.free_velocity().is_none());
    assert!(!turret.pull(&obj, spec, &mut load));
    let (mut obj, spec, mut turret, mut load) = spawn("turret1");
    assert!(!obj.tearable_mount());
    assert!(!turret.hostility.player(crate::play::PlayerId::HOST) && !turret.in_combat());
    assert!(turret.pull(&obj, spec, &mut load));
    assert_eq!(turret.detach(&mut obj), None);
    assert!(obj.turret_loose() && !obj.turret_sleeping() && !obj.turret_xp_claimed());
    assert!(Experience::defeat(&obj, None).is_some());
    obj.actor.as_mut().unwrap().ai = "ally".into();
    assert!(Experience::defeat(&obj, None).is_none());
}

impl Turret {
    fn set_held(&mut self, obj: &Object, holder: Option<(PlayerId, Vec2)>) {
        // Gripping a portable chassis is harmless. A real impact still
        // goes through the same damage/retaliation path as other attacks.
        if let Some((owner, source)) = holder
            && !self.chassis.held
            && obj.tearable_mount()
        {
            self.provoke_player(owner);
            self.alarm(Some(source));
        }
        self.chassis.held = holder.is_some();
    }

    // Unit.step skips run() on fixed mounts, so they never acquire
    // floor contact. Water still conducts through either body probe.
    pub(crate) fn airborne(&self) -> bool {
        !self.chassis.conducting && !self.chassis.motion.is_some_and(|m| m.grounded)
    }

    pub(crate) fn wall_damage(&self, data: &CreatureData, obj: &Object) -> f32 {
        let spec = &data.turrets[&obj.id];
        let base = if spec.fixed && obj.severed() {
            data.turrets["turret1"].damwall
        } else {
            spec.damwall
        };
        base * (1. + self.level * 0.04)
    }

    pub(super) fn detached(&self) -> bool {
        self.chassis.rigid || self.chassis.motion.is_some()
    }

    #[cfg(feature = "client")]
    pub(super) fn shaking(&self) -> bool {
        self.chassis.held && !self.detached()
    }

    pub(crate) fn free_velocity(&self) -> Option<Vec2> {
        Some(self.chassis.motion.as_ref()?.velocity)
    }

    pub(crate) fn free_velocity_mut(&mut self) -> Option<&mut Vec2> {
        Some(&mut self.chassis.motion.as_mut()?.velocity)
    }

    pub(crate) fn telekinetic_blast(&mut self, velocity: Vec2, stun: u8, player: Option<PlayerId>) {
        if let Some(motion) = self.chassis.motion.as_mut() {
            motion.launch(velocity, 30);
            self.chassis.thrower = player;
            self.stun = self.stun.saturating_add(stun);
        }
    }

    pub(crate) fn impulse(&mut self, impulse: Vec2, spec: &TurretSpec, obj: &Object) {
        if let Some(motion) = self.chassis.motion.as_mut() {
            let mass = if obj.turret_loose() {
                spec.mass
            } else {
                spec.mount_mass
            };
            let scatter = 0.8 + 0.4 * fastrand::f32();
            motion.velocity += impulse * (scatter * spec.knocked * 50. / mass).min(3.);
        }
    }

    // Unit.actions switches to the free mass on the first held frame,
    // even while the fasteners are still resisting the pull.
    fn pull(&self, obj: &Object, spec: &TurretSpec, resistance: &mut Resistance) -> bool {
        resistance.tick(self.chassis.held.then_some(0.));
        if !self.chassis.held || !resistance.available_for_lift() {
            return false;
        }
        resistance.mass = spec.loose_mass();
        !obj.turret_loose() && (!spec.fixed || resistance.strain > 75)
    }

    fn detach(&mut self, obj: &mut Object) -> Option<u32> {
        let xp = if obj.turret_xp_claimed() {
            0
        } else {
            obj.defeat_xp()
        };
        obj.detach_turret();
        if !obj.severed() {
            self.chassis.motion.get_or_insert_default();
            return None;
        }
        // Hand the visible bearing to the hinge, including a turn in progress.
        self.chassis.rigid = true;
        self.hostility = default();
        self.fold = 0;
        self.angle = angle_delta(0., self.angle);
        self.previous_angle = self.angle;
        obj.set_barrel_angle(self.angle);
        obj.actor.as_mut().unwrap().mount.as_mut().unwrap().variant = Some(self.variant as u8);
        self.sleep();
        Some(xp)
    }
}

type MobileTurrets<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Prop,
        &'static mut Position,
        &'static Health,
        &'static mut Turret,
        &'static mut Resistance,
        Has<Travel>,
        Option<&'static crate::play::Falling>,
    ),
    Without<Emergence>,
>;

pub(in crate::creature) fn move_turrets(
    mut commands: Commands,
    (time, mut room, data): (Res<Time<Fixed>>, ResMut<Room>, Res<CreatureData>),
    mut players: Query<(&PlayerId, &Player, &Vitals, &mut Focus, LiftAim)>,
    mut launches: MessageReader<TeleThrow>,
    mut turrets: MobileTurrets,
    mut shelves: support::Shelves,
) {
    let dt = time.delta_secs();
    let frames = dt * REFERENCE_HZ;
    let pulse = inhibitor::actor_tick(&time);
    let inhibitor = inhibitor::Field::new(
        &room,
        players.iter().map(|(_, player, stats, ..)| (player, stats)),
        pulse,
    );
    for launch in launches.read() {
        if let Ok((_, _, _, _, mut turret, ..)) = turrets.get_mut(launch.entity)
            && let Some(motion) = &mut turret.chassis.motion
        {
            motion.launch(motion.velocity + launch.impulse, 45);
            turret.chassis.thrower = Some(launch.owner);
        }
    }
    let mut sampled = false;
    for (entity, prop, mut pos, health, mut turret, mut resistance, on_track, falling) in
        &mut turrets
    {
        let obj = &room.objects[prop.0];
        if !obj.enabled || !health.alive() {
            for (_, _, _, mut focus, _) in &mut players {
                if focus.carried == Some(entity) {
                    focus.drop_carried();
                }
            }
            continue;
        }
        let spec = &data.turrets[&obj.id];
        let holder = players
            .iter()
            .find(|(.., focus, _)| focus.carried == Some(entity));
        let held = holder.is_some();
        turret.set_held(obj, holder.as_ref().map(|h| (*h.0, h.1.feet)));
        let unsupported = pulse
            && matches!(spec.body, 0 | 4)
            && !turret.detached()
            && !obj.summoned
            && !on_track
            && obj.path.is_none()
            && room.lost_support(
                pos.0 + Vec2::Y * (50. / TILE - obj.size[1] * 0.5),
                obj.size[0],
            );
        if unsupported
            || pulse && (held || resistance.strain > 0) && turret.pull(obj, spec, &mut resistance)
        {
            if let Some(amount) = turret.detach(&mut room.objects[prop.0]) {
                let detached = &room.objects[prop.0];
                // Loss of support can release the mount without a prior pull.
                resistance.mass = detached.mass;
                crate::play::spawn_prop_physics(
                    &mut commands.entity(entity),
                    detached,
                    None,
                    avian2d::prelude::Rotation::IDENTITY,
                );
                if amount > 0 {
                    commands.write_message(Experience {
                        amount,
                        center: Some(pos.0),
                    });
                }
                #[cfg(feature = "client")]
                for _ in 0..20 {
                    commands.write_message(view::StatusParticle {
                        source: entity,
                        position: pos.0,
                        name: "iskr_bul",
                    });
                }
            }
            if on_track {
                commands.entity(entity).remove::<Travel>();
            }
        }
        let obj = &room.objects[prop.0];
        let size = Vec2::from(obj.size);
        let body = Body {
            room: &room,
            feet: Brain::feet_at(pos.0, size),
            size,
            wet: room.wet(pos.0 + Vec2::Y * (size.y * 0.25)),
            lifted: held,
        };
        turret.chassis.conducting =
            falling.is_some_and(|f| f.grounded) || body.immersion(size.y) != Immersion::Dry;
        if on_track && !obj.turret_loose() {
            continue;
        }
        let wall_damage = turret.wall_damage(&data, obj);
        let chassis = &mut turret.chassis;
        let Some(motion) = &mut chassis.motion else {
            continue;
        };
        if !sampled {
            shelves.sample(&room, |id| {
                players
                    .iter()
                    .any(|(.., focus, _)| focus.carried == Some(id))
            });
            sampled = true;
        }
        if let Some((.., focus, aim)) = holder {
            let delta = aim.point().unwrap_or(pos.0) - pos.0;
            let drag = if body.wet { 0.8 * 0.8 } else { 0.8 };
            focus.guide.carry(&mut motion.velocity, delta, frames, drag);
        }
        if let Some(faction) = obj.turret_faction()
            && inhibitor.slow(
                faction,
                pos.0,
                &mut chassis.slow_frames,
                &mut motion.velocity,
            )
        {
            #[cfg(feature = "client")]
            commands.write_message(view::StatusParticle::slow(entity, pos.0, size.y));
        }
        let incoming = if !held && !motion.grounded && !body.wet {
            -motion.velocity.y
        } else {
            0.
        };
        let (center, impact, fallen) = motion.on_boards(
            body,
            dt,
            wall_damage,
            1.,
            Some((&mut shelves, resistance.mass)),
            obj.turret_loose(),
        );
        if fallen {
            let obj = &mut room.objects[prop.0];
            obj.hp = health.0;
            obj.fall_in_pit();
            for (_, _, _, mut focus, _) in &mut players {
                focus.forget(entity);
            }
            commands.entity(entity).despawn();
            continue;
        }
        pos.0 = center;
        if motion.grounded && incoming > Player::LAND_SPEED {
            let gain = (incoming / (2. * Player::LAND_SPEED)).min(1.);
            commands.write_message(SpatialCue(Cue("hit_metal".into(), gain), center));
        }
        if let Some(wall) = impact {
            let at = center + wall.face * size * 0.5;
            crate::play::HitEffects::thrown_by(chassis.thrower.take()).wall_impact(
                &mut commands,
                entity,
                at,
                wall.amount,
            );
            // The damage resolver owns sparks after armor has been applied.
        }
    }
}
