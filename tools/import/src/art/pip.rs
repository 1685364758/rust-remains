//! Pip-Buck geometry. Static controls retain the authored placements, with
//! runtime positions from PipPage, PipPageInfo, PipPageOpt and GUI applied once.
use super::*;

fn shield(key: &str) -> bool {
    matches!(key, "icon_armor1" | "stat_8")
}
pub fn raster_icon(key: &str) -> bool {
    shield(key) || key.starts_with("numb")
}

pub struct Pip {
    pub layers: Layers,
    pub skills: Layers,
    pub signs: Vec<u16>,
    fields: Fields,
    frame: Layer,
    progress: Placement,
}

// PipPage moves nested panels by setting x/y on the instance. It does not
// rescale the text boxes or local transforms of the individual controls.
#[derive(Clone, Copy)]
struct Panel<'a> {
    ui: &'a Movie,
    id: u16,
    at: Matrix,
}
impl<'a> Panel<'a> {
    fn new(ui: &'a Movie, symbol: &str, x: f64, y: f64) -> Self {
        Self {
            ui,
            id: ui.symbols[symbol],
            at: Matrix {
                x,
                y,
                ..Matrix::default()
            },
        }
    }
    fn child(self, name: &str) -> Result<Self> {
        let (id, mut at) = self.ui.child(self.id, name)?;
        at.x += self.at.x;
        at.y += self.at.y;
        Ok(Self {
            ui: self.ui,
            id,
            at,
        })
    }
    fn sprite(self) -> &'a [u8] {
        &self.ui.sprites[&self.id]
    }
    fn layer(self, name: &str) -> Result<Layer> {
        let child = self.child(name)?;
        shape_layer(self.ui, child.id, &[child.at])
    }
    fn text(self, name: &str) -> Result<Field> {
        let (num, m) = self
            .ui
            .children(self.id)?
            .into_iter()
            .find(|(k, n, _)| {
                k.as_deref().unwrap_or_default() == name && self.ui.texts.contains_key(n)
            })
            .map(|(_, n, m)| (n, m))
            .with_context(|| format!("missing text {}.{name}", self.id))?;
        field(self.ui, num, self.at.x + m.x, self.at.y + m.y)
    }
    fn texts(self, fields: &mut Fields, items: &[(&str, &str)]) -> Result<()> {
        for &(key, name) in items {
            fields.insert(key.into(), self.text(name)?);
        }
        Ok(())
    }
    fn labeled(self, out: &mut Layers, prefix: &str) -> Result<()> {
        let frames = depth_frames(self.sprite(), None)?;
        for (label, index) in labels(self.sprite())? {
            let (n, m) = frames[usize::from(index) - 1].context("empty labeled icon")?;
            out.insert(
                format!("{prefix}_{label}"),
                shape_layer(self.ui, n, &[self.at, m])?,
            );
        }
        Ok(())
    }
    fn sequence(self) -> Result<Vec<Placement>> {
        depth_frames(self.sprite(), None)?
            .into_iter()
            .map(|v| v.context("empty icon frame"))
            .collect()
    }
}

impl Pip {
    fn button(
        &mut self,
        key: &str,
        control: Panel,
        active: bool,
        text: Option<&str>,
    ) -> Result<()> {
        let mut frames = depth_frames(control.sprite(), None)?.into_iter();
        for suffix in ["", "_active"].into_iter().take(if active { 2 } else { 1 }) {
            let (n, m) = frames
                .next()
                .flatten()
                .with_context(|| format!("missing {key}{suffix} background"))?;
            self.layers.insert(
                format!("{key}{suffix}"),
                shape_layer(control.ui, n, &[control.at, m])?,
            );
        }
        if let Some(label) = text {
            self.fields.insert(key.into(), control.text(label)?);
        }
        if key == "tab" {
            self.signs = frames
                .map(|v| v.map(|p| p.0).context("empty tab notification"))
                .collect::<Result<_>>()?;
        }
        Ok(())
    }

    fn journal(&mut self, page: Panel, row: Panel) -> Result<()> {
        self.layers.insert("journal_row".into(), row.layer("back")?);
        let icons = row.child("mq")?;
        for (i, (n, m)) in icons.sequence()?.into_iter().enumerate() {
            self.layers.insert(
                format!("journal_icon{i}"),
                shape_layer(page.ui, n, &[icons.at, m])?,
            );
        }
        let f = &mut self.fields;
        f.insert("journal_empty".into(), page.text("emptytext")?);
        let name = row.text("nazv")?;
        f.insert(
            "journal_name".into(),
            Field {
                x: row.at.x + 32.,
                ..name
            },
        );
        f.insert(
            "bestiary_name".into(),
            Field {
                x: row.at.x + 5.,
                ..name
            },
        );
        f.insert("bestiary_count".into(), row.text("kol")?);
        let x = page.at.x + 458.;
        f.insert(
            "journal_title".into(),
            Field {
                x,
                width: 413.,
                ..page.text("nazv")?
            },
        );
        f.insert(
            "journal_info".into(),
            Field {
                x,
                width: 458.,
                y: page.child("ico")?.at.y - 2.,
                ..page.text("info")?
            },
        );
        Ok(())
    }

    fn saves(&mut self, inv: Panel, slot: Panel) -> Result<()> {
        let f = &mut self.fields;
        slot.texts(
            f,
            &[
                ("save_slot", "nazv"),
                ("save_player", "ggName"),
                ("save_land", "land"),
                ("save_date", "numb"),
            ],
        )?;
        // Four overlapping text boxes. Retain the full-width label/date
        // fields for sliders and split the middle equally between name and land.
        let start = f["save_player"].x;
        let end = f["save_land"].x + f["save_land"].width;
        let middle = (start + end) / 2.;
        let date = f["save_date"];
        for (source, key, x, right) in [
            ("save_slot", "save_label", f["save_slot"].x, start),
            ("save_player", "save_player", start, middle),
            ("save_land", "save_land", middle, end),
            ("save_date", "save_stamp", end, date.x + date.width),
        ] {
            f.insert(
                key.into(),
                Field {
                    x,
                    width: right - x,
                    ..f[source]
                },
            );
        }
        let text = inv.child("info")?;
        f.insert(
            "save_info".into(),
            field(inv.ui, text.id, text.at.x, inv.child("pers")?.at.y + 25.)?,
        );
        Ok(())
    }

    fn scrollbars(&mut self, inv: Panel, journal: Panel) -> Result<()> {
        let ui = inv.ui;
        let track = shape_layer(ui, ui.symbols["ScrollTrack_skin"], &[])?;
        // fl.controls swaps the placeholder for a skin after measuring it.
        for (prefix, page) in [("scroll", inv), ("journal", journal)] {
            for (key, child) in [("list", "scBar"), ("text", "scText")] {
                let bar = page.child(child)?;
                let (n, m) = placements(bar.sprite(), true)?
                    .into_iter()
                    .next()
                    .context("missing scrollbar placeholder")?;
                let area = shape_layer(ui, n, &[bar.at, m])?;
                self.layers.insert(
                    format!("{prefix}_{key}"),
                    Layer {
                        shape: track.shape,
                        ..area
                    },
                );
            }
        }
        for (key, symbol) in [
            ("arrow", "ScrollArrowUp_upSkin"),
            ("up", "ScrollArrowUp_overSkin"),
            ("down", "ScrollArrowDown_overSkin"),
            ("thumb", "ScrollThumb_upSkin"),
            ("active", "ScrollThumb_overSkin"),
            ("grip", "ScrollBar_thumbIcon"),
        ] {
            self.layers.insert(
                format!("scroll_{key}"),
                shape_layer(ui, ui.symbols[symbol], &[])?,
            );
        }
        Ok(())
    }

    fn status(&mut self, inv: Panel, stats: Panel, slot: Panel) -> Result<()> {
        let ui = inv.ui;
        let icons = stats.child("trol")?;
        for (index, (n, m)) in icons.sequence()?.into_iter().enumerate() {
            let at = Matrix {
                y: icons.at.y + index as f64 * 30.,
                ..icons.at
            };
            self.layers
                .insert(format!("stat_{index}"), shape_layer(ui, n, &[at, m])?);
        }
        let mut info = inv.text("info")?;
        info.y = inv.child("ico")?.at.y - 2.;
        info.height = inv.at.y + 680. - inv.child("ico")?.at.y;
        self.fields.insert("info".into(), info);
        self.fields.insert(
            "skill_info".into(),
            Field {
                y: info.y + 220.,
                height: info.height - 220.,
                ..info
            },
        );
        let vault = Panel::new(ui, "visPipVaultItem", slot.at.x, slot.at.y);
        vault.texts(
            &mut self.fields,
            &[
                ("vault_name", "nazv"),
                ("vault_carried", "kol"),
                ("vault_mass", "mass"),
                ("vault_total", "mass2"),
            ],
        )?;
        self.fields.insert("status_name".into(), slot.text("nazv")?);
        let value = slot.child("numb")?;
        for (name, offset) in [
            ("status", 335.),
            ("skill", 525.),
            ("post", 215.),
            ("effect", 500.),
        ] {
            self.fields.insert(
                format!("{name}_value"),
                field(ui, value.id, slot.at.x + offset, value.at.y)?,
            );
        }
        let hp = slot.child("hpbar")?;
        self.layers.insert("status_hp".into(), hp.layer("bar")?);
        self.layers.insert("status_hp_frame".into(), hp.layer("")?);
        Ok(())
    }

    fn feedback(&mut self, ui: &Movie) -> Result<()> {
        let numbers = &ui.sprites[&ui.symbols["visualNumb"]];
        for (i, value) in depth_frames(numbers, None)?.into_iter().enumerate() {
            let (n, m) = value.context("missing feedback style")?;
            self.fields
                .insert(format!("numb{}", i + 1), field(ui, n, m.x, m.y)?);
        }
        for (i, value) in depth_frames(numbers, Some(2))?.into_iter().enumerate() {
            if let Some((n, m)) = value {
                self.layers
                    .insert(format!("numb{}_icon", i + 1), shape_layer(ui, n, &[m])?);
            }
        }
        let pickup = Panel::new(ui, "visBulb", 0., 0.).child("text")?;
        let mut info = Panel::new(ui, "visualGUI", 0., 0.).child("info")?;
        info.at.x = 0.;
        self.fields.insert("pickup".into(), pickup.text("text")?);
        self.fields
            .insert("hud_info".into(), info.text("infoText")?);
        Ok(())
    }

    fn collection(&mut self, ui: &Movie) -> Result<()> {
        let stand = Panel::new(ui, "visualStand", 0., 0.);
        self.layers.insert("stand".into(), stand.layer("fon")?);
        let close = stand.child("butclose")?;
        self.button("stand_tab", close, true, Some("text"))?;
        self.button("stand_top", stand.child("toptext")?, false, Some("txt"))?;
        let icons = close.child("ico")?;
        for (index, (n, m)) in icons.sequence()?.into_iter().enumerate() {
            let parts = if ui.sprites.contains_key(&n) {
                ui.children(n)?
            } else {
                vec![(None, n, Matrix::default())]
            };
            for (i, (_, part, at)) in parts
                .into_iter()
                .filter(|(name, _, _)| name.as_deref() != Some("emit"))
                .enumerate()
            {
                self.layers.insert(
                    format!("stand_icon{index}_{i}"),
                    shape_layer(ui, part, &[icons.at, m, at])?,
                );
            }
        }
        let item = Panel::new(ui, "itemStand", 0., 0.);
        self.fields.insert("stand_name".into(), item.text("nazv")?);
        self.fields.insert(
            "stand_art".into(),
            Panel::new(ui, "itemArt", 0., 0.).text("nazv")?,
        );
        let stars = item.child("goldstar")?;
        for (i, frame) in depth_frames(stars.sprite(), None)?.into_iter().enumerate() {
            if let Some((n, m)) = frame {
                self.layers.insert(
                    format!("stand_star{i}"),
                    shape_layer(ui, n, &[stars.at, m])?,
                );
            }
        }
        let tip = Panel::new(ui, "visualStandInfo", 0., 0.);
        self.layers.insert("stand_tip".into(), tip.layer("fon")?);
        tip.texts(
            &mut self.fields,
            &[("stand_title", "nazv"), ("stand_info", "info")],
        )
    }
}

pub fn describe(ui: &Movie) -> Result<Pip> {
    let buck = Panel::new(ui, "visPipBuck", 0., 0.);
    let page = |symbol| Panel::new(ui, symbol, 165., 72.);
    let inv = page("visPipInv");
    let row = |symbol| Panel::new(ui, symbol, inv.at.x + 30., inv.at.y + 100.);
    let item = row("visPipInvItem");
    let slot = row("visPipOptItem");
    let status = row("visPipStatItem");
    let progress = status.child("progress")?;
    let right = buck.child("pr")?.at;
    let stat = Panel::new(ui, "visPipRItem", right.x + 5., right.y + 40.);
    let mut pip = Pip {
        layers: Layers::new(),
        fields: Fields::new(),
        frame: buck.layer("skin")?,
        signs: Vec::new(),
        skills: Layers::new(),
        progress: (progress.id, progress.at),
    };
    for (key, panel, name) in [
        ("shadow", buck, ""),
        ("screen", buck, "fon"),
        ("page_border", inv, "InstanceName_0"),
        ("right_panel", buck, "pr"),
    ] {
        pip.layers.insert(key.into(), panel.layer(name)?);
    }
    for (key, name) in [("main", "but1"), ("journal", "but3"), ("work_main", "but4")] {
        pip.button(key, buck.child(name)?, true, Some("text"))?;
    }
    pip.button("tab", inv.child("but1")?, true, Some("text"))?;
    pip.button("help", buck.child("butHelp")?, false, Some(""))?;
    pip.button("mass", buck.child("butMass")?, false, Some(""))?;
    pip.button("top", buck.child("toptext")?, false, Some("txt"))?;
    buck.child("pipError")?.texts(
        &mut pip.fields,
        &[("pip_error_title", "nazv"), ("pip_error_info", "info")],
    )?;
    pip.button("ok", inv.child("butOk")?, false, Some("text"))?;
    pip.button("save_main", buck.child("but5")?, true, Some("text"))?;
    pip.button("save_file", inv.child("butDef")?, false, Some("text"))?;
    pip.layers.insert("save_row".into(), slot.layer("back")?);
    for name in ["key1", "key2"] {
        pip.layers.insert(name.into(), slot.child(name)?.layer("")?);
    }
    let key = slot.child("key2")?;
    let placements = placements(key.sprite(), false)?;
    // The secondary keycap's initial label and background occupy two
    // placements before the authored mouse pictures.
    for (label, index) in labels(key.sprite())? {
        let (n, m) = placements[usize::from(index)];
        pip.layers
            .insert(format!("key_{label}"), shape_layer(ui, n, &[key.at, m])?);
    }
    let journal = page("visPipInfo");
    pip.journal(journal, row("visPipQuestItem"))?;
    pip.saves(inv, slot)?;
    let help = Panel::new(ui, "visPipHelp", 168., 138.);
    pip.layers.insert("help_panel".into(), help.layer("")?);
    pip.fields.insert("help_panel".into(), help.text("txt")?);
    let filter = inv.child("cats")?.child("cat0")?.child("fon")?;
    pip.button("filter", filter, true, None)?;
    pip.layers.insert("row".into(), item.layer("back")?);
    pip.layers.insert("stat_row".into(), stat.layer("")?);
    item.child("trol")?.labeled(&mut pip.layers, "icon")?;
    inv.texts(
        &mut pip.fields,
        &[
            ("title", "nazv"),
            ("footer", "bottext"),
            ("empty", "emptytext"),
        ],
    )?;
    pip.status(inv, stat, status)?;
    pip.scrollbars(inv, journal)?;
    inv.child("skill")?.labeled(&mut pip.skills, "skill")?;
    item.texts(
        &mut pip.fields,
        &[
            ("name", "nazv"),
            ("fav", "fav"),
            ("hp", "hp"),
            ("ammo", "ammo"),
            ("type", "ammotip"),
            ("weight", "mass"),
        ],
    )?;
    pip.fields.insert("stat".into(), stat.text("txt")?);
    pip.feedback(ui)?;
    pip.collection(ui)?;
    Ok(pip)
}

// Keep the shield's thin central stroke on a texel center. Resize coverage
// independently so bilinear sampling never attenuates its color twice.
fn artwork(source: &RgbaImage, layer: Layer, zoom: f64, key: &str) -> RgbaImage {
    let (width, height) = (
        (layer.width * zoom).round_ties_even() as u32,
        (layer.height * zoom).round_ties_even() as u32,
    );
    let mut image = resize(source, width, height);
    if !shield(key) {
        return image;
    }
    let alpha = image.pixels().map(|p| p[3]).max().unwrap_or_default();
    let color = *image
        .pixels()
        .find(|p| p[3] == alpha)
        .expect("empty shield");
    for p in image.pixels_mut() {
        p.0[..3].fill(0);
    }
    let mut mask = resize(
        &image,
        2 * (layer.width / 2.) as u32 + 1,
        layer.height.round_ties_even() as u32,
    );
    for p in mask.pixels_mut() {
        p.0[..3].copy_from_slice(&color.0[..3]);
    }
    mask
}

fn notifications(ui: &Movie, out: &Path, pip: &Pip, layout: &mut Layout) -> Result<()> {
    let base = read(out, "tab")?;
    for (i, &clip) in pip.signs.iter().enumerate() {
        let mut atlas = RgbaImage::new(base.width(), base.height() * u32::from(count(ui, clip)));
        let mut frame = base.clone();
        let mut y = 0;
        for (kind, b) in tags(&ui.sprites[&clip], 4)? {
            if kind == 26 && b[0] & 8 != 0 {
                ensure!(b[0] & 6 == 0, "unexpected tab sign placement");
                let (mul, add) = Stream::new(b, 3).cx()?;
                ensure!(mul == [1.; 4], "unexpected tab sign multiplier");
                for (p, src) in frame.pixels_mut().zip(base.pixels()) {
                    for c in 0..4 {
                        p[c] = (f64::from(src[c]) + add[c]) as u8;
                    }
                }
            } else if kind == 1 {
                imageops::replace(&mut atlas, &frame, 0, y);
                y += i64::from(base.height());
            }
        }
        let key = format!("tab_sign{}", i + 1);
        atlas.save(png(out, &key))?;
        layout.insert(key, pip.layers["tab"].rect());
    }
    Ok(())
}

// Retain the authored numerals and fonts. Each successive state replaces
// the cell shape at its original depth, inheriting its existing transform.
fn skill_bars(
    art: &Art,
    out: &Path,
    (progress, origin): Placement,
    layout: &mut Layout,
) -> Result<()> {
    let ui = art.ui;
    let names = ["skill_empty", "skill_owned", "skill_pending"];
    let mut ids = HashSet::new();
    let mut cells = HashMap::new();
    let mut columns = 0;
    for (name, n, _) in ui.children(progress)? {
        if name.is_some() {
            let states = placements(&ui.sprites[&n], false)?;
            ensure!(states.len() >= names.len(), "incomplete skill bar states");
            ids.extend(states.iter().map(|s| s.0));
            cells.insert(n, states);
            columns += 1;
        } else {
            ids.insert(n);
        }
    }
    let mut commands = Vec::new();
    for (k, b) in movie_tags(&ui.raw)? {
        if matches!(k, 10 | 48 | 75 | 91)
            || matches!(k, 2 | 22 | 32 | 83 | 37) && ids.contains(&u16(b))
        {
            commands.extend(tag(k, b));
        }
    }
    let placements = tags(&ui.sprites[&progress], 4)?;
    for i in 0..names.len() {
        for &(k, b) in &placements {
            if k != 26 {
                continue;
            }
            if let Some(states) = cells.get(&u16(&b[3..])) {
                let mut body = if i == 0 {
                    b.to_vec()
                } else {
                    vec![3, b[1], b[2], 0, 0]
                };
                body[3..5].copy_from_slice(&states[i].0.to_le_bytes());
                commands.extend(tag(26, &body));
            } else if i == 0 {
                commands.extend(tag(26, b));
            }
        }
        commands.extend(tag(1, &[]));
    }
    let (first, at) = ui.child(progress, "p1")?;
    let (_, second) = ui.child(progress, "p2")?;
    let cell = shape_layer(ui, cells[&first][0].0, &[at])?;
    let width = (second.x - at.x) * f64::from(columns);
    let bounds = [
        cell.left,
        cell.left + width,
        cell.top,
        cell.top + cell.height,
    ];
    let frames = stage::render(
        art.cx,
        "pip-art/skills",
        bounds,
        2,
        names.len() as u16,
        &commands,
    )?;
    for (i, name) in names.into_iter().enumerate() {
        fs::copy(png(&frames, i + 1), png(out, name))?;
        layout.insert(
            name.into(),
            [
                origin.x + cell.left,
                origin.y + cell.top,
                width,
                cell.height,
            ],
        );
    }
    Ok(())
}

pub(super) fn export(art: &Art) -> Result<()> {
    let out = art.dest("pip")?;
    let pip = describe(art.ui)?;
    save_fields(out.join("fields.csv"), &pip.fields, 4, true)?;
    let mut layout = Layout::new();
    // Scanlines, casing and skill pictures are native-resolution bitmaps.
    let native = [("frame", pip.frame), ("screen", pip.layers["screen"])]
        .into_iter()
        .chain(pip.skills.iter().map(|(k, l)| (k.as_str(), *l)))
        .collect::<Vec<_>>();
    let layers = pip
        .layers
        .iter()
        .filter(|(k, _)| k.as_str() != "screen")
        .map(|(k, l)| (k.as_str(), *l))
        .collect::<Vec<_>>();
    for (zoom, group) in [(2, layers), (1, native)] {
        let dir = art.shapes(group.iter().map(|(_, l)| l.shape), zoom)?;
        for (key, layer) in group {
            let img = read(&dir, layer.shape)?;
            artwork(&img, layer, f64::from(zoom), key).save(png(&out, key))?;
            layout.insert(key.into(), layer.rect());
        }
    }
    notifications(art.ui, &out, &pip, &mut layout)?;
    skill_bars(art, &out, pip.progress, &mut layout)?;
    save_layout(out.join("layout.csv"), "id x y width height", &layout, 4)
}
