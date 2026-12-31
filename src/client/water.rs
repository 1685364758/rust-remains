//! Grafon draws a surface only where the cell above is open air.
use super::{Room, TERRAIN_Z, TILE, WATER_Z};
use bevy::prelude::*;

type Span = (usize, usize, usize, bool); // x, y, length, surface

#[derive(Clone, Copy, PartialEq)]
struct Patch {
    center: Vec3,
    uv: Rect,
}

#[derive(Default)]
pub(super) struct Strips {
    pub revision: u32,
    image: Option<AssetId<Image>>,
    sprites: Vec<(Entity, Patch)>,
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

fn patches(room: &Room, mut draw: impl FnMut(Patch)) {
    let submerged = |x, y| {
        let tile = room.tile(x, y);
        tile.water && !tile.solid
    };
    strips(room, |(x, y, length, surface)| {
        let size = vec2(length as f32, 1.);
        let origin = vec2(0., if surface { 0. } else { TILE });
        let center = vec2(x as f32, y as f32) + size * 0.5;
        draw(Patch {
            center: center.extend(WATER_Z),
            uv: Rect::from_corners(origin, origin + size * TILE),
        });

        // Grafon's rectangular strips leave dry wedges at rounded walls.
        // Let the opaque foreground clip deep water to the actual curve.
        let (x, y) = (x as i32, y as i32);
        for (wall, dx) in [(x - 1, 1), (x + length as i32, -1)] {
            let tile = room.tile(wall, y);
            if !tile.solid || tile.water || tile.door.is_some() || !submerged(wall + dx, y) {
                continue;
            }
            // Partial tiles, glass and force fields would reveal the whole patch.
            if tile.cut != 0 || tile.slope != 0 || matches!(tile.mat, 5 | 7) {
                continue;
            }
            for dy in [-1, 1] {
                if !submerged(wall, y + dy) || !submerged(wall + dx, y + dy) {
                    continue;
                }
                let offset = ivec2(dx, dy).as_vec2() * 0.25;
                let center = vec2(wall as f32, y as f32) + Vec2::splat(0.5) + offset;
                // World Y points up, atlas Y down. The lower frame is deep water.
                let sample = vec2(0.5 + offset.x, 1.5 - offset.y);
                draw(Patch {
                    center: center.extend(TERRAIN_Z - 0.25),
                    uv: Rect::from_center_size(sample * TILE, Vec2::splat(TILE * 0.5)),
                });
            }
        }
    });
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
        patches(room, |patch| {
            // A door or a breach can change sight without touching this patch.
            let index = count;
            count += 1;
            let slot = self.sprites.get_mut(index);
            if !retinted
                && slot
                    .as_ref()
                    .is_some_and(|(_, previous)| *previous == patch)
            {
                return;
            }
            let strip = (
                Sprite {
                    image: image.clone(),
                    rect: Some(patch.uv),
                    custom_size: Some(patch.uv.size() / TILE),
                    ..default()
                },
                Transform::from_translation(patch.center),
            );
            if let Some((id, previous)) = slot {
                commands.entity(*id).insert(strip);
                *previous = patch;
            } else {
                self.sprites.push((commands.spawn(strip).id(), patch));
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
fn submerged_corners_follow_the_wall_and_adjacent_water() {
    let mut room = Room::test_grid(3, 3);
    for tile in &mut room.tiles {
        tile.water = true;
    }
    room.tiles[4].water = false;
    room.tiles[4].solid = true;
    let corners = |room: &Room| {
        let mut result = Vec::new();
        patches(room, |p| {
            if p.center.z < TERRAIN_Z {
                result.push((p.center.truncate(), p.uv.min));
            }
        });
        result
    };
    let expected = [
        (vec2(1.25, 1.25), vec2(0., 60.)),
        (vec2(1.25, 1.75), vec2(0., 40.)),
        (vec2(1.75, 1.25), vec2(20., 60.)),
        (vec2(1.75, 1.75), vec2(20., 40.)),
    ];
    let all = corners(&room);
    assert_eq!(all.len(), 4);
    assert!(expected.iter().all(|p| all.contains(p)));
    room.tiles[0].water = false;
    assert_eq!(corners(&room).len(), 3);
    room.tiles[4].solid = false;
    assert!(corners(&room).is_empty());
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
