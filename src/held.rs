//! The equipped world sprite has its own registration point and levitation
//! pose. Only the inventory switch decides when that sprite is attached.
use crate::{
    catalog::{Catalog, Detail, Id, Kind},
    inventory::Inventory,
    motor::Player,
    pip_data::{HeldPose, Model, PipData, SwingMotion, SwingSpec},
    play::{
        Pointer,
        ranged::{Aim, anchor},
        swing::{self, Swing},
        toss::Toss,
    },
    pulse::{PulseOrigin, RenderPulse},
    room::{HudArt, REFERENCE_HZ, Room, TILE},
};
use bevy::prelude::*;
use std::f32::consts::PI;

mod gun;

pub struct HeldPlugin;

impl Plugin for HeldPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Startup,
            |mut commands: Commands, server: Res<crate::vector::Artwork>| {
                commands.insert_resource(TrailFrames {
                    ordinary: server.load("held/swing"),
                    empowered: server.load("held/swing_empowered"),
                });
                commands.spawn((
                    Name::new("Swing trail"),
                    Trail,
                    Sprite::default(),
                    Visibility::Hidden,
                ));
                commands.spawn((
                    Held::default(),
                    LevitationMask::default(),
                    PulseOrigin::default(),
                    Sprite::default(),
                    Visibility::Hidden,
                ));
            },
        )
        .add_systems(FixedPostUpdate, (attach, follow).chain())
        .add_systems(
            Update,
            (
                draw.before(RenderPulse),
                trail,
                airborne.run_if(any_with_component::<Toss>),
            ),
        );
    }
}

#[derive(Component)]
struct Trail;

#[derive(Resource)]
pub(crate) struct TrailFrames {
    ordinary: Handle<Image>,
    empowered: Handle<Image>,
}

impl TrailFrames {
    pub(crate) fn apply(&self, sprite: &mut Sprite, empowered: bool) {
        let frame = if empowered {
            &self.empowered
        } else {
            &self.ordinary
        };
        if sprite.image != *frame {
            sprite.image.clone_from(frame);
        }
    }
}

/// The emitter may cover just one authored layer. None uses the entire silhouette.
#[derive(Component, Default)]
pub(crate) struct LevitationMask(pub Option<Handle<Image>>);

#[derive(Component, Default)]
pub(crate) struct Held {
    id: Option<Id>,
    art: Option<Appearance>,
}

impl Held {
    /// WThrow sets alpha to zero between throws without releasing the item.
    pub(crate) fn levitating(&self) -> bool {
        self.art.is_some()
    }
}

struct Appearance {
    symbol: String,
    action: Option<ActionArt>,
    pose: HeldPose,
    stack: Option<Id>,
    length: f32,
    registration: Registration,
    previous: Vec2,
    origin: Vec2,
    angle: f32,
    previous_angle: Option<f32>,
    side: f32,
}

impl Appearance {
    fn transform(&self, t: f32) -> (Vec2, Quat) {
        let angle = self.previous_angle.map_or(self.angle, |from| {
            let turn = self.angle - from;
            from + turn.sin().atan2(turn.cos()) * t
        });
        (
            self.previous.lerp(self.origin, t),
            Quat::from_rotation_z(angle),
        )
    }

    fn visibility(&self, inventory: &Inventory) -> Visibility {
        // WThrow hides the next item during this hand's recovery. A throw
        // from the shortcut slot leaves an unrelated primary visible.
        if self.stack.is_some_and(|id| {
            inventory.quantity(id) == 0
                || inventory
                    .firing_weapon()
                    .is_some_and(|weapon| inventory.held() == Some(weapon))
        }) {
            Visibility::Hidden
        } else {
            Visibility::Visible
        }
    }
}

/// Idle images are cropped, action frames are centred on the authored pivot.
/// Register both to the same contact point without changing weapon reach.
#[derive(Clone, Copy)]
pub(crate) struct Registration {
    pub idle: Vec2,
    pub action: Vec2,
}

pub(crate) fn weapon_sprite<'a>(
    server: &crate::vector::Artwork,
    catalog: &Catalog,
    data: &'a PipData,
    gear: &crate::room::LootSpec,
) -> Option<(&'a Model, Sprite)> {
    let key = catalog.find(gear.kind, &gear.id, gear.variant)?;
    let Detail::Image { symbol, frame, .. } = &catalog.get(key).detail else {
        return None;
    };
    let model = data.held.get(&(symbol.to_string(), *frame))?;
    let mut sprite = Sprite::from_image(server.load(format!("held/{}", model.path)));
    sprite.custom_size = Some(vec2(model.width, model.height) / TILE);
    Some((model, sprite))
}

impl Registration {
    pub(crate) fn new(model: &Model, melee: Option<&SwingSpec>) -> Self {
        let anchor = vec2(
            model.width * 0.5 - model.anchor_x,
            model.anchor_y - model.height * 0.5,
        ) / TILE;
        let action = match melee {
            Some(spec) if spec.motion == SwingMotion::Thrust => {
                Vec2::X * (spec.inset - (model.width - model.anchor_x)) / TILE
            }
            _ => Vec2::ZERO,
        };
        Self {
            idle: anchor + action,
            action,
        }
    }
}

// Animated canvases use the source pivot as their center. The idle
// drawing stays tightly cropped for the inventory and its aura.
struct Frames {
    images: Vec<Handle<Image>>,
    size: Vec2,
}

impl Frames {
    fn load(art: &crate::vector::Artwork, name: &str) -> Option<Self> {
        let size = art.canvas_size(&format!("{name}/1"))? / (3. * TILE);
        let count = art.frames(&format!("{name}/")).count();
        let images = (1..=count)
            .map(|i| art.load(format!("{name}/{i}")))
            .collect();
        Some(Self { images, size })
    }

    fn show(&self, sprite: &mut Sprite, index: usize) {
        let image = &self.images[index % self.images.len()];
        if sprite.image != *image {
            sprite.image = image.clone();
            sprite.custom_size = Some(self.size);
        }
    }
}

enum Motion {
    Swing([Frames; 2]),
    Gun(gun::Gun),
}

#[derive(Component)]
pub(crate) struct ActionArt {
    motion: Motion,
    mask: Option<Handle<Image>>,
    idle: Handle<Image>,
    idle_mask: Option<Handle<Image>>,
    idle_size: Vec2,
}

impl ActionArt {
    pub(crate) fn melee(
        art: &crate::vector::Artwork,
        symbol: &str,
        sprite: &Sprite,
    ) -> Option<Self> {
        Self::load(art, symbol, HeldPose::Swing, false, sprite, &default())
    }

    fn load(
        art: &crate::vector::Artwork,
        symbol: &str,
        pose: HeldPose,
        loading: bool,
        sprite: &Sprite,
        mask: &LevitationMask,
    ) -> Option<Self> {
        let (motion, mask_key) = match pose {
            HeldPose::Swing | HeldPose::Point | HeldPose::Center => {
                let key = format!("held/action/{symbol}");
                (
                    Motion::Swing([
                        Frames::load(art, &format!("{key}/2"))?,
                        Frames::load(art, &format!("{key}/3"))?,
                    ]),
                    format!("{key}/mask"),
                )
            }
            HeldPose::Follow => {
                let key = format!("held/gun/{symbol}");
                (
                    Motion::Gun(gun::Gun::load(art, &key, loading)?),
                    format!("{key}/mask/0001"),
                )
            }
            HeldPose::Toss => return None,
        };
        Some(Self {
            motion,
            mask: art.canvas_size(&mask_key).map(|_| art.load(mask_key)),
            idle: sprite.image.clone(),
            idle_mask: mask.0.clone(),
            idle_size: sprite.custom_size?,
        })
    }

    // WClub's powered weapons use poses 2 and 3 instead of visVzz. Their
    // action canvases are centered on the grip, unlike the cropped idle art.
    pub(crate) fn show(
        &mut self,
        art: &crate::vector::Artwork,
        sprite: &mut Sprite,
        swing: Option<(bool, usize)>,
    ) -> bool {
        let active = match &mut self.motion {
            Motion::Gun(gun) => gun.show(art, sprite),
            Motion::Swing(poses) => swing.is_some_and(|(contact, age)| {
                poses[usize::from(contact)].show(sprite, age);
                true
            }),
        };
        if !active && sprite.image != self.idle {
            sprite.image.clone_from(&self.idle);
            sprite.custom_size = Some(self.idle_size);
        }
        active
    }
}

#[derive(Component)]
struct Flight(Option<Frames>);

type FlightView = (&'static Flight, &'static mut Sprite, &'static mut Transform);

fn airborne(
    mut commands: Commands,
    art: Res<crate::vector::Artwork>,
    data: Res<PipData>,
    catalog: Res<Catalog>,
    mut items: Query<(Entity, &Toss, Option<FlightView>)>,
) {
    for (entity, item, view) in &mut items {
        let (pos, angle) = item.pose();
        let pose = Transform::from_translation(pos.extend(4.5))
            .with_rotation(Quat::from_rotation_z(angle));
        let def = catalog.get(item.gear);
        let frame_at = || item.frame(&data.toss[def.name.as_ref()]);
        if let Some((clip, mut sprite, mut current)) = view {
            if let Some(frames) = &clip.0 {
                frames.show(&mut sprite, frame_at());
            }
            *current = pose;
        } else if let Detail::Image { symbol, frame, .. } = &def.detail
            && let Some(model) = data.held.get(&(symbol.to_string(), *frame))
        {
            let clip = Frames::load(&art, &format!("held/flight/{symbol}"));
            let mut sprite = Sprite::default();
            if let Some(frames) = &clip {
                frames.show(&mut sprite, frame_at());
            } else {
                sprite.image = art.load(format!("held/{}", model.path));
                sprite.custom_size = Some(vec2(model.width, model.height) / TILE);
            }
            commands.entity(entity).insert((Flight(clip), sprite, pose));
        }
    }
}

fn attach(
    story: Res<crate::story::StoryState>,
    actor: Single<(&Player, &Inventory)>,
    catalog: Res<Catalog>,
    data: Res<PipData>,
    server: Res<crate::vector::Artwork>,
    room: Res<Room>,
    view: Single<(&mut Held, &mut Sprite, &mut Visibility, &mut LevitationMask)>,
) {
    let (player, inventory) = *actor;
    let (mut held, mut sprite, mut visibility, mut mask) = view.into_inner();
    if !story.control || story.pose().is_some() {
        visibility.set_if_neq(Visibility::Hidden);
        return;
    }
    if inventory.held() == held.id {
        if let Some(art) = &held.art {
            visibility.set_if_neq(art.visibility(inventory));
        }
        return;
    }
    held.id = inventory.held();
    held.art = None;
    mask.0 = None;
    *visibility = Visibility::Hidden;
    sprite.image = Handle::default();
    let Some(id) = held.id else { return };
    let definition = catalog.get(id);
    if data
        .ranged
        .get(definition.name.as_ref())
        .is_some_and(|rows| rows.first().is_some_and(|s| !s.cast.is_empty()))
    {
        return;
    }
    let Detail::Image { symbol, frame, .. } = &definition.detail else {
        return;
    };
    let Some(model) = data.held.get(&(symbol.to_string(), *frame)) else {
        warn!("Missing equipped image for {symbol} frame {frame}");
        return;
    };
    let size = vec2(model.width, model.height) / TILE;
    let melee = swing::weapon(&data, definition);
    let origin = player.feet + Vec2::Y * player.height(&room) * 0.5;
    let mut art = Appearance {
        symbol: symbol.to_string(),
        action: None,
        pose: model.pose,
        stack: if model.pose == HeldPose::Toss {
            catalog.find(Kind::Item, &definition.name, 0)
        } else {
            None
        },
        length: melee.map_or(0., |spec| spec.length / TILE),
        registration: Registration::new(model, melee),
        previous: origin,
        origin,
        angle: 0.,
        previous_angle: None,
        side: f32::from(player.facing),
    };
    sprite.image = server.load(format!("held/{}", model.path));
    mask.0 = model
        .has_glow_mask
        .then(|| server.load(format!("held/mask/{}", model.path)));
    sprite.custom_size = Some(size);
    art.action = ActionArt::load(
        &server,
        &art.symbol,
        art.pose,
        inventory.reload_progress().is_some(),
        &sprite,
        &mask,
    );
    *visibility = art.visibility(inventory);
    held.art = Some(art);
}

fn follow(
    poses: (Res<Swing>, Res<Aim>),
    sats: Res<crate::play::sats::Sats>,
    time: Res<Time<Fixed>>,
    room: Res<Room>,
    pointer: Res<Pointer>,
    actor: Single<(&Player, &Inventory)>,
    mut held: Single<&mut Held>,
    mut last_feet: Local<Option<Vec2>>,
) {
    use HeldPose::*;
    let (swing, aim) = poses;
    let aim = aim.primary();
    let (player, inventory) = *actor;
    let dt = time.delta_secs() * REFERENCE_HZ;
    if dt == 0. {
        return;
    }
    let last = last_feet.replace(player.feet);
    if let Some(id) = aim.id
        && Some(id) == held.id
    {
        if let Some(view) = &mut held.art {
            if let Some(ActionArt {
                motion: Motion::Gun(gun),
                ..
            }) = &mut view.action
            {
                gun.advance(sats.weapon_frames(id, dt), aim, inventory);
            }
            view.previous = aim.previous;
            view.origin = aim.origin;
            // WThrow.animate keeps the held model upright. Only the
            // projectile uses the throw angle and its own spin.
            view.angle = if view.pose == Toss {
                0.
            } else {
                aim.angle + if aim.side < 0. { PI } else { 0. }
            };
            view.side = aim.side;
        }
        return;
    }
    if swing.id.is_some() && swing.id == held.id && inventory.selected() == inventory.held() {
        if let Some(view) = &mut held.art {
            let continuous = last == Some(player.previous);
            view.previous = if continuous {
                view.origin
            } else {
                swing.display
            };
            view.previous_angle = (continuous && view.side == swing.side).then_some(view.angle);
            view.origin = swing.display;
            view.angle = swing.angle;
            view.side = swing.side;
        }
        return;
    }
    let Some(view) = &mut held.art else { return };
    view.previous_angle = None;
    let feet = player.feet;
    let facing = f32::from(player.facing);
    let height = player.height(&room);
    let middle = feet + Vec2::Y * height * 0.5;
    let cursor = pointer
        .0
        .unwrap_or(middle + Vec2::X * facing * room.player.width);
    let near = matches!(view.pose, Swing | Point | Center);
    let retract = inventory.selected() != inventory.held();
    let base = anchor(player, &room, cursor, retract, near);
    if last.is_some_and(|feet| feet != player.previous) {
        view.origin = base;
    }
    view.previous = view.origin;
    view.origin = view.origin.lerp(base, 1. - 0.8_f32.powf(dt));
    if view.pose == Follow {
        let delta = cursor - view.origin;
        view.side = if delta.x < 0. { -1. } else { 1. };
        view.angle = delta.to_angle() + if view.side < 0. { PI } else { 0. };
    }
}

fn draw(
    player: Single<(&Player, Option<&crate::creature::Senses>)>,
    story: Res<crate::story::StoryState>,
    time: Res<Time<Fixed>>,
    swing: Res<Swing>,
    server: Res<crate::vector::Artwork>,
    view: Single<(
        &mut Held,
        &mut Sprite,
        &mut Transform,
        &mut PulseOrigin,
        &mut LevitationMask,
        &Visibility,
    )>,
) {
    let (mut held, mut sprite, mut transform, mut pulse, mut mask, visibility) = view.into_inner();
    pulse.symbol.clear();
    let id = held.id;
    let Some(art) = &mut held.art else { return };
    let (player, senses) = *player;
    let alpha = if senses.is_some_and(crate::creature::Senses::cloaked) {
        crate::client::CLOAK_OPACITY
    } else {
        1.
    };
    sprite.color.set_alpha(alpha);
    let mut offset = art.registration.idle;
    if let Some(action) = &mut art.action {
        let phase = swing
            .action
            .filter(|_| swing.id == id)
            .map(|contact| (contact, swing.age as usize));
        let animated = action.show(&server, &mut sprite, phase);
        if animated {
            if mask.0 != action.mask {
                mask.0.clone_from(&action.mask);
            }
            offset = art.registration.action;
        } else if mask.0 != action.idle_mask {
            mask.0.clone_from(&action.idle_mask);
        }
    }
    sprite.flip_x = art.side < 0. && art.pose == HeldPose::Follow;
    sprite.flip_y = art.side < 0.
        && matches!(
            art.pose,
            HeldPose::Swing | HeldPose::Point | HeldPose::Center
        );
    if sprite.flip_x {
        offset.x = -offset.x;
    }
    if sprite.flip_y {
        offset.y = -offset.y;
    }
    let (origin, rotation) = art.transform(time.overstep_fraction());
    if *visibility != Visibility::Hidden && art.pose == HeldPose::Follow {
        pulse.symbol.clone_from(&art.symbol);
        pulse.origin = origin;
        pulse.left = sprite.flip_x;
        pulse.angle = art.angle - if sprite.flip_x { PI } else { 0. };
    }
    transform.rotation = rotation;
    let z = crate::client::AvatarLayers::new(player, &story).weapon(false);
    transform.translation = origin.extend(z) + transform.rotation * offset.extend(0.);
}

/// The player's and the raider's WClub use the same right-facing trail.
pub(crate) fn trail_bounds(art: &HudArt, length_tiles: f32) -> (Vec2, Vec2) {
    let [x, y, w, h] = art.0["swing"];
    let scale = length_tiles / 100.;
    (
        vec2(w, h) * scale,
        vec2(x + w * 0.5, -(y + h * 0.5)) * scale,
    )
}

fn trail(
    time: Res<Time<Fixed>>,
    swing: Res<Swing>,
    art: Res<HudArt>,
    frames: Res<TrailFrames>,
    player: Single<&Player>,
    story: Res<crate::story::StoryState>,
    held: Single<(&Held, &Visibility), Without<Trail>>,
    trail: Single<(&mut Sprite, &mut Transform, &mut Visibility), With<Trail>>,
) {
    let (mut sprite, mut transform, mut visible) = trail.into_inner();
    let (held, visibility) = *held;
    let Some(view) = held.art.as_ref().filter(|view| {
        view.action.is_none()
            && *visibility != Visibility::Hidden
            && swing.id == held.id
            && swing.trail > 0.
    }) else {
        visible.set_if_neq(Visibility::Hidden);
        return;
    };
    visible.set_if_neq(Visibility::Visible);
    frames.apply(&mut sprite, swing.empowered);
    let (size, offset) = trail_bounds(&art, view.length);
    sprite.custom_size = Some(size);
    sprite.flip_y = swing.side < 0.;
    sprite.color = Color::WHITE.with_alpha(swing.trail);
    let (origin, rotation) = view.transform(time.overstep_fraction());
    let offset = vec2(offset.x, offset.y * swing.side);
    transform.rotation = rotation;
    let z = crate::client::AvatarLayers::new(*player, &story).weapon(true);
    transform.translation = origin.extend(z) + transform.rotation * offset.extend(0.);
}
