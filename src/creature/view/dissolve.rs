//! Freeze the final atlas frame and dissolve it on the GPU, including vector canvases.
use super::*;
use crate::vector::{Artwork, snapshot::Layer};

const LIGHT: usize = 10;
const FADE: usize = 30;

#[derive(Clone, Copy)]
enum Tint {
    Add([u8; 3]),
    Multiply([f32; 3]),
}

#[derive(Component)]
#[require(crate::client::ViewEffect)]
pub(super) struct Dissolve {
    moving: Option<(Entity, Box<Brain>)>,
    mass: f32,
    size: Vec2,
    center: Vec2,
    offset: Vec2,
    age: f32,
    frame: usize,
    particle: &'static str,
    tint: Tint,
}

fn style(death: Death, blood: &str) -> Option<(&'static str, Tint, [u8; 3])> {
    Some(match death {
        Death::Physical => return None,
        Death::Burn => ("burn", Tint::Add([255, 100, 0]), [255, 170, 0]),
        Death::Liquid => ("plakap", Tint::Add([0, 255, 100]), [0, 255, 0]),
        Death::Magic => ("burn", Tint::Add([155, 155, 255]), [68, 68, 255]),
        Death::Freeze => ("krupa", Tint::Add([100, 100, 255]), [0, 0, 255]),
        // Unit.die calls Desintegr(4 + blood) for a destroyed body.
        Death::Shatter => match blood {
            "blood" => ("blood", Tint::Multiply([1., 0.85, 0.85]), [255, 0, 0]),
            "gblood" => ("gblood", Tint::Multiply([0.9, 1., 0.85]), [102, 204, 51]),
            "pblood" => ("pblood", Tint::Multiply([1., 0.85, 0.88]), [255, 102, 255]),
            _ => return None,
        },
    })
}

pub(in crate::creature) fn mount(
    commands: &mut Commands,
    frozen: (Sprite, Transform),
    death: Death,
    center: Vec2,
    size: Vec2,
    mass: f32,
) {
    let Some((particle, tint, glow)) = style(death, "metal") else {
        return;
    };
    commands.spawn((
        frozen,
        Visibility::Hidden,
        PictureFilter::Dissolve {
            seed: fastrand::u32(..),
            glow,
            intensity: 0.,
            transform: tint.at(0),
        },
        Dissolve {
            moving: None,
            center,
            size,
            offset: Vec2::ZERO,
            mass,
            age: 0.,
            frame: 0,
            particle,
            tint,
        },
    ));
}

pub(super) fn start(
    mut commands: Commands,
    mut hits: MessageReader<Burst>,
    (room, journey, fixed): (Res<Room>, Res<crate::play::Journey>, Res<Time<Fixed>>),
    data: Res<CreatureData>,
    creatures: Query<(&Prop, &Brain)>,
    pictures: Query<(&Picture, &Sprite, &Transform, Option<&Corpse>)>,
    attachments: Query<(&machines::Attachment, &Sprite, &Transform, &Visibility)>,
    weapons: Query<(&Carried, &Sprite, &Transform, &Visibility)>,
    art: Res<Artwork>,
    images: Res<Assets<Image>>,
) {
    for hit in hits.read() {
        let Some(death) = hit.death else {
            continue;
        };
        let Ok((prop, brain)) = creatures.get(hit.source) else {
            continue;
        };
        let species = &data.entries[&room.objects[prop.0].id];
        let Some((particle, tint, glow)) = style(death, &species.stats.blood) else {
            continue;
        };
        let Some((_, sprite, pose, corpse)) = pictures.iter().find(|(p, ..)| p.0 == hit.source)
        else {
            continue;
        };
        // Keep the last drawn pose, including the pivot, mirror and hero scale.
        // A unit killed on its first tick has not populated the sprite yet.
        let mut frozen = sprite.clone();
        let mut transform = *pose;
        if frozen.rect.is_none() {
            frozen.image = art.load(format!("creatures/{}", room.objects[prop.0].id));
            let sample = corpse.map_or_else(
                || species.clips[&brain.clip].frames[brain.pose_frame(species)],
                |pose| pose.sample(species, fixed.elapsed_secs_f64()),
            );
            let facing = brain.look_direction();
            let frame = sample.placement(facing);
            frame.apply(&mut frozen);
            frozen.flip_x = facing < 0.;
            transform.translation = (hit.center + frame.offset - Vec2::Y * hit.size.y * 0.5)
                .extend(super::creature_layer(species.stats.rig, false, prop.0, 0));
        }
        frozen.color = brain.unit_tint(journey.tint(), false);
        // Freeze structural artwork only. Trails, shields and magic retain their own lifetime.
        let mut layers = Vec::new();
        for (part, sprite, pose, visible) in &attachments {
            if part.source == hit.source
                && !part.field
                && *visible != Visibility::Hidden
                && let Some(layer) = Layer::new(sprite, pose, &images, ParticleBlend::Normal)
            {
                layers.push(layer);
            }
        }
        for (item, sprite, pose, visible) in &weapons {
            if item.source == hit.source
                && matches!(item.part, WeaponPart::Mounted | WeaponPart::Club)
                && *visible != Visibility::Hidden
                && let Some(layer) = Layer::new(sprite, pose, &images, ParticleBlend::Normal)
            {
                layers.push(layer);
            }
        }
        let hero = brain.level.hero;
        if (!layers.is_empty() || hero != 0)
            && let Some(body) = Layer::new(&frozen, &transform, &images, ParticleBlend::Normal)
        {
            layers.insert(0, body);
            if hero != 0 {
                let offset = crate::client::FlashSprites::ELITE[usize::from(hero - 1)] / 255.;
                for layer in &mut layers {
                    layer.offset = offset;
                }
            }
            if let Some(snapshot) = art.snapshot(layers, frozen.color) {
                (frozen, transform) = snapshot;
            }
        }
        commands.spawn((
            frozen,
            transform,
            Visibility::Hidden,
            PictureFilter::Dissolve {
                seed: fastrand::u32(..),
                glow,
                intensity: 0.,
                transform: tint.at(0),
            },
            Dissolve {
                mass: species.stats.mass,
                // Unit.die stops walking but keeps the impulse, gravity and ground.
                moving: Some((
                    hit.source,
                    Box::new(Brain {
                        velocity: brain.velocity,
                        facing: brain.look_direction(),
                        immersion: brain.immersion,
                        ground: brain.ground,
                        slope: brain.slope,
                        ..default()
                    }),
                )),
                center: hit.center,
                size: hit.size,
                offset: transform.translation.truncate() - hit.center,
                age: 0.,
                frame: 0,
                particle,
                tint,
            },
        ));
    }
}

impl Tint {
    fn at(self, frame: usize) -> Vec4 {
        let light = frame.min(LIGHT) as f32;
        let remaining = (LIGHT + FADE - frame).min(FADE) as f32 / FADE as f32;
        match self {
            Self::Add(rgb) => (Vec3::from_array(rgb.map(f32::from))
                * (light / (255. * LIGHT as f32)))
                .extend(remaining),
            Self::Multiply(rgb) => {
                Vec3::from_array(rgb.map(|x| x.powi(light as i32))).extend(-remaining)
            }
        }
    }
}

pub(super) fn step(
    mut commands: Commands,
    (time, room, data): (Res<Time>, Res<Room>, Res<CreatureData>),
    mut particles: MessageWriter<Fleck>,
    sources: Query<&Prop, With<Brain>>,
    mut bodies: Query<(Entity, &mut Dissolve, &mut PictureFilter, &mut Transform)>,
) {
    for (entity, mut body, mut filter, mut transform) in &mut bodies {
        let body = &mut *body;
        let size = body.size;
        let frame = 1 + body.age as usize;
        let phase = body.age.fract();
        body.age += time.delta_secs() * REFERENCE_HZ;
        // Emit every crossed reference frame, even on a slow render frame.
        while body.frame < frame.min(LIGHT + FADE) {
            body.frame += 1;
            if let Some((source, motion)) = &mut body.moving {
                let Ok(prop) = sources.get(*source) else {
                    commands.entity(entity).despawn();
                    break;
                };
                let stats = &data.entries[&room.objects[prop.0].id].stats;
                let physics = Body {
                    room: &room,
                    size,
                    feet: body.center - Vec2::Y * size.y * 0.5,
                    wet: room.wet(body.center + Vec2::Y * size.y * 0.25),
                    lifted: false,
                };
                motion.previous = body.center;
                body.center = motion
                    .integrate_body(stats, &physics, REFERENCE_HZ.recip())
                    .0;
                let wet = room.wet(body.center + Vec2::Y * size.y * 0.25);
                if wet != motion.immersed() {
                    // Unit.die clears plaKap, leaving only high-speed splashes.
                    motion.immersion = if wet {
                        Immersion::Swimming
                    } else {
                        Immersion::Dry
                    };
                    let feet = body.center - Vec2::Y * size.y * 0.5;
                    let vy = motion.velocity.y;
                    if vy.abs() > 8. * SPEED {
                        commands.write_message(MotionEvent::unit_splash(
                            feet,
                            size.y,
                            vy,
                            stats.mass / 50.,
                        ));
                    }
                    if vy < -5. * SPEED {
                        commands.write_message(SpatialCue(
                            Cue("fall_item_water".into(), -vy / (10. * SPEED)),
                            feet,
                        ));
                    }
                }
            }
            if body.frame > LIGHT && fastrand::f32() < body.mass * 4. / 50. {
                // Both keys in Desintegr.step are rx. The second one wins.
                particles.write(Fleck {
                    name: body.particle,
                    position: body.center + Vec2::X * ((fastrand::f32() - 0.5) * size.y * 0.5),
                });
            }
        }
        if frame >= LIGHT + FADE {
            commands.entity(entity).despawn();
            continue;
        }
        if let Some((_, motion)) = &body.moving {
            let center = motion.display_center(body.center, phase);
            transform.translation = (center + body.offset).extend(transform.translation.z);
        }
        if let PictureFilter::Dissolve {
            transform,
            intensity,
            ..
        } = &mut *filter
        {
            *intensity = ((frame as f32 + phase) / LIGHT as f32).min(1.);
            *transform = body.tint.at(frame).lerp(body.tint.at(frame + 1), phase);
        }
    }
}

#[test]
fn dissolve_keeps_its_tint_as_coverage_falls() {
    for tint in [Tint::Add([0, 255, 100]), Tint::Multiply([1., 0.85, 0.85])] {
        assert_eq!(tint.at(LIGHT).w.abs(), 1.);
        assert_eq!(tint.at(LIGHT + FADE / 2).w.abs(), 0.5);
        assert_eq!(
            tint.at(LIGHT).truncate(),
            tint.at(LIGHT + FADE / 2).truncate()
        );
        assert_eq!(tint.at(LIGHT + FADE).w, 0.);
    }
}

#[test]
#[ignore = "requires compiled creature data"]
fn scorpion_dissolve_stops_at_a_wall_after_combined_impulses() {
    let data = &crate::content::CREATURES;
    let stats = &data.entries["scorp1"].stats;
    let mut room = crate::creature::tests::arena();
    for row in 1..5 {
        room.tiles[8 * row + 4].solid = true;
    }
    let size = vec2(stats.sit_x, stats.sit_y) / TILE;
    let mut motion = Brain::default();
    motion.direct_hit(0., Vec2::NEG_Y * REFERENCE_HZ);
    motion.direct_hit(0., Vec2::X * 3. * REFERENCE_HZ);
    let mut feet = vec2(2., 2.);
    for _ in 0..LIGHT + FADE {
        let body = Body {
            room: &room,
            size,
            feet,
            wet: false,
            lifted: false,
        };
        let (center, _) = motion.integrate_body(stats, &body, REFERENCE_HZ.recip());
        assert!(center.x + size.x * 0.5 <= 4.);
        feet = Brain::feet_at(center, size);
    }
}
