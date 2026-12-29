//! Resolve nested clocks while keeping the player's appearance selectable.
use super::*;

#[derive(Default)]
struct Scene {
    slots: HashMap<u16, u8>,
    eye: u16,
    starts: HashMap<u16, Vec<HashMap<u16, u16>>>,
    costume: HashMap<u16, Option<u16>>,
    photos: HashMap<u16, Id>,
    poses: HashMap<(timeline::Key, u16, Option<u16>), Id>,
}

impl Scene {
    fn new(m: &mut Movie) -> Result<Self> {
        let ui = m.ui;
        let id = |name: &str| ui.symbols[&format!("pfe_fla.{name}")];
        let mut slots =
            HashMap::from([(id("zrak_30"), 3), (id("magic_36"), 4), (id("eye0_29"), 5)]);
        for name in ["tail_run_453", "hair_31", "mane_run_464"] {
            for p in m.layers(id(name), 1)? {
                slots.insert(
                    p.number,
                    match p.name.as_str() {
                        "h0" => 1,
                        "h1" => 2,
                        _ => bail!("unknown hair layer"),
                    },
                );
            }
        }
        for name in actor::COAT {
            slots.insert(id(name), 0);
        }
        Ok(Self {
            slots,
            eye: id("eye_28"),
            ..Default::default()
        })
    }
    fn clocks(&mut self, m: &mut Movie, id: u16) -> Result<()> {
        if self.starts.contains_key(&id) {
            return Ok(());
        }
        // A move or a replacement by the same character at the same depth
        // preserves the child's clock. Removing the placement resets it.
        let mut frames = Vec::new();
        let mut prev = HashMap::new();
        for f in 1..=m.count(id) {
            let mut current = HashMap::new();
            let mut starts = HashMap::new();
            for p in m.layers(id, f)? {
                let key = (p.depth, p.number);
                let start = prev.get(&key).copied().unwrap_or(f);
                current.insert(key, start);
                starts.insert(p.depth, start);
            }
            prev = current;
            frames.push(starts);
        }
        self.starts.insert(id, frames);
        self.costume.insert(id, m.labels(id)?.get("ali").copied());
        Ok(())
    }
    fn resolve(
        &mut self,
        m: &mut Movie,
        part: &Placement,
        age: u16,
        hold: u16,
        select: Option<u16>,
    ) -> Result<Id> {
        let id = part.number;
        let key = (timeline::key(id, age, part.ratio, part.color), hold, select);
        if let Some(&n) = self.poses.get(&key) {
            return Ok(n);
        }
        if m.record(id)?.0 != 39 {
            if let Some(&n) = self.photos.get(&id) {
                return Ok(n);
            }
            return match m.child(part, 1) {
                Err(e) if bitmap_error(&e) => {
                    let op = m.bitmap(&Placement::plain(id))?;
                    let n = m.pack.node(vec![op]);
                    self.photos.insert(id, n);
                    Ok(n)
                }
                result => result,
            };
        }
        self.clocks(m, id)?;
        if select.is_none()
            && let Some(&slot) = self.slots.get(&id)
        {
            let count = if matches!(slot, 1 | 2 | 5) {
                m.count(id)
            } else {
                1
            };
            let choices = (1..=count)
                .map(|i| self.resolve(m, part, age, 0, Some(i)))
                .collect::<Result<_>>()?;
            let node = m.pack.node(vec![Op::Part(slot, choices)]);
            self.poses.insert(key, node);
            return Ok(node);
        }
        let selected = select
            .or_else(|| (id == self.eye).then_some(1))
            .or(self.costume[&id]);
        let frame = selected.unwrap_or_else(|| 1 + age % m.count(id));
        let mut layers = m.layers(id, frame)?;
        // The live language pack supplies epilogue text. Decorative camera
        // filters use ordinary source-over while screen highlights stay bright.
        layers.retain(|p| !m.ui.texts.contains_key(&p.number));
        for p in &mut layers {
            if p.effect != Effect::Blend(4) {
                p.effect = Effect::Normal;
            }
        }
        let ops = m.group_with(&layers, part.color, |m, p, color| {
            let elapsed = if selected.is_some() {
                age
            } else {
                age + 1 - self.starts[&id][frame as usize - 1][&p.depth]
            };
            let mut child = p.clone();
            child.color = color;
            self.resolve(m, &child, elapsed + hold, 0, None)
        })?;
        let node = m.pack.node(ops);
        self.poses.insert(key, node);
        Ok(node)
    }
}

fn gameover(m: &mut Movie, id: u16, root: Id) -> Result<Id> {
    let emblem = m
        .layers(id, 1)?
        .into_iter()
        .find(|p| p.effect == Effect::Filter)
        .context("gameover emblem")?;
    let (_, b) = swf::tags(m.record(id)?.1, 4)?
        .into_iter()
        .find(|(k, b)| *k == 70 && b[1] & 1 != 0)
        .context("gameover filters")?;
    let raw = b
        .last_chunk::<41>()
        .context("incomplete gameover filters")?;
    let mut s = Stream::new(raw, 0);
    ensure!(s.byte()? == 2 && s.byte()? == 0, "missing emblem shadow");
    let [r, g, b, a] = s.color(true)?;
    s.bit += 64;
    let signed = |s: &mut Stream| -> Result<f64> {
        let n = s.word()? as u32 | (s.word()? as u32) << 16;
        Ok(n as i32 as f64 / 65536.)
    };
    let angle = signed(&mut s)?;
    let distance = signed(&mut s)?;
    let alpha = a as f64 / 255. * s.word()? as f64 / 256.;
    ensure!(s.byte()? & 0xe0 == 0x20, "unexpected shadow mode");
    let color = ([0., 0., 0., alpha], [r as f64, g as f64, b as f64, 0.]);
    let shadow = m.draw(emblem.number, 1, 0, color)?;
    let mut at = emblem.matrix;
    at[4] += angle.cos() * distance;
    at[5] += angle.sin() * distance;
    let mut ops = vec![Op::Child(shadow, at)];
    ops.extend_from_slice(m.pack.ops(root));
    let n = m.pack.node(ops);
    let mut glow = [1u8; 17];
    glow[1..].copy_from_slice(&raw[s.bit / 8..]);
    m.pack.glows.insert(n, timeline::glow(&glow, None)?);
    Ok(n)
}

impl Movie<'_> {
    pub(super) fn cinema(&mut self) -> Result<()> {
        let mut scene = Scene::new(self)?;
        let id = self.ui.symbols["visualScene"];
        let labels = self.labels(id)?;
        for label in ["thunder1", "thunder2", "thunder3", "endgame", "gameover"] {
            let number = self.child_clip(id, labels[label])?;
            let p = Placement::plain(number);
            for frame in 1..=self.count(number) {
                let name = format!("scene/{label}/{frame:03}");
                let node = scene.resolve(self, &p, frame - 1, 0, None)?;
                let node = if label == "gameover" {
                    gameover(self, number, node)?
                } else {
                    node
                };
                self.pack.root(&name, node)?;
                if matches!((label, frame), ("thunder2", 2) | ("thunder3", 2 | 50)) {
                    let flyer = self
                        .layers(number, frame)?
                        .into_iter()
                        .next()
                        .context("missing flyer")?;
                    for tick in 0..self.count(flyer.number) {
                        let node = scene.resolve(self, &p, frame - 1, tick, None)?;
                        self.pack.root(format!("hold/{name}/{tick:03}"), node)?;
                    }
                }
            }
        }
        Ok(())
    }
}
