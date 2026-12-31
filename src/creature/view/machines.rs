//! Rotating attachments use the body interpolation clock, with independent
//! atlas playback for aiming and the guardian's field.
use super::*;
use crate::vector::{Artwork, actor::Frames};

#[derive(Component)]
pub(super) struct Attachment {
    pub(super) source: Entity,
    pub(super) field: bool,
    model: Option<usize>,
}

pub(super) fn attach(
    commands: &mut Commands,
    source: Entity,
    stats: &Stats,
    arriving: bool,
    blend: &ScreenBlend,
) {
    let rig = stats.rig;
    if stats.arm.is_empty()
        && !matches!(
            rig,
            Rig::Eqd
                | Rig::Sentinel
                | Rig::Bossultra
                | Rig::Merc
                | Rig::Alicorn
                | Rig::Bossalicorn
                | Rig::Dron
                | Rig::Dront
                | Rig::Ttur
                | Rig::Bossdron
        )
    {
        return;
    }
    commands.entity(source).insert(PreviousAim::default());
    for field in [false, true].into_iter().take(
        1 + usize::from(matches!(
            rig,
            Rig::Bossultra | Rig::Alicorn | Rig::Bossalicorn
        )),
    ) {
        let mut part = commands.spawn((
            Attachment {
                source,
                field,
                model: None,
            },
            Sprite::default(),
            Visibility::Hidden,
        ));
        if rig == Rig::Dron {
            part.insert(SpriteMaterial(blend.0.clone()));
        } else if rig == Rig::Bossdron {
            part.insert(PictureFilter::Discharge);
        } else if arriving {
            part.insert(Arriving(source));
        }
    }
}

pub(super) fn draw(
    mut commands: Commands,
    (room, journey, fixed): (Res<Room>, Res<crate::play::Journey>, Res<Time<Fixed>>),
    (art, data): (Res<Artwork>, Res<CreatureData>),
    focus: Res<crate::play::Focus>,
    senses: Query<&Senses, With<Player>>,
    actors: Query<(
        &Prop,
        &Position,
        &Brain,
        &Health,
        &PreviousAim,
        Option<&thunder::Gun>,
        Option<&crate::play::Depth>,
    )>,
    mut parts: Query<(
        Entity,
        &mut Attachment,
        &mut Sprite,
        &mut Transform,
        &mut Visibility,
    )>,
) {
    let phase = control_phase(&senses, &fixed);
    let t = fixed.overstep_fraction();
    for (entity, mut part, mut sprite, mut pose, mut visible) in &mut parts {
        let Ok((prop, position, brain, hp, prev, deck_gun, depth)) = actors.get(part.source) else {
            commands.entity(entity).despawn();
            continue;
        };
        if !hp.alive() {
            commands.entity(entity).despawn();
            continue;
        }
        let obj = &room.objects[prop.0];
        let species = &data.entries[&obj.id];
        // UnitMerc adds the arm after the separate weapon. A shield is
        // another child of this actor, above its ordinary attachments.
        let carried = focus.carried == Some(part.source);
        let z = creature_layer(
            species.stats.rig,
            carried,
            prop.draw_order(&room, depth).1,
            if part.field { 4 } else { 3 },
        );
        let feet = brain.display_center(position.0, t) - Vec2::Y * obj.size[1] * 0.5;
        let mut facing = brain.look_direction();
        if let Some(drone) = &brain.drone
            && species.stats.rig != Rig::Dront
        {
            let signal = &drone.flash;
            if signal.alpha == 0. {
                visible.set_if_neq(Visibility::Hidden);
                continue;
            }
            if part.model.is_none() {
                sprite.image = art.load(format!("creatures/{}", obj.id));
                part.model = Some(0);
            }
            let clip = &species.clips[&Clip::Signal];
            let sample = clip.frames[signal.index];
            let [mx, my] = clip.mounts[signal.index];
            let pivot = vec2(mx * facing, my) / TILE;
            let frame = sample.placement(facing);
            frame.update(&mut sprite);
            let offset = frame.offset;
            sprite.flip_x = facing < 0.;
            // The large form is composited by the filtered picture pass.
            sprite.color = if brain.mega_drone() {
                Color::NONE
            } else {
                Color::LinearRgba(LinearRgba::WHITE * signal.alpha)
            };
            let pos = feet + pivot + brain.collapse_shake().unwrap_or_default();
            pose.rotation = Quat::from_rotation_z(signal.angle);
            pose.translation = pos.extend(z) + pose.rotation * (offset - pivot).extend(0.);
            visible.set_if_neq(Visibility::Inherited);
            continue;
        }
        if brain.collapsing() {
            visible.set_if_neq(Visibility::Hidden);
            continue;
        }
        let mut alpha = brain.veil.alpha();
        let target = prev.target(brain, phase);
        let (variant, name, pivot, angle, scale, frame) = if !species.stats.arm.is_empty() {
            let mount = prev.mount(brain, species, feet, target, t);
            (
                0,
                species.stats.arm.as_str(),
                mount.joint,
                mount.angle,
                1.,
                u32::from(brain.combat.arm_frame),
            )
        } else if let Some(moon) = &brain.moon {
            if part.field {
                let frame = u32::from(moon.field_frame);
                if frame >= data.effects["visShit3"].count {
                    visible.set_if_neq(Visibility::Hidden);
                    continue;
                }
                (0, "visShit3", feet + Vec2::Y * (50. / TILE), 0., 1.5, frame)
            } else {
                let Some(index) = brain.projectile.filter(|_| moon.cast_frame > 0) else {
                    visible.set_if_neq(Visibility::Hidden);
                    continue;
                };
                let spec = &species.projectiles[index];
                let mount = brain.mount_pose(species, feet);
                let frame = u32::from(moon.cast_frame).min(data.effects[&spec.mount].count - 1);
                let direction = moon.cast_direction;
                facing = direction.x.signum();
                (
                    index,
                    spec.mount.as_str(),
                    mount.joint,
                    facing * direction.y.atan2(direction.x.abs()),
                    1.,
                    frame,
                )
            }
        } else if species.stats.rig == Rig::Alicorn && part.field {
            let Some((name, age)) = brain.wings.as_ref().and_then(|w| w.shield()) else {
                visible.set_if_neq(Visibility::Hidden);
                continue;
            };
            (
                0,
                name,
                feet + Vec2::Y * (50. / TILE),
                0.,
                1.5,
                u32::from(age.saturating_sub(1)),
            )
        } else if species.stats.rig == Rig::Alicorn {
            // The spell is a separate weapon. Only the shield inherits the cloak.
            alpha = 1.;
            let warmup = species.projectiles[0].warmup;
            let Some(ticks) = warmup
                .checked_sub(brain.combat.windup)
                .filter(|&n| n < warmup)
            else {
                visible.set_if_neq(Visibility::Hidden);
                continue;
            };
            let mount = prev.mount(brain, species, feet, target, t);
            (
                0,
                "visalilight",
                mount.joint,
                mount.angle,
                1.,
                u32::from(ticks),
            )
        } else if part.field {
            let Some(state) = brain.ultra.as_ref().filter(|s| s.field_frame > 0) else {
                visible.set_if_neq(Visibility::Hidden);
                continue;
            };
            (
                0,
                "visShit",
                feet + Vec2::Y * (70. / TILE),
                0.,
                1.7,
                u32::from(state.field_frame - 1),
            )
        } else {
            let Some(index) = brain.projectile else {
                continue;
            };
            let spec = &species.projectiles[index];
            let pivot = species.stats.rig.mount_origin(feet, obj.size[1]);
            let barrel = barrel(brain, deck_gun);
            let aim = barrel.or_else(|| brain.ultra.as_ref().map(|guard| guard.stream_aim));
            let delta = match prev.barrel.segment(aim, phase) {
                (Some(from), Some(to), t)
                    if !prev.snap(brain) && from.x.signum() == to.x.signum() =>
                {
                    from.lerp(to, t)
                }
                _ => aim.unwrap_or(target - pivot),
            };
            if aim.is_some() {
                facing = delta.x.signum();
            }
            let angle = if brain.tracking || aim.is_some() {
                facing * delta.y.atan2(delta.x.abs())
            } else {
                0.
            };
            let frame = if brain.combat.recovery == 0 {
                0
            } else {
                // A barrel advances its cooldown on the release frame.
                u32::from(barrel.is_none())
                    + u32::from(spec.delay.saturating_sub(brain.combat.recovery))
            };
            (index, spec.mount.as_str(), pivot, angle, 1., frame)
        };
        if part.model != Some(variant) {
            sprite.image = art.load(format!("creatures/{name}"));
            part.model = Some(variant);
        }
        let fx = &data.effects[name];
        let size = vec2(fx.w as f32, fx.h as f32);
        let offset = vec2((size.x * 0.5 - fx.ax) * facing, fx.ay - size.y * 0.5);
        let scale = scale * fx.scale / TILE;
        let cell = if part.field {
            frame.min(fx.count - 1)
        } else {
            frame % fx.count
        };
        sprite.rect = Some(fx.cell(cell));
        sprite.custom_size = Some(size * scale);
        sprite.flip_x = facing < 0.;
        sprite.color = if part.field || carried {
            Color::WHITE
        } else {
            journey.tint()
        }
        .with_alpha(alpha);
        pose.rotation = Quat::from_rotation_z(angle);
        pose.translation = pivot.extend(z) + pose.rotation * (offset * scale).extend(0.);
        visible.set_if_neq(Visibility::Inherited);
    }
}

#[derive(Component)]
#[require(crate::play::Terrain)]
pub(super) struct Sequence {
    feet: Vec2,
    start: f64,
    blast: Vec<u32>,
}

pub(super) fn finish(
    mut commands: Commands,
    (room, clock): (Res<Room>, Res<Time>),
    // Blasts play once. Only overlapping bursts reuse recent poses.
    (art, mut frames): (Res<Artwork>, Frames<16>),
    (mut events, mut waves): (MessageReader<Burst>, MessageReader<ghoul::Wave>),
    mut flashes: MessageReader<Flash>,
    camera: Single<&Projection, With<Camera2d>>,
    window: Single<&Window, With<bevy::window::PrimaryWindow>>,
    actors: Query<&Prop, With<Brain>>,
    mut parts: Query<(Entity, &Sequence, &mut Sprite, &mut Transform)>,
) {
    let now = clock.elapsed_secs_f64();
    let mut spawn = |feet: Vec2, name: &str| {
        commands.spawn((
            Sequence {
                feet,
                start: now,
                blast: art.track(&format!("creatures/{name}/")),
            },
            Sprite {
                custom_size: Some(Vec2::ZERO),
                ..default()
            },
            Transform::from_translation(feet.extend(4.5)),
        ));
    };
    for flash in flashes.read() {
        spawn(flash.1, flash.0);
    }
    for wave in waves.read() {
        spawn(wave.center, "radioblast");
    }
    for event in events.read().filter(|e| e.death.is_some()) {
        if let Ok(prop) = actors.get(event.source)
            && matches!(room.objects[prop.0].id.as_str(), "bossultra" | "bossdron")
        {
            spawn(event.center - Vec2::Y * event.size.y * 0.5, "baleblast");
        }
    }
    if parts.is_empty() {
        frames.clear();
        return;
    }
    // These full-screen clips share the pose cache. Match device pixels
    // without supersampling an entire blast at the small actor's density.
    let density = match camera.into_inner() {
        Projection::Orthographic(p) if p.scale > 0. => (window.scale_factor() / (p.scale * TILE))
            .ceil()
            .clamp(1., 4.) as u32,
        _ => 1,
    };
    for (entity, state, mut sprite, mut pose) in &mut parts {
        let age = ((now - state.start) * f64::from(REFERENCE_HZ)) as f32;
        let i = age as usize;
        let Some(&node) = state.blast.get(i) else {
            commands.entity(entity).despawn();
            continue;
        };
        let next = state.blast.get(i + 1).copied().unwrap_or(node);
        let frame = frames.pair(node, next, age.fract(), density);
        sprite.image = frame.image.clone();
        sprite.custom_size = Some(frame.size);
        pose.translation = (state.feet + frame.offset).extend(4.5);
    }
}

#[test]
#[ignore = "requires compiled vector tracks and creature poses"]
fn boss_poses_stop_at_their_script_cues_and_bursts_keep_individual_frames() {
    let data = &crate::content::CREATURES;
    let clips = &data.entries["bossnecr"].clips;
    assert_eq!(clips[&Clip::Stay].frames.len(), 1);
    assert_eq!(clips[&Clip::Stay].repeat, -1);
    assert_eq!(clips[&Clip::Trot].repeat, 1);
    assert_eq!(clips[&Clip::Die].frames.len(), 20);

    let art = &crate::content::VECTOR;
    for (effect, length) in [
        ("bloodblast", 30),
        ("bloodblast2", 120),
        ("necrblast", 30),
        ("necrblast2", 120),
        ("necrblast3", 30),
        ("radioblast", 30),
        ("baleblast", 30),
        ("sparkleexpl", 25),
    ] {
        assert!(!data.effects.contains_key(effect));
        let frame = |i| art.roots[&format!("creatures/{effect}/{i:03}")];
        let mut scene = vello::Scene::new();
        let mut moving = false;
        for i in 1..=length {
            let a = frame(i);
            let sample = art.cycle_sample(a, frame((i + 1).min(length)), 0.5);
            moving |= sample != a.into();
            scene.reset();
            art.pose(sample)
                .draw(art, &mut scene, vello::kurbo::Affine::IDENTITY, &default());
        }
        assert!(moving, "{effect}");
    }
}
