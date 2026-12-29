//! NPCs keep their foot registration. Independent expression and flight
//! clocks are resolved before sharing identical frames in the library.
use super::*;

impl Movie<'_> {
    fn insignia(&mut self, id: u16) -> Result<()> {
        // The trader's insignia is one embedded DefineFont3 glyph.
        let mut text = Stream::new(self.record(id)?.1, 2);
        text.rect()?;
        let transform = text.matrix(false)?;
        let glyph_bits = text.byte()?;
        let advance_bits = text.byte()?;
        ensure!(text.byte()? == 0x8e, "unsupported insignia run");
        let mut font = Stream::new(self.record(text.word()?)?.1, 2);
        let color = text.color(false)?;
        let baseline = text.word()? as f64 / 20.;
        let em = text.word()? as f64 / (20. * 1024.);
        ensure!(text.byte()? == 1, "expected a single glyph");
        let i = text.read(glyph_bits as usize)? as usize;
        text.read(advance_bits as usize)?;
        text.align();
        ensure!(text.byte()? == 0, "unexpected extra text runs");
        let flags = font.byte()?;
        font.byte()?;
        let len = font.byte()?;
        font.bit += len as usize * 8;
        let count = font.word()? as usize;
        ensure!(flags & 8 == 0 && i < count, "unsupported glyph offsets");
        let base = font.bit / 8;
        font.bit += 16 * i;
        let start = base + font.word()? as usize;
        let end = base + font.word()? as usize;
        let bytes = font.data.get(start..end).context("invalid glyph range")?;
        let paths = shape::glyph(bytes, color, compose(transform, scale(em, 0., baseline)))?;
        self.shapes.insert((id, 0), std::rc::Rc::new(paths));
        Ok(())
    }
    fn idle(
        &mut self,
        id: u16,
        mut variant: Option<u16>,
        color: Color,
        first: bool,
    ) -> Result<Vec<Id>> {
        let count = self.count(id);
        if count > 1 && variant.is_none() {
            let mut poses = Vec::new();
            for frame in 1..=if first { 1 } else { count } {
                for p in self.layers(id, frame)? {
                    if self.record(p.number)?.0 == 11 && !self.shapes.contains_key(&(p.number, 0)) {
                        self.insignia(p.number)?;
                    }
                    if color == WHITE && p.color == WHITE && self.ui.shapes.contains_key(&p.number)
                    {
                        match self.child(&p, 1) {
                            Err(e) if bitmap_error(&e) => {
                                let op = self.bitmap(&Placement::plain(p.number))?;
                                let n = self.pack.node(vec![op]);
                                self.cache
                                    .insert(timeline::key(p.number, 1, p.ratio, color), n);
                            }
                            other => {
                                other?;
                            }
                        }
                    }
                }
                poses.push(self.draw(id, frame, 0, color)?);
            }
            return Ok(poses);
        }
        let frame = if count > 1 {
            variant.take().unwrap().min(count)
        } else {
            1
        };
        let layers = self.layers(id, frame)?;
        let children: Vec<_> = layers
            .iter()
            .filter(|p| self.ui.sprites.contains_key(&p.number))
            .collect();
        if children.is_empty() {
            ensure!(variant.is_none(), "missing variant in NPC {id}");
            let n = match self.draw(id, frame, 0, color) {
                Err(e) if color == WHITE && bitmap_error(&e) => {
                    let layer = self.one(id, 1)?;
                    let op = self.bitmap(&layer)?;
                    self.pack.node(vec![op])
                }
                result => result?,
            };
            return Ok(vec![n]);
        }
        ensure!(
            variant.is_none() || children.len() == 1,
            "ambiguous NPC variant in {id}"
        );
        let mut tracks = Vec::new();
        let mut length = 1;
        for p in children {
            let palette = tint(color, p.color);
            let poses = self.idle(p.number, variant, palette, false)?;
            if poses.len() > 1 || variant.is_some() {
                length = period(length, poses.len() as u16)?;
                tracks.push((p, palette, poses));
            }
        }
        let mut ops = self.group(&layers, color)?;
        let mut slots = Vec::new();
        for (p, palette, poses) in tracks {
            let anchor = p.simple(self.draw(p.number, 1, p.ratio, palette)?);
            let index = ops
                .iter()
                .position(|o| o == &anchor)
                .context("missing NPC anchor")?;
            slots.push((index, p, poses));
        }
        let mut result = Vec::new();
        for tick in 0..if first { 1 } else { length } {
            for (index, p, poses) in &slots {
                ops[*index] = p.simple(poses[tick as usize % poses.len()]);
            }
            result.push(self.pack.node(ops.clone()));
        }
        Ok(result)
    }
    fn movement(&mut self, id: u16, pose: &str) -> Result<Vec<Id>> {
        let root = self.one(id, 1)?;
        let body = self.one(root.number, self.labels(root.number)?[pose])?;
        let matrix = compose(root.matrix, body.matrix);
        let color = tint(root.color, body.color);
        if pose == "stay" {
            let node = self.draw(body.number, 1, body.ratio, color)?;
            return Ok(vec![self.pack.place(node, matrix)]);
        }
        let count = self.count(body.number);
        let frames = (1..=count)
            .map(|i| self.layers(body.number, i))
            .collect::<Result<Vec<_>>>()?;
        let duration = frames
            .iter()
            .flatten()
            .try_fold(count, |n, p| period(n, self.count(p.number)))?;
        let mut poses = Vec::new();
        for i in 0..duration {
            let mut ops = Vec::new();
            for p in &frames[(i % count) as usize] {
                ensure!(
                    p.effect == Effect::Normal && p.end == 0,
                    "unsupported flying NPC layer"
                );
                let n = self.draw(
                    p.number,
                    1 + i % self.count(p.number),
                    p.ratio,
                    tint(color, p.color),
                )?;
                ops.push(Op::Child(n, compose(matrix, p.matrix)));
            }
            poses.push(self.pack.node(ops));
        }
        Ok(poses)
    }
    fn dialogue_icons(&mut self) -> Result<u16> {
        let id = self.ui.symbols["visNPCIco"];
        let labels = self.labels(id)?;
        let n = self.node(id, labels["dial1"])?;
        self.pack.root("npc/status/dial1/0000", n)?;
        let mut layers = self.layers(id, labels["dial2"])?;
        let i = layers
            .iter()
            .position(|p| p.number == self.ui.symbols["visualSign1"])
            .context("dialogue badge sign")?;
        let sign = layers.remove(i);
        let badge = self.group(&layers, WHITE)?;
        for f in 1..=self.count(sign.number) {
            let mut ops = badge.clone();
            ops.push(Op::Child(self.child(&sign, f)?, sign.matrix));
            let n = self.pack.node(ops);
            self.pack.root(format!("npc/status/dial2/{f:04}"), n)?;
        }
        let n = self.pack.node(badge);
        self.pack.root("npc/status/quiet/0000", n)?;
        Ok(id)
    }
    pub(super) fn npcs(
        &mut self,
        actors: crate::stage::Residents,
        game: &Node,
        data: &Node,
    ) -> Result<()> {
        let status = self.dialogue_icons()?;
        for (name, flying) in actors {
            let mut variant = None;
            let mut icon = 1;
            let symbol = if let Some((family, f)) = name.split_once('/') {
                variant = Some(f.parse()?);
                match family {
                    "ponpon" => "visualPonPon",
                    "zebpon" => "visualZebPon",
                    "stabpon" => "visualStabPon",
                    _ => bail!("unknown NPC family {family}"),
                }
                .to_owned()
            } else if name == "vendor" {
                "visualVendor".to_owned()
            } else if name == "doctor" {
                "visualDoctor".to_owned()
            } else {
                let speaker = game.def("npc", &name)?;
                icon = speaker.get("ico").unwrap_or("1").parse()?;
                if let Some(item) = speaker.get("weap") {
                    let (key, tier) = item.split_once('^').unwrap_or((item, "0"));
                    let (held, _) = crate::weapon_model(
                        data.def("weapon", key)?,
                        tier.parse()?,
                        &self.ui.symbols,
                    );
                    let n = self.idle(self.ui.symbols[&held], None, WHITE, true)?[0];
                    self.pack.root(format!("npc/{name}/held/0000"), n)?;
                }
                format!("visual{}", speaker.attr("vis"))
            };
            if icon > 1 {
                let n = self.node(status, icon)?;
                self.pack.root(format!("npc/{name}/icon/0000"), n)?;
            }
            let id = self.ui.symbols[&symbol];
            let mut mobile = false;
            for p in self.layers(id, 1)? {
                if self.ui.sprites.contains_key(&p.number)
                    && self.labels(p.number)?.contains_key("fly")
                {
                    mobile = true;
                    break;
                }
            }
            for mut pose in ["stay", "fly"].into_iter().take(if flying { 2 } else { 1 }) {
                let mut poses = if mobile {
                    self.movement(id, pose)?
                } else {
                    self.idle(id, variant, WHITE, false)?
                };
                if matches!(symbol.as_str(), "visualMentor2" | "visualSpriteBot") {
                    poses.truncate(1);
                }
                if pose == "stay"
                    && poses.len() == 1
                    && matches!(self.pack.ops(poses[0]), [Op::Image(..)])
                {
                    pose = "native";
                }
                for (i, n) in poses.into_iter().enumerate() {
                    self.pack.root(format!("npc/{name}/{pose}/{i:04}"), n)?;
                }
            }
        }
        Ok(())
    }
}
