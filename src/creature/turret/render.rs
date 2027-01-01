use super::*;
use crate::{
    client::PreviousPose,
    creature::view::PictureFilter,
    motion::control_phase,
    play::GunBarrel,
    vector::{Artwork, actor::Frames},
};
use avian2d::prelude::Rotation;

#[derive(Component)]
struct Part {
    source: Entity,
    layer: u8,
    frame: Option<u8>,
    track: Box<[u32]>,
}

impl Part {
    fn motion(
        &mut self,
        art: &Artwork,
        turret: &Turret,
        data: &CreatureData,
        t: f32,
    ) -> Option<(u32, u32, f32)> {
        // Frame 1 is the separate, deployed artwork. A shot starts on
        // frame 2, so interpolation cannot introduce a flash before firing.
        let (clip, last, age) = match self.layer {
            0 if turret.fold != 0 => {
                let phase = if turret.next_fold() > turret.fold {
                    control_phase(turret.phase, t).max(0.)
                } else {
                    0.
                };
                ("fold", LAST_FOLD, f32::from(turret.fold - 2) + phase)
            }
            1 if turret.recoil > 0. => {
                let recoil = data.turret_shots[&turret.variant].recoil;
                let elapsed = f32::from(recoil - 1) - turret.recoil;
                ("head", recoil, control_phase(elapsed, t).max(0.))
            }
            _ => return None,
        };
        if self.track.is_empty() {
            self.track = (2..=last)
                .map(|frame| {
                    art.centered_node(&format!(
                        "creatures/turrets/{clip}{}/{frame}",
                        turret.variant
                    ))
                })
                .collect();
        }
        let i = age as usize;
        let a = self.track[i];
        Some((a, self.track.get(i + 1).copied().unwrap_or(a), age.fract()))
    }
}

pub(crate) fn install_view(app: &mut App) {
    app.add_systems(
        Update,
        (create, freeze, draw)
            .chain()
            .run_if(resource_exists::<crate::vector::Artwork>),
    );
}

fn create(
    mut commands: Commands,
    room: Res<Room>,
    data: Res<CreatureData>,
    blend: Res<crate::client::ScreenBlend>,
    sources: Query<(Entity, &Prop, Has<Emergence>), Added<Turret>>,
) {
    for (source, prop, arriving) in &sources {
        let spec = &data.turrets[&room.objects[prop.0].id];
        let layers = if spec.body == 5 { 5 } else { 3 };
        for layer in 0..layers {
            let mut part = commands.spawn((
                Part {
                    source,
                    layer,
                    frame: None,
                    track: Box::default(),
                },
                Sprite::default(),
                Visibility::Hidden,
            ));
            if layer < 3 {
                part.insert(crate::client::TargetPart(source));
            }
            if arriving {
                part.insert(crate::creature::view::Arriving(source));
            }
            // The workshop overlay uses hard light. The two halves share
            // the particle materials and the original gradient geometry.
            if layer == 3 {
                part.insert(SpriteMaterial(blend.1.clone()));
            } else if layer == 4 {
                part.insert(SpriteMaterial(blend.0.clone()));
            }
        }
    }
}

fn freeze(
    mut commands: Commands,
    art: Res<crate::vector::Artwork>,
    images: Res<Assets<Image>>,
    room: Res<Room>,
    data: Res<CreatureData>,
    journey: Res<crate::play::Journey>,
    sources: Query<(Entity, &Turret, &Prop, &Position, &Health), Changed<Health>>,
    parts: Query<(&Part, &Sprite, &Transform, &Visibility)>,
) {
    use crate::{creature::ParticleBlend, vector::snapshot::Layer};
    for (source, turret, prop, pos, hp) in &sources {
        let Some(death) = turret.death else {
            continue;
        };
        if hp.alive()
            || matches!(
                death,
                crate::creature::Death::Physical | crate::creature::Death::Shatter
            )
        {
            continue;
        }
        let obj = &room.objects[prop.0];
        let layers = parts
            .iter()
            .filter(|(part, _, _, visible)| {
                part.source == source && **visible != Visibility::Hidden
            })
            .filter_map(|(part, sprite, pose, _)| {
                Layer::new(
                    sprite,
                    pose,
                    &images,
                    match part.layer {
                        3 => ParticleBlend::Multiply,
                        4 => ParticleBlend::Screen,
                        _ => ParticleBlend::Normal,
                    },
                )
            })
            .collect();
        if let Some(snapshot) = art.snapshot(layers, journey.tint()) {
            crate::creature::view::dissolve::mount(
                &mut commands,
                snapshot,
                death,
                pos.0,
                obj.size.into(),
                data.turrets[&obj.id].mass,
            );
        }
    }
}

type DrawPart<'a> = (
    Entity,
    &'a mut Part,
    &'a mut Sprite,
    &'a mut Transform,
    &'a mut Visibility,
    Option<&'a mut PictureFilter>,
);

fn draw(
    mut commands: Commands,
    mut frames: Frames,
    clock: Res<Time<Fixed>>,
    players: Query<(Entity, &crate::play::Focus)>,
    (art, data, room, journey): (
        Res<crate::vector::Artwork>,
        Res<CreatureData>,
        Res<Room>,
        Res<crate::play::Journey>,
    ),
    sources: Query<(
        &Turret,
        &Prop,
        &Position,
        &Health,
        Option<&Rotation>,
        Option<&PreviousPose>,
        Option<&GunBarrel>,
        Option<&crate::play::Depth>,
        Option<&crate::play::Falling>,
    )>,
    barrels: Query<(&Rotation, Option<&PreviousPose>)>,
    mut parts: Query<DrawPart<'static>>,
) {
    let tick = (clock.elapsed_secs_f64() * f64::from(REFERENCE_HZ)) as u64;
    let t = clock.overstep_fraction();
    for (entity, mut part, mut sprite, mut transform, mut visible, filtered) in &mut parts {
        let Ok((turret, prop, pos, hp, chassis, prev, barrel, depth, falling)) =
            sources.get(part.source)
        else {
            commands.entity(entity).despawn();
            continue;
        };
        let obj = &room.objects[prop.0];
        let spec = &data.turrets[&obj.id];
        let hidden = !hp.alive()
            || !obj.enabled
            || (part.layer != 0 && turret.fold != 0)
            || (part.layer == 2 && turret.state == 0 && matches!(spec.body, 0 | 2 | 5));
        let owner = players.iter().find_map(|(player, focus)| {
            (!hidden && focus.carried == Some(part.source)).then_some(player)
        });
        if let Some(owner) = owner {
            if let Some(mut filter) = filtered {
                filter.set_if_neq(PictureFilter::Grab(owner));
            } else {
                commands.entity(entity).insert(PictureFilter::Grab(owner));
            }
        } else if filtered.is_some() {
            commands.entity(entity).remove::<PictureFilter>();
        }
        let carried = owner.is_some();
        if hidden {
            visible.set_if_neq(Visibility::Hidden);
            continue;
        }
        visible.set_if_neq(Visibility::Inherited);
        let arm = part.layer == 1;
        let frame = if part.layer == 2 { turret.state } else { 0 };
        let mut offset = Vec2::ZERO;
        if let Some((a, b, phase)) = part.motion(&art, turret, &data, t) {
            let pose = frames.pair(a, b, phase, 2);
            if sprite.image != pose.image {
                sprite.image.clone_from(&pose.image);
            }
            offset = pose.offset;
            part.frame = None;
        } else if part.frame != Some(frame) {
            let key = match part.layer {
                0 => obj.id.clone(),
                1 => format!("head{}/1", turret.variant),
                3 => format!("{}/multiply", obj.id),
                4 => format!("{}/screen", obj.id),
                _ => format!("{}/{frame}", obj.id),
            };
            sprite.image = art.load(format!("creatures/turrets/{key}"));
            sprite.flip_x = !arm && spec.body == 3 && turret.home != 0.;
            part.frame = Some(frame);
        }
        sprite.color = if carried || part.layer == 3 {
            Color::WHITE
        } else {
            journey.tint()
        };
        // UnitTurret.animate rotates the whole mount about its feet. Every
        // layer shares one sample per actor frame, including during pause.
        let mut rotation = if turret.shaking() {
            let mut rng = fastrand::Rng::with_seed(tick ^ part.source.to_bits());
            Quat::from_rotation_z((rng.f32() * 6. - 3.).to_radians())
        } else {
            Quat::IDENTITY
        };
        let (center, body) =
            PreviousPose::sample(prev, pos.0, chassis.copied().unwrap_or_default(), t);
        let body_rotation = Quat::from(body);
        let mut origin = center - (body_rotation * Vec3::Y).truncate() * obj.size[1] * 0.5;
        rotation = body_rotation * rotation;
        if arm {
            origin += (rotation * spec.pivot().extend(0.)).truncate();
            // Keep the pin on the sampled base. A loose barrel's angle is
            // already in world space, independent of the chassis rotation.
            if let Some(barrel) = barrel {
                let (angle, previous) = barrels.get(barrel.entity()).unwrap();
                rotation = PreviousPose::rotation(previous, *angle, t).into();
            } else {
                rotation *= Quat::from_rotation_z(turret.display_angle(t));
            }
        }
        // UnitTurret is one clip in the Unit layer; its parts are local to it.
        let z = crate::client::unit_layer(
            prop.draw_order(&room, depth).1,
            carried,
            falling,
            usize::from(part.layer),
        );
        // Cropped recoil frames have different centers. Rotate the offset
        // around the barrel pin while the mount stays on its own origin.
        transform.translation = origin.extend(z) + rotation * offset.extend(0.);
        transform.rotation = rotation;
        transform.scale = Vec3::splat(1. / (2. * TILE));
    }
}
