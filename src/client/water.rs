//! Grafon draws a surface only where the cell above is open air.
use super::{Room, TILE, WATER_Z};
use bevy::prelude::*;

type Span = (usize, usize, usize, bool); // x, y, length, surface

#[derive(Default)]
pub(super) struct Strips {
    pub revision: u32,
    image: Option<AssetId<Image>>,
    sprites: Vec<(Entity, Span)>,
}

fn strips(room: &Room, mut draw: impl FnMut(Span)) {
    let width = room.columns as usize;
    for (y, row) in room.tiles.chunks_exact(width).enumerate() {
        // Location.getTile returns an empty cell above the top row.
        let exposed = |x: usize| {
            room.tiles
                .get((y + 1) * width + x)
                .is_none_or(|above| !above.solid && !above.water)
        };
        let mut x = 0;
        while x < width {
            if !row[x].water {
                x += 1;
                continue;
            }
            let start = x;
            let surface = exposed(x);
            x += 1;
            while x < width && row[x].water && exposed(x) == surface {
                x += 1;
            }
            draw((start, y, x - start, surface));
        }
    }
}

impl Strips {
    pub fn clear(&mut self, commands: &mut Commands) {
        for (id, _) in self.sprites.drain(..) {
            commands.entity(id).despawn();
        }
    }

    pub fn update(&mut self, commands: &mut Commands, room: &Room, image: &Handle<Image>) {
        self.revision = room.sight.revision;
        let retinted = self.image.replace(image.id()) != Some(image.id());
        let mut count = 0;
        strips(room, |span @ (x, y, length, surface)| {
            // A door or a breach can change sight without touching this span.
            let index = count;
            count += 1;
            let slot = self.sprites.get_mut(index);
            if !retinted && slot.as_ref().is_some_and(|(_, previous)| *previous == span) {
                return;
            }
            let size = vec2(length as f32, 1.);
            let origin = vec2(0., if surface { 0. } else { TILE });
            let position = vec2(x as f32, y as f32) + size * 0.5;
            let strip = (
                Sprite {
                    image: image.clone(),
                    rect: Some(Rect::from_corners(origin, origin + size * TILE)),
                    custom_size: Some(size),
                    ..default()
                },
                Transform::from_translation(position.extend(WATER_Z)),
            );
            if let Some((id, previous)) = slot {
                commands.entity(*id).insert(strip);
                *previous = span;
            } else {
                self.sprites.push((commands.spawn(strip).id(), span));
            }
        });
        for (id, _) in self.sprites.drain(count..) {
            commands.entity(id).despawn();
        }
    }
}

#[test]
fn water_surface_tracks_the_row_above_after_breaks_and_drainage() {
    let mut room = Room::test_grid(4, 2);
    for i in [0, 1, 2, 6, 7] {
        room.tiles[i].water = true;
    }
    room.tiles[5].solid = true;
    let spans = |room: &Room| {
        let mut result = Vec::new();
        strips(room, |span| result.push(span));
        result
    };
    assert_eq!(
        spans(&room),
        [(0, 0, 1, true), (1, 0, 2, false), (2, 1, 2, true)]
    );
    room.tiles[5].solid = false;
    room.tiles[6].water = false;
    assert_eq!(spans(&room), [(0, 0, 3, true), (3, 1, 1, true)]);
}

#[test]
fn water_only_rewrites_changed_spans_unless_the_image_changes() {
    let mut room = Room::test_grid(3, 2);
    room.tiles[0].water = true;
    room.tiles[2].water = true;
    let images = Assets::<Image>::default();
    let image = images.reserve_handle();
    let mut world = World::new();
    let mut water = Strips::default();
    let mut update = |room: &Room, image: &Handle<Image>| {
        world.clear_trackers();
        water.update(&mut world.commands(), room, image);
        world.flush();
        world
            .query_filtered::<Entity, Changed<Sprite>>()
            .iter(&world)
            .count()
    };
    assert_eq!(update(&room, &image), 2);
    room.tiles[4].solid = true;
    assert_eq!(update(&room, &image), 0);
    room.tiles[3].solid = true;
    assert_eq!(update(&room, &image), 1);
    assert_eq!(update(&room, &images.reserve_handle()), 2);
}
