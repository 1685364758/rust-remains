//! One terrain pipeline for native and web. Geometry is resolved before
//! lighting. Later damage only changes the affected display sections.
pub(crate) mod alpha;
mod cache;
mod filter;
pub mod format;
mod layout;
mod material;
mod paint;
mod work;
#[cfg(feature = "client")]
pub(crate) use filter::{SHADOW_OFFSET, SHADOW_RADIUS, shadow};

use super::{Pack, invalid};
use crate::room::GridPower;
use bevy::tasks::AsyncComputeTaskPool;
use format::{Kind, Object, Recipe, Stamp};
use paint::{Color, Palette, over};
use std::{
    collections::{HashMap, HashSet},
    io,
    sync::Arc,
};
use work::Budget;

const CELL: usize = crate::room::TILE as usize;

#[derive(Clone, Copy)]
struct Band {
    width: usize,
    top: usize,
    height: usize,
    mirrored: bool,
}

impl Band {
    fn overlaps(self, y: i32, height: usize) -> bool {
        y < (self.top + self.height) as i32
            && y.saturating_add_unsigned(height as u32) > self.top as i32
    }

    // Empty strips have no backing pixels until the first overlapping span.
    fn buffer(self, pixels: &mut Vec<Color>) -> &mut [Color] {
        if pixels.is_empty() {
            pixels.resize(self.width * self.height, [0; 4]);
        }
        pixels
    }
}

impl Recipe {
    fn canvas(&self, mirrored: bool) -> Band {
        Band {
            width: self.width,
            top: 0,
            height: self.height,
            mirrored,
        }
    }

    fn prepare(
        &mut self,
        theme: Option<&str>,
        mirrored: bool,
        apertures: &[[i32; 2]],
    ) -> io::Result<()> {
        let (w, h) = (self.width, self.height);
        let valid = |id: u8| usize::from(id) <= self.materials.len();
        if w == 0
            || h == 0
            || !w.is_multiple_of(CELL)
            || !h.is_multiple_of(CELL)
            || w.checked_mul(h).is_none_or(|n| n > super::MAX_ENTRY / 4)
            || self.cells.len() != w / CELL * (h / CELL)
            || self.form > 3
            || self.cells.iter().any(|c| {
                !valid(c.front)
                    || !valid(c.back)
                    || !valid(c.lining)
                    || !valid(c.beam)
                    || c.flags > 15
                    || !matches!(c.cut, 0 | 10 | 20 | 30)
            })
            || self.details.iter().any(|d| d.index >= self.cells.len())
            || (self.water.width, self.water.height) != (CELL, 2 * CELL)
        {
            return Err(invalid("invalid terrain grid"));
        }
        layout::carve(&mut self.cells, w / CELL, mirrored, apertures)?;
        self.details.retain(|d| !self.cells[d.index].framed());
        let power = theme.and_then(GridPower::from_tag);
        let state = match power {
            None => 1,
            Some(GridPower::On) => {
                self.darkness = 150;
                2
            }
            Some(GridPower::Off) => {
                self.darkness = 190;
                4
            }
        };
        self.objects.retain(|obj| obj.states & state != 0);
        if let Some(name) = theme {
            self.tint = crate::room::tint_rgb(power.map_or(name, |p| p.color())).map(f64::from);
        }
        Ok(())
    }
}

pub struct Layers {
    pub width: u32,
    pub height: u32,
    pub background: Vec<u8>,
    pub foreground: Vec<u8>,
    /// Surface above deep water, with matching colors across the seam.
    pub water: Vec<u8>,
    pub light: Vec<[u8; 3]>,
}

pub struct Renderer {
    pack: Arc<Pack>,
    cache: cache::Cache,
}

impl Renderer {
    pub fn new(pack: Arc<Pack>) -> Self {
        Self {
            pack,
            cache: cache::Cache::default(),
        }
    }

    pub fn draw(&self, bytes: &[u8]) -> io::Result<Layers> {
        self.draw_themed(bytes, None, false, &[])
    }

    pub(crate) fn draw_themed(
        &self,
        bytes: &[u8],
        theme: Option<&str>,
        mirrored: bool,
        apertures: &[[i32; 2]],
    ) -> io::Result<Layers> {
        bevy::tasks::block_on(self.render(bytes, theme, mirrored, apertures, Budget::default()))
    }

    #[cfg(feature = "client")]
    pub(crate) async fn draw_room(
        &self,
        bytes: &[u8],
        theme: Option<&str>,
        mirrored: bool,
        apertures: &[[i32; 2]],
    ) -> io::Result<Layers> {
        self.render(bytes, theme, mirrored, apertures, Budget::interactive())
            .await
    }

    async fn render(
        &self,
        bytes: &[u8],
        theme: Option<&str>,
        mirrored: bool,
        apertures: &[[i32; 2]],
        mut budget: Budget,
    ) -> io::Result<Layers> {
        let mut room: Recipe = postcard::from_bytes(bytes).map_err(|e| invalid(e.to_string()))?;
        room.prepare(theme, mirrored, apertures)?;
        let plan = material::plan(&mut room, mirrored);
        let mut masks = HashMap::new();
        let mut stamps = HashSet::from([room.water]);
        if room.wallpaper.index != 0 {
            stamps.insert(room.wallpaper);
        }
        stamps.extend(room.objects.iter().map(|obj| obj.stamp));
        stamps.extend(room.details.iter().map(|detail| detail.stamp));
        for layer in plan.materials.iter().flat_map(|m| &m.layers) {
            if let std::collections::hash_map::Entry::Vacant(entry) = masks.entry(layer.mask) {
                entry.insert(self.cache.mask(&self.pack, layer.mask)?);
            }
            stamps.insert(layer.texture);
        }
        let pages = self.cache.images(&self.pack, stamps, &mut budget).await?;
        let bank = Materials {
            canvas: room.canvas(mirrored),
            pages,
            masks,
        };
        bank.compose(&room, &plan, &self.cache, &mut budget).await
    }
}

struct Materials {
    canvas: Band,
    pages: HashMap<Stamp, Arc<Vec<u8>>>,
    masks: HashMap<u8, Arc<material::Mask>>,
}

impl Materials {
    fn details(
        &self,
        room: &Recipe,
        band: Band,
        rear: bool,
        mut blit: impl FnMut(usize, &[Color]),
    ) {
        let cols = room.width / CELL;
        for detail in room.details.iter().filter(|d| d.rear == rear) {
            let x = (detail.index % cols * CELL) as i32 + detail.dx;
            let y = (detail.index / cols * CELL) as i32 + detail.dy;
            self.paint_stamp(band, &detail.stamp, x, y, false, &mut blit);
        }
    }

    fn backdrop(&self, room: &Recipe, area: Band, back: &mut [Color]) {
        if room.wallpaper.index != 0 {
            let wallpaper = self.pages[&room.wallpaper].as_chunks::<4>().0;
            let width = room.wallpaper.width;
            for (dst, src) in back.chunks_exact_mut(room.width).zip(
                wallpaper
                    .chunks_exact(width)
                    .cycle()
                    .skip(area.top % room.wallpaper.height),
            ) {
                for band in dst.chunks_mut(width) {
                    band.copy_from_slice(&src[..band.len()]);
                }
                if self.canvas.mirrored {
                    dst.reverse();
                }
            }
        }
        // The suspended bridge has a gap in the wallpaper, not a second texture.
        match room.form {
            1 => {
                let side = (11 * CELL - 10).min(room.width / 2);
                for row in back.chunks_exact_mut(room.width) {
                    row[side..room.width - side].fill([0; 4]);
                }
            }
            2 | 3 => {
                let y = if room.form == 2 { 16 } else { 24 };
                back[..(y * CELL + 10).saturating_sub(area.top).min(area.height) * room.width]
                    .fill([0; 4]);
            }
            _ => {}
        }
    }

    fn paint_object(&self, band: Band, obj: &Object, paint: impl FnMut(usize, &[Color])) {
        let x = obj.mirror_x.filter(|_| band.mirrored);
        self.paint_stamp(
            band,
            &obj.stamp,
            x.unwrap_or(obj.x),
            obj.y,
            x.is_some(),
            paint,
        )
    }

    fn paint_stamp(
        &self,
        band: Band,
        stamp: &Stamp,
        origin: i32,
        y: i32,
        reverse: bool,
        mut paint: impl FnMut(usize, &[Color]),
    ) {
        let (w, h) = (band.width, band.height);
        let y = y.saturating_sub(band.top as i32);
        let sx = origin.min(0).unsigned_abs() as usize;
        let x = origin.max(0) as usize;
        let width = stamp.width.saturating_sub(sx).min(w.saturating_sub(x));
        let sy = y.min(0).unsigned_abs() as usize;
        let y = y.max(0) as usize;
        if width == 0 || y >= h || sy >= stamp.height {
            return;
        }
        let src = self.pages[stamp].as_chunks::<4>().0;
        let mut flipped = Vec::new();
        for (dy, row) in src
            .chunks_exact(stamp.width)
            .skip(sy)
            .take(h.saturating_sub(y))
            .enumerate()
        {
            let at = (y + dy) * w + x;
            if reverse {
                let end = row.len() - sx;
                flipped.clear();
                flipped.extend(row[end - width..end].iter().rev().copied());
                paint(at, &flipped);
            } else {
                paint(at, &row[sx..sx + width]);
            }
        }
    }

    fn composite(&self, band: Band, obj: &Object, target: &mut [Color]) {
        self.paint_object(band, obj, |at, span| {
            for (d, &s) in target[at..].iter_mut().zip(span) {
                match obj.kind {
                    Kind::CutoutOverlay => paint::blend(d, s, paint::overlay),
                    Kind::BackMultiply => paint::blend(d, s, paint::multiply),
                    _ => over(d, s),
                }
            }
        })
    }

    fn backdrop_objects(&self, room: &Recipe, band: Band, back: &mut [Color]) {
        // Grafon keeps the original wall coverage separate until every
        // window and hole has painted its frame and erased its opening.
        let mut cutouts = room
            .objects
            .iter()
            .filter(|o| {
                matches!(o.kind, Kind::Cutout | Kind::CutoutOverlay | Kind::Erase)
                    && band.overlaps(o.y, o.stamp.height)
            })
            .peekable();
        if cutouts.peek().is_some() {
            let mut mask = filter::coverage(back);
            for obj in cutouts {
                if obj.kind == Kind::Erase {
                    self.paint_object(band, obj, |at, span| {
                        for (a, p) in mask[at..].iter_mut().zip(span) {
                            *a = paint::mix(*a, 0, p[3]);
                        }
                    });
                } else {
                    self.composite(band, obj, back);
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
            self.composite(band, obj, back);
        }
    }

    fn overlay_plane(
        &self,
        room: &Recipe,
        band: Band,
        kind: Kind,
        layer: &mut Vec<Color>,
        normal: &[u8; 256],
        lamp: &[u8; 256],
    ) {
        layer.clear();
        for obj in &room.objects {
            let tint = match (&kind, &obj.kind) {
                (Kind::Near, Kind::Near) => Some(normal),
                (Kind::Near, Kind::Lamp) => Some(lamp),
                (Kind::Light, Kind::Light) => None,
                _ => continue,
            };
            self.paint_object(band, obj, |at, span| {
                for (d, &s) in band.buffer(layer)[at..].iter_mut().zip(span) {
                    if s[3] == 0 {
                        continue;
                    }
                    if let Some(lut) = tint {
                        let [r, g, b, a] = s;
                        over(d, [lut[r as usize], lut[g as usize], lut[b as usize], a]);
                    } else {
                        if d[3] == 0 {
                            *d = [0, 0, 0, room.darkness];
                        }
                        over(d, s);
                    }
                }
            });
        }
    }

    async fn compose(
        &self,
        room: &Recipe,
        plan: &material::Plan,
        cache: &cache::Cache,
        budget: &mut Budget,
    ) -> io::Result<Layers> {
        let (w, h) = (room.width, room.height);
        let palette = Palette::new(room.tint, 1.);
        let near_palette = Palette::new(
            room.tint,
            (1. + (170. - room.darkness as f64) / 33.).max(1.),
        );
        // MSAA can sample just outside a strip at fractional screen positions.
        // Keep the bright waterline at the clamped edge of the texture.
        let (deep, surface) = self.pages[&room.water].split_at(CELL * CELL * 4);
        let mut water = [surface, deep].concat();
        palette.apply(water.as_chunks_mut::<4>().0);
        let material::Surfaces {
            background: mut back,
            foreground: ground,
            alpha,
            rear,
        } = plan.paint(room, self, &palette, cache, budget).await?;
        let shadow = filter::room_shadow(alpha, w, budget).await;
        budget.checkpoint().await;
        // The near timeline has its own brightness. Lamp housings and
        // their light masks are independent objects in the display list.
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
        let mut gain = vec![[0; 3]; w * h];
        // Composite disjoint rows in display order. A worker reuses the
        // same scratch for light, near objects and rear terrain.
        let band = 32 * w;
        let bands = back.chunks_mut(band).zip(gain.chunks_mut(band)).enumerate();
        budget
            .map(bands, |(i, (dst, recovery))| {
                let offset = i * band;
                let area = Band {
                    top: offset / w,
                    height: dst.len() / w,
                    ..self.canvas
                };
                let mut scratch = Vec::new();
                self.overlay_plane(room, area, Kind::Light, &mut scratch, &normal, &lamp);
                palette.illuminate(
                    dst,
                    &scratch,
                    room.darkness,
                    &shadow[offset..offset + dst.len()],
                    room.transparent,
                    recovery,
                );
                self.overlay_plane(room, area, Kind::Near, &mut scratch, &normal, &lamp);
                near_palette.apply(&mut scratch);
                for obj in room
                    .objects
                    .iter()
                    .filter(|o| o.kind == Kind::Haze && area.overlaps(o.y, o.stamp.height))
                {
                    self.composite(area, obj, area.buffer(&mut scratch));
                }
                paint::cover(dst, &scratch, recovery);
                scratch.clear();
                for decal in &rear {
                    decal.blit(&mut scratch, area);
                }
                self.details(room, area, true, |at, src| {
                    paint::over_span(&mut area.buffer(&mut scratch)[at..], src)
                });
                palette.apply(&mut scratch);
                paint::cover(dst, &scratch, recovery);
                Ok(())
            })
            .await?;
        Ok(Layers {
            width: w as u32,
            height: h as u32,
            background: back.into_flattened(),
            foreground: ground.into_flattened(),
            light: gain,
            water,
        })
    }
}

#[test]
#[ignore = "requires compiled terrain"]
fn chipped_concrete_reveals_brick_at_the_rim_and_lining_only_after_damage() {
    bevy::app::TaskPoolOptions::default().create_default_pools();
    let pack = Arc::new(Pack::terrain(crate::content::TEST_ROOT).unwrap());
    let bytes = pack.read("rooms/room_1_0.room").unwrap();
    let mut recipe: Recipe = postcard::from_bytes(&bytes).unwrap();
    let renderer = Renderer::new(pack);
    let original = renderer.draw(&bytes).unwrap();
    // Compare against the same room without the material exposed on breakage.
    for cell in &mut recipe.cells {
        cell.lining = 0;
    }
    let bare = renderer
        .draw(&postcard::to_allocvec(&recipe).unwrap())
        .unwrap();
    let mut under_wall = false;
    for ((face, wall), brick) in original
        .foreground
        .as_chunks::<4>()
        .0
        .iter()
        .zip(original.background.as_chunks::<4>().0)
        .zip(bare.background.as_chunks::<4>().0)
    {
        if wall != brick {
            assert_eq!(face[3], 255);
            under_wall = true;
        }
    }
    assert!(under_wall);
}

#[test]
#[ignore = "requires compiled terrain"]
fn earth_lining_meets_concrete_without_exposing_sky() {
    bevy::app::TaskPoolOptions::default().create_default_pools();
    let pack = Arc::new(Pack::terrain(crate::content::TEST_ROOT).unwrap());
    let bytes = pack.read("rooms/post/room_1_0.room").unwrap();
    let layers = Renderer::new(pack).draw(&bytes).unwrap();
    let alpha = |x: usize, y: usize| layers.background[(y * layers.width as usize + x) * 4 + 3];
    // A four-tile concrete inset joins earth on both sides.
    for edge in [4 * CELL, 8 * CELL] {
        for y in 23 * CELL..24 * CELL {
            for x in edge - 4..edge + 4 {
                assert_eq!(alpha(x, y), 255, "gap at ({x}, {y})");
            }
        }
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
    let room: Recipe = postcard::from_bytes(&bytes).unwrap();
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
        .draw_themed(&bytes, Some(GridPower::On.tag()), false, &[])
        .unwrap();
    let off = renderer
        .draw_themed(&bytes, Some(GridPower::Off.tag()), false, &[])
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

#[test]
#[ignore = "requires compiled terrain"]
fn factory_exit_repaints_both_rims_without_mutating_the_template() {
    bevy::app::TaskPoolOptions::default().create_default_pools();
    let pack = Arc::new(Pack::terrain(crate::content::TEST_ROOT).unwrap());
    let bytes = pack.read("rooms/random_plant/вход1.room").unwrap();
    let renderer = Renderer::new(pack);
    let sealed = renderer.draw(&bytes).unwrap();
    let open = renderer
        .draw_themed(&bytes, None, false, &[[47, 9], [47, 10], [47, 11]])
        .unwrap();
    let row = sealed.width as usize * 4;
    assert_ne!(
        sealed.foreground[520 * row..640 * row],
        open.foreground[520 * row..640 * row]
    );
    for y in [480, 640] {
        // Removing the three middle squares alone leaves these rows unchanged.
        assert_ne!(
            sealed.foreground[y * row..(y + CELL) * row],
            open.foreground[y * row..(y + CELL) * row]
        );
    }
    assert_eq!(renderer.draw(&bytes).unwrap().foreground, sealed.foreground);
}
