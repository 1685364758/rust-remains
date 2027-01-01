//! Cache only changed terrain pixels. Unchanged rectangles refer to the
//! current room images, so this cache cannot pin an entire map.
use super::*;
use crate::client::{ArtKey, TERRAIN_Z};
use bevy::tasks::AsyncComputeTaskPool;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Cache {
    mask: Option<AssetId<Image>>,
    bounds: Option<decal::Bounds>,
    recent: VecDeque<Prepared>,
    pixels: usize,
}

struct Patch {
    area: Section,
    marks: Vec<Mark>,
    front: Handle<Image>,
    back: Option<Handle<Image>>,
}

pub(super) struct Prepared {
    artwork: ArtKey,
    instance: String,
    marks: Vec<Mark>,
    pixels: usize,
    unchanged: Vec<Section>,
    patches: Vec<Patch>,
}

impl Cache {
    pub(super) fn clear(&mut self) {
        self.recent.clear();
        self.pixels = 0;
    }

    pub(super) fn prepare(
        &mut self,
        room: &Room,
        layers: &RoomImages,
        mask: &Handle<Image>,
        marks: &[Mark],
        images: &mut Assets<Image>,
    ) -> Option<&Prepared> {
        if self.mask != Some(mask.id()) {
            self.clear();
            self.bounds = None;
            self.mask = Some(mask.id());
        }
        if let Some(index) = self
            .recent
            .iter()
            .position(|entry| entry.artwork.matches(room) && entry.marks == marks)
        {
            let hit = self.recent.remove(index)?;
            self.recent.push_front(hit);
            return self.recent.front();
        }
        // A new impact supersedes only this instance. Other rooms may
        // use the same artwork with different holes.
        let prior = self
            .recent
            .iter()
            .position(|entry| entry.instance == room.name && entry.artwork.matches(room));
        let prepared = Prepared::build(
            room,
            layers,
            mask,
            marks,
            images,
            &mut self.bounds,
            prior.map(|i| &self.recent[i]),
        )?;
        if let Some(index) = prior
            && let Some(stale) = self.recent.remove(index)
        {
            self.pixels -= stale.pixels;
        }
        // Bound the working set by one room's full pair of RGBA surfaces.
        let budget = (room.columns * room.rows * CELL * CELL * 2) as usize;
        self.pixels += prepared.pixels;
        while self.pixels > budget
            && let Some(old) = self.recent.pop_back()
        {
            self.pixels -= old.pixels;
        }
        self.recent.push_front(prepared);
        self.recent.front()
    }
}

impl Prepared {
    fn build(
        room: &Room,
        layers: &RoomImages,
        mask: &Handle<Image>,
        marks: &[Mark],
        images: &mut Assets<Image>,
        bounds: &mut Option<decal::Bounds>,
        prior: Option<&Self>,
    ) -> Option<Self> {
        let original = marks;
        let masks = Pixels::get(images, mask)?;
        if masks.size != ivec2(4, 11) * DECAL {
            return None;
        }
        let art = Art {
            bounds: bounds.get_or_insert_with(|| decal::Bounds::scan(&masks)),
            front: Pixels::get(images, &layers.foreground)?,
            back: Pixels::get(images, &layers.background)?,
            light: &layers.light,
            masks,
        };
        // Use stable section boundaries. A new bullet mark must not
        // merge unrelated patches into a new texture or relight old holes.
        // Two stamp widths balance the dirty area against the number of
        // resident GPU images.
        let side = 2 * DECAL / CELL;
        let span = ivec2(room.columns, room.rows);
        let grid = (span + IVec2::splat(side - 1)) / side;
        let index = |p: IVec2| (p.y * grid.x + p.x) as usize;
        let mut groups = vec![Vec::new(); (grid.x * grid.y) as usize];
        for &original in marks {
            // Crop and relight in template space. Draw both pieces
            // reflected together with the rest of the terrain.
            let mut mark = original;
            if room.mirrored {
                mark.cell.x = room.columns - 1 - mark.cell.x;
                mark.pixel.x = room.columns * CELL - mark.pixel.x;
            }
            let extent = IVec2::splat(art.bounds.radius(&mark, SHADOW_PAD));
            let min = (mark.pixel - extent).max(IVec2::ZERO) / (CELL * side);
            let max = ((mark.pixel + extent - IVec2::ONE) / (CELL * side)).min(grid - IVec2::ONE);
            for y in min.y..=max.y {
                for x in min.x..=max.x {
                    groups[index(ivec2(x, y))].push(mark);
                }
            }
        }
        let unchanged = sections(room, |_, p| groups[index(p / side)].is_empty().then_some(0));
        let mut pixels = 0;
        let mut patches = Vec::new();
        let mut pending = Vec::new();
        for (slot, group) in groups.into_iter().enumerate() {
            if group.is_empty() {
                continue;
            }
            let min = ivec2(slot as i32 % grid.x, slot as i32 / grid.x) * side;
            let max = (min + IVec2::splat(side)).min(span);
            let previous = prior.and_then(|old| {
                old.patches.iter().find(|patch| {
                    patch.area.min == min && patch.area.max == max && patch.marks == group
                })
            });
            let area = Section { min, max, cut: 0 };
            if let Some(old) = previous {
                patches.push(Patch {
                    area,
                    marks: group,
                    front: old.front.clone(),
                    back: old.back.clone(),
                });
            } else {
                pending.push((area, group));
            }
        }
        // A cold revisit can have dozens of independent sections. Work on
        // borrowed pixels only. Insert assets on the main thread afterwards.
        let paint = |(area, group): (Section, Vec<Mark>)| {
            let at = ivec2(area.min.x, room.rows - area.max.y) * CELL;
            let pair = art.patch(at, (area.max - area.min) * CELL, &group);
            (area, group, pair)
        };
        let painted = if pending.len() > 1
            && let Some(pool) = AsyncComputeTaskPool::try_get()
            && pool.thread_num() > 1
        {
            pool.scope(|scope| {
                for item in pending {
                    scope.spawn(async move { paint(item) });
                }
            })
        } else {
            pending.into_iter().map(paint).collect()
        };
        for (area, group, (front, back)) in painted {
            patches.push(Patch {
                area,
                marks: group,
                front: images.add(front),
                back: back.map(|image| images.add(image)),
            });
        }
        for patch in &patches {
            let size = (patch.area.max - patch.area.min) * CELL;
            pixels += (size.x * size.y) as usize * (1 + usize::from(patch.back.is_some()));
        }
        Some(Self {
            artwork: ArtKey::new(room),
            instance: room.name.clone(),
            marks: original.to_vec(),
            pixels,
            unchanged,
            patches,
        })
    }
}

// Each source image has a fixed layer and orientation for the current
// visit. Keep the entities for unchanged patches as well as their textures.
pub(super) type Drawn = HashMap<(IVec2, IVec2, AssetId<Image>), Entity>;

pub(super) fn display(
    commands: &mut Commands,
    room: &Room,
    layers: &RoomImages,
    prepared: Option<&Prepared>,
    drawn: &mut Drawn,
) {
    let mut old = std::mem::take(drawn);
    let mut paint = |min: IVec2, max: IVec2, image: &Handle<Image>, z, cropped: bool| {
        let key = (min, max, image.id());
        let entity = old.remove(&key).unwrap_or_else(|| {
            let size = (max - min).as_vec2();
            let center = min.as_vec2() + size * 0.5;
            let rect = cropped.then(|| {
                let start = ivec2(min.x, room.rows - max.y).as_vec2() * TILE;
                Rect::from_corners(start, start + size * TILE)
            });
            draw(commands, image.clone(), size, center, z, rect, room)
        });
        drawn.insert(key, entity);
    };
    let size = ivec2(room.columns, room.rows);
    // A relit patch replaces its part of the background. Drawing both would
    // double the opacity of glass and sky edges across the entire patch.
    let relit = prepared.is_some_and(|set| set.patches.iter().any(|p| p.back.is_some()));
    if !relit {
        paint(IVec2::ZERO, size, &layers.background, 0., false);
    }
    if let Some(prepared) = prepared {
        for part in &prepared.unchanged {
            paint(part.min, part.max, &layers.foreground, TERRAIN_Z, true);
            if relit {
                paint(part.min, part.max, &layers.background, 0., true);
            }
        }
        for patch in &prepared.patches {
            let area = &patch.area;
            paint(area.min, area.max, &patch.front, TERRAIN_Z, false);
            if let Some(bg) = &patch.back {
                paint(area.min, area.max, bg, 0., false);
            } else if relit {
                paint(area.min, area.max, &layers.background, 0., true);
            }
        }
    } else {
        paint(IVec2::ZERO, size, &layers.foreground, TERRAIN_Z, false);
    }
    for entity in old.into_values() {
        commands.entity(entity).despawn();
    }
}

#[cfg(test)]
fn sample(images: &mut Assets<Image>, size: IVec2) -> (RoomImages, Handle<Image>) {
    let mut layer =
        |size: IVec2| images.add(texture(size, vec![255; (size.x * size.y * 4) as usize]));
    (
        RoomImages {
            foreground: layer(size),
            background: layer(size),
            light: vec![[255; 3]; (size.x * size.y) as usize],
            water: Handle::default(),
        },
        layer(ivec2(4, 11) * DECAL),
    )
}

#[test]
fn patch_cache_reuses_only_matching_holes_and_limits_pixels() {
    let mut room = crate::breakable::tests::wall();
    let mut cache = Cache::default();
    let mut images = Assets::<Image>::default();
    let size = ivec2(room.columns, room.rows) * CELL;
    let (layers, mask) = sample(&mut images, size);
    let mut marks = Vec::new();
    mark(
        &mut marks,
        ivec2(1, 1),
        Vec2::ZERO,
        Tile {
            broken: true,
            ..default()
        },
        Stamp::hole(Tile::default(), None),
    );
    let mut prepare = |cache: &mut Cache, room: &Room, marks: &[Mark]| {
        let set = cache
            .prepare(room, &layers, &mask, marks, &mut images)
            .unwrap();
        assert!(set.patches[0].back.is_some());
        set.patches[0].front.id()
    };
    let id = prepare(&mut cache, &room, &marks);
    assert_eq!(prepare(&mut cache, &room, &marks), id);
    room.apertures.push([0, 1]);
    let opened = prepare(&mut cache, &room, &marks);
    assert_ne!(opened, id);
    room.mirrored = true;
    assert_ne!(prepare(&mut cache, &room, &marks), opened);
    assert_eq!(cache.recent.len(), 1);
    room.mirrored = false;
    marks[0].stamp = Stamp::hole(Tile::default(), Some(Flash::Melt));
    assert_ne!(prepare(&mut cache, &room, &marks), opened);
    assert!(cache.pixels <= (size.x * size.y * 2) as usize);
    cache.clear();
    assert_eq!(cache.pixels, 0);
}

#[test]
fn an_opening_on_a_section_seam_preserves_both_alpha_and_cast_shadow() {
    let mut images = Assets::<Image>::default();
    let size = ivec2(8, 6) * CELL;
    let (mut layers, mask) = sample(&mut images, size);
    // Alternating one-pixel stripes must survive the soft shadow edge.
    for pixel in layers.light.iter_mut().step_by(2) {
        *pixel = [0; 3];
    }
    images
        .get_mut(&layers.background)
        .unwrap()
        .data
        .as_mut()
        .unwrap()
        .fill(0);
    let masks = Pixels::get(&images, &mask).unwrap();
    let bounds = decal::Bounds::scan(&masks);
    let art = Art {
        bounds: &bounds,
        front: Pixels::get(&images, &layers.foreground).unwrap(),
        back: Pixels::get(&images, &layers.background).unwrap(),
        light: &layers.light,
        masks,
    };
    let split = ivec2(size.x / 2, size.y);
    let opening = |cell: IVec2| Mark {
        cell,
        pixel: cell * CELL + IVec2::splat(CELL / 2),
        clear_cell: true,
        broken: true,
        stamp: Stamp::hole(Tile::default(), Some(Flash::Burn)),
    };
    let marks = [opening(ivec2(3, 2)), opening(ivec2(0, 5))];
    // Only the shadow reaches the right half.
    let (front, back) = art.patch(IVec2::ZERO, size, &marks);
    let back = back.unwrap();
    let center = (size.y / 2 + CELL / 2 + SHADOW_OFFSET) * size.x + split.x - CELL / 2;
    let red = |i: i32| back.data.as_ref().unwrap()[(i * 4) as usize];
    assert_eq!(red(center), 0);
    assert!(red(center + 1) > 180);
    // The top-left opening reaches both room edges. Clamped coverage
    // restores the full 75% shade, starting at the same row as the room.
    assert_eq!(red((SHADOW_OFFSET - 1) * size.x + 1), 0);
    assert_eq!(red(SHADOW_OFFSET * size.x + 1), 191);
    for origin in [IVec2::ZERO, IVec2::X * split.x] {
        let (part, light) = art.patch(origin, split, &marks);
        for (piece, full) in [(part, &front), (light.unwrap(), &back)] {
            let reference = Pixels {
                size,
                data: full.data.as_deref().unwrap(),
            }
            .crop(origin, split);
            assert!(
                piece
                    .data
                    .unwrap()
                    .into_iter()
                    .zip(reference)
                    .all(|(x, y)| x.abs_diff(y) <= 1)
            );
        }
    }
}

#[test]
fn another_shot_keeps_distant_wall_textures_and_sprites() {
    let mut room = crate::breakable::tests::wall();
    room.columns = 30;
    room.tiles
        .resize((room.columns * room.rows) as usize, Tile::default());
    let mut world = World::new();
    let mut cache = Cache::default();
    let mut images = Assets::<Image>::default();
    let (layers, mask) = sample(&mut images, ivec2(room.columns, room.rows) * CELL);
    let mut drawn = Drawn::default();
    let mut marks = Vec::new();
    let mut add = |room: &Room, x| {
        let tile = Tile {
            broken: true,
            ..default()
        };
        mark(
            &mut marks,
            ivec2(x, 1),
            Vec2::ZERO,
            tile,
            Stamp::hole(tile, None),
        );
        let set = cache
            .prepare(room, &layers, &mask, &marks, &mut images)
            .unwrap();
        display(&mut world.commands(), room, &layers, Some(set), &mut drawn);
        world.flush();
        let first = set
            .patches
            .iter()
            .find(|p| p.area.min == IVec2::ZERO)
            .unwrap();
        let key = (first.area.min, first.area.max, first.front.id());
        let entity = drawn[&key];
        assert!(world.get::<Sprite>(entity).is_some());
        (entity, first.front.id())
    };
    let first = add(&room, 1);
    assert_eq!(first, add(&room, 25));
    // The mark in the first section stays the same, but it now lies beside
    // a generated passage. The previous pixels can no longer be reused.
    room.apertures.push([0, 1]);
    assert_ne!(first.1, add(&room, 26).1);

    // A window under any hole must be composited exactly once, just
    // like the undamaged tiles between them.
    let mut coverage = vec![0; room.columns as usize];
    for (sprite, transform) in world.query::<(&Sprite, &Transform)>().iter(&world) {
        if transform.translation.z == 0. {
            let width = sprite.custom_size.unwrap().x;
            let start = (transform.translation.x - width * 0.5) as usize;
            for count in &mut coverage[start..start + width as usize] {
                *count += 1;
            }
        }
    }
    assert!(coverage.iter().all(|&count| count == 1));
}
