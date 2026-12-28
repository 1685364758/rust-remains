//! A still pool costs one background sprite. After a breach, crop strips
//! from the same image and update only the rows touched by the next wave.
use super::{Room, TILE};
use crate::room::WaterFlow;
use bevy::prelude::*;

#[derive(Default)]
pub(super) struct Strips {
    pub revision: Option<u32>,
    rows: Vec<Row>,
}

#[derive(Default)]
struct Row {
    version: Option<u32>,
    sprites: Vec<Entity>,
}

impl Strips {
    pub fn clear(&mut self, commands: &mut Commands) {
        self.revision = None;
        for row in self.rows.drain(..) {
            for id in row.sprites {
                commands.entity(id).despawn();
            }
        }
    }

    pub fn update(
        &mut self,
        commands: &mut Commands,
        room: &Room,
        flow: &WaterFlow,
        image: &Handle<Image>,
    ) {
        self.revision = Some(room.sight.revision);
        self.rows.resize_with(flow.rows.len(), Row::default);
        let width = room.columns as usize;
        for (y, (row, &version)) in self.rows.iter_mut().zip(&flow.rows).enumerate() {
            if row.version == Some(version) {
                continue;
            }
            row.version = Some(version);
            let mut count = 0;
            let mut i = y * width;
            let end = i + width;
            while i < end {
                if !room.tiles[i].water {
                    i += 1;
                    continue;
                }
                let start = i;
                let original = flow.samples.get(&i).copied();
                i += 1;
                if original.is_none() {
                    while i < end && room.tiles[i].water && !flow.samples.contains_key(&i) {
                        i += 1;
                    }
                }
                let source = original.unwrap_or(start);
                let length = i - start;
                let sx = if room.mirrored {
                    width - source % width - length
                } else {
                    source % width
                };
                let sy = room.rows as usize - 1 - source / width;
                let size = vec2(length as f32, 1.);
                let origin = vec2(sx as f32, sy as f32);
                let position = vec2((start % width) as f32, y as f32) + size * 0.5;
                let sprite = Sprite {
                    image: image.clone(),
                    flip_x: room.mirrored,
                    rect: Some(Rect::from_corners(origin * TILE, (origin + size) * TILE)),
                    custom_size: Some(size),
                    ..default()
                };
                let strip = (
                    sprite,
                    Transform::from_translation(position.extend(super::WATER_Z)),
                );
                if let Some(&id) = row.sprites.get(count) {
                    commands.entity(id).insert(strip);
                } else {
                    row.sprites.push(commands.spawn(strip).id());
                }
                count += 1;
            }
            for id in row.sprites.drain(count..) {
                commands.entity(id).despawn();
            }
        }
    }
}
