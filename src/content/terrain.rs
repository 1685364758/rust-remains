//! Room display lists. A page holds unlit material quadrants shared by rooms.
//! Only the current room and Bevy's neighbours need composited images.
mod material;
mod paint;
pub use material::Compiler;

use super::{Pack, invalid};
use crate::room::GridPower;
use bevy::tasks::AsyncComputeTaskPool;
use paint::{Color, Palette, over};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    io,
    sync::{Arc, Mutex},
};

const PATCH: usize = 20;
const CELL: usize = 2 * PATCH;
const PATCH_BYTES: usize = PATCH * PATCH * 4;

#[derive(Deserialize, Serialize)]
struct Stamp {
    index: u32,
    width: usize,
    height: usize,
}

#[derive(Deserialize, Serialize)]
struct Object {
    kind: Kind,
    // Bit 0 is the authored frame, bits 1 and 2 select allon and alloff.
    states: u8,
    stamp: Stamp,
    x: i32,
    y: i32,
}

#[derive(Deserialize, Serialize, PartialEq)]
enum Kind {
    Back,
    Erase,
    Light,
    Near,
    Cutout,
    Lamp,
    CutoutOverlay,
    BackMultiply,
    Haze,
}

#[derive(Deserialize)]
struct Batch<'a> {
    page: u32,
    patches: &'a [u8],
}

type Room<'a> = Recipe<Batch<'a>>;

#[derive(Deserialize, Serialize)]
struct Recipe<T> {
    width: usize,
    height: usize,
    wallpaper: Stamp,
    darkness: u8,
    transparent: bool,
    tint: Vec<u8>,
    near_tint: Vec<u8>,
    walls: Vec<T>,
    rear: Vec<T>,
    ground: Vec<T>,
    water: Vec<T>,
    shadow: Vec<T>,
    objects: Vec<Object>,
}

pub struct Layers {
    pub width: u32,
    pub height: u32,
    pub background: Vec<u8>,
    pub foreground: Vec<u8>,
    pub water: Option<Vec<u8>>,
    pub light: Vec<[u8; 3]>,
}

#[derive(Default)]
struct Cache {
    pages: HashMap<u32, (u64, Arc<Vec<u8>>)>,
    // Eviction must not scan every page while holding the loader lock.
    recency: BTreeMap<u64, u32>,
    size: usize,
    clock: u64,
}

pub struct Renderer {
    pack: Arc<Pack>,
    cache: Mutex<Cache>,
    masks: std::sync::OnceLock<Vec<u8>>,
}

impl Renderer {
    pub fn new(pack: Arc<Pack>) -> Self {
        Self {
            pack,
            cache: Mutex::default(),
            masks: Default::default(),
        }
    }

    fn page(&self, index: u32, kind: material::Kind) -> io::Result<Arc<Vec<u8>>> {
        self.cached(index, || {
            let mut page = self.pack.read(&format!("terrain/{index}"))?;
            match kind {
                material::Kind::Shadow => Ok(page),
                material::Kind::Stamp => Ok(super::bitmap::decode(&page)?.2),
                material::Kind::Tiles => material::decode(&mut page, self.masks.get().unwrap()),
            }
        })
    }

    fn cached(
        &self,
        index: u32,
        load: impl FnOnce() -> io::Result<Vec<u8>>,
    ) -> io::Result<Arc<Vec<u8>>> {
        // Keep recently used materials between rooms. Never block another
        // loading task on decompression or retain every region's pages.
        const LIMIT: usize = 48 * 1024 * 1024;
        let mut cache = self.cache.lock().unwrap();
        cache.clock += 1;
        let now = cache.clock;
        if let Some((last, data)) = cache.pages.get_mut(&index) {
            let old = std::mem::replace(last, now);
            let data = data.clone();
            cache.recency.remove(&old);
            cache.recency.insert(now, index);
            return Ok(data);
        }
        drop(cache);
        let bytes = Arc::new(load()?);
        let mut cache = self.cache.lock().unwrap();
        if let Some((_, data)) = cache.pages.get(&index) {
            return Ok(data.clone());
        }
        if bytes.len() <= LIMIT {
            while cache.size + bytes.len() > LIMIT {
                let (_, oldest) = cache.recency.pop_first().unwrap();
                cache.size -= cache.pages.remove(&oldest).unwrap().1.len();
            }
            cache.size += bytes.len();
            cache.recency.insert(now, index);
            cache.pages.insert(index, (now, bytes.clone()));
        }
        Ok(bytes)
    }

    pub fn draw(&self, bytes: &[u8]) -> io::Result<Layers> {
        self.draw_themed(bytes, None)
    }

    pub(crate) fn draw_themed(&self, bytes: &[u8], theme: Option<&str>) -> io::Result<Layers> {
        let mut room: Room = postcard::from_bytes(bytes).map_err(|e| invalid(e.to_string()))?;
        let (w, h) = (room.width, room.height);
        if w == 0
            || h == 0
            || !w.is_multiple_of(CELL)
            || !h.is_multiple_of(CELL)
            || w.checked_mul(h)
                .is_none_or(|len| len > super::MAX_ENTRY / 4)
        {
            return Err(invalid("invalid room dimensions"));
        }
        let power = theme.and_then(GridPower::from_tag);
        let state = match power {
            None => 1,
            Some(GridPower::On) => {
                room.darkness = 170 - 20;
                2
            }
            Some(GridPower::Off) => {
                room.darkness = 170 + 20;
                4
            }
        };
        room.objects.retain(|obj| obj.states & state != 0);
        if let Some(palette) = theme {
            let rgb = crate::room::tint_rgb(match power {
                Some(power) => power.color(),
                None => palette,
            });
            // Match terrain.recipe. Rebuild the two tiny lookup tables before
            // composing, never recolor a full resolution image after lighting.
            let gain = (1. + (170. - f32::from(room.darkness)) / 33.).max(1.);
            for (table, factor) in [(&mut room.tint, 1.), (&mut room.near_tint, gain)] {
                for (i, channel) in table.iter_mut().take(3 * 256).enumerate() {
                    *channel = ((i % 256) as f32 * rgb[i / 256] * factor).round_ties_even() as u8;
                }
            }
        }
        if self.masks.get().is_none() {
            let _ = self.masks.set(self.pack.read("terrain/coverage")?);
        }
        self.load_materials(&room)?.compose(room)
    }

    // Keep one reference per page for the whole composition. Workers can
    // then share stamps without revisiting the global LRU for every object.
    fn load_materials(&self, room: &Room) -> io::Result<Materials> {
        use material::Kind as Page;
        let mut pages = HashMap::new();
        let stamps = room.objects.iter().map(|obj| &obj.stamp);
        for stamp in std::iter::once(&room.wallpaper).chain(stamps) {
            if stamp.index != 0 {
                pages.insert(
                    stamp.index,
                    (Page::Stamp, stamp.width.saturating_mul(stamp.height)),
                );
            }
        }
        for batch in [&room.walls, &room.ground, &room.rear, &room.water]
            .into_iter()
            .flatten()
        {
            pages.insert(batch.page, (Page::Tiles, 0));
        }
        for batch in &room.shadow {
            pages.insert(batch.page, (Page::Shadow, 0));
        }
        // Each room references hundreds of pages. Keep one task per worker
        // and let the first one to finish pick up the next page.
        let mut jobs: Vec<_> = pages.into_iter().collect();
        jobs.sort_unstable_by_key(|&(_, (_, area))| std::cmp::Reverse(area));
        let pool = AsyncComputeTaskPool::get();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let loaded = pool.scope(|scope| {
            for _ in 0..pool.thread_num().min(jobs.len()) {
                scope.spawn(async {
                    let mut pages = Vec::new();
                    while let Some(&(id, (kind, _))) =
                        jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    {
                        pages.push((id, self.page(id, kind)?));
                    }
                    Ok::<_, io::Error>(pages)
                });
            }
        });
        let mut pages = HashMap::with_capacity(jobs.len());
        for batch in loaded {
            pages.extend(batch?);
        }
        Ok(Materials { pages })
    }
}

struct Materials {
    pages: HashMap<u32, Arc<Vec<u8>>>,
}

impl Materials {
    fn stamp(&self, image: &Stamp) -> io::Result<&[u8]> {
        let data = self
            .pages
            .get(&image.index)
            .ok_or_else(|| invalid("missing terrain image"))?;
        if image.width == 0
            || image.height == 0
            || image
                .width
                .checked_mul(image.height)
                .and_then(|n| n.checked_mul(4))
                != Some(data.len())
        {
            return Err(invalid("invalid terrain image"));
        }
        Ok(data)
    }

    fn patches<const SIDE: usize>(
        &self,
        room: &Room,
        batches: &[Batch],
        mut paint: impl FnMut(usize, &[u8; PATCH_BYTES], bool),
    ) -> io::Result<()> {
        let columns = room.width / SIDE;
        let count = columns * (room.height / SIDE);
        for batch in batches {
            let data = &self.pages[&batch.page];
            let tiles = data.as_chunks::<PATCH_BYTES>().0;
            let mut cells = batch.patches;
            let mut cell = 0usize;
            while let Some((&code, rest)) = cells.split_first() {
                cells = rest;
                cell += match code >> 6 {
                    0 => {
                        let (delta, rest) = postcard::take_from_bytes::<u32>(rest)
                            .map_err(|_| invalid("truncated terrain run"))?;
                        cells = rest;
                        delta as usize
                    }
                    step => usize::from(step),
                };
                let slot = code & 31;
                let opaque = code & 32 != 0;
                let Some(tile) = tiles.get(slot as usize).filter(|_| cell < count) else {
                    return Err(invalid("invalid terrain patch"));
                };
                let start = (cell / columns * room.width + cell % columns) * SIDE;
                paint(start, tile, opaque);
            }
        }
        Ok(())
    }

    fn blit(target: &mut [Color], width: usize, tile: &[u8; PATCH_BYTES], opaque: bool) {
        let (pixels, _) = tile.as_chunks::<4>();
        for (dst, src) in target.chunks_mut(width).zip(pixels.as_chunks::<PATCH>().0) {
            if opaque {
                dst[..PATCH].copy_from_slice(src);
            } else {
                for (d, &s) in dst.iter_mut().zip(src) {
                    over(d, s);
                }
            }
        }
    }

    fn tiles(&self, room: &Room, batches: &[Batch], target: &mut [Color]) -> io::Result<()> {
        self.patches::<PATCH>(room, batches, |at, tile, opaque| {
            Self::blit(&mut target[at..], room.width, tile, opaque);
        })
    }

    fn backdrop(&self, room: &Room) -> io::Result<Vec<Color>> {
        let mut back = vec![[0; 4]; room.width * room.height];
        if room.wallpaper.index != 0 {
            let data = self.stamp(&room.wallpaper)?;
            let wallpaper = data.as_chunks::<4>().0;
            let width = room.wallpaper.width;
            for (dst, src) in back
                .chunks_exact_mut(room.width)
                .zip(wallpaper.chunks_exact(width).cycle())
            {
                for band in dst.chunks_mut(width) {
                    band.copy_from_slice(&src[..band.len()]);
                }
            }
        }
        self.tiles(room, &room.walls, &mut back)?;
        Ok(back)
    }

    fn paint_object(
        &self,
        room: &Room,
        obj: &Object,
        mut paint: impl FnMut(usize, &[Color]),
    ) -> io::Result<()> {
        let (w, h) = (room.width, room.height);
        let data = self.stamp(&obj.stamp)?;
        let src = data.as_chunks::<4>().0;
        let sx = obj.x.min(0).unsigned_abs() as usize;
        let x = obj.x.max(0) as usize;
        let width = obj.stamp.width.saturating_sub(sx).min(w.saturating_sub(x));
        if width == 0 {
            return Ok(());
        }
        let sy = obj.y.min(0).unsigned_abs() as usize;
        let y = obj.y.max(0) as usize;
        for (dy, row) in src
            .chunks_exact(obj.stamp.width)
            .skip(sy)
            .take(h.saturating_sub(y))
            .enumerate()
        {
            let at = (y + dy) * w + x;
            paint(at, &row[sx..sx + width]);
        }
        Ok(())
    }

    fn composite(&self, room: &Room, obj: &Object, target: &mut [Color]) -> io::Result<()> {
        self.paint_object(room, obj, |at, span| {
            for (d, &s) in target[at..].iter_mut().zip(span) {
                match obj.kind {
                    Kind::CutoutOverlay => paint::blend(d, s, paint::overlay),
                    Kind::BackMultiply => paint::blend(d, s, paint::multiply),
                    _ => over(d, s),
                }
            }
        })
    }

    fn backdrop_objects(&self, room: &Room) -> io::Result<Vec<Color>> {
        let mut back = self.backdrop(room)?;
        // Grafon keeps the original wall coverage separate until every
        // window and hole has painted its frame and erased its opening.
        let mut cutouts = room
            .objects
            .iter()
            .filter(|o| matches!(o.kind, Kind::Cutout | Kind::CutoutOverlay | Kind::Erase))
            .peekable();
        if cutouts.peek().is_some() {
            let mut mask: Vec<_> = back.iter().map(|p| p[3]).collect();
            for obj in cutouts {
                if obj.kind == Kind::Erase {
                    self.paint_object(room, obj, |at, span| {
                        for (a, p) in mask[at..].iter_mut().zip(span) {
                            *a = paint::mix(*a, 0, p[3]);
                        }
                    })?;
                } else {
                    self.composite(room, obj, &mut back)?;
                }
            }
            for (p, a) in back.iter_mut().zip(mask) {
                p[3] = a;
            }
        }
        for obj in room
            .objects
            .iter()
            .filter(|o| matches!(o.kind, Kind::Back | Kind::BackMultiply))
        {
            self.composite(room, obj, &mut back)?;
        }
        Ok(back)
    }

    // Grafon uses independent colorBmp and backBmp2 surfaces. Each needs
    // only its own stamps in display-list order until the final composite.
    fn overlay_plane(&self, room: &Room, kind: Kind) -> io::Result<Vec<Color>> {
        if !room.objects.iter().any(|obj| {
            obj.kind == kind || kind == Kind::Near && matches!(obj.kind, Kind::Lamp | Kind::Haze)
        }) {
            return Ok(Vec::new());
        }
        let mut layer = vec![[0; 4]; room.width * room.height];
        // Grafon draws the near timeline with its own brightness before
        // blending. A lamp's visible housing also has a separate light mask.
        let brightness = 1. - (255. - f64::from(room.darkness)) / 150.;
        let table = |gain: f64| {
            std::array::from_fn::<u8, 256, _>(|i| (i as f64 * gain).round_ties_even() as u8)
        };
        let normal = table(brightness);
        let lamp = table(if brightness >= 0.43 {
            1.
        } else {
            brightness + 0.55
        });
        for obj in &room.objects {
            let tint = match (&kind, &obj.kind) {
                (Kind::Near, Kind::Near) => Some(&normal),
                (Kind::Near, Kind::Lamp) => Some(&lamp),
                (Kind::Light, Kind::Light) => None,
                _ => continue,
            };
            self.paint_object(room, obj, |at, span| {
                for (d, &s) in layer[at..].iter_mut().zip(span) {
                    if s[3] == 0 {
                        continue;
                    }
                    if let Some(lut) = tint {
                        let [r, g, b, a] = s;
                        over(d, [lut[r as usize], lut[g as usize], lut[b as usize], a]);
                    } else {
                        // Untouched lighting pixels receive ambient at composite.
                        if d[3] == 0 {
                            *d = [0, 0, 0, room.darkness];
                        }
                        over(d, s);
                    }
                }
            })?;
        }
        Ok(layer)
    }

    fn surface(&self, room: &Room, batches: &[Batch]) -> io::Result<Vec<Color>> {
        let mut pixels = vec![[0; 4]; room.width * room.height];
        self.tiles(room, batches, &mut pixels)?;
        Ok(pixels)
    }

    fn compose(&self, room: Room) -> io::Result<Layers> {
        let (w, h) = (room.width, room.height);
        let palette = Palette::new(&room.tint)?;
        let near_palette = Palette::new(&room.near_tint)?;
        let pool = AsyncComputeTaskPool::get();
        // Each plane can now be drawn independently.
        // Use Bevy's background workers, leaving the simulation pool alone.
        let (mut back, mut light, mut near) = (Vec::new(), Vec::new(), Vec::new());
        let (mut rear, mut ground, mut water) = (BTreeMap::new(), Vec::new(), None);
        let mut shadow = Vec::new();
        let tasks = pool.scope(|scope| {
            scope.spawn(async {
                back = self.backdrop_objects(&room)?;
                Ok(())
            });
            scope.spawn(async {
                near = self.overlay_plane(&room, Kind::Near)?;
                near_palette.apply(&mut near);
                for obj in room.objects.iter().filter(|o| o.kind == Kind::Haze) {
                    self.composite(&room, obj, &mut near)?;
                }
                Ok(())
            });
            scope.spawn(async {
                light = self.overlay_plane(&room, Kind::Light)?;
                Ok(())
            });
            scope.spawn(async {
                ground = self.surface(&room, &room.ground)?;
                palette.apply(&mut ground);
                Ok(())
            });
            scope.spawn(async {
                // Steps and rails cover a small fraction of the room. Blend
                // overlapping patches before applying the room palette once.
                self.patches::<PATCH>(&room, &room.rear, |at, tile, opaque| {
                    let block = rear
                        .entry(at)
                        .or_insert_with(|| Box::new([[0; 4]; PATCH * PATCH]));
                    Self::blit(&mut block[..], PATCH, tile, opaque);
                })?;
                for block in rear.values_mut() {
                    palette.apply(&mut block[..]);
                }
                if !room.water.is_empty() {
                    let mut pixels = self.surface(&room, &room.water)?;
                    palette.apply(&mut pixels);
                    water = Some(pixels.into_flattened());
                }
                Ok(())
            });
            scope.spawn(async {
                if room.shadow.is_empty() {
                    return Ok(());
                }
                shadow.resize(w * h, 0);
                self.patches::<CELL>(&room, &room.shadow, |at, tile, _| {
                    for (dst, src) in shadow[at..].chunks_mut(w).zip(tile.as_chunks::<CELL>().0) {
                        dst[..CELL].copy_from_slice(src);
                    }
                })
            });
        });
        for task in tasks {
            task?;
        }
        // Keep complete rear patches on one worker, including the final band.
        let band = h.div_ceil(pool.thread_num() * PATCH) * PATCH * w;
        let mut gain = vec![[0; 3]; w * h];
        let tint = &palette;
        let sky = room.transparent;
        pool.scope(|scope| {
            for (i, (dst, recovery)) in back.chunks_mut(band).zip(gain.chunks_mut(band)).enumerate()
            {
                let range = i * band..i * band + dst.len();
                let near = near.get(range.clone()).unwrap_or_default();
                let light = light.get(range.clone()).unwrap_or_default();
                let steps = rear.range(range.clone());
                let shadow = shadow.get(range).unwrap_or_default();
                scope.spawn(async move {
                    tint.illuminate(dst, light, room.darkness, sky);
                    paint::cast_shadow(dst, shadow, sky, recovery);
                    paint::cover(dst, near, recovery);
                    for (&at, block) in steps {
                        for (dy, row) in block.as_chunks::<PATCH>().0.iter().enumerate() {
                            let p = at - i * band + dy * w;
                            paint::cover(&mut dst[p..], row, &mut recovery[p..]);
                        }
                    }
                });
            }
        });
        Ok(Layers {
            width: w as u32,
            height: h as u32,
            background: back.into_flattened(),
            light: gain,
            foreground: ground.into_flattened(),
            water,
        })
    }
}

#[test]
#[ignore = "requires compiled terrain"]
fn last_opening_reveals_the_sky_without_erasing_the_window_frames() {
    bevy::app::TaskPoolOptions::default().create_default_pools();
    let pack = Arc::new(Pack::terrain(crate::content::TEST_ROOT).unwrap());
    let bytes = pack.read("rooms/random_encl/облака3.room").unwrap();
    let room = Renderer::new(pack).draw(&bytes).unwrap();
    let pixel = |x: usize, y: usize| &room.background[4 * (y * room.width as usize + x)..][..4];
    // The central opening follows ten windows in the display list.
    assert_eq!(pixel(970, 450)[3], 0);
    assert!(pixel(800, 120)[3] > 240);
    // The darkest part of the rim modulates cloud blue, not bare rock.
    let rim = pixel(874, 380);
    assert_eq!(rim[3], 255);
    assert!(rim[2] > pixel(820, 380)[2] / 2);
}

#[test]
#[ignore = "requires compiled terrain"]
fn generator_switches_lamps_without_changing_the_floor() {
    let path = crate::content::TEST_ROOT;
    let pack = Arc::new(Pack::terrain(path).unwrap());
    let bytes = pack.read("rooms/random_plant/generator.room").unwrap();
    let room: Room = postcard::from_bytes(&bytes).unwrap();
    let lamps = |state: u8| {
        room.objects
            .iter()
            .filter(|obj| obj.kind == Kind::Light && obj.states & state != 0)
            .count()
    };
    assert_eq!(lamps(1), lamps(4));
    assert!(lamps(2) > lamps(4));

    bevy::app::TaskPoolOptions::default().create_default_pools();
    let renderer = Renderer::new(pack);
    let on = renderer
        .draw_themed(&bytes, Some(GridPower::On.tag()))
        .unwrap();
    let off = renderer
        .draw_themed(&bytes, Some(GridPower::Off.tag()))
        .unwrap();
    assert!(on.light != off.light);
    assert!(on.background != off.background);
    assert!(
        on.foreground
            .iter()
            .skip(3)
            .step_by(4)
            .eq(off.foreground.iter().skip(3).step_by(4))
    );
}
