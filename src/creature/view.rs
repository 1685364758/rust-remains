//! Original creature motion, particles and S.A.T.S. presentation.
use super::*;
use crate::{
    client::{GuestView, PlayerView, ScreenBlend, view_layer},
    motion::ControlHistory,
    play::vision::Vision,
    story::StoryState,
};
use bevy::camera::visibility::RenderLayers;
use bevy::platform::collections::HashMap;
use bevy::render::render_resource::TextureFormat;
use std::sync::Arc;

mod captive;
pub(super) mod dissolve;
mod electric;
mod storm;
mod wounds;

#[derive(Message, Clone, Copy)]
pub(crate) enum ElectricArc {
    Contact { from: Vec2, to: Vec2 },
    Column { center: Vec2, height: f32 },
}

#[derive(Message)]
pub(crate) struct Fleck {
    pub name: &'static str,
    pub position: Vec2,
}
mod machines;

#[derive(Message)]
pub(super) struct Flash(pub &'static str, pub Vec2);

#[derive(Component)]
pub(crate) struct Picture(pub Entity);

#[derive(Component, Clone)]
pub(crate) struct BodyTracks(Arc<BTreeMap<Clip, Box<[u32]>>>);

// Prediction and spawn must agree on whether this species uses a sprite
// sheet. Keep the clip lookup, never an image handle, across room changes.
#[derive(Resource, Default)]
pub(crate) struct Bodies(HashMap<String, BodyArt>);

pub(crate) enum BodyArt {
    Motion(BodyTracks),
    Bitmap { pixels: u64 },
}

impl Bodies {
    pub(crate) fn get(
        &mut self,
        art: &crate::vector::Artwork,
        id: &str,
        species: &Species,
    ) -> &BodyArt {
        self.0.entry_ref(id).or_insert_with(|| {
            if let Some(body) = BodyTracks::index(art, id, species) {
                return BodyArt::Motion(body);
            }
            let mut size = UVec2::ZERO;
            for f in species.clips.values().flat_map(|clip| &clip.frames) {
                let [x, y, w, h] = f.rect;
                size = size.max(UVec2::new(x + w, y + h));
            }
            BodyArt::Bitmap {
                pixels: u64::from(size.x) * u64::from(size.y),
            }
        })
    }
}

impl BodyTracks {
    fn index(art: &crate::vector::Artwork, id: &str, species: &Species) -> Option<Self> {
        let mut tracks = BTreeMap::new();
        for (&clip, animation) in &species.clips {
            let nodes = animation
                .frames
                .iter()
                .map(|f| {
                    let [x, y, ..] = f.rect;
                    art.find_node(&format!("motion/{id}/{x}/{y}"))
                })
                .collect::<Option<Box<[_]>>>()?;
            tracks.insert(clip, nodes);
        }
        tracks
            .values()
            .any(|nodes| art.moving_track(nodes))
            .then(|| Self(Arc::new(tracks)))
    }

    // Use the same pair of control ticks as rotation. A clip change is
    // immediate, even if the two clips happen to have matching layers.
    fn live(&self, brain: &Brain, index: usize, phase: f32) -> (u32, u32, f32) {
        let nodes = &self.0[&brain.clip];
        let key = Some((brain.clip, index as u16));
        let (a, b, t) = brain.poses.segment(key, phase);
        match (a, b) {
            (Some((from, a)), Some((to, b))) if from == brain.clip && to == from => {
                (nodes[a as usize], nodes[b as usize], t)
            }
            _ => (nodes[index], nodes[index], 0.),
        }
    }
}

#[derive(Component)]
struct RadiationLight(Entity);

// One soft mask shared by all contact radiation sources. The light lives
// on the body, independently of the crop and registration of each pose.
fn radiation_mask() -> Image {
    use bevy::{
        asset::RenderAssetUsages, image::ToExtents, render::render_resource::TextureDimension,
    };
    const SIDE: u32 = 64;
    let pixels = (0..SIDE * SIDE).flat_map(|i| {
        let p = uvec2(i % SIDE, i / SIDE).as_vec2() + 0.5;
        let r = (p / SIDE as f32 * 2. - 1.).length();
        let alpha = (1. - r).max(0.).powi(2);
        [255, 255, 255, (alpha * 255.).round() as u8]
    });
    Image::new(
        UVec2::splat(SIDE).to_extents(),
        TextureDimension::D2,
        pixels.collect(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// Filtered forms replace the base picture but share its atlas
/// cell, pivot and interpolation with targeting and status effects.
#[derive(Component, Clone, Copy, Default, PartialEq)]
pub(crate) enum PictureFilter {
    #[default]
    Material,
    Grab(Entity),
    Weapon([u8; 3]),
    Shadow(f32),
    Ghost(f32),
    Phase {
        color: [u8; 3],
        alpha: f32,
    },
    Discharge,
    Dissolve {
        seed: u32,
        intensity: f32,
        glow: [u8; 3],
        transform: Vec4,
    },
    Arc {
        alpha: f32,
        screen: bool,
    },
}

/// The sprite needs a glow only for the lifetime of its source's emergence.
#[derive(Component)]
pub(crate) struct Arriving(pub Entity);

/// The pose timer belongs to the picture. Physical presence and selection
/// come from the simulation's Remains component, even before the first draw.
#[derive(Component, Clone, Copy)]
struct Corpse {
    // A body already at rest on room entry holds its final pose.
    since: Option<f64>,
    landing: bool,
    grounded: bool,
}

impl Corpse {
    fn pose(self, species: &Species, now: f64) -> (Clip, usize, f32) {
        let clips = &species.clips;
        let clip = if self.landing { Clip::Fall } else { Clip::Die };
        let action = &clips[&clip];
        // Death is airborne even on units without a separate Fall strip.
        // A stopped Die timeline holds its last drawing until lifted again.
        if self.grounded {
            let last = action.frames.len() - 1;
            let frame = self.since.map_or(last as f32, |since| {
                ((now - since) as f32 * REFERENCE_HZ * action.rate).min(last as f32)
            });
            (clip, frame as usize, frame.fract())
        } else {
            (Clip::Death, 0, 0.)
        }
    }

    fn sample(self, species: &Species, now: f64) -> Frame {
        let (clip, index, _) = self.pose(species, now);
        species.clips[&clip].frames[index]
    }
}

#[test]
#[ignore = "requires the compiled creature clips"]
fn corpse_landing_holds_the_last_gutsy_pose_until_lifted_again() {
    let data = &crate::content::CREATURES;
    let mut corpse = Corpse {
        since: Some(0.),
        landing: false,
        grounded: true,
    };
    for id in ["gutsy", "gutsy1"] {
        let species = &data.entries[id];
        let resting = species.clips[&Clip::Die].frames.last().unwrap().rect;
        let airborne = species.clips[&Clip::Death].frames[0].rect;
        assert_ne!(resting, airborne);
        assert_eq!(corpse.sample(species, 2.).rect, resting);
        let returned = Corpse {
            since: None,
            ..corpse
        };
        assert_eq!(returned.sample(species, 0.).rect, resting);
        corpse.grounded = false;
        assert_eq!(corpse.sample(species, 3.).rect, airborne);
        corpse.grounded = true;
    }
}

impl Picture {
    /// Frame bounds in world coordinates, including the interpolated anchor
    /// and facing from draw(). The exporter trims transparent cell padding.
    pub(crate) fn bounds(transform: &Transform, sprite: &Sprite) -> Option<Rect> {
        Some(Rect::from_center_size(
            transform.translation.truncate(),
            sprite.custom_size?,
        ))
    }
}

#[derive(Message)]
pub(crate) struct StatusParticle {
    pub source: Entity,
    pub position: Vec2,
    pub name: &'static str,
}

#[derive(Message)]
pub(crate) struct Metal(pub Vec2);

#[derive(Message)]
pub(crate) enum SummonBurst {
    Field { center: Vec2, size: Vec2 },
    Moon(Vec2),
    Phoenix(Vec2),
    Owl(Vec2),
}

use crate::client::particles::{Animation, Cloud, Particle, advance};

// These messages use coordinates local to one visit. Keep the cached art
// and world-space projectiles, but never play their old emissions again.
pub(crate) fn clear_room_effects(world: &mut World) {
    use crate::play::clear_room_messages as clear;
    clear::<ElectricArc>(world);
    clear::<StatusParticle>(world);
    clear::<Flash>(world);
    clear::<Metal>(world);
    clear::<SummonBurst>(world);
    clear::<Fleck>(world);
    clear::<HitFx>(world);
    clear::<Ripple>(world);
    clear::<Burst>(world);
    clear::<ghoul::Wave>(world);
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Bodies>();
    app.add_systems(
        FixedPreUpdate,
        remember_aim.run_if(any_with_component::<PreviousAim>),
    );
    app.add_systems(
        Update,
        (captive::spawn, captive::draw)
            .chain()
            .run_if(resource_exists::<AssetServer>),
    );
    app.add_message::<ElectricArc>()
        .add_message::<StatusParticle>()
        .add_message::<Flash>()
        .add_message::<Metal>()
        .add_message::<SummonBurst>()
        .add_message::<Fleck>()
        .add_message::<HitFx>();
    app.add_systems(
        Update,
        (
            spawn,
            show_droplets,
            dissolve::start,
            machines::draw,
            draw,
            storm::animate.run_if(any_with_component::<storm::Lights>),
            carry.before(crate::pulse::RenderPulse),
            dissolve::step,
            electric::spawn.run_if(on_message::<ElectricArc>),
            electric::advance.run_if(any_with_component::<electric::Bolt>),
            emit.after(crate::pulse::RenderPulse)
                .run_if(not(resource_exists::<crate::client::title::Title>)),
            machines::finish,
            crate::client::particles::admit_clouds.after(crate::pulse::RenderPulse),
            advance,
        )
            .chain()
            .run_if(resource_exists::<AssetServer>),
    );
}

fn show_droplets(
    mut commands: Commands,
    (room, journey, fixed): (Res<Room>, Res<crate::play::Journey>, Res<Time<Fixed>>),
    (data, art, blend): (
        Res<CreatureData>,
        Res<crate::vector::Artwork>,
        Res<ScreenBlend>,
    ),
    shooters: Query<(
        &Prop,
        &Position,
        &Health,
        Option<&Brain>,
        Option<&Turret>,
        Option<&crate::client::PreviousPose>,
    )>,
    drops: Query<(Entity, &flight::Droplet)>,
    mut transforms: Query<(&mut Transform, &mut Sprite, &mut Visibility), With<flight::Droplet>>,
) {
    let t = fixed.overstep_fraction();
    let muzzle = |drop: &flight::Droplet| {
        let (slot, obj) = drop.source?.resident_in(&room)?;
        let (_, pos, _, brain, turret, previous) = shooters
            .iter()
            .find(|(prop, _, hp, ..)| prop.0 == slot && hp.alive())?;
        let half = Vec2::Y * (obj.size[1] * 0.5);
        if drop.kind == "turret" {
            let spec = data.turrets.get(&obj.id)?;
            let center = crate::client::PreviousPose::position(previous, pos.0, t);
            return Some(turret?.visible_muzzle(spec, &room, center - half, t));
        }
        if obj.id != drop.kind {
            return None;
        }
        let brain = brain?;
        let species = &data.entries[&drop.kind];
        let feet = brain.display_center(pos.0, t) - half;
        Some(match species.stats.rig {
            Rig::Bossalicorn => brain.mount_pose(species, feet).grip,
            rig => rig.mount_origin(feet, obj.size[1]),
        })
    };
    for (entity, drop) in &drops {
        if drop.room != journey.at {
            if let Ok((_, _, mut visible)) = transforms.get_mut(entity) {
                visible.set_if_neq(Visibility::Hidden);
            }
            continue;
        }
        let spec = drop.spec(&data);
        if spec.frames == 0 {
            continue;
        }
        // The tracer and its leading edge share one sample. Once a hit
        // starts playback the registration point stays on the contact.
        let position = if drop.linger.is_some() {
            drop.position
        } else {
            drop.previous.lerp(drop.position, t)
        };
        let (frame, stretch, alpha) = spec.playback(
            drop.age,
            drop.velocity.length() / SPEED,
            position.distance(drop.visible_from) * TILE,
            drop.linger,
        );
        let size = vec2(spec.width as f32, spec.height as f32);
        let angle = drop.velocity.to_angle();
        // Stretch around the authored pivot, including asymmetric atlas padding.
        let scale = vec2(stretch, 1.) * (spec.scale / TILE);
        let offset = vec2(size.x * 0.5 - spec.ax, spec.ay - size.y * 0.5) * scale;
        let shown = size * scale;
        let mut pos = position + Vec2::from_angle(angle).rotate(offset);
        // Bullet.step translates the fading ray with its launcher. The
        // original heading, length and the contact emitter remain fixed.
        if spec.stretch == ProjectileStretch::Beam
            && drop.linger.is_some_and(flight::Residue::follows_muzzle)
            && let Some(origin) = muzzle(drop)
        {
            pos += origin - drop.visible_from;
        }
        let transform = Transform::from_translation(pos.extend(3.5))
            .with_rotation(Quat::from_rotation_z(angle));
        let start = Vec2::X * (frame * spec.width) as f32;
        let rect = Some(Rect::from_corners(start, start + size));
        // Screen compositing uses the premultiplied tint to fade a live beam.
        let color = if spec.screen {
            Color::linear_rgba(alpha, alpha, alpha, alpha)
        } else {
            Color::WHITE.with_alpha(alpha)
        };
        if let Ok((mut current, mut sprite, mut visible)) = transforms.get_mut(entity) {
            visible.set_if_neq(Visibility::Inherited);
            *current = transform;
            sprite.rect = rect;
            sprite.custom_size = Some(shown);
            sprite.color = color;
        } else {
            let mut sprite = commands.entity(entity);
            sprite.insert((
                transform,
                Sprite {
                    image: art.load(format!("creatures/{}", spec.symbol)),
                    rect,
                    custom_size: Some(shown),
                    color,
                    ..default()
                },
            ));
            if spec.screen {
                sprite.insert(SpriteMaterial(blend.0.clone()));
            }
        }
    }
}

fn spawn(
    mut commands: Commands,
    server: Res<crate::vector::Artwork>,
    mut bodies: ResMut<Bodies>,
    blend: Res<ScreenBlend>,
    flash: Res<crate::client::FlashSprites>,
    mut mask: Local<Option<Handle<Image>>>,
    mut images: ResMut<Assets<Image>>,
    room: Res<Room>,
    (catalog, data, species, hud): (
        Res<Catalog>,
        Res<PipData>,
        Res<CreatureData>,
        Res<crate::room::HudArt>,
    ),
    creatures: Query<(Entity, &Prop, Has<Emergence>), Added<Brain>>,
) {
    for (source, prop, arriving) in &creatures {
        let obj = &room.objects[prop.0];
        let id = &obj.id;
        machines::attach(
            &mut commands,
            source,
            &species.entries[id].stats,
            arriving,
            &blend,
        );
        if let Some(spec) = &obj.actor
            && species.entries[id].stats.weapon_mount() == WeaponMount::Separate
            && let Some(gear) = &spec.equipped
            && let Some((model, sprite)) =
                crate::held::weapon_sprite(&server, &catalog, &data, gear)
        {
            let mut attach = |part: WeaponPart, sprite: Sprite, registration| {
                let mut held = commands.spawn((
                    Carried {
                        source,
                        registration,
                        part,
                    },
                    sprite,
                ));
                if arriving {
                    held.insert(Arriving(source));
                }
                if part == WeaponPart::Mounted {
                    held.insert(crate::pulse::PulseOrigin {
                        gunner: crate::pulse::Gunner::Resident(prop.0),
                        symbol: model.symbol.clone(),
                        ..default()
                    });
                }
                let stats = &species.entries[id].stats;
                if stats.floating_weapon
                    && stats.telecolor != 0
                    && matches!(part, WeaponPart::Mounted | WeaponPart::Club)
                {
                    let [_, r, g, b] = stats.telecolor.to_be_bytes();
                    held.insert(PictureFilter::Weapon([r, g, b]));
                }
                held.id()
            };
            let mut action = None;
            let melee = data
                .melee_weapon(spec)
                .filter(|_| species.entries[id].stats.floating_weapon);
            let part = if let Some(club) = melee {
                action = crate::held::ActionArt::melee(&server, &model.symbol, &sprite);
                if action.is_none() && club.motion == crate::pip_data::SwingMotion::Arc {
                    let (size, offset) = crate::held::trail_bounds(&hud, club.length / TILE);
                    let trail = Sprite {
                        custom_size: Some(size),
                        color: Color::NONE,
                        ..default()
                    };
                    attach(
                        WeaponPart::Trail,
                        trail,
                        crate::held::Registration {
                            idle: offset,
                            action: Vec2::ZERO,
                        },
                    );
                }
                WeaponPart::Club
            } else if data.toss.contains_key(&gear.id) {
                WeaponPart::Throw
            } else {
                WeaponPart::Mounted
            };
            let weapon = attach(part, sprite, crate::held::Registration::new(model, melee));
            if part == WeaponPart::Mounted {
                commands.entity(source).insert(PreviousAim::default());
            }
            if let Some(action) = action {
                commands.entity(weapon).insert(action);
            }
        }
        let mut picture = commands.spawn(Picture(source));
        if let BodyArt::Motion(body) = bodies.get(&server, id, &species.entries[id]) {
            picture.insert((body.clone(), Sprite::default()));
        } else {
            picture.insert(Sprite::from_image(server.load(format!("creatures/{id}"))));
        }
        if obj.hp == 0. {
            picture.insert(Corpse {
                since: None,
                landing: false,
                grounded: true,
            });
        }
        if arriving {
            picture.insert(Arriving(source));
        }
        if matches!(species.entries[id].stats.rig, Rig::Bossnecr | Rig::Alicorn) {
            picture.insert(PictureFilter::default());
        }
        if let Some(actor) = &obj.actor
            && actor.hero > 0
        {
            picture.insert(SpriteMaterial(
                flash.elite[usize::from(actor.hero - 1)].clone(),
            ));
        }
        let parent = picture.id();
        if species.entries[id].stats.contact_radiation > 0. {
            let image = mask.get_or_insert_with(|| images.add(radiation_mask()));
            let light = commands
                .spawn((
                    ChildOf(parent),
                    Sprite {
                        image: image.clone(),
                        custom_size: Some(Vec2::splat(obj.size[1] * 2.)),
                        color: Color::NONE,
                        ..default()
                    },
                    SpriteMaterial(blend.0.clone()),
                ))
                .id();
            commands.entity(parent).insert(RadiationLight(light));
        }
        storm::attach(
            &mut commands,
            &server,
            &blend,
            parent,
            species.entries[id].stats.rig,
        );
    }
}

impl Brain {
    pub(crate) fn display_center(&self, at: Vec2, t: f32) -> Vec2 {
        self.previous.lerp(at, t)
    }
}

// A suspended grip moves every physics step. Aim changes only on a
// control frame. The arm, gun and flash must use the same two samples.
#[derive(Component, Default)]
struct PreviousAim {
    center: Vec2,
    grip: Option<Vec2>,
    target: ControlHistory<Option<Vec2>>,
    barrel: ControlHistory<Option<Vec2>>,
    facing: f32,
    recovery: u16,
}

fn barrel(brain: &Brain, deck: Option<&thunder::Gun>) -> Option<Vec2> {
    deck.map(|gun| gun.barrel.aim)
        .or_else(|| brain.drone.as_ref()?.barrel())
}

fn remember_aim(
    time: Res<Time<Fixed>>,
    population: Res<opponents::Population>,
    mut actors: Query<(&Brain, &Position, Option<&thunder::Gun>, &mut PreviousAim)>,
) {
    let turning = population.phase + time.delta_secs() * REFERENCE_HZ >= 1.;
    for (brain, pos, gun, mut prev) in &mut actors {
        if turning {
            let target = brain.tracking.then_some(brain.target);
            let aim = barrel(brain, gun).or_else(|| brain.ultra.as_ref().map(|g| g.stream_aim));
            if prev.snap(brain) {
                prev.target = ControlHistory::new(target);
                prev.barrel = ControlHistory::new(aim);
            } else {
                prev.target.push(target);
                prev.barrel.push(aim);
            }
            prev.facing = brain.look_direction();
            prev.recovery = brain.combat.recovery;
        }
        prev.center = pos.0;
        prev.grip = brain.combat.floating_grip;
    }
}

fn control_phase(population: &opponents::Population, fixed: &Time<Fixed>) -> f32 {
    crate::motion::control_phase(population.phase, fixed.overstep_fraction())
}

impl PreviousAim {
    fn snap(&self, brain: &Brain) -> bool {
        // Changing sides is a sprite flip. On release the picture must
        // already point along the shot instead of trailing by a frame.
        self.center != brain.previous
            || self.facing != brain.look_direction()
            || self.recovery < brain.combat.recovery
    }

    fn target(&self, brain: &Brain, phase: f32) -> Vec2 {
        if !brain.tracking || self.snap(brain) {
            return brain.target;
        }
        match self.target.segment(Some(brain.target), phase) {
            (Some(from), Some(to), t) => from.lerp(to, t),
            _ => brain.target,
        }
    }

    fn grip(&self, brain: &Brain, t: f32) -> Option<Vec2> {
        let to = brain.combat.floating_grip?;
        Some(match self.grip {
            Some(from) if self.center == brain.previous => from.lerp(to, t),
            _ => to,
        })
    }

    fn mount(
        &self,
        brain: &Brain,
        species: &Species,
        feet: Vec2,
        target: Vec2,
        t: f32,
    ) -> wings::Mount {
        let joint = self
            .grip(brain, t)
            .unwrap_or_else(|| brain.mount_anchor(species, feet));
        brain.mount_from(species, joint, target)
    }
}

#[test]
fn weapon_render_tracks_grip_and_snaps_on_fire_or_flip() {
    let prev = PreviousAim {
        target: ControlHistory::new(Some(Vec2::X)),
        grip: Some(Vec2::ZERO),
        facing: 1.,
        ..default()
    };
    let mut brain = Brain {
        tracking: true,
        facing: 1.,
        target: Vec2::ONE,
        ..default()
    };
    brain.combat.floating_grip = Some(Vec2::X);
    assert_eq!(prev.grip(&brain, 0.5), Some(Vec2::X * 0.5));
    assert_eq!(prev.target(&brain, 0.25), vec2(1., 0.25));
    brain.combat.recovery = 1;
    assert_eq!(prev.target(&brain, 0.25), brain.target);
    brain.combat.recovery = 0;
    brain.facing = -1.;
    assert_eq!(prev.target(&brain, 0.), brain.target);
    brain.teleport(Vec2::splat(12.));
    assert_eq!(prev.grip(&brain, 0.), brain.combat.floating_grip);
}

#[derive(Component)]
#[require(crate::play::Terrain)]
struct Carried {
    source: Entity,
    registration: crate::held::Registration,
    part: WeaponPart,
}

#[derive(Clone, Copy, PartialEq)]
enum WeaponPart {
    Mounted,
    Club,
    Throw,
    Trail,
}

type CarriedSprites<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Carried,
        Option<&'static mut crate::pulse::PulseOrigin>,
        Option<&'static mut crate::held::ActionArt>,
        &'static mut Sprite,
        &'static mut Transform,
        &'static mut Visibility,
    ),
>;

fn carry(
    mut commands: Commands,
    population: Res<opponents::Population>,
    players: Query<&crate::play::Focus>,
    journey: Res<crate::play::Journey>,
    fixed: Res<Time<Fixed>>,
    (room, data): (Res<Room>, Res<CreatureData>),
    server: Res<crate::vector::Artwork>,
    frames: Res<crate::held::TrailFrames>,
    agents: Query<(
        &Prop,
        &Position,
        &Brain,
        &Health,
        Option<&crate::play::Depth>,
        Option<&PreviousAim>,
    )>,
    mut items: CarriedSprites,
) {
    // Interpolate the same control-frame poses for the weapon and trail.
    // Never feed presentation transforms back into the strike trace.
    let phase = control_phase(&population, &fixed);
    let grips = crate::play::Focus::held_entities(players);
    for (entity, held, muzzle, action, mut sprite, mut pose, mut visibility) in &mut items {
        let Ok((prop, pos, brain, hp, depth, previous)) = agents.get(held.source) else {
            commands.entity(entity).despawn();
            continue;
        };
        if !hp.alive() {
            commands.entity(entity).despawn();
            continue;
        }
        let trail = held.part == WeaponPart::Trail;
        let mut alpha = brain.veil.alpha();
        if held.part == WeaponPart::Throw {
            if !brain.throw_visible() {
                visibility.set_if_neq(Visibility::Hidden);
                continue;
            }
            visibility.set_if_neq(Visibility::Inherited);
        }
        if trail {
            let (opacity, empowered) = brain.club_trail();
            alpha *= opacity;
            if alpha <= 0. {
                visibility.set_if_neq(Visibility::Hidden);
                continue;
            }
            frames.apply(&mut sprite, empowered);
            visibility.set_if_neq(Visibility::Inherited);
        }
        let t = fixed.overstep_fraction();
        let center = brain.display_center(pos.0, t);
        let obj = &room.objects[prop.0];
        let species = &data.entries[&obj.id];
        let stats = &species.stats;
        let body_facing = brain.look_direction();
        let target = previous.map_or(brain.target, |prev| prev.target(brain, phase));
        let mount = stats.frame_mount().then(|| {
            let feet = center - Vec2::Y * obj.size[1] * 0.5;
            match previous {
                Some(prev) => prev.mount(brain, species, feet, target, t),
                None => brain.mount_pose(species, feet),
            }
        });
        let origin = mount
            .as_ref()
            .map_or(center + vec2(body_facing, 0.12), |m| m.grip);
        let (origin, facing, angle) = if held.part == WeaponPart::Throw {
            // WThrow.animate doesn't rotate or mirror the held grenade.
            (origin, 1., 0.)
        } else if held.part != WeaponPart::Mounted {
            brain.club_pose(origin, body_facing, phase)
        } else {
            let aim = target - origin;
            let facing = if stats.floating_weapon && brain.tracking && aim.x != 0. {
                aim.x.signum()
            } else {
                body_facing
            };
            let angle = if let Some(mount) = mount
                && !stats.floating_weapon
            {
                mount.angle
            } else if brain.tracking {
                aim.y.atan2(aim.x.abs()) * facing
            } else {
                -0.25 * facing
            };
            (origin, facing, angle)
        };
        if let Some(mut muzzle) = muzzle {
            muzzle.origin = origin;
            muzzle.left = facing < 0.;
            muzzle.angle = angle
                - if muzzle.left {
                    std::f32::consts::PI
                } else {
                    0.
                };
        }
        let mut offset = if let Some(mut action) = action
            && action.show(&server, &mut sprite, brain.club_action())
        {
            held.registration.action
        } else {
            held.registration.idle
        };
        offset.x *= facing;
        sprite.flip_x = facing < 0.;
        let carried = grips.contains(&held.source);
        sprite.color = if carried {
            Color::WHITE
        } else {
            journey.tint()
        }
        .with_alpha(alpha);
        pose.rotation = Quat::from_rotation_z(angle);
        let layer = creature_layer(
            stats.rig,
            carried,
            prop.draw_order(&room, depth).1,
            if trail { 2 } else { 1 },
        );
        pose.translation = origin.extend(layer) + pose.rotation * offset.extend(0.);
    }
}

type Drawable<'a> = (
    Entity,
    &'a Picture,
    Option<&'a BodyTracks>,
    &'a mut Sprite,
    &'a mut Transform,
    Option<&'a Corpse>,
    Option<&'a mut PictureFilter>,
    Option<&'a RadiationLight>,
);

fn creature_layer(rig: Rig, carried: bool, rank: usize, part: usize) -> f32 {
    if rig == Rig::Thunderhead {
        crate::client::actor_layer(2.9, rank, part)
    } else {
        crate::client::unit_layer(rank, carried, None, part)
    }
}

fn draw(
    mut commands: Commands,
    mut frames: crate::vector::actor::Frames<128>,
    (room, journey, players): (
        Res<Room>,
        Res<crate::play::Journey>,
        Query<&crate::play::Focus>,
    ),
    fixed: Res<Time<Fixed>>,
    population: Res<opponents::Population>,
    data: Res<CreatureData>,
    creatures: Query<(
        &Prop,
        &Position,
        &Brain,
        &Health,
        Option<&Remains>,
        Option<&crate::play::Depth>,
    )>,
    mut views: Query<Drawable>,
    mut lights: Query<(&mut Sprite, &mut Transform), Without<Picture>>,
) {
    let phase = control_phase(&population, &fixed);
    let grips = crate::play::Focus::held_entities(players);
    for (entity, picture, tracks, mut sprite, mut transform, corpse, form, light) in &mut views {
        let Ok((prop, position, brain, hp, remains, depth)) = creatures.get(picture.0) else {
            commands.entity(entity).despawn();
            continue;
        };
        let obj = &room.objects[prop.0];
        let species = &data.entries[&obj.id];
        let clips = &species.clips;
        let (sample, motion) =
            if hp.alive() || matches!(species.stats.rig, Rig::Thunderhead | Rig::Destr1) {
                if corpse.is_some() {
                    commands.entity(entity).remove::<Corpse>();
                }
                let i = brain.pose_frame(species);
                (
                    clips[&brain.clip].frames[i],
                    tracks.map(|body| body.live(brain, i, phase)),
                )
            } else if let Some(body) = remains.filter(|r| r.reforming() && r.revival < 20) {
                // UnitZombie.animate runs the original death poses in reverse.
                let i = usize::from(body.revival);
                let motion = tracks.map(|body| {
                    let node = body.0[&Clip::Die][i];
                    (node, node, 0.)
                });
                (clips[&Clip::Die].frames[i], motion)
            } else if clips.contains_key(&Clip::Die) && remains.is_some() {
                let now = fixed.elapsed_secs_f64() + fixed.overstep().as_secs_f64();
                // A species with no separate landing clip plays its die strip
                // exactly once, including while it is falling or being carried.
                let grounded = brain.standing() || !clips.contains_key(&Clip::Fall);
                let landing = clips.contains_key(&Clip::Fall)
                    && (!grounded || corpse.is_some_and(|c| c.landing));
                let pose = if let Some(state) = corpse.filter(|state| state.grounded == grounded) {
                    *state
                } else {
                    let state = Corpse {
                        since: Some(now),
                        landing,
                        grounded,
                    };
                    commands.entity(entity).insert(state);
                    state
                };
                let (clip, i, t) = pose.pose(species, now);
                let motion = tracks.map(|body| {
                    let nodes = &body.0[&clip];
                    (nodes[i], nodes[(i + 1).min(nodes.len() - 1)], t)
                });
                (clips[&clip].frames[i], motion)
            } else {
                commands.entity(entity).despawn();
                continue;
            };
        // Rotation through 180 degrees mirrors the registration point as
        // well as the image, independently of the patrol direction.
        let upended = brain.anchor == Some(Anchor::Slime);
        let climbing = species.stats.rig == Rig::Ant && brain.combat.climbing();
        let facing = if climbing {
            if (brain.facing > 0.) == brain.combat.climbing_up() {
                1.
            } else {
                -1.
            }
        } else if matches!(
            species.stats.rig,
            Rig::Necros | Rig::Thunderhead | Rig::Ttur | Rig::Destr1
        ) {
            1.
        } else if upended {
            -1.
        } else {
            brain.look_direction()
        };
        let mut frame = if let Some((a, b, t)) = motion {
            let density = sample.scale.recip().round().max(2.) as u32;
            let pose = frames.pair(a, b, t, density);
            if sprite.image != pose.image {
                sprite.image.clone_from(&pose.image);
            }
            crate::client::FramePlacement::body(pose, facing, density)
        } else {
            sample.placement(facing)
        };
        let mut offset = frame.offset;
        if upended {
            offset.y = 40. / TILE - offset.y;
        }
        let center = brain.display_center(position.0, fixed.overstep_fraction());
        let flip = facing < 0. && !matches!(species.stats.rig, Rig::Roller | Rig::Dront);
        if sprite.flip_y != upended || sprite.flip_x != flip {
            sprite.flip_y = upended;
            sprite.flip_x = flip;
        }
        // UnitPlayer.actTele brings the held object to the front of its
        // world layer. Keep the atlas untouched for S.A.T.S. and particles.
        let rig = species.stats.rig;
        let carried = rig != Rig::Thunderhead && grips.contains(&picture.0);
        let color = if carried {
            Color::WHITE
        } else {
            journey.tint()
        };
        let layer = creature_layer(rig, carried, prop.draw_order(&room, depth).1, 0);
        let mut pose = *transform;
        pose.scale.z = crate::client::part_step(layer);
        let mut tint = if hp.alive() {
            color.with_alpha(brain.opacity())
        } else {
            color
        };
        if let Some(mut form) = form {
            let shape = if !hp.alive() {
                PictureFilter::Material
            } else if brain.phasing()
                && let Some(aspect) = species.stats.aspect
            {
                // UnitAlicorn.nmColor is distinct from its levitation tint.
                let color = match aspect {
                    Aspect::Veil => [0x25, 0x3b, 0x8e],
                    Aspect::Blink => [0x55, 0x00, 0x88],
                    Aspect::Psy => [0x00, 0x99, 0x00],
                };
                PictureFilter::Phase {
                    color,
                    alpha: brain.opacity(),
                }
            } else if brain.in_shadow() {
                PictureFilter::Shadow(brain.opacity())
            } else if brain.ghost_form() {
                PictureFilter::Ghost(brain.opacity())
            } else {
                PictureFilter::Material
            };
            form.set_if_neq(shape);
            if shape != PictureFilter::Material {
                tint = color.with_alpha(0.);
            }
        }
        if species.stats.roost && brain.level.hero == 1 {
            // UnitBat.setHero scales the artwork about its feet, keeping
            // the original collision bounds and hanging anchor.
            frame.size *= 1.2;
            offset *= 1.2;
        }
        if brain.veil.slime() {
            frame.size.y *= 0.5;
            offset.y *= 0.5;
        }
        let rotation = || brain.turns.angle(brain.rotation, phase);
        let mut rotate = |pivot: Vec2, local: Vec2, angle: f32| {
            pose.rotation = Quat::from_rotation_z(angle);
            pose.translation = pivot.extend(layer) + pose.rotation * local.extend(0.);
        };
        if climbing {
            let angle = brain.facing * std::f32::consts::FRAC_PI_2;
            let feet = center + Vec2::X * (brain.facing * obj.size[0] * 0.5);
            rotate(feet, offset, angle);
        } else if rig == Rig::Fish && hp.alive() {
            let mut pivot = Vec2::from(clips[&brain.clip].mounts[brain.frame]) / TILE;
            pivot.x *= facing;
            let scale = if brain.level.hero == 1 { 1.2 } else { 1. };
            frame.size *= scale;
            let feet = center - Vec2::Y * (obj.size[1] * 0.5);
            rotate(feet + pivot, (offset - pivot) * scale, rotation());
        } else if rig == Rig::Msp {
            let size = Vec2::from(obj.size);
            let (angle, pivot) = match brain.anchor {
                Some(Anchor::Surface(field::Mount::Ceiling, _)) => {
                    (std::f32::consts::PI, Vec2::Y * size.y * 0.5)
                }
                Some(Anchor::Surface(field::Mount::Wall(side), _)) => (
                    side * std::f32::consts::FRAC_PI_2,
                    Vec2::X * side * size.x * 0.5,
                ),
                _ => (0., Vec2::NEG_Y * size.y * 0.5),
            };
            rotate(center + pivot, offset, angle);
        } else if rig == Rig::Thunderhead {
            pose.translation = (center - thunder::HIT_OFFSET).extend(layer);
        } else if matches!(rig, Rig::Roller | Rig::Dront) {
            rotate(center, offset, rotation());
        } else if matches!(
            rig,
            Rig::Vortex | Rig::Scythe | Rig::Spectre | Rig::Transmitter | Rig::Dron
        ) {
            // Rotate at the authored osn registration, not at the center
            // of its cropped picture. Both adjoined blade layers share it.
            let pivot = match rig {
                Rig::Dron => Vec2::from(clips[&Clip::Stay].mounts[brain.frame]) / TILE,
                Rig::Spectre => vec2(-4.15 * facing, 52.45) / TILE,
                Rig::Transmitter => vec2(0., 15.) / TILE,
                Rig::Scythe => vec2(4.9, 30.35) / TILE,
                _ => Vec2::Y * (20. / TILE),
            };
            let feet = center - Vec2::Y * obj.size[1] * 0.5;
            rotate(feet + pivot, offset - pivot, rotation());
        } else {
            // Release a climbing pose and reset the last live fish tilt on death.
            pose.rotation = Quat::IDENTITY;
            let height = remains.map_or(obj.size[1], |body| body.size.y);
            if let Some(jitter) = brain.collapse_shake() {
                offset += jitter;
            }
            pose.translation = (center - Vec2::Y * height * 0.5 + offset).extend(layer);
        }
        frame.update(&mut sprite);
        if sprite.color != tint {
            sprite.color = tint;
        }
        transform.set_if_neq(pose);
        if let Some(light) = light
            && let Ok((mut halo, mut local)) = lights.get_mut(light.0)
        {
            let amount = if !hp.alive() {
                0.
            } else if matches!(brain.veil, veil::Veil::Digging) {
                ((brain.frame as f32 + phase) * 0.05).clamp(0., 1.)
            } else {
                brain.opacity()
            };
            local.translation = (Vec2::Y * (obj.size[1] * 0.5 * amount) - offset).extend(1.);
            halo.color = Color::linear_rgba(0.12 * amount, 0.5 * amount, 0.04 * amount, amount);
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct Emissions<'w, 's> {
    events: MessageReader<'w, 's, Burst>,
    tiles: MessageReader<'w, 's, crate::breakable::TileImpact>,
    metal: MessageReader<'w, 's, Metal>,
    summons: MessageReader<'w, 's, SummonBurst>,
    statuses: MessageReader<'w, 's, StatusParticle>,
    flecks: MessageReader<'w, 's, Fleck>,
    ripples: MessageReader<'w, 's, Ripple>,
    hits: MessageReader<'w, 's, HitFx>,
    bubbles: MessageReader<'w, 's, crate::play::Bubble>,
    player_fx: MessageReader<'w, 's, crate::play::PlayerEmission>,
    traps: MessageReader<'w, 's, crate::play::TrapEffect>,
    levels: MessageReader<'w, 's, crate::play::LevelUp>,
    unlocks: MessageReader<'w, 's, crate::play::RemoteUnlock>,
    props: Query<'w, 's, (&'static Prop, &'static Position)>,
    creatures: Query<'w, 's, (&'static Prop, &'static Brain)>,
}

// Bullet.explLiquid leaves an emitter on each exposed top surface. The
// visual particles have no independent damage clock.
fn residue(room: &Room, center: Vec2, radius: f32, mut emit: impl FnMut(Vec2)) {
    let extent = Vec2::splat(radius);
    let lo = (center - extent).floor().as_ivec2().max(IVec2::ZERO);
    let hi = (center + extent)
        .floor()
        .as_ivec2()
        .min(ivec2(room.columns - 1, room.rows - 3));
    for x in lo.x..=hi.x {
        for y in lo.y..=hi.y {
            let tile = room.tile(x, y);
            if !(tile.solid || tile.shelf || tile.slope != 0)
                || tile.slope == 0 && room.tile(x, y + 1).solid
                || center.distance_squared(vec2(x as f32 + 0.5, y as f32 + 0.5)) >= radius * radius
            {
                continue;
            }
            let top = (y + 1) as f32 - f32::from(tile.cut) * 0.25;
            emit(vec2(
                x as f32 + 0.5 + (fastrand::f32() * 4. - 2.) / TILE,
                top,
            ));
        }
    }
}

// Emitter.cast applies overrides to each particle after sampling the part.
struct Cast {
    spread: Vec2,
    start_variation: u32,
    impulse: Vec2,
    cell: Option<u32>,
    alpha: f32,
    scale: f32,
    mirror: bool,
    defeat_frame: Option<u8>,
    layers: Option<RenderLayers>,
}

impl Default for Cast {
    fn default() -> Self {
        Self {
            spread: Vec2::ZERO,
            start_variation: 0,
            impulse: Vec2::ZERO,
            cell: None,
            alpha: 1.,
            scale: 1.,
            mirror: false,
            defeat_frame: None,
            layers: None,
        }
    }
}

fn emit(
    mut commands: Commands,
    (server, blend, flash_art): (
        Res<crate::vector::Artwork>,
        Res<ScreenBlend>,
        Res<crate::client::FlashSprites>,
    ),
    (mut sheets, mut last_defeat): (Local<HashMap<String, Handle<Image>>>, Local<u8>),
    (room, journey, visit): (
        Res<Room>,
        Res<crate::play::Journey>,
        Res<crate::play::RoomVisit>,
    ),
    data: Res<CreatureData>,
    player: crate::LocalActor<&Player>,
    story: Res<StoryState>,
    cameras: Query<(&PlayerView, Has<GuestView>)>,
    players: Query<(&PlayerId, &Vision, &Player)>,
    messages: Emissions,
    mut flashes: MessageWriter<Flash>,
) {
    let Emissions {
        mut events,
        mut metal,
        mut summons,
        mut tiles,
        mut statuses,
        mut flecks,
        mut ripples,
        mut hits,
        mut bubbles,
        mut player_fx,
        mut traps,
        mut levels,
        mut unlocks,
        props,
        creatures,
    } = messages;
    let load = |name: &str| server.load(format!("creatures/{name}"));
    if sheets.is_empty() || visit.is_changed() {
        // Warm short-lived sprays before contact. Arms and shields share the
        // same table but are loaded by their actors. The curse alone is 26 MiB.
        let curse = creatures.iter().any(|(_, brain)| brain.necr.is_some());
        if !curse {
            sheets.remove("magsymbol");
        }
        for name in data.effects.keys().map(String::as_str) {
            let warm = match name {
                "magsymbol" => curse,
                "moln_len" => false,
                "tele" | "teleport" | "impexpl" => true,
                _ => !room.base && !name.starts_with("vis"),
            };
            if warm {
                sheets.entry_ref(name).or_insert_with(|| load(name));
            }
        }
    }
    use crate::client::particles;
    let mut spray = |name: &str, count: u32, position: Vec2, cast: Cast| {
        // A species with no fragments skips the cast entirely.
        if count == 0 {
            return;
        }
        let e = &data.effects[name];
        let image = sheets.entry_ref(name).or_insert_with(|| load(name));
        let color = if e.tint { journey.tint() } else { Color::WHITE };
        let (flash_material, alpha) = match name {
            // Only the teleport departure spray needs the softer intensity.
            "tele" | "telered" => (Some(&flash_art.screen), cast.alpha * 0.78),
            "teleport" => (Some(&flash_art.arrival), cast.alpha),
            _ => (None, cast.alpha),
        };
        let material = match (e.blend, flash_material.is_none()) {
            (ParticleBlend::Screen, true) => Some(&blend.0),
            (ParticleBlend::Multiply, true) => Some(&blend.1),
            _ => None,
        };
        let premultiplied_tint = material.map(|_| color.to_linear());
        let scale = e.scale * cast.scale / TILE;
        let (w, h) = (e.w as f32, e.h as f32);
        let layer = particles::layer(e.sloy, matches!(e.blend, ParticleBlend::Screen));
        let offset = vec2(
            if cast.mirror {
                e.ax - w * 0.5
            } else {
                w * 0.5 - e.ax
            },
            e.ay - h * 0.5,
        );
        for _ in 0..particles::cast_count(count) {
            let cell = if e.anim == 0 {
                cast.cell.unwrap_or_else(|| fastrand::u32(0..e.count))
            } else {
                0
            };
            let velocity =
                particles::velocity(cast.impulse, e.dy, e.minv, e.rv, vec2(e.rdx, e.rdy));
            let gravity = e.grav + particles::variation(e.rgrav);
            let scale = scale * (1. - e.rsc + particles::variation(e.rsc));
            let rotation = particles::rotation(e.rot != 0.);
            let jitter = particles::jitter(cast.spread);
            let mut entity = commands.spawn((
                Sprite {
                    image: image.clone(),
                    color,
                    rect: Some(e.cell(cell)),
                    custom_size: Some(vec2(w, h) * scale),
                    flip_x: cast.mirror,
                    ..default()
                },
                rotation,
                Particle {
                    alpha,
                    fade: e.alph != 0,
                    fade_in: e.fade_in,
                    premultiplied_tint,
                    defeat_frame: cast.defeat_frame,
                    animation: if e.anim == 0 {
                        Animation::Still
                    } else {
                        Animation::Grid {
                            columns: e.columns,
                            frames: e.count,
                            loop_start: (e.anim == 2).then(|| fastrand::u32(0..e.count)),
                            step: e.frame_step,
                        }
                    },
                    spin: 0.,
                    age: if cast.start_variation == 0 {
                        0.
                    } else {
                        fastrand::u32(1..=cast.start_variation) as f32
                    },
                    layer,
                    position: position + jitter,
                    offset: offset * scale,
                    velocity,
                    gravity: gravity * GRAVITY,
                    brake: e.brake,
                    water: e.water,
                    lifetime: e.minliv + particles::variation(e.rliv).floor(),
                },
            ));
            if e.cloud {
                entity.insert(Cloud::new(position, vec2(w, h) * scale));
            }
            if let Some(layers) = &cast.layers {
                entity.insert(layers.clone());
            }
            if let Some(handle) = material {
                entity.insert(SpriteMaterial(handle.clone()));
            }
            if let Some(handle) = flash_material {
                entity.insert(SpriteMaterial(handle.clone()));
            }
        }
    };
    // UnitPlayer.animate emits once per source frame when 120 < 205 - n < 170.
    // A render frame may span zero or several of those frames.
    let now = story.defeat.floor().min(84.) as u8;
    for frame in (*last_defeat + 1).max(36)..=now {
        let origin = player.feet + Vec2::X * (20. * f32::from(player.facing) / TILE);
        spray(
            "die_spark",
            1,
            origin,
            Cast {
                spread: Vec2::X * (120. / TILE),
                defeat_frame: Some(frame),
                ..default()
            },
        );
    }
    *last_defeat = now;
    for &crate::play::RemoteUnlock(target) in unlocks.read() {
        if let Ok((prop, center)) = props.get(target) {
            // Interact.shine staggers the animation of ten stationary glints.
            spray(
                "unlock",
                10,
                center.0,
                Cast {
                    spread: room.objects[prop.0].size.into(),
                    start_variation: 6,
                    ..default()
                },
            );
        }
    }
    for level in levels.read() {
        if let Some((_, _, actor)) = players.iter().find(|(id, ..)| **id == level.owner) {
            let center = actor.center(&room);
            spray("gold_spark", 25, center, default());
        }
    }
    for bubble in bubbles.read() {
        spray("bubble", 1, bubble.0, default());
    }
    for emission in player_fx.read() {
        use crate::play::PlayerEmission;
        let (name, center) = match *emission {
            PlayerEmission::Poison(pos) => ("poison", pos),
            PlayerEmission::Flame(pos) => ("flame", pos),
            PlayerEmission::Fetter(pos) => ("slow", pos),
            PlayerEmission::FlightTrail { center, velocity } => {
                let jitter = particles::jitter(Vec2::splat(4.));
                spray(
                    "magrun",
                    1,
                    center,
                    Cast {
                        impulse: velocity * 0.5 + jitter,
                        ..default()
                    },
                );
                continue;
            }
            PlayerEmission::Alicorn(center) => {
                spray("redray", 40, center, default());
                continue;
            }
            PlayerEmission::Teleport { from, to, size } => {
                spray(
                    "tele",
                    30,
                    from,
                    Cast {
                        spread: size,
                        ..default()
                    },
                );
                spray("teleport", 1, to, default());
                continue;
            }
            PlayerEmission::Morph(center) => {
                spray("black", 30, center, default());
                continue;
            }
            PlayerEmission::Transform(center) => {
                spray("black", 15, center, default());
                continue;
            }
            PlayerEmission::Blood { center, count } => {
                spray("blood", count, center, default());
                continue;
            }
            PlayerEmission::Blind(feet) => {
                let offset = particles::jitter(vec2(600., 400.)) / TILE;
                ("blind", feet + offset)
            }
        };
        let effect = &data.effects[name];
        spray(
            name,
            1,
            center,
            Cast {
                spread: vec2(effect.rx, effect.ry) / TILE,
                ..default()
            },
        );
    }
    for event in traps.read() {
        use crate::play::TrapVisual;
        match event.visual {
            TrapVisual::Plasma => spray("plaexpl", 1, event.center, default()),
            // ttexpl and ttplaexpl reuse the regular sheets with scale=2, rsc=0.5.
            TrapVisual::ThunderheadBlast | TrapVisual::ThunderheadPlasma => spray(
                if event.visual == TrapVisual::ThunderheadBlast {
                    "expl"
                } else {
                    "plaexpl"
                },
                1,
                event.center,
                Cast {
                    scale: 1.5 + fastrand::f32() * 0.5,
                    ..default()
                },
            ),
            TrapVisual::Emp => spray("impexpl", 1, event.center, default()),
            TrapVisual::Gas => spray("gas", 1, event.center, default()),
            TrapVisual::PinkCloud => spray("pinkgas", 1, event.center, default()),
            TrapVisual::Ice => {
                spray("iceexpl", 1, event.center, default());
                spray("snow", 16, event.center, default());
            }
            TrapVisual::Bale => {
                spray(
                    "balefire",
                    1,
                    event.center + Vec2::Y * (60. / TILE),
                    default(),
                );
                flashes.write(Flash("baleblast", event.center));
            }
            TrapVisual::Sparkle => {
                spray("expl", 1, event.center, default());
                flashes.write(Flash("sparkleexpl", event.center));
                spray("iskr", 16, event.center, default());
            }
            TrapVisual::Fire | TrapVisual::Acid => {
                let (liquid, lift) = if event.visual == TrapVisual::Acid {
                    spray("acidexpl", 1, event.center, default());
                    spray("acidkap", fastrand::u32(30..35), event.center, default());
                    ("acid", 0.)
                } else {
                    spray("fireexpl", 1, event.center, default());
                    spray("flare", 1, event.center, default());
                    spray("iskr", 16, event.center, default());
                    ("fire", 33. / TILE)
                };
                residue(&room, event.center, event.radius, |at| {
                    spray(liquid, 1, at + Vec2::Y * lift, default());
                });
            }
            TrapVisual::Underwater => {
                spray("explw", 1, event.center, default());
                for _ in 0..30 {
                    spray(
                        "bubble",
                        1,
                        event.center,
                        Cast {
                            spread: Vec2::splat(100. / TILE),
                            impulse: particles::jitter(Vec2::splat(10.)),
                            ..default()
                        },
                    );
                }
            }
            TrapVisual::Alarm | TrapVisual::Flash => {}
        }
    }
    for (center, flash) in tiles.read().filter_map(|hit| hit.flash(&room.name)) {
        use crate::breakable::TileFlash;
        let effect = match flash {
            TileFlash::BarrierHit => {
                spray("pole", 5, center, default());
                continue;
            }
            TileFlash::Burn => "bur",
            TileFlash::Melt => "plav",
            TileFlash::Secret | TileFlash::Barrier => "fake",
        };
        spray(effect, 1, center, default());
        if flash == TileFlash::Barrier {
            spray(
                "pole",
                10,
                center,
                Cast {
                    spread: Vec2::ONE,
                    ..default()
                },
            );
        }
    }
    for Metal(center) in metal.read() {
        spray("metal", 3, *center, default());
    }
    for event in summons.read() {
        match *event {
            SummonBurst::Field { center, size } => {
                spray(
                    "pole",
                    12,
                    center,
                    Cast {
                        spread: size,
                        ..default()
                    },
                );
            }
            SummonBurst::Moon(center) => spray("blue_spark", 25, center, default()),
            SummonBurst::Phoenix(center) => spray("green_spark", 25, center, default()),
            SummonBurst::Owl(center) => spray("orange_spark", 25, center, default()),
        }
    }
    for particle in statuses.read() {
        if let Ok((prop, center)) = props.get(particle.source) {
            let fx = &data.effects[particle.name];
            let actor = &room.objects[prop.0];
            if particle.name == "vsos" {
                let direction =
                    (center.0 - thunder::HIT_OFFSET - particle.position).normalize_or_zero();
                let jitter = particles::jitter(Vec2::splat(4.));
                spray(
                    "vsos",
                    1,
                    particle.position,
                    Cast {
                        impulse: direction * 36. + jitter,
                        scale: 6.,
                        ..default()
                    },
                );
                continue;
            }
            if particle.name == "discharge" {
                spray("iskr", 5, particle.position, default());
            }
            let (count, spread) = match particle.name {
                "tele" | "telered" => (30, Vec2::from(actor.size)),
                "unlock" => (1, Vec2::splat(20. / TILE)),
                // Interact.signal precedes the coordinated door change.
                "red" | "green" => (6, Vec2::from(actor.size) * vec2(0.5, 0.8)),
                "black" if actor.id == "bossnecr" => (20, Vec2::ZERO),
                "blood" if actor.is_blood_moon() => (100, Vec2::from(actor.size) * 0.5),
                _ => (1, vec2(fx.rx, fx.ry) / TILE),
            };
            spray(
                particle.name,
                count,
                particle.position,
                Cast {
                    spread,
                    ..default()
                },
            );
        }
    }
    for fleck in flecks.read() {
        spray(fleck.name, 1, fleck.position, default());
    }
    for ripple in ripples.read() {
        if ripple
            .source
            .is_some_and(|source| !creatures.contains(source))
        {
            continue;
        }
        // Footsteps draw above the exploration mask. Share a single ring
        // only between cameras whose observer cannot see its source.
        let layers = if let Some(at) = ripple.unseen {
            let visible_to = cameras.iter().filter_map(|(view, guest)| {
                let (_, vision, _) = players.get(view.owner).ok()?;
                (!vision.sees_unit(at)).then(|| view_layer(guest))
            });
            let Some(layers) = visible_to.reduce(|a, b| a | b) else {
                continue;
            };
            Some(layers)
        } else {
            None
        };
        spray(
            ripple.name,
            1,
            ripple.feet,
            Cast {
                spread: Vec2::splat(40. / TILE),
                alpha: ripple.alpha,
                layers,
                ..default()
            },
        );
    }
    let avatar = |body: Rect| wounds::Body {
        center: body.center(),
        size: body.size(),
        mass: Player::MASS,
        blood: "blood",
    };
    for hit in hits.read() {
        match *hit {
            HitFx::Projectile {
                body,
                at,
                direction,
                wound,
            } => avatar(body).emit(wound, Some((at, direction)), &mut spray),
            HitFx::Contact {
                contact,
                wound,
                body,
                scale,
            } => {
                if let Some(body) = body {
                    avatar(body).emit(wound, None, &mut spray);
                }
                if let Some(contact) = contact {
                    let effect = match wound.kind {
                        10 => "buma",
                        16 => "bumn",
                        _ => "bum",
                    };
                    spray(effect, 1, contact, Cast { scale, ..default() });
                }
            }
        }
    }
    for burst in events.read() {
        let Ok((prop, brain)) = creatures.get(burst.source) else {
            continue;
        };
        let species = &data.entries[&room.objects[prop.0].id];
        let stats = &species.stats;
        let explodes = burst.death == Some(Death::Physical)
            && (!stats.corpse || room.objects[prop.0].in_wave());
        if stats.rig.machine() && burst.wound.amount <= 0. && burst.death.is_none() {
            continue;
        }
        if brain.warded() {
            spray("pole", 1, burst.contact, default());
            continue;
        }
        if stats.rig == Rig::Scythe || brain.ghost_form() {
            continue;
        }
        if stats.rig == Rig::Necros {
            if burst.death.is_some() {
                spray("black", 24, burst.center, default());
            }
            continue;
        }
        if stats.rig.machine() {
            // Unit.damage adds the field ripple at the projectile contact
            // (Thunderhead's material 10), independent of the death burst.
            if stats.rig == Rig::Thunderhead && !burst.periodic && burst.direction != Vec2::ZERO {
                spray("pole2", 1, burst.contact, default());
            }
            // Projectile impacts own sparks. Only a broken chassis sheds metal.
            if explodes || burst.death == Some(Death::Shatter) {
                let count = match stats.rig {
                    Rig::Bossultra | Rig::Bossdron | Rig::Thunderhead => 22,
                    Rig::Sentinel => 12,
                    _ => 4,
                };
                spray("metal", count, burst.center, default());
                match stats.rig {
                    Rig::Sentinel | Rig::Ttur => spray("expl", 1, burst.center, default()),
                    Rig::Bossultra | Rig::Bossdron | Rig::Eqd => (),
                    _ => spray("miniexpl", 1, burst.center, default()),
                }
            }
            continue;
        }
        if explodes {
            let feet = burst.center - Vec2::Y * burst.size.y * 0.5;
            spray(
                &stats.blood,
                stats.mass as u32,
                feet,
                Cast {
                    spread: burst.size * 0.5,
                    ..default()
                },
            );
            spray(
                if stats.id == "eant" {
                    "schep"
                } else {
                    "shmatok"
                },
                u32::from(stats.fragments),
                burst.center,
                // UnitMonstrik.expl and UnitBloat.expl select different
                // one-based variants of the same fragment symbol.
                Cast {
                    cell: Some(u32::from(stats.flying || stats.fixed)),
                    ..default()
                },
            );
            if stats.flying {
                spray("bloat_kap", fastrand::u32(4..=6), burst.center, default());
            }
        }
        let target = wounds::Body {
            center: burst.center,
            size: burst.size,
            mass: stats.mass / 50.,
            blood: &stats.blood,
        };
        let projectile = (!burst.periodic && burst.direction != Vec2::ZERO)
            .then_some((burst.contact, burst.direction));
        target.emit(burst.wound, projectile, &mut spray);
    }
}
