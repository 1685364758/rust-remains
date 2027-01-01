//! UnitThunderHead.animate and visualStolp.osn. The child sprites inherit
//! the interpolated picture transform, so bolts stay on the moving deck.
use super::*;
use crate::vector::Artwork;

const CORE_SIZE: UVec2 = UVec2::new(164, 884);

#[derive(Component)]
pub(super) enum Lights {
    Hull {
        bolts: [Entity; 2],
        tick: u8,
        wait: u8,
        collapse: u8,
    },
    Column {
        canvas: Handle<Image>,
        live: Vec<u32>,
        spent: u32,
        previous: Option<u32>,
    },
}

pub(super) fn attach(
    commands: &mut Commands,
    art: &Artwork,
    blend: &ScreenBlend,
    parent: Entity,
    rig: Rig,
) {
    let mut child = |sprite, slot| {
        commands
            .spawn((
                ChildOf(parent),
                sprite,
                Transform::from_xyz(0., 0., slot),
                SpriteMaterial(blend.0.clone()),
            ))
            .id()
    };
    let lights = match rig {
        Rig::Thunderhead => Lights::Hull {
            bolts: std::array::from_fn(|index| {
                child(
                    Sprite {
                        color: Color::NONE,
                        ..default()
                    },
                    (index + 1) as f32,
                )
            }),
            tick: 0,
            wait: 100,
            collapse: 0,
        },
        Rig::Destr1 => {
            let canvas = art.animation_canvas(CORE_SIZE);
            child(
                Sprite {
                    image: canvas.clone(),
                    custom_size: Some(CORE_SIZE.as_vec2() / TILE),
                    ..default()
                },
                1.,
            );
            Lights::Column {
                canvas,
                live: art.track("reactor/live/"),
                spent: art.frames("reactor/spent/").next().expect("spent reactor"),
                previous: None,
            }
        }
        _ => return,
    };
    commands.entity(parent).insert(lights);
}

pub(super) fn animate(
    art: Res<Artwork>,
    fixed: Res<Time<Fixed>>,
    population: Res<opponents::Population>,
    sources: Query<(&Brain, &Health)>,
    mut pictures: Query<(&Picture, &mut Lights, &mut Sprite)>,
    mut sparks: Query<(&mut Sprite, &mut Transform), Without<Picture>>,
) {
    for (picture, mut lights, mut body) in &mut pictures {
        let Ok((brain, health)) = sources.get(picture.0) else {
            continue;
        };
        match &mut *lights {
            Lights::Column {
                canvas,
                live,
                spent,
                previous,
            } => {
                let node = if health.alive() {
                    live[usize::from(brain.emission) % live.len()]
                } else {
                    *spent
                };
                if previous.replace(node) != Some(node) {
                    art.draw_frame(canvas, node, CORE_SIZE, CORE_SIZE.as_vec2());
                }
            }
            Lights::Hull {
                bolts,
                tick,
                wait,
                collapse,
            } => {
                let elapsed = brain.emission.wrapping_sub(*tick);
                *tick = brain.emission;
                for _ in 0..elapsed {
                    *wait -= 1;
                    if *wait == 0 {
                        *wait = fastrand::u8(10..30);
                        let side = fastrand::usize(..2);
                        if let Ok((mut sprite, mut pose)) = sparks.get_mut(bolts[side]) {
                            flash(&art, &mut sprite, &mut pose, side);
                        }
                    }
                    for &entity in bolts.iter() {
                        if let Ok((mut sprite, _)) = sparks.get_mut(entity)
                            && sprite.color.alpha() > 0.
                        {
                            let opacity = sprite.color.alpha() + 0.03 - fastrand::f32() * 0.2;
                            sprite.color.set_alpha(opacity.clamp(0., 1.));
                        }
                    }
                }
                if !health.alive() {
                    // The original ramps red for ten ticks, then cools as the ship falls.
                    *collapse = collapse.saturating_add(elapsed).min(150);
                    let age =
                        (f32::from(*collapse) + control_phase(&population, &fixed)).clamp(0., 150.);
                    let red = |tick: f32| if tick > 10. { 10. - tick / 10. } else { tick };
                    let t = red(age.floor()).lerp(red(age.ceil()), age.fract());
                    let mut tint = body.color.to_srgba();
                    tint.red *= 1. + t / 15.;
                    tint.green += (1. + t / 10.) / 255.;
                    tint.blue += (1. + t / 5.) / 255.;
                    body.color = tint.into();
                }
            }
        }
    }
}

fn flash(art: &Artwork, sprite: &mut Sprite, pose: &mut Transform, side: usize) {
    let key = format!("creatures/thunder_bolt/{}", fastrand::u8(..3));
    let scale = thunder::ZOOM / TILE;
    sprite.image = art.load(&key);
    sprite.custom_size = art.canvas_size(&key).map(|size| size * scale);
    sprite.color = Color::WHITE;
    // The source billboard is 2000 x 1000, pivoted at the centre.
    pose.translation.x = ([500., 1700.][side] + 300. * (fastrand::f32() - 0.5) - 1000.) * scale;
    pose.translation.y = (500. - 666. - 30. * (fastrand::f32() - 0.5)) * scale;
    pose.rotation = Quat::from_rotation_z(std::f32::consts::TAU * fastrand::f32());
    pose.scale = Vec3::splat(0.7 + fastrand::f32() * 0.3);
}
