use super::*;
use crate::vector::{Artwork, PoseCanvas};

pub(super) fn blast(commands: &mut Commands, origin: Vec2, player: bool) {
    commands.spawn((
        Terrain,
        Sprite::default(),
        Overlay::new(Kind::Blast { origin, player }),
    ));
}

pub(in crate::play) fn install(app: &mut App) {
    app.add_systems(Startup, setup)
        .add_systems(Update, draw.run_if(resource_exists::<Artwork>));
}

#[derive(Clone, Copy)]
enum Kind {
    Shield { dark: bool },
    Fetter,
    Crystal,
    Inhibitor,
    Blast { origin: Vec2, player: bool },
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

fn setup(mut commands: Commands, flash: Option<Res<crate::client::FlashSprites>>) {
    if let Some(flash) = flash {
        for (pass, handle) in flash.hard_light.iter().enumerate() {
            commands.spawn((
                Overlay::new(Kind::Shield { dark: pass == 0 }),
                Sprite::default(),
                SpriteMaterial(handle.clone()),
                Visibility::Hidden,
            ));
        }
    }
    for kind in [Kind::Crystal, Kind::Inhibitor, Kind::Fetter] {
        commands.spawn((Overlay::new(kind), Sprite::default(), Visibility::Hidden));
    }
}

type Layer<'a> = (
    Entity,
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
    owner: Single<(&Player, &Vitals)>,
    mut layers: Query<Layer>,
    mut shield_canvas: Local<Option<PoseCanvas>>,
) {
    let (actor, stats) = *owner;
    let t = fixed.overstep_fraction();
    let feet = actor.previous.lerp(actor.feet, t);
    let center = feet + Vec2::Y * (40. / TILE);
    let shield = &stats.spells;
    let avatar = crate::client::AvatarLayers::new(actor, &story);
    // The field plays once and stops at frame 30. Use the effect's own
    // lifetime so refreshing, pausing and restoring it keep the same phase.
    let inhibitor = stats
        .effects
        .iter()
        .find(|a| a.id == "inhibitor")
        .map_or(0., |a| {
            let elapsed = data.timed_effects["inhibitor"].seconds - a.seconds;
            crate::motion::control_phase(elapsed * REFERENCE_HZ, t).clamp(0., 29.) + 1.
        });
    for (entity, mut layer, mut sprite, mut pose, mut visible) in &mut layers {
        let age = layer.age;
        let (clip, frame, origin, scale) = match layer.kind {
            Kind::Blast { origin, player } => {
                if age >= 7. {
                    commands.entity(entity).despawn();
                    continue;
                }
                let phase = if player { age.min(6.) } else { age.floor() };
                ("blast", phase + 1., origin, 1.)
            }
            Kind::Shield { .. } if shield.shield > 0. => ("shield", age.min(19.) + 1., center, 0.5),
            Kind::Fetter if actor.fetter.is_some() => {
                let pin = actor.fetter.unwrap();
                let start = feet + Vec2::Y * (30. / TILE);
                let delta = pin - start;
                pose.rotation = Quat::from_rotation_z(delta.to_angle());
                pose.scale.x = delta.length() * TILE / 100.;
                ("fetter", 1., start, 0.5)
            }
            Kind::Inhibitor if inhibitor > 0. => (
                "inhibitor",
                inhibitor,
                feet + vec2(-1., 32.5) / TILE,
                1.54 * 0.5,
            ),
            Kind::Crystal if shield.crystal > 0. => {
                let remaining = shield.crystal * REFERENCE_HZ;
                // UnitPlayer.actions starts the release on t_cryst == 4.
                let frame = if remaining <= 4. {
                    14. - remaining.ceil()
                } else {
                    age.floor().min(4.) + 1.
                };
                ("crystal", frame, center, 0.5)
            }
            _ => {
                visible.set_if_neq(Visibility::Hidden);
                layer.age = 0.;
                continue;
            }
        };
        layer.age += clock.delta_secs() * REFERENCE_HZ;
        if matches!(layer.kind, Kind::Crystal | Kind::Shield { .. }) {
            // Both clips inherit visualPlayer.scaleX. The crystal's Normal
            // blend uses only the alpha baked into its facets and strokes.
            sprite.flip_x = actor.facing < 0;
        }
        if layer.frame != frame {
            let key = format!("spells/{clip}/{}", frame as u8);
            let pixels = art.canvas_size(&key).expect("compiled spell frame");
            let size = pixels * scale / TILE;
            // Both Hard Light passes use the same drawing. Only moving
            // placements need a canvas; crystal facets swap on whole keys.
            let canvas = match layer.kind {
                Kind::Shield { .. } => Some(&mut *shield_canvas),
                Kind::Inhibitor | Kind::Blast { player: true, .. } => Some(&mut layer.canvas),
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
        // VisualPlayer puts the inhibitor behind the body. Its shield,
        // tether and crystal follow the horn in a stable display order.
        let z = match layer.kind {
            Kind::Inhibitor => avatar.inhibitor(),
            // visualPlayer.shit uses SWF blend mode 14 (Hard Light).
            Kind::Shield { dark } => avatar.shield(dark),
            Kind::Fetter => avatar.fetter(),
            Kind::Crystal => avatar.crystal(),
            Kind::Blast { .. } => 7.1,
        };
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
