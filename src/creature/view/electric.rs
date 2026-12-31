//! flMoln.len and vismoln1.len resolve to the same four vector shapes.
//! The emitter moves a separate endpoint flare. The fixed column instead
//! tapers the bolt over frames 3..=8 and stops on its closed frame.
use super::*;

#[derive(Component)]
#[require(crate::play::Terrain)]
pub(super) struct Bolt {
    source: ElectricArc,
    age: f32,
}

pub(super) fn spawn(
    mut commands: Commands,
    mut events: MessageReader<ElectricArc>,
    art: Res<crate::vector::Artwork>,
) {
    for &source in events.read() {
        if let ElectricArc::Contact { from, to } = source {
            commands.write_message(Fleck {
                name: "moln_fl",
                position: to,
            });
            if from.distance_squared(to) < f32::EPSILON {
                continue;
            }
        }
        commands.spawn((
            Bolt { source, age: 0. },
            Sprite {
                image: art.load("creatures/moln_len"),
                color: Color::NONE,
                ..default()
            },
            PictureFilter::Material,
        ));
    }
}

pub(super) fn advance(
    mut commands: Commands,
    mut bolts: Query<(
        Entity,
        &mut Bolt,
        &mut Sprite,
        &mut Transform,
        &mut PictureFilter,
    )>,
    data: Res<CreatureData>,
    time: Res<Time>,
) {
    let line = &data.effects["moln_len"];
    for (entity, mut bolt, mut sprite, mut pose, mut filter) in &mut bolts {
        let frame = bolt.age.floor();
        let screen = matches!(bolt.source, ElectricArc::Contact { .. });
        if frame >= if screen { line.minliv } else { 6. } {
            commands.entity(entity).despawn();
            continue;
        }
        let (origin, angle, scale, alpha) = match bolt.source {
            ElectricArc::Contact { from, to } => {
                // Emitter.cast rotates len around its local registration,
                // stretching only the longitudinal axis to the contact.
                let delta = to - from;
                let width = (line.w as f32 - 2.) * line.scale / TILE;
                (
                    from + vec2(1.8, 1.95) / TILE,
                    delta.to_angle(),
                    vec2(delta.length() / width, 1.),
                    1.,
                )
            }
            ElectricArc::Column { center, height } => {
                // Authored 120px column: root y=-116.7, rotated +90 in
                // Flash coordinates. Six tweened samples shrink to 29.45%.
                let top = center + vec2(0.55 / TILE, height * 0.5 - 3.3 / TILE);
                let phase = bolt.age.min(5.);
                (
                    top,
                    -std::f32::consts::FRAC_PI_2,
                    vec2(1.13513, 1. - 0.1411 * phase),
                    1. - 0.16 * phase,
                )
            }
        };
        let size = vec2(line.w as f32, line.h as f32);
        let offset = vec2(size.x * 0.5 - line.ax, line.ay - size.y * 0.5);
        let factor = scale * (line.scale / TILE);
        sprite.rect = Some(line.cell(frame as u32 % line.count));
        sprite.custom_size = Some(size * factor);
        pose.rotation = Quat::from_rotation_z(angle);
        pose.translation = origin.extend(4.5) + pose.rotation * (offset * factor).extend(0.);
        filter.set_if_neq(PictureFilter::Arc { alpha, screen });
        bolt.age += time.delta_secs() * REFERENCE_HZ;
    }
}
