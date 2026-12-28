use super::*;
use crate::vector::Artwork;

pub(super) fn blast(commands: &mut Commands, feet: Vec2) {
    commands.spawn((Terrain, Sprite::default(), Overlay::new(Kind::Blast(feet))));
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
    Blast(Vec2),
}

#[derive(Component)]
struct Overlay {
    kind: Kind,
    age: f32,
    frame: u8,
}

impl Overlay {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            age: 0.,
            frame: 0,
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
) {
    let (actor, stats) = *owner;
    let feet = actor.previous.lerp(actor.feet, fixed.overstep_fraction());
    let center = feet + Vec2::Y * (40. / TILE);
    let shield = &stats.spells;
    let avatar = crate::client::AvatarLayers::new(actor, &story);
    // The field plays once and stops at frame 30. Use the effect's own
    // lifetime so refreshing, pausing and restoring it keep the same phase.
    let inhibitor = stats
        .effects
        .iter()
        .find(|a| a.id == "inhibitor")
        .map_or(0, |a| {
            let elapsed = data.timed_effects["inhibitor"].seconds - a.seconds;
            (elapsed * REFERENCE_HZ).clamp(0., 29.) as u8 + 1
        });
    for (entity, mut layer, mut sprite, mut pose, mut visible) in &mut layers {
        let age = layer.age as u32;
        let (clip, frame, origin, scale) = match layer.kind {
            Kind::Blast(origin) => {
                if age >= 7 {
                    commands.entity(entity).despawn();
                    continue;
                }
                ("blast", age as u8 + 1, origin, 1.)
            }
            Kind::Shield { .. } if shield.shield > 0. => {
                ("shield", age.min(19) as u8 + 1, center, 0.5)
            }
            Kind::Fetter if actor.fetter.is_some() => {
                let pin = actor.fetter.unwrap();
                let start = feet + Vec2::Y * (30. / TILE);
                let delta = pin - start;
                pose.rotation = Quat::from_rotation_z(delta.to_angle());
                pose.scale.x = delta.length() * TILE / 100.;
                ("fetter", 1, start, 0.5)
            }
            Kind::Inhibitor if inhibitor > 0 => (
                "inhibitor",
                inhibitor,
                feet + vec2(-1., 32.5) / TILE,
                1.54 * 0.5,
            ),
            Kind::Crystal if shield.crystal > 0. => {
                let remaining = shield.crystal * REFERENCE_HZ;
                // UnitPlayer.actions starts the release on t_cryst == 4.
                let frame = if remaining <= 4. {
                    14 - remaining.ceil() as u8
                } else {
                    age.min(4) as u8 + 1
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
            let key = format!("spells/{clip}/{frame}");
            sprite.image = art.load(&key);
            sprite.custom_size = art.canvas_size(&key).map(|size| size * scale / TILE);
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
            Kind::Blast(_) => 7.1,
        };
        pose.translation = origin.extend(z);
        visible.set_if_neq(Visibility::Inherited);
    }
}
