//! Construct small, script-free stages for FFDec. The display list keeps
//! original SWF filters, masks and color transforms all the way to rasterization.
use super::*;

pub const SCALE: f64 = 3.;
pub(crate) const LEFT: f64 = 630.;
pub(crate) const TOP: f64 = 120.;
pub(super) const WIDTH: f64 = 280.;
pub(super) const HEIGHT: f64 = 260.;
pub const CENTER: (f64, f64) = (LEFT + WIDTH / 2., TOP + HEIGHT / 2.);

pub(super) fn save(path: &Path, body: &[u8]) -> Result<()> {
    let mut raw = b"FWS\x0a".to_vec();
    raw.extend(u32::try_from(body.len() + 8)?.to_le_bytes());
    raw.extend(body);
    Ok(fs::write(path, raw)?)
}

pub(super) fn render(
    cx: &Context,
    key: &str,
    bounds: [f64; 4],
    zoom: u32,
    frames: u16,
    commands: &[u8],
) -> Result<PathBuf> {
    let stage = cx.out.join("work").join(key);
    fs::create_dir_all(&stage)?;
    let path = stage.join("frames.swf");
    let mut fields = vec![(5, 16)];
    fields.extend(bounds.map(|v| (16, (v * 20.).round_ties_even() as i32)));
    let mut raw = swf::bits(&fields);
    raw.extend((30u16 * 256).to_le_bytes());
    raw.extend(frames.to_le_bytes());
    raw.extend(tag(69, &[0; 4]));
    raw.extend(commands);
    raw.extend(tag(0, &[]));
    save(&path, &raw)?;
    let log = stage.join("export.log");
    let zoom = zoom.to_string();
    let args = [
        "-ignorebackground",
        "-zoom",
        &zoom,
        "-format",
        "frame:png",
        "-export",
        "frame",
    ];
    cx.ffdec(
        args.into_iter()
            .map(Path::new)
            .chain([stage.as_path(), path.as_path()]),
        &log,
    )?;
    ensure!(
        !String::from_utf8_lossy(&fs::read(&log)?).contains("SEVERE:"),
        "FFDec reported malformed artwork, see {}",
        log.display()
    );
    Ok(stage)
}

pub(super) fn clip(id: u16, frames: u16, timeline: &[u8]) -> Vec<u8> {
    let mut b = id.to_le_bytes().to_vec();
    b.extend(frames.to_le_bytes());
    b.extend(timeline);
    b.extend(tag(0, &[]));
    b
}

pub struct Stage<'a> {
    ui: &'a Movie,
    shapes: HashMap<u16, (u16, &'a [u8])>,
    included: HashSet<u16>,
    next: u16,
    direct: Vec<u8>,
    timeline: Vec<u8>,
    frames: u16,
    animated: bool,
}

impl<'a> Stage<'a> {
    pub fn new(ui: &'a Movie, animated: bool) -> Result<Self> {
        let mut max = ui
            .symbols
            .values()
            .chain(ui.shapes.keys())
            .chain(ui.sprites.keys())
            .copied()
            .max()
            .context("no artwork")?;
        let mut shapes = HashMap::new();
        let mut direct = Vec::new();
        for (k, b) in movie_tags(&ui.raw)? {
            match k {
                6 | 8 | 20 | 21 | 35 | 36 => {
                    if k != 8 {
                        max = max.max(u16(b));
                    }
                    direct.extend(tag(k, b));
                }
                2 | 22 | 32 | 83 => {
                    shapes.insert(u16(b), (k, b));
                }
                _ => {}
            }
        }
        Ok(Self {
            ui,
            shapes,
            included: HashSet::new(),
            next: max.checked_add(1).context("no available SWF ids")?,
            direct,
            timeline: Vec::new(),
            frames: 0,
            animated,
        })
    }

    pub fn include(&mut self, id: u16) -> Result<()> {
        if !self.included.insert(id) {
            return Ok(());
        }
        if let Some(&(k, b)) = self.shapes.get(&id) {
            self.direct.extend(tag(k, b));
        } else {
            let source = &self.ui.sprites[&id];
            let mut body = Vec::new();
            for (k, b) in tags(source, 4)? {
                match k {
                    26 | 70 => body.extend(tag(k, b)),
                    1 if !self.animated => break,
                    1 | 28 if self.animated => body.extend(tag(k, b)),
                    43 => {}
                    _ => bail!("unexpected nested tag {k} in {id}"),
                }
            }
            if !self.animated {
                body.extend(tag(1, &[]));
            }
            self.define(
                id,
                if self.animated { count(self.ui, id) } else { 1 },
                &body,
            )?;
        }
        Ok(())
    }

    pub fn include_clip(&mut self, id: u16) -> Result<()> {
        if self.included.insert(id) {
            let sprite = &self.ui.sprites[&id];
            for (n, _) in placements(sprite, false)? {
                self.include(n)?;
            }
            self.direct.extend(tag(39, sprite));
        }
        Ok(())
    }

    fn define(&mut self, id: u16, len: u16, body: &[u8]) -> Result<()> {
        let sprite = clip(id, len, body);
        for (n, _) in placements(&sprite, false)? {
            self.include(n)?;
        }
        self.direct.extend(tag(39, &sprite));
        Ok(())
    }

    pub fn add(&mut self, len: u16, body: &[u8]) -> Result<u16> {
        let id = self.next;
        self.next = self.next.checked_add(1).context("too many SWF ids")?;
        self.define(id, len, body)?;
        Ok(id)
    }

    // Place everything at depth 1, removing the previous clip to reset
    // nested animation clocks. Return the one-based index of the first frame.
    pub fn play(
        &mut self,
        id: u16,
        len: u16,
        (x, y): (f64, f64),
        scale: f64,
        filters: &[u8],
    ) -> Result<u16> {
        ensure!(len > 0, "no frames in sprite {id}");
        if self.frames != 0 {
            self.timeline.extend(tag(28, &1u16.to_le_bytes()));
        }
        let fixed = (scale * 65536.).round_ties_even() as i32;
        let tx = ((x - LEFT) * 20.).round_ties_even() as i32;
        let ty = ((y - TOP) * 20.).round_ties_even() as i32;
        let mut place = vec![6, 1, 1, 0];
        place.extend(id.to_le_bytes());
        place.extend(swf::bits(&[
            (1, 1),
            (5, 20),
            (20, fixed),
            (20, fixed),
            (1, 0),
            (5, 16),
            (16, tx),
            (16, ty),
        ]));
        place.extend(filters);
        self.timeline.extend(tag(70, &place));
        self.timeline.extend(tag(1, &[]).repeat(usize::from(len)));
        let offset = self.frames;
        self.frames = self
            .frames
            .checked_add(len)
            .context("too many SWF frames")?;
        Ok(offset + 1)
    }

    pub fn finish(mut self, cx: &Context, key: &str) -> Result<PathBuf> {
        self.direct.extend(self.timeline);
        render(
            cx,
            key,
            [0., WIDTH, 0., HEIGHT],
            SCALE as u32,
            self.frames,
            &self.direct,
        )
    }
}

pub struct Crop {
    pub image: RgbaImage,
    pub left: u32,
    pub top: u32,
}

impl Crop {
    pub fn read(dir: &Path, frame: u16, key: &str) -> Result<Self> {
        let img = read(dir, frame)?;
        let [l, t, r, b] = bbox(&img).with_context(|| format!("empty {key} frame {frame}"))?;
        ensure!(
            l > 0 && t > 0 && r < img.width() && b < img.height(),
            "clipped {key} frame {frame}"
        );
        Ok(Self {
            image: imageops::crop_imm(&img, l, t, r - l, b - t).to_image(),
            left: l,
            top: t,
        })
    }

    pub fn origin(&self) -> (f64, f64) {
        (
            LEFT + self.left as f64 / SCALE,
            TOP + self.top as f64 / SCALE,
        )
    }
}
