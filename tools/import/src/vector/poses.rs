//! Frame metadata and actual atlas placements share a single layout plan.
use super::*;
use crate::{
    creature,
    stage::{BLOAT_KING, SLIMES},
};

pub struct Pose {
    pub action: String,
    pub repeat: i32,
    pub index: u16,
    pub rect: [i32; 6],
    pub scale: f64,
    pub mount: Option<(f64, f64)>,
    node: Id,
    matrix: Matrix,
}

impl Pose {
    fn new(action: &str, index: u16, repeat: i32, rect: [i32; 6]) -> Self {
        Self {
            action: action.into(),
            repeat,
            index,
            rect,
            scale: 0.5,
            mount: None,
            node: 0,
            matrix: ID,
        }
    }
    fn cell(&self) -> Matrix {
        let [x, y, _, _, ax, ay] = self.rect;
        compose(
            scale(1. / self.scale, (x + ax) as f64, (y + ay) as f64),
            self.matrix,
        )
    }
}

pub(super) fn crop([l, r, t, b]: Bounds, z: f64) -> [i32; 6] {
    let x = (l * z).floor() as i32;
    let y = (t * z).floor() as i32;
    [
        1,
        1,
        (r * z).ceil() as i32 - x,
        (b * z).ceil() as i32 - y,
        -x,
        -y,
    ]
}

/// Pack in descending height, keeping logical playback order independent
/// from atlas order. Each cell owns a transparent texel at all four edges.
pub(super) fn shelves(rects: &mut [[i32; 6]]) -> Result<()> {
    let area: i64 = rects
        .iter()
        .map(|r| i64::from(r[2] + 2) * i64::from(r[3] + 2))
        .sum();
    let width = rects
        .iter()
        .map(|r| r[2] + 2)
        .max()
        .context("empty poses")?
        .max((area as f64).sqrt().ceil() as i32);
    let mut order: Vec<_> = (0..rects.len()).collect();
    order.sort_by_key(|&i| -rects[i][3]);
    let (mut x, mut y, mut height) = (0, 0, 0);
    for i in order {
        let r = &mut rects[i];
        if x + r[2] + 2 > width {
            x = 0;
            y += height;
            height = 0;
        }
        r[0] = x + 1;
        r[1] = y + 1;
        x += r[2] + 2;
        height = height.max(r[3] + 2);
    }
    ensure!(
        ((width + 255) / 256) * ((y + height + 255) / 256) <= 256,
        "pose atlas exceeds Vello bin limit"
    );
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Track {
    Thunder,
    Nested,
    Single,
}
fn track(name: &str) -> Option<Track> {
    Some(match name {
        "ttur" | "dront" | "destr1" => Track::Thunder,

        "dron1" | "dron2" | "dron3" | "bossdron" | "roller" | "roller2" | "msp" | "spritebot"
        | "robobrain" | "fish1" | "fish2" | "fish3" | "bossnecr" | "bossraider" | "bossraider1" => {
            Track::Nested
        }
        "ebloat" | "eant" | "vortex" | "bossultra" | "scythe" | "transmitter" | "spectre" => {
            Track::Single
        }
        _ if BLOAT_KING.contains(&name) || SLIMES.contains(&name) => Track::Single,
        _ => return None,
    })
}

fn thunder(name: &str) -> (&'static str, Vec<Pose>) {
    let (symbol, count, w, h, ax, ay) = match name {
        "ttur" => ("visualTTurret", 4, 200, 232, 100, 165),
        "dront" => ("visualMegaDron", 1, 160, 160, 80, 140),
        _ => ("visualStolp", 2, 164, 884, 82, 882),
    };
    (
        symbol,
        (0..count)
            .map(|i| Pose {
                scale: 1.,
                ..Pose::new("stay", i as u16 + 1, -1, [i * w, 0, w, h, ax, ay])
            })
            .collect(),
    )
}

pub fn poses(ui: &swf::Movie, data: &Node, name: &str) -> Result<Vec<Pose>> {
    let Some(kind) = track(name) else {
        return Ok(Vec::new());
    };
    if kind == Track::Thunder {
        return Ok(thunder(name).1);
    }
    Ok(Movie::new(ui)?.plan(data, name, kind)?.1)
}

impl Movie<'_> {
    fn plan(&mut self, data: &Node, name: &str, track: Track) -> Result<(u16, Vec<Pose>)> {
        let unit = data.def(
            "unit",
            if name == "bossraider1" {
                "bossraider"
            } else {
                name
            },
        )?;
        let symbol = creature::body(name, unit);
        let root = self.ui.symbols[&symbol];
        if track == Track::Nested {
            return Ok((root, self.nested(root, name)?));
        }
        let bloat = BLOAT_KING.contains(&name);
        let (clip, matrix) =
            if bloat || matches!(name, "vortex" | "transmitter" | "spectre" | "ebloat") {
                let p = self.one(root, 1)?;
                (p.number, p.matrix)
            } else {
                (root, ID)
            };
        let count = match name {
            "bossultra" => self.cycle(root)?,
            "scythe" => 50,
            "ebloat" => {
                let lengths: BTreeSet<_> = self
                    .layers(clip, 1)?
                    .iter()
                    .map(|p| self.count(p.number))
                    .filter(|&n| n > 1)
                    .collect();
                ensure!(lengths.len() == 1, "mismatched nest clocks");
                *lengths.first().unwrap()
            }
            _ => self.count(clip),
        };
        let bounds = if bloat || SLIMES.contains(&name) {
            // Move records change the registration without new placements.
            let mut bounds = EMPTY;
            for f in 1..=count {
                let node = self.node(clip, f)?;
                self.pack
                    .visit(node, matrix, &mut |p| expand(&mut bounds, p))?;
            }
            bounds
        } else {
            self.ui.bounds(root, false)?
        };
        let cell = crop(bounds, 2.);
        let columns = (count as f64).sqrt().ceil() as i32;
        let poses = (0..count)
            .map(|i| {
                let mut rect = cell;
                rect[0] += i as i32 % columns * (rect[2] + 2);
                rect[1] += i as i32 / columns * (rect[3] + 2);
                let mut pose = Pose::new(
                    if bloat { "fly" } else { "stay" },
                    i + 1,
                    if name == "scythe" { -1 } else { 0 },
                    rect,
                );
                pose.matrix = matrix;
                pose
            })
            .collect();
        Ok((clip, poses))
    }
    fn cycle(&mut self, id: u16) -> Result<u16> {
        if !self.ui.sprites.contains_key(&id) {
            return Ok(1);
        }
        let mut count = self.count(id);
        for p in self.layers(id, 1)? {
            count = period(count, self.cycle(p.number)?)?;
        }
        Ok(count)
    }
    fn boss_pose(&mut self, pose: &Placement, action: &str, index: u16) -> Result<Id> {
        let layers = self.layers(pose.number, index)?;
        let ops = self.group_with(&layers, pose.color, |s, p, color| {
            if p.name == "sleg1" && matches!(action, "stay" | "derg") {
                let mut visible = s.layers(p.number, 1)?;
                visible.retain(|part| part.name != "mark");
                let ops = s.group(&visible, color)?;
                return Ok(s.pack.node(ops));
            }
            if p.name == "head" && matches!(action, "die" | "derg") {
                let head = s.layers(p.number, 1)?;
                let ops = s.group_with(&head, color, |s, p, c| {
                    let frame = match p.name.as_str() {
                        "eye" if action == "die" && matches!(index, 20 | 33) => 3,
                        "eye" => 2,
                        "morda" if action == "die" => 2,
                        _ => 1,
                    };
                    s.draw(p.number, frame, p.ratio, c)
                })?;
                return Ok(s.pack.node(ops));
            }
            let animate = action == "run" && p.name == "tail"
                || action == "cast" && s.ui.symbols.get("visualNecroNoise") == Some(&p.number);
            let frame = if animate {
                1 + (index - p.start) % s.count(p.number)
            } else {
                1
            };
            s.draw(p.number, frame, p.ratio, color)
        })?;
        Ok(self.pack.node(ops))
    }
    fn nested(&mut self, root: u16, name: &str) -> Result<Vec<Pose>> {
        let drone = matches!(name, "dron1" | "dron2" | "dron3" | "bossdron");
        let mut tracks = Vec::new();
        if drone {
            let layers = self.layers(root, 1)?;
            ensure!(layers.len() == 2, "expected body and signal in {name}");
            for (action, p) in ["stay", "signal"].into_iter().zip(layers) {
                let m = p.matrix;
                tracks.push((action.to_owned(), p, m, Some((m[4], -m[5]))));
            }
        } else {
            let selector = self.one(root, 1)?;
            let mut labels = self.labels(selector.number)?;
            if labels.is_empty() {
                labels.extend([("stay".to_owned(), 1), ("attack".to_owned(), 2)]);
            }
            let mount = name
                .starts_with("fish")
                .then_some((selector.matrix[4], -selector.matrix[5]));
            for (action, frame) in labels {
                if name == "bossnecr"
                    && !matches!(
                        action.as_str(),
                        "stay" | "trot" | "run" | "jump" | "derg" | "cast" | "die"
                    )
                {
                    continue;
                }
                let pose = self.one(selector.number, frame)?;
                let matrix = compose(selector.matrix, pose.matrix);
                tracks.push((action, pose, matrix, mount));
            }
        }
        let mut samples = Vec::new();
        for (action, pose, matrix, mount) in tracks {
            let mut count = self.count(pose.number);
            let mut repeat = -1;
            if !drone {
                let marks = self.labels(pose.number)?;
                let stop = match action.as_str() {
                    "stay" => "sit",
                    "die" => "jump",
                    _ => "",
                };
                if let Some(&frame) = marks.get(stop) {
                    count = frame - 1;
                }
                if matches!(
                    action.as_str(),
                    "trot" | "walk" | "run" | "plav" | "laz" | "derg" | "bac"
                ) || action == "attack" && matches!(name, "roller" | "roller2")
                {
                    repeat = marks.get(&action).copied().unwrap_or(1) as i32 - 1;
                }
            }
            ensure!(
                count > 0 && repeat < i32::from(count),
                "invalid playback range {name}/{action}"
            );
            for index in 1..=count {
                let node = if matches!(name, "bossraider" | "bossraider1" | "bossnecr")
                    && matches!(action.as_str(), "stay" | "derg" | "die" | "run" | "cast")
                {
                    self.boss_pose(&pose, &action, index)?
                } else {
                    self.child(&pose, index)?
                };
                let mut bounds = self.pack.bounds(node, matrix)?;
                if drone && bounds == EMPTY {
                    bounds = [0., 1., 0., 1.];
                }
                ensure!(bounds != EMPTY, "empty pose {name}/{action}/{index}");
                samples.push(Pose {
                    node,
                    matrix,
                    mount,
                    ..Pose::new(&action, index, repeat, crop(bounds, 2.))
                });
            }
        }
        let mut rects: Vec<_> = samples.iter().map(|p| p.rect).collect();
        shelves(&mut rects)?;
        for (p, r) in samples.iter_mut().zip(rects) {
            p.rect = r;
        }
        Ok(samples)
    }
    fn ultra(&mut self, id: u16, frame: u16, color: Color) -> Result<Id> {
        if !self.ui.sprites.contains_key(&id) {
            return self.draw(id, 1, 0, color);
        }
        let mut ops = Vec::new();
        for p in self.layers(id, 1 + (frame - 1) % self.count(id))? {
            ops.push(Op::Child(
                self.ultra(p.number, frame, tint(color, p.color))?,
                p.matrix,
            ));
        }
        Ok(self.pack.node(ops))
    }
    fn sequence(&mut self, clip: u16, name: &str, index: u16) -> Result<Id> {
        match name {
            "bossultra" => self.ultra(clip, index, WHITE),
            "spectre" | "transmitter" => {
                let p = self.one(clip, index)?;
                let op = self.bitmap(&p)?;
                Ok(self.pack.node(vec![op]))
            }
            "scythe" => {
                let layers = self.layers(clip, 1)?;
                ensure!(layers.len() == 2, "expected two scythe layers");
                let mut ops = Vec::new();
                for (p, duration) in layers.iter().zip([20., 50.]) {
                    let alpha = (index as f64 / duration).min(1.);
                    ops.push(p.simple(self.draw(
                        p.number,
                        1,
                        p.ratio,
                        tint(p.color, fade(alpha)),
                    )?));
                }
                Ok(self.pack.node(ops))
            }
            "ebloat" => {
                let mut ops = Vec::new();
                for p in self.layers(clip, 1)? {
                    let f = 1 + (index - 1) % self.count(p.number);
                    ops.push(Op::Child(self.child(&p, f)?, p.matrix));
                }
                Ok(self.pack.node(ops))
            }
            _ => self.node(clip, index),
        }
    }
    fn thunder(&mut self, name: &str) -> Result<()> {
        let (symbol, poses) = thunder(name);
        let body = self
            .layers(self.ui.symbols[symbol], 1)?
            .into_iter()
            .next()
            .context("thunder body")?;
        let mut cells = Vec::new();
        let mut size = (0, 0);
        for pose in poses {
            let [x, y, w, h, ax, ay] = pose.rect;
            size = ((x + w) as u32, (y + h) as u32);
            let (a, b) = ((x + ax) as f64, ay as f64);
            match name {
                "dront" => cells.push(Op::Child(
                    self.node(body.number, 1)?,
                    scale(1.5, a, b - 60.),
                )),
                "destr1" => {
                    let base = compose(shift(a, b), body.matrix);
                    for p in self.layers(body.number, pose.index)? {
                        if p.effect == Effect::Normal {
                            cells.push(Op::Child(self.node(p.number, 1)?, compose(base, p.matrix)));
                        }
                    }
                }
                _ => {
                    let layers = self.layers(body.number, 1)?;
                    let [turret, shield] = layers.as_slice() else {
                        bail!("expected Thunderhead turret and shield")
                    };
                    let base = scale(3., a, b);
                    let flip = if pose.index % 2 == 0 {
                        scale(-1., 0., 0.)
                    } else {
                        ID
                    };
                    cells.push(Op::Child(
                        self.node(turret.number, 1)?,
                        compose(compose(base, turret.matrix), flip),
                    ));
                    if pose.index > 2 {
                        cells.push(Op::Screen(
                            self.draw(shield.number, 1, 0, shield.color)?,
                            compose(base, shield.matrix),
                        ));
                    }
                }
            }
        }
        self.pack.sheet(format!("creatures/{name}"), cells, size)?;
        Ok(())
    }
    pub(super) fn pose_sheet(&mut self, data: &Node, name: &str) -> Result<()> {
        let Some(kind) = track(name) else {
            return Ok(());
        };
        if kind == Track::Thunder {
            return self.thunder(name);
        }
        let (clip, poses) = self.plan(data, name, kind)?;
        let animated = poses.len() > 1;
        let mut cells = Vec::new();
        let mut size = (0, 0);
        for p in poses {
            let node = if kind == Track::Nested {
                p.node
            } else {
                self.sequence(clip, name, p.index)?
            };
            let [x, y, w, h, _, _] = p.rect;
            // The atlas cell identifies a pose, but its packing offset must
            // never enter interpolation in the creature's local coordinates.
            if animated {
                let local = self.pack.place(node, p.matrix);
                self.pack.root(format!("motion/{name}/{x}/{y}"), local)?;
            }
            cells.push(Op::Child(node, p.cell()));
            size.0 = size.0.max((x + w + 1) as u32);
            size.1 = size.1.max((y + h + 1) as u32);
        }
        self.pack.sheet(format!("creatures/{name}"), cells, size)?;
        Ok(())
    }
}
