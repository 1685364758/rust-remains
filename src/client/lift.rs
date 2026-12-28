//! Columns, portals and independent area particle emitters.
use super::{Artwork, REFERENCE_HZ, Room, ScreenBlend, TILE};
use crate::creature::view::Fleck;
use crate::room::{AreaEmitter, AreaVisual};
use bevy::prelude::*;

pub(super) struct LiftPlugin;

impl Plugin for LiftPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, animate);
    }
}

#[derive(Component)]
enum Light {
    Source { index: usize, emission: f32 },
    Spark { velocity: f32, remaining: f32 },
}

// The screen material expects intensity in the RGB channels as well as alpha.
fn intensity(amount: f32) -> Color {
    Color::LinearRgba(LinearRgba::WHITE * amount)
}

fn animate(
    mut commands: Commands,
    room: Res<Room>,
    time: Res<Time<Virtual>>,
    (art, blend): (Res<Artwork>, Res<ScreenBlend>),
    mut particles: MessageWriter<Fleck>,
    visit: Res<crate::play::RoomVisit>,
    mut lights: Query<(Entity, &mut Light, Option<&mut Sprite>, &mut Transform)>,
) {
    if visit.is_changed() {
        for (entity, ..) in &lights {
            commands.entity(entity).despawn();
        }
        for (index, obj) in room.objects.iter().enumerate() {
            let Some(area) = &obj.area else { continue };
            if area.visual.is_none() && area.emitter.is_none() {
                continue;
            }
            let mut source = commands.spawn((
                Light::Source {
                    index,
                    emission: 0.,
                },
                Transform::from_translation(Vec2::from(obj.center).extend(5.)),
            ));
            let (key, scale) = match area.visual {
                // Area uses 100 units for the trigger bounds. Include
                // the column's blur and the portal's halo beyond those bounds.
                Some(AreaVisual::Lift) => ("area/lift", vec2(1., 1.3)),
                Some(AreaVisual::Jump) => ("area/jump", vec2(1., 1.3)),
                Some(AreaVisual::Portal) => ("area/portal", Vec2::splat(1.26)),
                Some(AreaVisual::Necr) => ("area/necr", Vec2::splat(1.26)),
                None => continue,
            };
            source.insert((
                Sprite {
                    image: art.load(key),
                    custom_size: Some(Vec2::from(obj.size) * scale),
                    color: intensity(if obj.enabled { 1. } else { 0.1 }),
                    ..default()
                },
                SpriteMaterial(blend.0.clone()),
            ));
        }
        return;
    }
    let frames = time.delta_secs() * REFERENCE_HZ;
    for (entity, mut light, sprite, mut pose) in &mut lights {
        match &mut *light {
            Light::Source { index, emission } => {
                let obj = &room.objects[*index];
                if let Some(mut sprite) = sprite {
                    sprite.color = intensity(if obj.enabled { 1. } else { 0.1 });
                }
                if !obj.enabled {
                    continue;
                }
                let Some(area) = &obj.area else { continue };
                let Some(emitter) = area.emitter else {
                    continue;
                };
                let size = Vec2::from(obj.size);
                *emission += area.density * size.x * size.y / 100. * frames;
                if *emission <= 1. {
                    continue;
                }
                let count = emission.floor() as usize;
                *emission -= count as f32;
                let sample = || {
                    Vec2::from(obj.center) + (vec2(fastrand::f32(), fastrand::f32()) - 0.5) * size
                };
                // Area.step emits within the full trigger rectangle. Share
                // the normal effect library's motion and lifetime.
                let mut emit = |name| {
                    particles.write_batch((0..count).map(|_| Fleck {
                        name,
                        position: sample(),
                    }));
                    None
                };
                let Some(image) = (match emitter {
                    AreaEmitter::Lift => Some(art.load("area/lift_spark")),
                    AreaEmitter::PurpleSpark => Some(art.load("area/purple_spark")),
                    AreaEmitter::Flame => emit("flame"),
                    AreaEmitter::DieSpark => emit("die_spark"),
                    AreaEmitter::Poison => emit("poison"),
                }) else {
                    continue;
                };
                for _ in 0..count {
                    let point = sample();
                    // Emitter.cast applies a signed spread about dy, with Y down.
                    let (velocity, remaining, extent) = if matches!(emitter, AreaEmitter::Lift) {
                        (
                            (5. + (fastrand::f32() - 0.5) * 5.) / TILE,
                            fastrand::u8(20..40) as f32,
                            Vec2::splat(9.),
                        )
                    } else {
                        (0., 40., vec2(22., 31.) * (0.3 + 0.7 * fastrand::f32()))
                    };
                    commands.spawn((
                        Light::Spark {
                            velocity,
                            remaining,
                        },
                        Sprite {
                            image: image.clone(),
                            custom_size: Some(extent / TILE),
                            ..default()
                        },
                        SpriteMaterial(blend.0.clone()),
                        Transform::from_translation(point.extend(5.1)),
                    ));
                }
            }
            Light::Spark {
                velocity,
                remaining,
            } => {
                *remaining -= frames;
                if *remaining <= 0. {
                    commands.entity(entity).despawn();
                } else {
                    pose.translation.y += *velocity * frames;
                    if *remaining < 9.
                        && let Some(mut sprite) = sprite
                    {
                        sprite.color = intensity(*remaining / 10.);
                    }
                }
            }
        }
    }
}
