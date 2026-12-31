//! TRN4 stores shared images and masks once. Room recipes refer to them by ID.
use super::*;
use crate::terrain::{Clip, Detail, Effect, Fill, Material, Part, Plane, Recipe, Stamp};
use std::io::{BufWriter, Write};

pub(super) struct Bank<'a> {
    output: BufWriter<fs::File>,
    sprites: HashMap<((u32, u32), Vec<u8>), Stamp>,
    masks: HashMap<String, u8>,
    textures: HashMap<String, Stamp>,
    sources: HashMap<String, swf::Bitmap>,
    originals: &'a mut swf::Originals,
    water: HashMap<u16, Stamp>,
    details: HashMap<u16, Stamp>,
}

impl<'a> Bank<'a> {
    fn open(
        path: &Path,
        sources: HashMap<String, swf::Bitmap>,
        originals: &'a mut swf::Originals,
    ) -> Result<Self> {
        let mut output = BufWriter::new(fs::File::create(path)?);
        output.write_all(b"TRN4")?;
        Ok(Self {
            output,
            sources,
            originals,
            sprites: HashMap::new(),
            masks: HashMap::new(),
            textures: HashMap::new(),
            water: HashMap::new(),
            details: HashMap::new(),
        })
    }

    fn record(&mut self, key: &str, parts: &[&[u8]]) -> Result<()> {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        self.output
            .write_all(&u16::try_from(key.len())?.to_le_bytes())?;
        self.output.write_all(&u32::try_from(len)?.to_le_bytes())?;
        self.output.write_all(key.as_bytes())?;
        for p in parts {
            self.output.write_all(p)?;
        }
        Ok(())
    }

    pub(super) fn stamp(&mut self, image: RgbaImage) -> Result<Stamp> {
        self.store(image, None)
    }

    fn store(&mut self, image: RgbaImage, source: Option<swf::Bitmap>) -> Result<Stamp> {
        let (width, height) = image.dimensions();
        let key = ((width, height), image.into_raw());
        if let Some(&stamp) = self.sprites.get(&key) {
            return Ok(stamp);
        }
        let index = u32::try_from(self.sprites.len() + 1)?;
        let stamp = Stamp {
            index,
            width: width as usize,
            height: height as usize,
        };
        let path = format!("terrain/stamp/{index}");
        self.record(
            &path,
            &[&width.to_le_bytes(), &height.to_le_bytes(), &key.1],
        )?;
        if let Some(source) = source {
            source.retain_jpeg(path, &key.1, self.originals);
        }
        self.sprites.insert(key, stamp);
        Ok(stamp)
    }

    fn texture(&mut self, name: &str) -> Result<Stamp> {
        if let Some(&stamp) = self.textures.get(name) {
            return Ok(stamp);
        }
        let source = self
            .sources
            .remove(name)
            .with_context(|| format!("missing texture {name}"))?;
        let stamp = self.store(source.decode()?, Some(source))?;
        self.textures.insert(name.into(), stamp);
        Ok(stamp)
    }

    fn detail(&mut self, ui: &Movie, frame: u16) -> Result<Stamp> {
        if let Some(&stamp) = self.details.get(&frame) {
            return Ok(stamp);
        }
        let stamp = self.stamp(natural(&ui.image(ui.symbols["tileFront"], frame)?))?;
        self.details.insert(frame, stamp);
        Ok(stamp)
    }

    fn fluid(&mut self, ui: &Movie, id: u16) -> Result<Stamp> {
        if let Some(&stamp) = self.water.get(&id) {
            return Ok(stamp);
        }
        let mut water = RgbaImage::new(TILE, TILE * 2);
        for index in [1u16, 2] {
            let image = natural(&ui.image(id, index)?);
            ensure!(image.dimensions() == (TILE, TILE), "unexpected water frame");
            imageops::replace(
                &mut water,
                &image,
                0,
                i64::from(index - 1) * i64::from(TILE),
            );
        }
        opacity(&mut water, 0.6);
        let stamp = self.stamp(water)?;
        self.water.insert(id, stamp);
        Ok(stamp)
    }

    fn mask(&mut self, ui: &Movie, name: &str) -> Result<u8> {
        if let Some(&index) = self.masks.get(name) {
            return Ok(index);
        }
        let parts = mask_layers(ui, name)?;
        let count = if parts.len() == 1 { 1 } else { 5 };
        let mut frames = Vec::new();
        for (id, m) in parts {
            let mut clip = Vec::new();
            for i in 1..=count {
                clip.push(corner(ui, id, i, m)?);
            }
            frames.push(clip);
        }
        let index = u8::try_from(self.masks.len())?;
        self.record(
            &format!("terrain/mask/{index}"),
            &[&postcard::to_allocvec(&frames)?],
        )?;
        self.masks.insert(name.into(), index);
        Ok(index)
    }

    fn materials(
        &mut self,
        ui: &Movie,
        materials: &[(Plane, &Node)],
        home: bool,
    ) -> Result<Vec<Material>> {
        let mut result = Vec::with_capacity(materials.len());
        for &(plane, node) in materials {
            let effect = match node.child("filter").map_or("", |f| f.attr("f")) {
                "" => Effect::None,
                "cont" => Effect::Cont,
                "cont_metal" => Effect::ContMetal,
                "cont_th" => Effect::ContTh,
                "potek" => Effect::Potek,
                "dyrka" => Effect::Dyrka,
                "cloud" => Effect::Cloud,
                "plitka" => Effect::Plitka,
                other => anyhow::bail!("unknown material filter {other}"),
            };
            let mut layers = Vec::new();
            // Floors always paint over trim. Only the peacetime home
            // substitutes an alternate back-wall texture on the main layer.
            for (kind, slot) in [
                ("main", Part::Main),
                ("border", Part::Border),
                ("floor", Part::Floor),
            ] {
                let Some(part) = node.child(kind) else {
                    continue;
                };
                let Some(mut name) = part.get("tex") else {
                    continue;
                };
                if plane == Plane::Wall
                    && home
                    && slot == Part::Main
                    && !part.attr("alt").is_empty()
                {
                    name = part.attr("alt");
                }
                let texture = self.texture(name)?;
                let mask = self.mask(ui, part.get("mask").unwrap_or("TileMask"))?;
                layers.push(Fill {
                    texture,
                    mask,
                    part: slot,
                });
            }
            result.push(Material {
                plane,
                effect,
                layers,
            });
        }
        Ok(result)
    }

    fn write_room(&mut self, key: &str, suffix: &str, recipe: &Recipe) -> Result<()> {
        self.record(
            &format!("rooms/{key}{suffix}.room"),
            &[&postcard::to_allocvec(recipe)?],
        )
    }
}

fn mask_layers(ui: &Movie, name: &str) -> Result<Vec<(u16, Matrix)>> {
    let n = *ui
        .symbols
        .get(name)
        .with_context(|| format!("missing tile mask {name}"))?;
    let parts = placements(&ui.sprites[&n], false)?;
    Ok(if parts.iter().all(|(id, _)| ui.sprites.contains_key(id)) {
        parts
    } else {
        vec![(n, Matrix::default())]
    })
}

fn corner(ui: &Movie, id: u16, frame: u16, m: Matrix) -> Result<Clip> {
    ensure!(
        m.skew_x == 0. && m.skew_y == 0. && m.sx.abs() == 1. && m.sy.abs() == 1.,
        "unsupported mask transform {id}"
    );
    let [l, _, t, _] = ui.bounds(id, false)?;
    let mut image = ui.image(id, frame)?;
    let center = TILE as f64 / 2.;
    let mut dx = ((center + m.x + m.sx * l) * ZOOM).round_ties_even() as i32;
    let mut dy = ((center + m.y + m.sy * t) * ZOOM).round_ties_even() as i32;
    // Reflect the padded canvas before trimming, retaining any subpixel
    // overhang beyond the nominal tile.
    if m.sx < 0. {
        imageops::flip_horizontal_in_place(&mut image);
        dx -= image.width() as i32;
    }
    if m.sy < 0. {
        imageops::flip_vertical_in_place(&mut image);
        dy -= image.height() as i32;
    }
    let Some([l, t, r, b]) = bbox(&image) else {
        return Ok(Clip::default());
    };
    let mut pixels = Vec::with_capacity(((r - l) * (b - t)) as usize);
    for y in t..b {
        for x in l..r {
            pixels.push(image.get_pixel(x, y)[3]);
        }
    }
    Ok(Clip {
        x: i16::try_from(dx + l as i32)?,
        y: i16::try_from(dy + t as i32)?,
        width: u16::try_from(r - l)?,
        pixels,
    })
}

struct Renderer<'a> {
    ui: &'a Movie,
    scenery: &'a Movie,
    props: &'a Props<'a>,
    decor: &'a decor::Catalog<'a>,
    cache: decor::Cache,
    forms: grid::Forms<'a>,
    water: Vec<(u16, Matrix)>,
    detail_origin: (i32, i32),
}

impl Renderer<'_> {
    fn draw(&mut self, bank: &mut Bank, r: &Room) -> Result<()> {
        let (land, room) = (r.land, &r.room);
        let local = room.child("options");
        let base = land.child("options");
        let option = |key: &str| {
            local
                .and_then(|o| o.get(key))
                .or_else(|| base.and_then(|o| o.get(key)))
        };
        let wall = option("backwall")
            .filter(|s| !s.is_empty())
            .or_else(|| base.and_then(|o| o.get("backwall")))
            .filter(|s| !s.is_empty())
            .unwrap_or("tBackWall");
        let water = option("wtip").unwrap_or("0").parse::<usize>()?;
        let darkness = option("dark")
            .or_else(|| option("darkness"))
            .unwrap_or("0")
            .parse::<i32>()?;
        let sky = wall == "sky";
        let form = if sky {
            0
        } else if let Some(f) = option("backform") {
            f.parse()?
        } else {
            match room.attr("form") {
                "pass" => 1,
                "roof" => 2,
                "surface" => 3,
                _ => 0,
            }
        };
        let fog = if land.attr("conf") == "5"
            && room.get("frame").is_some()
            && local.is_none_or(|o| o.attr("tip") != "beg0")
        {
            Some(self.cache.haze(bank, self.scenery)?)
        } else {
            None
        };
        let grid = self.forms.resolve(room, self.scenery, self.props)?;
        let mut details = Vec::new();
        let (dx, dy) = self.detail_origin;
        for &(index, frame, rear) in &grid.details {
            details.push(Detail {
                index,
                rear,
                stamp: bank.detail(self.ui, frame)?,
                dx,
                dy,
            });
        }
        let fluid = bank.fluid(
            self.ui,
            self.water.get(water).context("invalid water type")?.0,
        )?;
        let wallpaper = if sky {
            Stamp::default()
        } else {
            bank.texture(wall)?
        };
        let mode = option("lon").unwrap_or("0").parse()?;
        let mut objects = self
            .cache
            .draw(bank, self.scenery, room, self.decor, mode, 1)?;
        objects.extend(fog);
        let mut recipe = Recipe {
            width: grid::WIDTH * TILE as usize,
            height: grid::HEIGHT * TILE as usize,
            wallpaper,
            form,
            water: fluid,
            darkness: (170 + darkness).clamp(0, 255) as u8,
            sky,
            transparent: stage::open_air(land, room),
            tint: crate::model::tint(option("color").unwrap_or("")),
            cells: grid.cells,
            materials: Vec::new(),
            details,
            objects,
        };
        let variants = stage::art_variants(land, room);
        if variants.contains(&"home") {
            recipe.materials = bank.materials(self.ui, &grid.materials, true)?;
            bank.write_room(&r.key, "@home", &recipe)?;
        }
        if variants.contains(&"right") {
            recipe.wallpaper = bank.texture("tWindows2")?;
        }
        recipe.materials = bank.materials(self.ui, &grid.materials, false)?;
        if variants.contains(&"right") {
            bank.write_room(&r.key, "@right", &recipe)?;
            recipe.wallpaper = wallpaper;
        }
        bank.write_room(&r.key, "", &recipe)?;
        if variants.contains(&"mural") {
            recipe.objects = self
                .cache
                .draw(bank, self.scenery, room, self.decor, mode, 2)?;
            recipe.objects.extend(fog);
            bank.write_room(&r.key, "@mural", &recipe)?;
        }
        Ok(())
    }
}

pub(super) fn compile(
    cx: &Context,
    assets: &crate::Assets,
    scenery: &Movie,
    props: &Props,
    decor: &decor::Catalog,
    rooms: &[Room],
    originals: &mut swf::Originals,
) -> Result<()> {
    let crate::Assets { ui, data, .. } = assets;
    let path = cx.out.join("terrain.bin");
    let pending = path.with_extension("tmp");
    let sources = textures(cx, data, rooms, originals)?;
    let mut bank = Bank::open(&pending, sources, originals)?;
    let water = placements(&ui.sprites[&ui.symbols["tileVoda"]], false)?;
    let detail = ui.symbols["tileFront"];
    let mut sprites = BTreeSet::from([detail]);
    sprites.extend(water.iter().map(|item| item.0));
    let masks: BTreeSet<_> = data
        .named("mat")
        .flat_map(|m| &m.children)
        .filter(|part| part.get("tex").is_some())
        .map(|part| part.get("mask").unwrap_or("TileMask"))
        .collect();
    for name in masks {
        sprites.extend(mask_layers(ui, name)?.into_iter().map(|item| item.0));
    }
    ui.prepare(sprites)?;
    let [x, _, y, _] = ui.bounds(detail, false)?;
    let mut renderer = Renderer {
        ui,
        scenery,
        props,
        decor,
        cache: decor::Cache::default(),
        forms: grid::Forms::new(data),
        water,
        detail_origin: (x.round_ties_even() as i32, y.round_ties_even() as i32),
    };
    for room in rooms {
        renderer
            .draw(&mut bank, room)
            .with_context(|| format!("terrain {}", room.key))?;
    }
    bank.output.write_all(&[0; 6])?;
    bank.output.flush()?;
    drop(bank);
    Ok(fs::rename(pending, path)?)
}
