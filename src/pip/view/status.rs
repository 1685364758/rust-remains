use super::*;
use crate::pip::status::{Factors, round_tenth};
use crate::progression::{ADVANCED_TIERS, Ability, Operation, tier};

#[derive(Component)]
pub(in crate::pip) struct Sign {
    frames: usize,
    size: Vec2,
}

#[derive(Component)]
pub(in crate::pip) struct PlayedClock {
    prefix: String,
    seconds: u64,
}
impl PlayedClock {
    fn display(&self) -> String {
        let s = self.seconds;
        format!(
            "{}: {}:{:02}:{:02}",
            self.prefix,
            s / 3600,
            s / 60 % 60,
            s % 60
        )
    }
}

pub(in crate::pip) fn animate_signs(
    menu: Res<Menu>,
    surface: surface::Surface,
    mut clocks: Query<(Entity, &mut PlayedClock, &mut Text)>,
    time: Res<Time<Real>>,
    mut signs: Query<(Entity, &Sign, &mut ImageNode)>,
) {
    for (id, mut clock, mut text) in &mut clocks {
        if !surface.owns(&menu, id) {
            continue;
        }
        let now = menu
            .saves
            .as_ref()
            .map_or(menu.played_secs, |s| s.played_secs);
        if now != clock.seconds {
            clock.seconds = now;
            text.0 = clock.display();
        }
    }
    let frame = (time.elapsed_secs_f64() * f64::from(crate::room::REFERENCE_HZ)) as usize;
    for (id, sign, mut image) in &mut signs {
        if !surface.owns(&menu, id) {
            continue;
        }
        let start = Vec2::Y * sign.size.y * (frame % sign.frames) as f32;
        let next = Some(Rect::from_corners(start, start + sign.size));
        if image.rect != next {
            image.rect = next;
        }
    }
}

impl Canvas<'_, '_, '_, '_> {
    pub(super) fn sign(&mut self, id: u8, by: Vec2) {
        let key = format!("tab_sign{id}");
        let area = self.data.layout[&key];
        let size = vec2(area[2], area[3]).round() * 2.;
        self.parent.spawn((
            self.stage.rect(area, by),
            Sign {
                frames: if id == 3 { 30 } else { 60 },
                size,
            },
            ImageNode {
                rect: Some(Rect::from_corners(Vec2::ZERO, size)),
                image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                ..ImageNode::new(self.server.load(format!("pip/{key}")))
            },
        ));
    }
    pub(super) fn bar(&mut self, key: &str, by: Vec2, fraction: f32) {
        if fraction <= 0. {
            return;
        }
        let mut area = self.data.layout[key];
        area[2] *= fraction.min(1.);
        let end = vec2(area[2], area[3]) * 2.;
        self.parent.spawn((
            self.stage.rect(area, by),
            ImageNode {
                rect: Some(Rect::from_corners(Vec2::ZERO, end)),
                image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                ..ImageNode::new(self.server.load(format!("pip/{key}")))
            },
        ));
    }
    pub(super) fn status(&mut self, c: &Content, m: &Menu, v: &Vitals) {
        let s = &m.status;
        let page = s.page;
        let p = &v.progress;
        let current = if page == 6 { 3 } else { page };
        let lowest = v.organs.into_iter().fold(v.blood, f32::min) / v.organ_hp;
        for (tab, by) in m.numbered_tabs() {
            self.art(if tab == current { "tab_active" } else { "tab" }, by);
            match tab {
                _ if tab == current => {}
                2 if p.skill_points > 0
                    && c.data
                        .progression
                        .abilities
                        .iter()
                        .any(|a| p.skill_capacity(a) > 0) =>
                {
                    self.sign(1, by)
                }
                3 if p.perk_points > 0
                    && c.data.progression.abilities.iter().any(|a| p.eligible(a)) =>
                {
                    self.sign(1, by)
                }
                5 if lowest < 0.25 => self.sign(3, by),
                5 if lowest < 0.5 => self.sign(2, by),
                _ => {}
            }
            self.label("tab", by, c.pip(&format!("stat{tab}")));
        }
        if page == 2 || page == 5 && v.medical {
            self.top(c, if page == 2 { "infoskills" } else { "usemed1" });
        }
        let title = match page {
            2 => Some(("is1", "is2")),
            3 | 6 => Some(("is5", "is2")),
            4 => Some(("is3", "is4")),
            _ => None,
        };
        if s.rows.is_empty() {
            let empty = match page {
                3 => "emptyperk",
                4 => "emptyeff",
                5 => "emptymed",
                _ => "",
            };
            self.label("empty", Vec2::ZERO, c.pip(empty));
        } else if let Some((name, value)) = title {
            let top = vec2(0., -ROW_HEIGHT);
            self.label("status_name", top, c.pip(name));
            self.label(
                if page == 4 {
                    "effect_value"
                } else {
                    "status_value"
                },
                top,
                c.pip(value),
            );
        }
        self.rows(None);
        match page {
            1 => {
                let seconds = m.saves.as_ref().map_or(m.played_secs, |s| s.played_secs);
                if self.footer_end.is_some() {
                    let clock = PlayedClock {
                        prefix: c.pip("tgame").to_owned(),
                        seconds,
                    };
                    let value = clock.display();
                    self.clock = Some(clock);
                    self.label("footer", Vec2::ZERO, &value);
                }
            }
            2 | 3 | 6 => {
                let label = if page == 2 { "skillpoint" } else { "perkpoint" };
                self.line(
                    "footer",
                    Vec2::ZERO,
                    &format!("{}: ", c.pip(label)),
                    MINT,
                    [(s.available(p).to_string(), PINK)],
                );
                if page == 6 {
                    self.art("save_file", Vec2::ZERO);
                    self.label("save_file", Vec2::ZERO, c.text("gui/cancel"));
                }
            }
            _ => {}
        }
    }

    pub(super) fn status_row(&mut self, c: &Content, m: &Menu, index: usize, v: &Vitals) {
        let by = Vec2::ZERO;
        let s = &m.status;
        let page = s.page;
        let r = &s.rows[index];
        let extra = s.pending.get(&r.id).copied().unwrap_or(0);
        self.art("save_row", by);
        if extra > 0 {
            self.selection("save_row", by);
        }
        let color = if r.enabled {
            MINT
        } else {
            MINT.with_alpha(0.4)
        };
        self.colored("status_name", by, &r.name, color);
        if page == 2 {
            let a = c.data.progression.find(&r.id).expect("skill row");
            let owned = v.progress.points(&r.id);
            let points = owned + extra;
            let level = tier(a.advanced, points);
            if a.advanced {
                let needed = ADVANCED_TIERS
                    .get(usize::from(level))
                    .copied()
                    .unwrap_or(a.limit)
                    .saturating_sub(points);
                let value = format!("{points}  (+{needed})       {}: {level}", c.pip("level"));
                self.colored("post_value", by, &value, color);
            } else {
                self.art("skill_empty", by);
                if extra > 0 {
                    self.bar("skill_pending", by, f32::from(points) / f32::from(a.limit));
                }
                self.bar("skill_owned", by, f32::from(owned) / f32::from(a.limit));
                self.colored("skill_value", by, &level.to_string(), color);
            }
            return;
        }
        let field = if page == 4 {
            "effect_value"
        } else {
            "status_value"
        };
        self.colored(field, by, &r.value, color);
        if let Some(hp) = r.bar {
            self.bar("status_hp", by, hp);
            self.art("status_hp_frame", by);
        }
    }

    pub(super) fn status_info(&mut self, c: &Content, m: &Menu, bag: &Inventory, v: &Vitals) {
        let s = &m.status;
        let page = s.page;
        if let Target::Row(Line::Stat(i)) = m.inspected
            && let Some(row) = s.rows.get(i)
            && !row.id.is_empty()
        {
            if matches!(page, 2 | 3 | 6) {
                if let Some(a) = c.data.progression.find(&row.id) {
                    self.ability(c, a, v, page == 6);
                }
            } else if page == 4 {
                self.label("title", Vec2::ZERO, &row.name);
                let effect = &v.effects[i];
                let key = effect_text_key(c, &row.id, effect.rank);
                let definition = &c.data.timed_effects[&effect.id];
                let intro = if definition.meal {
                    let mut food = rich(c, "info_eff/food");
                    food.push(("\n\n".into(), MINT));
                    food.extend(rich(c, &key));
                    food
                } else {
                    rich(c, &key)
                };
                let mut details = Vec::new();
                for curve in &definition.curves {
                    let change = curve.sample(&effect.id, effect.rank.into(), effect.rank.into());
                    let Some(param) = c
                        .data
                        .progression
                        .parameters
                        .iter()
                        .find(|p| p.target == change.target)
                    else {
                        continue;
                    };
                    let step = change.step;
                    if !step.changes_value() {
                        continue;
                    }
                    let value = match step.0 {
                        Operation::Multiply => format!("×{}", step.1),
                        Operation::Set if param.style == 0 => format!("= {}", step.1),
                        Operation::Set => format!("= {}%", round_tenth(100. * step.1)),
                        _ if param.style == 0 => format!("{:+}", round_tenth(step.apply(0.))),
                        _ => {
                            let sign = if matches!(param.style, 3 | 4) {
                                -1.
                            } else {
                                1.
                            };
                            format!("{:+}%", round_tenth(sign * 100. * step.apply(0.)))
                        }
                    };
                    details.push((format!("\n{}  ", c.pip(&param.id)), MINT));
                    details.push((value, YELLOW));
                }
                self.description("info", None, intro, details);
            } else if page == 5 {
                if let Some((name, count)) = row.medical_stock(c, bag, v) {
                    self.line(
                        "footer",
                        Vec2::ZERO,
                        &format!("{}: ", name.trim_end_matches(['：', ':', ' '])),
                        MINT,
                        [(count.to_string(), YELLOW)],
                    );
                }
                let id = row.id.as_str();
                if id == "phoenix" {
                    self.label("title", Vec2::ZERO, &row.name);
                    self.description("info", None, rich(c, "info_unit/phoenix"), None);
                } else if let Some(&points) = v.addictions.get(id) {
                    let rank = crate::play::health::addiction_rank(points).max(1);
                    self.label("title", Vec2::ZERO, &row.name);
                    let key = format!("info_eff/{id}_ad/{rank}");
                    self.description("info", None, rich(c, &key), None);
                } else {
                    let (key, rank) = clinic::rows()
                        .filter_map(|(_, treatment)| treatment)
                        .find(|t| t.name() == id)
                        .map_or_else(|| (id.to_owned(), 0), |site| site.condition(v));
                    self.label("title", Vec2::ZERO, c.pip(&key));
                    let mut text = rich(c, &format!("info_pip/{key}"));
                    if rank > 0 {
                        let effect = format!("info_eff/trauma_{id}/{rank}");
                        if !c.text(&effect).is_empty() {
                            text.push(("\n\n".into(), MINT));
                            text.extend(rich(c, &effect));
                        }
                    }
                    let details = row.factors.as_ref().map(|f| f.spans(c)).unwrap_or_default();
                    self.description("info", None, text, details);
                }
            } else {
                let id = &row.id;
                self.label("title", Vec2::ZERO, c.pip(id));
                let key = if id == "diff" {
                    format!("info_gui/dif{}", v.difficulty)
                } else {
                    format!("info_pip/{id}")
                };
                let details = row.factors.as_ref().map(|f| f.spans(c)).unwrap_or_default();
                self.description("info", None, rich(c, &key), details);
            }
        }
    }
    fn ability(&mut self, c: &Content, a: &Ability, v: &Vitals, choose: bool) {
        let p = &v.progress;
        let id = &a.id;
        self.label("title", Vec2::ZERO, c.text(&format!("eff/{id}")));
        let icon = format!("skill_{id}");
        let field = if self.data.layout.contains_key(&icon) {
            self.art(&icon, Vec2::ZERO);
            "skill_info"
        } else {
            "info"
        };
        if v.alicorn && !a.perk {
            let name = c.text(&format!("eff/{id}_al"));
            if !name.is_empty() {
                let mut intro: Runs = name
                    .chars()
                    .zip(RAINBOW.into_iter().cycle())
                    .map(|(ch, color)| (ch.to_string(), color))
                    .collect();
                intro.push(("\n\n".into(), MINT));
                self.description(field, None, intro, rich(c, &format!("info_eff/{id}_al")));
                return;
            }
        }
        let rank = if a.perk {
            p.perk(id) + u16::from(choose)
        } else {
            u16::from(p.rank(id))
        };
        let mut text = rich(c, &format!("info_eff/{id}"));
        let mut spans = Vec::new();
        let bonus = rich(c, &format!("effect_bonus/{id}/{rank}"));
        if !bonus.is_empty() {
            text.push(("\n".into(), MINT));
            spans.extend(bonus);
        }
        if p.rules.limited_weight {
            let capacity = a
                .curves
                .iter()
                .filter(|curve| curve.op == Operation::Add && curve.target.starts_with("maxm"));
            for (i, curve) in capacity.enumerate() {
                if i == 0 {
                    spans.push(("\n".into(), MINT));
                }
                let label = c.pip(&format!("add_{}", curve.target));
                let amount = curve.values[1];
                spans.push((format!("\n{label} "), MINT));
                spans.push((format!("+{amount}"), MASS));
                if curve.values.get(2).is_some_and(|&next| next > amount) {
                    spans.push((format!(" {}", c.pip("perlevel")), MINT));
                }
            }
        }
        if !a.requirements.is_empty() {
            spans.push((format!("\n\n{}", c.pip("requir")), MINT));
            for req in &a.requirements {
                let label = match req.id.as_str() {
                    "level" => c.pip("level").to_owned(),
                    "guns" => format!(
                        "{} {} {}",
                        c.text("eff/smallguns"),
                        c.pip("or"),
                        c.text("eff/energy")
                    ),
                    id => c.text(&format!("eff/{id}")).to_owned(),
                };
                let owned = rank.saturating_sub(1);
                let color = if p.satisfies(req, owned) {
                    YELLOW
                } else {
                    Color::srgb_u8(255, 51, 51)
                };
                spans.push((format!("\n{label}: {}", req.minimum(owned)), color));
            }
        }
        self.description(field, None, text, spans);
    }
}

// PipPage.factor colors only the numbers. Let the usual detail viewport
// wrap and scroll the entire block, including translated source names.
impl Factors {
    fn spans(&self, c: &Content) -> Vec<(String, Color)> {
        let mut lines = vec![(format!("\n\n{}", c.pip("factor")), MINT)];
        let resistance = matches!(self.style, 3 | 4);
        let number = |value: f32| {
            if self.style == 0 {
                round_tenth(value).to_string()
            } else {
                format!("{}%", round_tenth(value * 100.))
            }
        };
        let mut total = self.base;
        if self.show_base && (self.style != 0 || total != 0.) {
            let label = if resistance { "begvulner" } else { "begval" };
            lines.push((format!("\n- {}: ", c.pip(label)), MINT));
            lines.push((number(total), YELLOW));
        }
        for (key, step) in &self.steps {
            let source = c.text(key);
            total = step.apply(total);
            if step.0 == Operation::Set {
                lines.push((format!("\n- {source}: "), MINT));
            } else {
                let (op, amount) = match step.0 {
                    Operation::Add | Operation::Resist => {
                        // Resistance subtracts from vulnerability. A negative
                        // resistance (e.g. freezing) therefore adds to it.
                        let delta = step.apply(0.);
                        (if delta < 0. { "-" } else { "+" }, number(delta.abs()))
                    }
                    Operation::Multiply if resistance => {
                        let sign = if step.1 < 1. { "-" } else { "+" };
                        let delta = ((step.1 - 1.).abs() * 100.).round() / 100.;
                        ("×", format!("(1 {sign} {delta})"))
                    }
                    Operation::Multiply => ("×", step.1.to_string()),
                    Operation::Set => unreachable!(),
                };
                lines.push((format!("\n- {source}: {op} "), MINT));
                lines.push((amount, YELLOW));
                lines.push((" = ".into(), MINT));
            }
            lines.push((number(total), YELLOW));
        }
        if resistance {
            lines.push((format!("\n- {}: 100% - ", c.pip("result")), MINT));
            lines.push((number(total), YELLOW));
            lines.push((" = ".into(), MINT));
            lines.push((number(1. - total), YELLOW));
        }
        lines
    }
}
