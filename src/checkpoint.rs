//! Presentation of vischeckpoint.osn. Activation and the saved position belong
//! to the fixed-step game, so room entry never replays a completed animation.
use crate::{
    client::FlashSprites,
    play::{Journey, Prop},
    room::{Object, REFERENCE_HZ, Room, TILE},
    vector::Artwork,
};
use bevy::prelude::*;

pub struct CheckpointPlugin;

impl Plugin for CheckpointPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (attach, animate, return_light).chain());
    }
}

// Source frame numbers. cp_open_676 stops on the first and last frames.
const CLOSED: usize = 1;
const REOPEN: usize = 26;
const OPEN: usize = 45;
const SECURITY: &str = "room/checkpoint_lock";

#[derive(Component)]
struct Checkpoint {
    frame: f32,
    security: Option<Entity>,
    light: Option<Entity>,
}

/// CheckPoint.step hides the lock panel as soon as the last obstacle
/// is gone, even if the player disarmed it from outside the trigger.
fn security_frame(object: &Object) -> Option<usize> {
    if object.opened {
        return None;
    }
    if let Some(trap) = object.active_trap() {
        return Some(if trap.alarm { 5 } else { 4 });
    }
    if object.lock.level <= 0 {
        return None;
    }
    match object.lock.kind {
        1 => Some(1),
        2 => Some(2),
        5 => Some(3),
        _ => None,
    }
}

fn rest_frame(object: &Object, journey: &Journey) -> usize {
    if !object.opened {
        return CLOSED;
    }
    if object.checkpoint_is_old(journey) {
        REOPEN
    } else {
        OPEN
    }
}

fn rect(frame: usize, size: Vec2, columns: usize) -> Rect {
    let index = frame - 1;
    let dimensions = size * (2. * TILE);
    let origin = vec2((index % columns) as f32, (index / columns) as f32) * dimensions;
    Rect::from_corners(origin, origin + dimensions)
}

fn attach(
    mut commands: Commands,
    server: Res<Artwork>,
    room: Res<Room>,
    journey: Res<Journey>,
    props: Query<(Entity, &Prop), Added<Prop>>,
) {
    for (entity, prop) in &props {
        let object = &room.objects[prop.0];
        if !object.visible_checkpoint() {
            continue;
        }
        let frame = rest_frame(object, &journey);
        let size = Vec2::from(object.size) + Vec2::splat(2. / TILE);
        let security = security_frame(object).map(|frame| {
            let size = server
                .canvas_size(SECURITY)
                .expect("missing checkpoint lock")
                / vec2(5., 1.)
                / (2. * TILE);
            commands
                .spawn((
                    ChildOf(entity),
                    Sprite {
                        image: server.load(SECURITY),
                        rect: Some(rect(frame, size, 5)),
                        custom_size: Some(size),
                        color: journey.tint(),
                        ..default()
                    },
                    Transform::from_xyz(0., 0., 0.02),
                ))
                .id()
        });
        commands.entity(entity).insert((
            Checkpoint {
                security,
                light: None,
                frame: frame as f32,
            },
            Sprite {
                image: server.load("room/checkpoint"),
                rect: Some(rect(frame, size, 9)),
                custom_size: Some(size),
                color: journey.tint(),
                ..default()
            },
            Transform::from_translation(Vec2::from(object.center).extend(2.)),
        ));
    }
}

fn animate(
    mut commands: Commands,
    room: Res<Room>,
    journey: Res<Journey>,
    time: Res<Time<Virtual>>,
    mut checkpoints: Query<(&Prop, &mut Checkpoint, &mut Sprite)>,
) {
    for (prop, mut clip, mut sprite) in &mut checkpoints {
        let object = &room.objects[prop.0];
        if security_frame(object).is_none()
            && let Some(panel) = clip.security.take()
        {
            commands.entity(panel).despawn();
        }
        let target = rest_frame(object, &journey);
        let frame = if target == OPEN {
            (clip.frame + time.delta_secs() * REFERENCE_HZ).min(OPEN as f32)
        } else {
            target as f32
        };
        if frame as usize != clip.frame as usize {
            sprite.rect = Some(rect(frame as usize, sprite.custom_size.unwrap(), 9));
        }
        if frame != clip.frame {
            clip.frame = frame;
        }
    }
}

// vischeckpoint.fiol frame 1 is empty. Frames 2..25 tween the same image.
// Already active terminals enter on frame 25, without replaying the activation.
#[derive(Component)]
struct ReturnLight(f32);

fn return_light(
    mut commands: Commands,
    room: Res<Room>,
    journey: Res<Journey>,
    time: Res<Time<Virtual>>,
    (art, flash): (Res<Artwork>, Res<FlashSprites>),
    mut points: Query<(Entity, &Prop, &mut Checkpoint)>,
    mut lights: Query<(&mut ReturnLight, &mut Sprite, &mut Transform)>,
) {
    for (entity, prop, mut clip) in &mut points {
        let obj = &room.objects[prop.0];
        if obj.checkpoint_destination(&journey).is_none() {
            if let Some(light) = clip.light.take() {
                commands.entity(light).despawn();
            }
            continue;
        }
        if let Some(id) = clip.light {
            if let Ok((mut frame, mut sprite, mut pose)) = lights.get_mut(id)
                && frame.0 < 25.
            {
                frame.0 = (frame.0 + time.delta_secs() * REFERENCE_HZ).min(25.);
                (sprite.color, *pose) = light_pose(frame.0, journey.tint());
            }
        } else {
            let frame = if clip.frame >= OPEN as f32 { 25. } else { 1. };
            let (color, pose) = light_pose(frame, journey.tint());
            clip.light = Some(
                commands
                    .spawn((
                        ChildOf(entity),
                        ReturnLight(frame),
                        // vischeckpoint.fiol uses Flash's Screen blend over the terminal.
                        SpriteMaterial(flash.screen.clone()),
                        Sprite {
                            image: art.load("room/checkpoint_return"),
                            custom_size: Some(vec2(74., 229.) / TILE),
                            color,
                            ..default()
                        },
                        pose,
                    ))
                    .id(),
            );
        }
    }
}

fn light_pose(frame: f32, tint: Color) -> (Color, Transform) {
    let t = ((frame - 2.) / 23.).clamp(0., 1.);
    let alpha = if frame < 2. {
        0.
    } else {
        (26. + 107. * t) / 256.
    };
    let scale = vec2(0.8, 0.28704834).lerp(Vec2::ONE, t);
    let center = vec2(-0.45 * scale.x, 13.95 + 9.5 - 9. * t + 0.5 * scale.y);
    (
        tint.with_alpha(alpha),
        Transform::from_translation((center / TILE).extend(0.03)).with_scale(scale.extend(1.)),
    )
}
