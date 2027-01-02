//! Freeze the playable body directly into the same drawing graph as the UI.
//! Pose selectors retain their authored labels. Hair, coat, eye, equipment
//! and wing choices remain live renderer slots and share the same geometry.
use super::*;

pub(super) const COAT: &[&str] = &[
    "sleg2a0_4",
    "sleg10_6",
    "fleg10_10",
    "fleg20_12",
    "fleg30_14",
    "korpus0_19",
    "neck0_21",
    "morda0_27",
    "ear0_34",
    "horn_35",
    "fleg3a0_51",
    "sleg20_53",
    "horn2_48",
];

fn named(layers: &[Placement], name: &str) -> Result<Placement> {
    layers
        .iter()
        .find(|p| p.name == name)
        .cloned()
        .with_context(|| format!("missing actor layer {name}"))
}

#[derive(Default, Clone, Copy)]
struct Sample {
    body: u16,
    tick: u16,
    left: bool,
    eye: u16,
    magic: bool,
    wing: Option<OrderedFloat<f64>>,
}

// The end excludes redirect-only frames. Named entries into the same selector
// are distinct animations with frame numbers relative to their own start.
fn samples(m: &mut Movie, root: u16) -> Result<Vec<(&'static str, u16, Sample)>> {
    let labels = m.labels(root)?;
    let mut samples = Vec::new();
    for (key, name, from, end) in [
        ("idle", "stay", "", 2),
        ("crouch", "stay", "sit", 3),
        ("crouch_in", "stay", "down", 11),
        ("crouch_out", "stay", "up", 20),
        ("crouch_land", "stay", "downjump", 26),
        ("land", "stay", "jump", 76),
        ("trot", "trot", "", 18),
        ("trot_up", "trot_up", "", 18),
        ("trot_down", "trot_down", "", 18),
        ("walk", "walk", "", 26),
        ("run", "run", "", 0),
        ("crawl", "polz", "", 0),
        ("roll", "roll", "", 16),
        ("jump", "jump", "", 0),
        ("fall", "pinok", "", 0),
        ("levitate", "levit", "", 76),
        ("swim", "plav", "", 0),
        ("climb", "laz", "", 0),
        ("punch", "punch", "", 14),
        ("kick", "kick", "", 14),
        ("free_one", "free1", "", 50),
        ("free_two", "free2", "", 50),
        ("free_three", "free3", "", 50),
        ("balance", "stay", "", 71),
        ("die", "die", "", 0),
        ("res", "res", "", 0),
        ("cover_recess", "lurk1", "", 0),
        ("cover_edge", "lurk2", "", 0),
        ("cover_center", "lurk3", "", 0),
    ] {
        let layer = m.one(root, labels[name])?;
        ensure!(layer.matrix == ID, "unexpected player registration {name}");
        let body = layer.number;
        let start = if key == "balance" {
            27
        } else if from.is_empty() {
            1
        } else {
            m.labels(body)?[from]
        };
        let stop = if end == 0 { m.count(body) + 1 } else { end };
        ensure!(
            start > 0 && start < stop && stop <= m.count(body) + 1,
            "unexpected {key} timeline"
        );
        for left in [false, true] {
            for tick in start..stop {
                let eye = match key {
                    "die" if tick < 17 => 2,
                    "die" => 3,
                    "res" if tick < 13 || (23..26).contains(&tick) => 3,
                    "res" | "cover_recess" | "cover_edge" | "cover_center" => 1,
                    _ => 0,
                };
                samples.push((
                    key,
                    tick - start + 1,
                    Sample {
                        body,
                        tick,
                        left,
                        eye,
                        ..Default::default()
                    },
                ));
            }
        }
    }
    Ok(samples)
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
struct Variant {
    hide: bool,
    left: bool,
    magic: bool,
    eye: u16,
    tick: u16,
    wing: Option<OrderedFloat<f64>>,
}
struct Actor {
    eye: u16,
    tail: u16,
    face: u16,
    head: u16,
    leg: u16,
    portrait: u16,
    right_wing: u16,
    slots: HashMap<u16, u8>,
    strands: HashSet<u16>,
    hair: HashSet<u16>,
    armor: HashMap<u16, Vec<Option<u16>>>,
    cache: HashMap<(timeline::Key, Variant), Id>,
}

impl Actor {
    fn new(cx: &Context, m: &mut Movie, root: u16) -> Result<Self> {
        let ui = m.ui;
        let id = |name: &str| ui.symbols[&format!("pfe_fla.{name}")];
        let standing = m.one(root, m.labels(root)?["stay"])?;
        let body = m.layers(standing.number, 1)?;
        let mut slots: HashMap<_, _> = COAT.iter().map(|name| (id(name), 0)).collect();
        let right_wing = id("rwing_448");
        slots.extend([
            (id("zrak_30"), 3),
            (id("eye0_29"), 5),
            (id("morda0_27"), 7),
            (id("lwing_442"), 6),
            (right_wing, 6),
        ]);
        let tail = id("tail_run_453");
        let mut strands = HashSet::new();
        let mut hair = HashSet::new();
        for name in [
            "tail_15",
            "tail_run_453",
            "hair_31",
            "mane_22",
            "mane_run_464",
        ] {
            for p in m.layers(id(name), 1)? {
                let slot = match p.name.as_str() {
                    "h0" => 1,
                    "h1" => 2,
                    _ => bail!("unexpected hair layer"),
                };
                slots.insert(p.number, slot);
                if id(name) == tail {
                    hair.insert(p.number);
                    for f in 1..=m.count(p.number) {
                        strands.insert(m.child_clip(p.number, f)?);
                    }
                }
            }
        }
        let mut labels = HashMap::new();
        let mut outfits = BTreeSet::from([String::new()]);
        for name in [
            "sleg3a_3",
            "sleg1_5",
            "fleg1_9",
            "fleg2_11",
            "fleg3_13",
            "korpus_18",
            "neck_20",
            "morda_26",
            "fleg3a_50",
            "sleg3_52",
        ] {
            let marks = m.labels(id(name))?;
            outfits.extend(marks.keys().cloned());
            labels.insert(id(name), marks);
        }
        ensure!(outfits.len() <= 256, "too many outfit choices");
        m.pack.outfits = outfits.into_iter().collect();
        let mut covered = HashSet::new();
        for row in rows(cx.out.join("scene/armor.csv"))? {
            if row["hide"].parse::<i32>()? != 0 {
                covered.insert(row["id"].clone());
            }
        }
        let mut armor = HashMap::new();
        for (part, marks) in labels {
            let choices = m
                .pack
                .outfits
                .iter()
                .map(|s| Some(marks.get(s).copied().unwrap_or(1)))
                .collect();
            armor.insert(part, choices);
        }
        for name in ["mane_22", "mane_run_464"] {
            armor.insert(
                id(name),
                m.pack
                    .outfits
                    .iter()
                    .map(|s| (!covered.contains(s)).then_some(1))
                    .collect(),
            );
        }
        Ok(Self {
            eye: id("eye_28"),
            tail,
            face: id("morda_26"),
            head: named(&body, "head")?.number,
            leg: named(&body, "sleg1")?.number,
            portrait: ui.symbols["visBodyStay"],
            right_wing,
            slots,
            strands,
            hair,
            armor,
            cache: HashMap::new(),
        })
    }

    fn freeze(
        &mut self,
        m: &mut Movie,
        part: &Placement,
        s: Sample,
        hide: bool,
        selected: u16,
    ) -> Result<Id> {
        let id = part.number;
        if !m.ui.sprites.contains_key(&id) {
            return m.child(part, 1);
        }
        let body = id == s.body;
        let face = id == self.face || id == self.head;
        let variant = Variant {
            hide,
            left: body && s.left,
            magic: (id == self.portrait || face) && s.magic,
            eye: if body || face || id == self.eye {
                s.eye
            } else {
                0
            },
            tick: if body
                || id == self.tail
                || self.hair.contains(&id)
                || self.strands.contains(&id)
            {
                s.tick
            } else {
                0
            },
            wing: s.wing,
        };
        let key = (timeline::key(id, selected, 0, part.color), variant);
        if let Some(&node) = self.cache.get(&key) {
            return Ok(node);
        }
        let slot = self.slots.get(&id).copied();
        let node = if selected == 0
            && let Some(frames) = self.armor.get(&id).cloned()
        {
            let mut choices = Vec::new();
            for frame in frames {
                choices.push(match frame {
                    Some(f) => self.freeze(m, part, s, hide, f)?,
                    None => m.pack.node(vec![]),
                });
            }
            m.pack.node(vec![Op::Part(8, choices)])
        } else if selected == 0
            && let Some(slot) = slot
        {
            let count = [1, 5, 5, 1, 1, 6, 9, 3][slot as usize];
            ensure!(
                count == 1 || m.count(id) == if slot == 6 { 11 } else { count },
                "unexpected actor component {id}"
            );
            let mut choices = (1..=count)
                .map(|f| self.freeze(m, part, s, hide, f))
                .collect::<Result<Vec<_>>>()?;
            if slot == 6 {
                let rate = if id == self.right_wing { 1.6 } else { 1.2 };
                for speed in 0..=40 {
                    let angle = OrderedFloat(50. - speed as f64 * rate);
                    choices.push(self.freeze(
                        m,
                        part,
                        Sample {
                            wing: Some(angle),
                            ..s
                        },
                        hide,
                        11,
                    )?);
                }
            }
            m.pack.node(vec![Op::Part(slot, choices)])
        } else {
            let frame = if selected != 0 {
                selected
            } else if body {
                s.tick
            } else if id == self.eye {
                s.eye.max(1)
            } else if self.strands.contains(&id) {
                s.tick + 2
            } else {
                1
            };
            let mut layers = m.layers(id, frame)?;
            let far_leg = if body || id == self.portrait {
                layers
                    .iter()
                    .find(|p| p.number == self.leg)
                    .map(|p| p.depth)
            } else {
                None
            };
            let (hidden, band, leg) = if s.left {
                ("pip1", "pip2", "flleg3")
            } else {
                ("pip2", "pip1", "frleg3")
            };
            let limb = layers.iter().find(|p| p.name == leg).map(|p| p.matrix);
            layers.retain(|p| {
                !(p.name == "magic" && !s.magic
                    || hide && p.name == "mark"
                    || body && p.name == hidden)
            });
            for p in &mut layers {
                p.effect = Effect::Normal;
                if self.slots.contains_key(&p.number) {
                    p.color = WHITE;
                }
                if m.record(p.number)?.0 != 46 {
                    p.ratio = 0;
                }
                if p.name == "wing2"
                    && let Some(degrees) = s.wing
                {
                    let angle = degrees.0.to_radians();
                    let radius = p.matrix[0].hypot(p.matrix[1]);
                    p.matrix = rotation(radius * angle.cos(), radius * angle.sin(), p.matrix);
                }
                if body
                    && p.name == band
                    && let Some(at) = limb
                {
                    let radius = at[0].hypot(at[1]);
                    p.matrix = rotation(at[0] / radius, at[1] / radius, at);
                }
            }
            let ops = m.group_with(&layers, part.color, |m, p, color| {
                let mut child = p.clone();
                child.color = color;
                let n = self.freeze(m, &child, s, far_leg == Some(p.depth), 0)?;
                let slot = if p.name == "magic" {
                    4
                } else if id == self.head && p.name == "morda" {
                    9
                } else if p.name == "mark" || p.number == self.eye {
                    // Stand hides the whole eye (including its static outline)
                    // and flank mark embedded in otherwise wearable layers.
                    10
                } else {
                    return Ok(n);
                };
                Ok(m.pack.node(vec![Op::Part(slot, vec![n])]))
            })?;
            m.pack.node(ops)
        };
        self.cache.insert(key, node);
        Ok(node)
    }
}

fn rotation(c: f64, s: f64, at: Matrix) -> Matrix {
    let fixed = |v: f64| (v * 65536. + 0.5).floor() / 65536.;
    let (c, s) = (fixed(c), fixed(s));
    [c, s, -s, c, at[4], at[5]]
}

pub(super) fn compile(cx: &Context, m: &mut Movie) -> Result<()> {
    let player = m.layers(m.ui.symbols["visualPlayer"], 1)?;
    let root = named(&player, "osn")?;
    let z = root.matrix[0];
    ensure!(
        root.matrix == scale(z, 0., 0.),
        "unexpected player root transform"
    );
    let samples = samples(m, root.number)?;
    let mut actor = Actor::new(cx, m, root.number)?;
    let default = Sample {
        tick: 1,
        ..Default::default()
    };
    for (key, magic) in [("portrait", false), ("portrait/customize", true)] {
        let n = actor.freeze(
            m,
            &Placement::plain(actor.portrait),
            Sample { magic, ..default },
            false,
            0,
        )?;
        m.pack.root(key, n)?;
    }
    let rat = named(&player, "rat")?;
    let n = actor.freeze(m, &Placement::plain(rat.number), default, false, 0)?;
    let n = if rat.matrix == ID {
        n
    } else {
        m.pack.place(n, rat.matrix)
    };
    m.pack.root("form/rat", n)?;
    let face = named(&m.layers(actor.head, 1)?, "morda")?;
    let magic = named(&m.layers(face.number, 1)?, "magic")?;
    let shape = m.one(magic.number, 1)?;
    let mut offset = [0.; 2];
    for p in [shape.clone(), magic, face] {
        ensure!(p.matrix[..4] == ID[..4], "scaled magic anchor");
        for (i, v) in offset.iter_mut().enumerate() {
            *v += (p.matrix[i + 4] * 20.).round();
        }
    }
    let n = m.node(shape.number, 1)?;
    let horn = m.pack.node(vec![Op::Part(4, vec![n])]);
    for &(clip, frame, s) in &samples {
        if s.left {
            continue;
        }
        let head = named(&m.layers(s.body, s.tick)?, "head")?;
        ensure!(head.number == actor.head, "unexpected head group");
        let [a, b, c, d, x, y] = head.matrix;
        let [u, v] = offset;
        let at = [
            a * z,
            b * z,
            c * z,
            d * z,
            ((x * 20.).round() + a * u + c * v) * z / 20.,
            ((y * 20.).round() + b * u + d * v) * z / 20.,
        ];
        let n = m.pack.place(horn, at);
        m.pack.root(format!("horn/{clip}/{frame}"), n)?;
    }
    for eye in 1..=3 {
        for &(clip, frame, mut s) in &samples {
            if s.eye != 0 && eye != 1 {
                continue;
            }
            if s.eye == 0 {
                s.eye = eye;
            }
            let n = actor.freeze(m, &Placement::plain(s.body), s, false, 0)?;
            let n = if root.matrix == ID {
                n
            } else {
                m.pack.place(n, root.matrix)
            };
            m.pack.root(
                format!("actor/{clip}/{}/{frame}/{eye}", u8::from(s.left)),
                n,
            )?;
        }
    }
    Ok(())
}
