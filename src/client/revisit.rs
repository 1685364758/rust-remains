//! Keep art for the previous room and the most likely next exit.
//! The simulation scheduler owns room activity independently.
use super::*;
use crate::{creature::view::Picture, play::Entering};
use bevy::ecs::system::SystemParam;
use std::collections::HashMap;

type Root = (String, Handle<RoomImages>);
type Sheets = HashMap<AssetId<Image>, Handle<Image>>;

#[derive(Default)]
pub(super) struct Recent {
    previous: Option<Root>,
    ahead: Option<Root>,
    sheets: Sheets,
    attached: Vec<Handle<Image>>,
}

impl Recent {
    pub(super) fn get(&self, key: &str) -> Option<&Handle<RoomImages>> {
        self.previous
            .iter()
            .chain(&self.ahead)
            .find_map(|(name, handle)| (name == key).then_some(handle))
    }

    pub(super) fn warm(&mut self, key: &str, server: &AssetServer) {
        self.ahead = Some((key.to_owned(), RoomImages::load(server, key)));
    }
}

// Props and their children can disappear in FixedUpdate, before the
// outgoing views are sampled. Take their named sheets once after entry.
// They compete for the same pixel budget as the other sprites on exit.
pub(super) fn remember_attachments(
    title: Option<Res<title::Title>>,
    mut art: ResMut<RoomArt>,
    sprites: Query<&Sprite, Or<(With<Prop>, With<ChildOf>)>>,
) {
    if title.is_some() {
        art.recent = Recent::default();
        return;
    }
    let attached = &mut art.recent.attached;
    attached.clear();
    for sprite in &sprites {
        if sprite
            .image
            .path()
            .is_some_and(|p| p.path().starts_with("room"))
        {
            attached.push(sprite.image.clone());
        }
    }
}

type RoomSprite = (
    Without<Backdrop>,
    Or<(With<View>, With<Picture>, With<camera::Sky>)>,
);

#[derive(SystemParam)]
pub(super) struct Visit<'w, 's> {
    actor: Single<'w, 's, &'static Player>,
    entering: Query<'w, 's, &'static Prop, Changed<Entering>>,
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
        let key = room.artwork();
        let recent = &mut art.recent;
        if replaced {
            *recent = Recent::default();
        }
        let active = recent
            .get(key)
            .cloned()
            .unwrap_or_else(|| RoomImages::load(server, key));
        if !replaced && !art.artwork.is_empty() {
            if active != art.active {
                recent.previous = Some((
                    std::mem::take(&mut art.artwork),
                    std::mem::take(&mut art.active),
                ));
            }
            self.remember_sheets(recent, room);
        }
        recent.ahead = None;
        key.clone_into(&mut art.artwork);
        art.active = active;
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

    pub(super) fn approaching<'a>(&self, room: &Room, journey: &'a Journey) -> Option<&'a Room> {
        if room.open_sky || room.trial.is_some() || self.actor.fetter.is_some() {
            return None;
        }
        let [x, y, z] = journey.at;
        if self
            .entering
            .iter()
            .any(|p| room.objects[p.0].kind == Kind::Passage)
        {
            return journey.region.rooms.get(&[x, y, 1 - z]);
        }
        approaching_edge(room, journey, &self.actor)
    }
}

fn approaching_edge<'a>(room: &Room, journey: &'a Journey, actor: &Player) -> Option<&'a Room> {
    // Two reference frames cover the measured layer-composition P95. Leave
    // one more frame for upload. The simulation still owns the actual exit.
    let step = actor.velocity * (3. / REFERENCE_HZ);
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
            return journey.region.rooms.get(&target);
        }
    }
    None
}

#[test]
fn edge_warmup_requires_outward_motion_and_an_open_border() {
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

#[test]
fn diagonal_warmup_uses_the_opening_at_arrival() {
    let mut room = crate::creature::tests::arena();
    let mut journey = Journey::default();
    let next = [1, 0, 0];
    journey.region.rooms.insert(next, room.clone());
    let mut actor = Player::new(vec2(7., 1.));
    let remaining = room.columns as f32 - room.player.width * 0.5 - actor.feet.x;
    actor.velocity = vec2(remaining, 1.1) * REFERENCE_HZ / 2.;
    room.tiles[15].solid = true;
    assert!(approaching_edge(&room, &journey, &actor).is_some());
    actor.velocity.y = 0.;
    assert!(approaching_edge(&room, &journey, &actor).is_none());
}
