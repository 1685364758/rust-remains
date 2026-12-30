//! Keep art for the previous room and the most likely next exit.
//! The simulation scheduler owns room activity independently.
use super::*;
use crate::{
    creature::view::Picture,
    play::{Entering, Terrain},
};
use bevy::{asset::LoadState, ecs::system::SystemParam};
use std::collections::HashMap;

type Root = (ArtKey, Handle<RoomImages>);
type Sheets = HashMap<AssetId<Image>, Handle<Image>>;

#[derive(Default)]
pub(super) struct Recent {
    previous: Option<Root>,
    ahead: Option<Root>,
    sheets: Sheets,
    attached: Vec<Handle<Image>>,
}

impl RoomArt {
    fn cached(&self, room: &Room) -> Option<&Handle<RoomImages>> {
        if self.artwork.matches(room) {
            return Some(&self.active);
        }
        self.recent
            .previous
            .iter()
            .chain(&self.recent.ahead)
            .find_map(|(key, handle)| key.matches(room).then_some(handle))
    }
}

#[derive(SystemParam)]
pub(super) struct Preload<'w> {
    art: ResMut<'w, RoomArt>,
    server: Res<'w, AssetServer>,
    media: Res<'w, crate::content::Media>,
}

impl Preload<'_> {
    fn room(&mut self, room: &Room, sky: Option<&crate::room::SkyLayer>) {
        if self.art.cached(room).is_some() {
            return;
        }
        let key = ArtKey::new(room);
        let handle = key.load(&self.server);
        self.art.recent.ahead = Some((key, handle));

        // Warm compressed pages only. Actor spawning still owns the GPU sheets.
        let props = room.objects.iter().filter(|o| o.enabled).map(|o| {
            if o.kind == Kind::Creature {
                format!("creatures/{}.rgba", o.id)
            } else {
                format!("room/{}-closed.rgba", o.id)
            }
        });
        self.media
            .graphics
            .prefetch(props.chain(sky.into_iter().map(|s| format!("skies/{}.rgba", s.image))));
    }
}

pub(super) fn prepare_land(room: Res<Room>, journey: Res<Journey>, mut preload: Preload) {
    preload.room(&room, journey.region.skies.get(&journey.at));
}

// Room entities, including carried weapons, can disappear in FixedUpdate,
// before the outgoing views are sampled. Take their sheets once after entry.
// They compete for the same pixel budget as the other sprites on exit.
pub(super) fn remember_attachments(
    title: Option<Res<title::Title>>,
    mut art: ResMut<RoomArt>,
    sprites: Query<&Sprite, Or<(With<Prop>, With<ChildOf>, With<Terrain>)>>,
) {
    if title.is_some() {
        art.recent = Recent::default();
        return;
    }
    let attached = &mut art.recent.attached;
    attached.clear();
    for sprite in &sprites {
        if sprite.image.path().is_some_and(|p| {
            ["room", "held", "creatures"]
                .iter()
                .any(|dir| p.path().starts_with(dir))
        }) {
            attached.push(sprite.image.clone());
        }
    }
}

type RoomSprite = Or<(With<View>, With<Picture>)>;

#[derive(SystemParam)]
pub(super) struct Visit<'w, 's> {
    journey: Res<'w, Journey>,
    sky: Query<'w, 's, (&'static camera::Sky, &'static Sprite)>,
    sprites: Query<'w, 's, (&'static Sprite, Option<&'static PropImages>), RoomSprite>,
    images: Res<'w, Assets<Image>>,
}

impl Visit<'_, '_> {
    pub(super) fn enter(
        &self,
        art: &mut RoomArt,
        room: &Room,
        server: &AssetServer,
        replaced: bool,
    ) {
        let key = ArtKey::new(room);
        // A committed land can already have an in-flight root. Keep that
        // handle across the reset, never any of the outgoing attachments.
        let active = art
            .cached(room)
            .cloned()
            .unwrap_or_else(|| key.load(server));
        let recent = &mut art.recent;
        if replaced {
            *recent = Recent::default();
        } else if !art.artwork.template.is_empty() {
            if active != art.active {
                recent.previous = Some((
                    std::mem::take(&mut art.artwork),
                    std::mem::take(&mut art.active),
                ));
            }
            self.remember_sheets(recent, room);
        }
        recent.ahead = None;
        art.artwork = key;
        art.active = active;
        art.entering = STREAMED;
    }

    // At the end of the fixed loop these are still the outgoing views. Bevy
    // tracks dropped handles in PreUpdate, after the incoming Update has had
    // a chance to request its own sheets. Anonymous vector canvases already
    // have owners. Keep at most one room's three RGBA planes of native images.
    fn remember_sheets(&self, recent: &mut Recent, room: &Room) {
        let sheets = &mut recent.sheets;
        sheets.clear();
        let mut budget = (room.columns * room.rows * 3) as u64 * TILE as u64 * TILE as u64;
        let mut keep = |handle: &Handle<Image>| {
            if handle.path().is_none() || sheets.contains_key(&handle.id()) {
                return;
            }
            if let Some(image) = self.images.get(handle) {
                let pixels = u64::from(image.width()) * u64::from(image.height());
                if pixels <= budget {
                    budget -= pixels;
                    sheets.insert(handle.id(), handle.clone());
                }
            }
        };
        // The camera keeps a shared sky alive even when its tint changes.
        // Only charge the previous room for a sky the camera will release.
        let next_sky = self.journey.region.skies.get(&self.journey.at);
        if let Ok((sky, sprite)) = self.sky.single()
            && next_sky.is_none_or(|next| next.image != sky.0)
        {
            keep(&sprite.image);
        }
        for (sprite, _) in &self.sprites {
            keep(&sprite.image);
        }
        for image in recent.attached.drain(..) {
            keep(&image);
        }
        for (_, sprite) in &self.sprites {
            if let Some(s) = sprite {
                keep(&s.closed);
                for image in [&s.open, &s.active, &s.broken, &s.entering]
                    .into_iter()
                    .flatten()
                {
                    keep(image);
                }
            }
        }
    }
}

pub(super) fn predict(
    room: Res<Room>,
    actor: Single<&Player>,
    clock: Res<Time<Virtual>>,
    entering: Query<&Prop, Changed<Entering>>,
    journey: Res<Journey>,
    mut preload: Preload,
) {
    if room.open_sky
        || room.trial.is_some()
        || actor.fetter.is_some()
        || journey.travel.is_some()
        || journey.room_locked()
        || clock.is_paused()
    {
        return;
    }
    let next = if entering
        .iter()
        .any(|p| room.objects[p.0].kind == Kind::Passage)
    {
        journey.region.rooms.get_key_value(&journey.other_floor())
    } else {
        // Explicit doors and committed destinations can replace a running prediction.
        if preload.art.pending
            || preload
                .art
                .recent
                .ahead
                .as_ref()
                .is_some_and(|(_, handle)| {
                    matches!(preload.server.load_state(handle.id()), LoadState::Loading)
                })
        {
            return;
        }
        approaching_edge(&room, &journey, &actor)
    };
    if let Some((at, room)) = next {
        preload.room(room, journey.region.skies.get(at));
    }
}

fn approaching_edge<'a>(
    room: &Room,
    journey: &'a Journey,
    actor: &Player,
) -> Option<(&'a crate::room::RoomKey, &'a Room)> {
    // Leave time for composition and GPU upload. The browser may spread
    // composition over several turns. Only the simulation commits the exit.
    let lead = if STREAMED { 6. } else { 3. };
    let step = actor.velocity * (lead / REFERENCE_HZ);
    let size = vec2(room.player.width - 4. / TILE, actor.height(room));
    let half = room.player.width * 0.5;
    let low = vec2(half, 0.);
    let high = vec2(room.columns as f32 - half, room.rows as f32 - size.y);
    for axis in 0..2 {
        if step[axis] == 0. {
            continue;
        }
        let edge = if step[axis] > 0. { high } else { low };
        let distance = edge[axis] - actor.feet[axis];
        if distance.abs() > step[axis].abs() {
            continue;
        }
        let mut outward = Vec2::ZERO;
        outward[axis] = step[axis].signum();
        // Use the actual entrance inset and clearance rules. A diagonal jump
        // can reach a different opening than the one beside the player now.
        let mut from = actor.feet + step * (distance / step[axis]).max(0.);
        from[axis] = edge[axis];
        if room.clear_for(from, size)
            && let Some(crate::play::Boundary::Passage(target, _)) =
                journey.boundary(room, from, size.y, outward)
        {
            return journey.region.rooms.get_key_value(&target);
        }
    }
    None
}

#[test]
fn preloaded_images_match_the_lit_template_orientation_and_carved_cells() {
    let mut room = crate::creature::tests::arena();
    room.template = Some("@power-on/plant/door".into());
    room.apertures = vec![[0, 1], [1, 1]];
    let mut art = RoomArt::default();
    art.recent.ahead = Some((ArtKey::new(&room), Handle::default()));
    room.name = "another instance".into();
    room.tiles[0].broken = true;
    assert!(art.cached(&room).is_some());
    room.mirrored = !room.mirrored;
    assert!(art.cached(&room).is_none());
    room.mirrored = !room.mirrored;
    room.apertures[1] = [0, 2];
    assert!(art.cached(&room).is_none());
    room.apertures[1] = [1, 1];
    room.template = Some("@power-off/plant/door".into());
    assert!(art.cached(&room).is_none());
}

#[test]
fn committed_land_keeps_the_inflight_root_until_its_layers_arrive() {
    use crate::play::save::Loaded;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<RoomImages>()
        .init_resource::<Journey>()
        .add_message::<Loaded>()
        .add_systems(Update, backdrop);
    let world = app.world_mut();
    let mut room = crate::creature::tests::arena();
    room.name = "same room".into();
    let rooms = world.resource::<Assets<RoomImages>>();
    let incoming = rooms.reserve_handle();
    let mut art = RoomArt {
        name: room.name.clone(),
        artwork: ArtKey::new(&room),
        active: rooms.reserve_handle(),
        ..default()
    };
    art.recent.attached.push(Handle::default());
    room.apertures.push([0, 1]);
    art.recent.ahead = Some((ArtKey::new(&room), incoming.clone()));
    world.insert_resource(art);
    world.insert_resource(room);
    world.spawn(Player::new(vec2(4., 1.)));
    world.write_message(Loaded);
    world.run_schedule(Update);
    let art = world.resource::<RoomArt>();
    assert_eq!(art.active, incoming);
    assert!(art.pending && art.recent.attached.is_empty() && art.recent.ahead.is_none());
    world
        .resource_mut::<Assets<RoomImages>>()
        .insert(
            incoming.id(),
            RoomImages {
                background: default(),
                foreground: default(),
                water: default(),
                light: Vec::new(),
            },
        )
        .unwrap();
    world.run_schedule(Update);
    assert!(!world.resource::<RoomArt>().pending);
}

#[test]
fn edge_warmup_requires_outward_motion_and_an_open_path_at_arrival() {
    let mut room = crate::creature::tests::arena();
    let mut journey = Journey::default();
    let next = [1, 0, 0];
    journey.region.rooms.insert(next, room.clone());
    let mut actor = Player::new(vec2(7., 1.));
    assert!(approaching_edge(&room, &journey, &actor).is_none());
    actor.velocity.x = -6.;
    assert!(approaching_edge(&room, &journey, &actor).is_none());
    actor.velocity.x = 6.;
    assert!(approaching_edge(&room, &journey, &actor).is_some());
    let remaining = room.columns as f32 - room.player.width * 0.5 - actor.feet.x;
    actor.velocity = vec2(remaining, 1.1) * REFERENCE_HZ / 2.;
    room.tiles[15].solid = true;
    assert!(approaching_edge(&room, &journey, &actor).is_some());
    actor.velocity.y = 0.;
    assert!(approaching_edge(&room, &journey, &actor).is_none());
    room.tiles[15].solid = false;

    let wall = room.columns as usize;
    journey.region.rooms.get_mut(&next).unwrap().tiles[wall].solid = true;
    assert!(approaching_edge(&room, &journey, &actor).is_none());
    room.tiles.fill(default());
    journey.region.rooms.insert([0, 1, 0], room.clone());
    actor.feet = vec2(4., 0.5);
    actor.velocity = vec2(0., -8.);
    assert!(approaching_edge(&room, &journey, &actor).is_some());
    room.tiles[4].solid = true;
    assert!(approaching_edge(&room, &journey, &actor).is_none());
}
