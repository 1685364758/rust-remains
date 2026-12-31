use super::*;
use crate::{client::ScreenBlend, pulse::PulseOrigin, vector::Artwork};
use pet::{Kind, Pet};

impl Pet {
    fn display_center(&self, body: &Shield, t: f32) -> Vec2 {
        self.previous_center.lerp(body.center, t)
    }

    // UnitPet.animate fades the body and its overhead strip together.
    fn opacity(&self, room: &Room) -> f32 {
        if room.pet_off {
            0.
        } else {
            (self.age / 30. - 1.).clamp(0., 1.)
        }
    }

    pub(crate) fn health_bar(
        &self,
        room: &Room,
        body: &Shield,
        owner: &Vitals,
        t: f32,
    ) -> Option<(Vec2, f32, f32)> {
        let alpha = self.opacity(room);
        let ratio = owner.pets.fraction(self.kind);
        (alpha > 0. && owner.pets.active(self.kind) && ratio < 1.).then_some((
            self.display_center(body, t) + Vec2::Y * body.half.y,
            ratio,
            alpha,
        ))
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(
        Update,
        (
            draw,
            owl_muzzle
                .after(draw)
                .before(crate::pulse::RenderPulse)
                .run_if(any_with_component::<Pet>),
            animate_flash.run_if(any_with_component::<Flash>),
        )
            .run_if(resource_exists::<Artwork>),
    );
}

#[derive(Component, Clone, Copy, PartialEq)]
enum Frame {
    Ghost,
    Flash(u8),
    Field(u8),
    Moon(bool),
    Bird(&'static str),
}

impl Frame {
    fn sprite(self, art: &Artwork) -> Sprite {
        let key = match self {
            Self::Ghost => "spells/gwall".to_string(),
            Self::Flash(frame) => format!("spells/gwall/{frame}"),
            Self::Field(frame) => format!("spells/mwall/{frame}"),
            Self::Moon(attack) => format!("spells/moon/{}", 1 + u8::from(attack)),
            Self::Bird(path) => return Sprite::from_image(art.load(path)),
        };
        let size = if self == Self::Ghost {
            Some(Vec2::ONE)
        } else {
            art.canvas_size(&key).map(|px| px * (0.5 / TILE))
        };
        Sprite {
            custom_size: size,
            ..Sprite::from_image(art.load(key))
        }
    }
}

type Subjects<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Option<&'static Wall>,
        Option<&'static Shield>,
        Option<&'static Pet>,
        Option<&'static wild::Wild>,
    ),
    Or<(With<Wall>, With<Pet>, With<wild::Wild>)>,
>;

// UnitPet uses one companion at a time. Restart the strip on takeoff,
// not when the owner turns around or the current target changes.
#[derive(Default)]
struct Flight {
    started: Option<(Entity, f32)>,
}

impl Flight {
    fn column(&mut self, entity: Entity, pet: &Pet, last: u32) -> u32 {
        if pet.perched {
            self.started = None;
            return 0;
        }
        let start = match self.started {
            Some((id, age)) if id == entity && age <= pet.age => age,
            _ => {
                self.started = Some((entity, pet.age));
                pet.age
            }
        };
        // BlitAnim: firstf=1, retf=2. Column one plays once per takeoff.
        match (pet.age - start) as u32 {
            0 => 1,
            n => 2 + (n - 1) % (last - 1),
        }
    }
}

fn draw(
    mut commands: Commands,
    fixed: Res<Time<Fixed>>,
    room: Res<Room>,
    art: Res<Artwork>,
    subjects: Subjects,
    mut views: Query<(&mut Sprite, &mut Transform, &Frame)>,
    mut flight: Local<Flight>,
) {
    for (e, wall, shield, pet, wild) in &subjects {
        let mut cell = None;
        let mut bird = |kind, feet: Vec2, facing, anim: Option<&Pet>, alpha| {
            let (path, side, pivot, last) = match kind {
                Kind::Phoenix => ("creatures/phoenix", 121., vec2(76., 72.), 10),
                Kind::Owl => ("creatures/owl", 61., vec2(31., 48.), 8),
                Kind::Moon => unreachable!("moon uses a rotating timeline"),
            };
            let x = anim.map_or(0, |p| flight.column(e, p, last)) as f32 * side;
            let left = facing < 0;
            cell = Some((Rect::new(x, 0., x + side, side), left));
            // AllData.vis registers each untrimmed square at the feet.
            let offset = vec2(
                (side * 0.5 - pivot.x) * if left { -1. } else { 1. },
                pivot.y - side * 0.5,
            ) / TILE;
            (Frame::Bird(path), feet + offset, 0., alpha)
        };
        let (frame, center, angle, alpha) = match (wall, shield, pet, wild) {
            (Some(w), Some(field), ..) => (
                Frame::Field((w.age as u8).min(19) + 1),
                w.center,
                0.,
                (field.power.expect("wall durability") / 50.).clamp(0., 1.),
            ),
            (Some(w), None, ..) => (Frame::Ghost, w.center, 0., 1.),
            (_, _, _, Some(w)) => bird(Kind::Phoenix, w.feet, w.facing, None, 1.),
            (None, Some(body), Some(pet), _) => {
                let alpha = pet.opacity(&room);
                let t = fixed.overstep_fraction();
                let center = pet.display_center(body, t);
                if pet.kind == Kind::Moon {
                    // Register the rotating art about osn, not the hit box.
                    (
                        Frame::Moon(pet.spinning()),
                        center + vec2(-1.5, 0.95) / TILE,
                        // The blade accumulates whole turns without wrapping.
                        pet.previous_rotation.lerp(pet.rotation, t),
                        alpha,
                    )
                } else {
                    let feet = center - Vec2::Y * body.half.y;
                    bird(pet.kind, feet, pet.facing, Some(pet), alpha)
                }
            }
            _ => continue,
        };
        let pose = Transform::from_translation(center.extend(7.))
            .with_rotation(Quat::from_rotation_z(angle));
        let update = |sprite: &mut Sprite| {
            sprite.color.set_alpha(alpha);
            if let Some((rect, left)) = cell {
                sprite.rect = Some(rect);
                sprite.custom_size = Some(rect.size() / TILE);
                sprite.flip_x = left;
            }
        };
        if let Ok((mut sprite, mut pos, old)) = views.get_mut(e)
            && *old == frame
        {
            pos.set_if_neq(pose);
            if sprite.color.alpha() != alpha
                || cell
                    .is_some_and(|(rect, left)| sprite.rect != Some(rect) || sprite.flip_x != left)
            {
                update(&mut sprite);
            }
        } else {
            let mut sprite = frame.sprite(&art);
            update(&mut sprite);
            commands.entity(e).insert((frame, sprite, pose));
        }
    }
}

#[derive(Component)]
struct Muzzle;

// The child sprite reuses the four-frame shoot strip. The beam's separate
// fade-out also follows the same muzzle through PulseOrigin.
fn owl_muzzle(
    mut commands: Commands,
    fixed: Res<Time<Fixed>>,
    room: Res<Room>,
    art: Res<Artwork>,
    blend: Res<ScreenBlend>,
    bird: Single<(Entity, &Pet, &Shield, &Transform, Option<&mut PulseOrigin>), Without<Muzzle>>,
    mut flash: Query<(&mut Sprite, &mut Transform, &mut Visibility), With<Muzzle>>,
) {
    let (entity, pet, shield, body, source) = bird.into_inner();
    if pet.kind != Kind::Owl {
        return;
    }
    let Some((mount, angle, index)) = pet
        .weapon
        .flash()
        .filter(|_| !room.pet_off && pet.age >= 60.)
    else {
        if let Ok((_, _, mut visible)) = flash.single_mut() {
            visible.set_if_neq(Visibility::Hidden);
        }
        return;
    };
    let origin = pet.display_center(shield, fixed.overstep_fraction()) + mount;
    if let Some(mut source) = source {
        source.origin = origin;
        source.angle = angle;
    } else {
        commands.entity(entity).insert(PulseOrigin {
            gunner: crate::pulse::Gunner::Companion,
            symbol: "visowllaser".into(),
            origin,
            angle,
            left: false,
        });
    }
    let pose = Transform::from_translation((origin - body.translation.truncate()).extend(0.1))
        .with_rotation(Quat::from_rotation_z(angle));
    let key = "spells/owllaser";
    let size = art.canvas_size(key).expect("owl muzzle strip") * vec2(1., 0.25);
    let top = Vec2::Y * size.y * index as f32;
    let rect = Rect::from_corners(top, top + size);
    if let Ok((mut sprite, mut transform, mut visible)) = flash.single_mut() {
        transform.set_if_neq(pose);
        visible.set_if_neq(Visibility::Inherited);
        if sprite.rect != Some(rect) {
            sprite.rect = Some(rect);
        }
    } else {
        commands.spawn((
            Muzzle,
            ChildOf(entity),
            Sprite {
                rect: Some(rect),
                custom_size: Some(size * (0.5 / TILE)),
                ..Sprite::from_image(art.load(key))
            },
            SpriteMaterial(blend.0.clone()),
            pose,
        ));
    }
}

#[derive(Component)]
struct Flash(f32);

pub(super) fn flash(commands: &mut Commands, center: Vec2) {
    commands.spawn((
        Terrain,
        Flash(0.),
        Transform::from_translation(center.extend(7.1)),
    ));
}

// The placement emitter's glow changes on each frame independently of the
// permanent tile. Its authored lifetime ends before the thirteenth pose.
fn animate_flash(
    mut commands: Commands,
    art: Res<Artwork>,
    blend: Res<ScreenBlend>,
    time: Res<Time>,
    mut flashes: Query<(Entity, &mut Flash, Option<&Frame>)>,
) {
    let dt = time.delta_secs() * REFERENCE_HZ;
    for (entity, mut age, old) in &mut flashes {
        if age.0 >= 12. {
            commands.entity(entity).despawn();
            continue;
        }
        let frame = Frame::Flash(age.0 as u8 + 1);
        if old != Some(&frame) {
            commands.entity(entity).insert((
                frame,
                frame.sprite(&art),
                SpriteMaterial(blend.0.clone()),
            ));
        }
        age.0 += dt;
    }
}
