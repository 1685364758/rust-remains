use super::*;
use crate::client::ViewOf;
use crate::vector::{Artwork, PoseCanvas};

pub(super) fn blast(commands: &mut Commands, origin: Vec2) {
    commands.spawn((
        crate::client::scene::ViewEffect,
        Sprite::default(),
        Overlay::new(Kind::Blast { origin }),
    ));
}

pub(in crate::play) fn install(app: &mut App) {
    app.add_systems(
        Update,
        (setup, draw).chain().run_if(resource_exists::<Artwork>),
    );
}

#[derive(Clone, Copy)]
enum Kind {
    Shield { dark: bool },
    Fetter,
    Crystal,
    Inhibitor,
    Blast { origin: Vec2 },
}

#[derive(Component)]
struct Overlay {
    kind: Kind,
    age: f32,
    frame: f32,
    canvas: Option<PoseCanvas>,
}

impl Overlay {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            age: 0.,
            frame: 0.,
            canvas: None,
        }
    }
}

#[derive(Component, Default)]
struct ShieldArt(Option<PoseCanvas>);

fn setup(
    mut commands: Commands,
    flash: Option<Res<crate::client::FlashSprites>>,
    players: Query<Entity, Added<crate::client::AvatarView>>,
) {
    for owner in &players {
        commands.entity(owner).insert(ShieldArt::default());
        if let Some(flash) = &flash {
            for (pass, handle) in flash.hard_light.iter().enumerate() {
                commands.spawn((
                    ViewOf(owner),
                    Overlay::new(Kind::Shield { dark: pass == 0 }),
                    Sprite::default(),
                    SpriteMaterial(handle.clone()),
                    Visibility::Hidden,
                ));
            }
        }
        for kind in [Kind::Crystal, Kind::Inhibitor, Kind::Fetter] {
            commands.spawn((
                ViewOf(owner),
                Overlay::new(kind),
                Sprite::default(),
                Visibility::Hidden,
            ));
        }
    }
}

type Layer<'a> = (
    Entity,
    Option<&'a ViewOf>,
    &'a mut Overlay,
    &'a mut Sprite,
    &'a mut Transform,
    &'a mut Visibility,
);

fn draw(
    mut commands: Commands,
    (clock, fixed): (Res<Time>, Res<Time<Fixed>>),
    art: Res<Artwork>,
    data: Res<crate::pip_data::PipData>,
    story: Res<StoryState>,
    mut players: Query<(&Player, &Vitals, &crate::play::PlayerId, &mut ShieldArt)>,
    mut layers: Query<Layer>,
) {
    let t = fixed.overstep_fraction();
    for (entity, owner, mut layer, mut sprite, mut pose, mut visible) in &mut layers {
        let age = layer.age;
        let mut shield_canvas = None;
        let (clip, frame, origin, scale, z) = if let Kind::Blast { origin } = layer.kind {
            if age >= 7. {
                commands.entity(entity).despawn();
                continue;
            }
            ("blast", age.min(6.) + 1., origin, 1., 7.1)
        } else {
            let (actor, stats, &id, drawing) = players.get_mut(owner.unwrap().0).unwrap();
            let feet = actor.previous.lerp(actor.feet, t);
            let center = feet + Vec2::Y * (40. / TILE);
            let avatar = crate::client::AvatarLayers::new(actor, &story, id);
            let shield = &stats.spells;
            // VisualPlayer draws the inhibitor behind the body. The other
            // attached effects follow the horn in a stable display order.
            match layer.kind {
                Kind::Shield { dark } if shield.shield > 0. => {
                    shield_canvas = Some(&mut drawing.into_inner().0);
                    sprite.flip_x = actor.facing < 0;
                    (
                        "shield",
                        age.min(19.) + 1.,
                        center,
                        0.5,
                        avatar.shield(dark),
                    )
                }
                Kind::Fetter if let Some(pin) = actor.fetter => {
                    let start = feet + Vec2::Y * (30. / TILE);
                    let delta = pin - start;
                    pose.rotation = Quat::from_rotation_z(delta.to_angle());
                    pose.scale.x = delta.length() * TILE / 100.;
                    ("fetter", 1., start, 0.5, avatar.fetter())
                }
                Kind::Inhibitor
                    if let Some(effect) =
                        stats.effects.iter().find(|effect| effect.id == "inhibitor") =>
                {
                    // Follow the effect's lifetime through a refresh or reload.
                    let elapsed = data.timed_effects["inhibitor"].seconds - effect.seconds;
                    let frame =
                        crate::motion::control_phase(elapsed * REFERENCE_HZ, t).clamp(0., 29.) + 1.;
                    (
                        "inhibitor",
                        frame,
                        feet + vec2(-1., 32.5) / TILE,
                        1.54 * 0.5,
                        avatar.inhibitor(),
                    )
                }
                Kind::Crystal if shield.crystal > 0. => {
                    let remaining = shield.crystal * REFERENCE_HZ;
                    // UnitPlayer.actions starts the release on t_cryst == 4.
                    let frame = if remaining <= 4. {
                        14. - remaining.ceil()
                    } else {
                        age.floor().min(4.) + 1.
                    };
                    sprite.flip_x = actor.facing < 0;
                    ("crystal", frame, center, 0.5, avatar.crystal())
                }
                _ => {
                    visible.set_if_neq(Visibility::Hidden);
                    layer.age = 0.;
                    continue;
                }
            }
        };
        layer.age += clock.delta_secs() * REFERENCE_HZ;
        if layer.frame != frame {
            let key = format!("spells/{clip}/{}", frame as u8);
            let pixels = art.canvas_size(&key).expect("compiled spell frame");
            let size = pixels * scale / TILE;
            // Both Hard Light passes use the same drawing. Only moving
            // placements need a canvas; crystal facets swap on whole keys.
            let canvas = match layer.kind {
                Kind::Shield { .. } => shield_canvas,
                Kind::Inhibitor | Kind::Blast { .. } => Some(&mut layer.canvas),
                _ => None,
            };
            let drawn = canvas.is_some_and(|canvas| {
                let next = art.node(&format!("spells/{clip}/{}", frame.ceil() as u8));
                let sample = art.motion_sample(art.node(&key), next, frame.fract());
                canvas
                    .get_or_insert_with(|| PoseCanvas::new(&art, pixels.as_uvec2()))
                    .show(&art, &mut sprite, sample, size)
            });
            if !drawn {
                sprite.image = art.load(&key);
                sprite.custom_size = Some(size);
            }
            layer.frame = frame;
        }
        pose.translation = origin.extend(z);
        visible.set_if_neq(Visibility::Inherited);
    }
}

#[test]
#[ignore = "requires the compiled player spell drawings"]
fn spell_expansion_has_four_distinct_steps_per_source_frame() {
    use crate::vector::scene::PoseSample;
    use vello::kurbo::Affine;

    let art = &crate::content::VECTOR;
    // The shield finishes growing at frame ten. Its remaining keys only
    // change the paint, so those don't need intermediate placements.
    for (clip, last) in [("blast", 7), ("shield", 10), ("inhibitor", 30)] {
        let node = |n| art.roots[&format!("spells/{clip}/{n}")];
        for frame in 1..last {
            let width = |t| {
                let pose = art.pose(PoseSample::new(node(frame), node(frame + 1), t));
                pose.bounds(art, Affine::IDENTITY, &default())
                    .unwrap()
                    .width()
            };
            let widths = [0., 0.25, 0.5, 0.75, 1.].map(width);
            assert!(widths.windows(2).all(|w| w[0] < w[1]), "{clip}/{frame}");
        }
    }
}
