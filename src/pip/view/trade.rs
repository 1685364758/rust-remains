use super::*;
use crate::pip::trade::{Tab, TaskState};

impl Canvas<'_, '_, '_, '_> {
    fn trade_number(&mut self, by: Vec2, left: f32, right: f32, value: &str, color: Color) {
        let field = &self.data.fields["hp"];
        let [_, y, _, height] = field.rect;
        // Inventory rows leave one em of breathing room before the next
        // section. Keep both headings and values inside the same gutter.
        let [x, _, width, _] = self.data.layout["row"];
        let right = right.min(x + width - field.size);
        let y = y + (height - field.size * UiFont::LINE) * 0.5;
        self.parent.spawn((
            self.stage.rect([left, y, right - left, height], by),
            FitLine::new(Align::Right),
            Text::new(value),
            TextLayout::default().with_no_wrap(),
            self.font.text(field.size * self.stage.unit),
            UiFont::DENSE,
            TextColor(color),
        ));
    }

    pub(super) fn trade(&mut self, c: &Content, m: &Menu, bag: &Inventory, stats: &Vitals) {
        let shop = &m.trade;
        for (by, tab, label) in shop.tabs() {
            self.art(if shop.tab == tab { "tab_active" } else { "tab" }, by);
            if tab == Tab::Tasks
                && shop.tab != tab
                && shop.tasks.iter().any(|task| task.state.action().is_some())
            {
                self.sign(1, by);
            }
            // The animated sign covers the whole tab. Keep the label on top
            // at every frame, in the same order as the status page.
            self.label("tab", by, c.pip(label));
        }
        if let Tab::Clinic(service) = shop.tab {
            self.clinic(c, bag, stats, service);
            return;
        }
        if shop.tab == Tab::Tasks {
            self.vendor_tasks(c, m);
            return;
        }
        let selling = shop.tab == Tab::Sell;
        let repairing = shop.tab == Tab::Repair;
        self.top(c, if repairing { "inforepair" } else { "infotrade" });
        let head = -Vec2::Y * ROW_HEIGHT;
        let end = 500.;
        if m.rows.is_empty() {
            self.label(
                "empty",
                Vec2::ZERO,
                c.pip(match shop.tab {
                    Tab::Repair => "emptyrep",
                    Tab::Sell => "emptysell",
                    _ => "emptybuy",
                }),
            );
        } else if repairing {
            self.item_name(head, "", Some(c.pip("iv2").into()), end, MINT);
            self.trade_number(head, end, 668., c.pip("iv5"), MINT);
        } else {
            let held = (!selling).then(|| format!("{} / {}", c.pip("iv2"), c.pip("iv6")));
            self.item_name(head, c.pip("iv1"), held, end, MINT);
            self.trade_number(head, end, 577., c.pip("iv3"), MINT);
            self.trade_number(
                head,
                580.,
                668.,
                c.pip(if selling { "iv6" } else { "iv4" }),
                MINT,
            );
            self.trade_number(head, 671., 752., c.pip("sel"), MINT);
        }
        self.rows(None);
        let caps = c.count(bag, "money");
        let total = shop.total();
        let mut spans = vec![(caps.to_string(), YELLOW)];
        if selling {
            if total > 0 {
                spans.push((format!(" (+{total})"), MINT));
            }
            if let Some(till) = shop.till()
                && m.notice.is_none()
            {
                spans.push((format!("   {}: ", c.pip("vcaps")), MINT));
                spans.push((till.to_string(), YELLOW));
            }
        } else if !repairing && total > 0 {
            let remaining = u64::from(caps).saturating_sub(total);
            spans.push((format!(" (-{total}, {remaining} {})", c.pip("ost")), MINT));
        }
        if shop.short > 0 {
            spans.push((
                format!(
                    "   {}",
                    c.text("info/noMoney")
                        .replace("@1", &shop.short.to_string())
                ),
                Color::srgb_u8(255, 95, 70),
            ));
        }
        self.line(
            "footer",
            Vec2::ZERO,
            &format!("{}: ", c.pip("caps")),
            MINT,
            spans,
        );
    }

    pub(super) fn trade_row(
        &mut self,
        c: &Content,
        m: &Menu,
        id: Id,
        bag: &Inventory,
        stats: &Vitals,
    ) {
        let by = Vec2::ZERO;
        let shop = &m.trade;
        let selling = shop.tab == Tab::Sell;
        let repairing = shop.tab == Tab::Repair;
        let end = 500.;
        self.art("row", by);
        if repairing {
            if let Some(q) = shop.repair_quote(c, bag, stats, id) {
                self.icon(&c.entry(id).icon, by, 1.);
                self.item_name(by, c.name(id), Some(percent(q.condition())), end, MINT);
                self.trade_number(by, end, 668., &q.bill().to_string(), MINT);
            }
            return;
        }
        let q = &shop.quotes[&id];
        let alpha = if shop.conflicts(&c.catalog, id) {
            0.4
        } else {
            1.
        };
        let color = MINT.with_alpha(alpha);
        let gear = c.entry(id).kind != Kind::Item;
        let selected = shop.basket.get(&id).copied().unwrap_or(0);
        if selected > 0 {
            self.selection("row", by);
        }
        self.icon(&c.entry(id).icon, by, alpha);
        let held = if selling {
            None
        } else if gear {
            Some(percent(q.condition))
        } else {
            let count = bag.quantity(id);
            Some(if count == 0 {
                "-".into()
            } else {
                count.to_string()
            })
        };
        self.item_name(by, c.name(id), held, end, color);
        let price = q.shown_price(gear);
        self.trade_number(by, end, 577., &price.to_string(), color);
        if gear {
            if selected > 0 {
                self.trade_number(by, 671., 752., c.pip("sel"), YELLOW);
            } else {
                self.trade_number(by, 580., 668., c.pip("est"), color);
            }
        } else {
            let left = q.available.saturating_sub(selected);
            self.trade_number(by, 580., 668., &left.to_string(), color);
            if selected > 0 {
                self.trade_number(by, 671., 752., &selected.to_string(), YELLOW);
            }
        }
    }

    fn vendor_tasks(&mut self, c: &Content, m: &Menu) {
        let tasks = &m.trade.tasks;
        if tasks.is_empty() {
            self.label("empty", Vec2::ZERO, c.pip("emptytasks"));
            return;
        }
        self.rows(None);
    }

    pub(super) fn task_row(&mut self, c: &Content, task: crate::pip::trade::Task) {
        let by = Vec2::ZERO;
        self.art("row", by);
        let title = c.text(&c.data.quests[task.index].name_key());
        let color = if task.state == TaskState::Done {
            MINT.with_alpha(0.5)
        } else {
            MINT
        };
        self.item_name(by, title, None, 538., color);
        if let Some(key) = task.state.status() {
            self.trade_number(by, 540., 752., c.pip(key), color);
        }
    }

    pub(super) fn trade_info(&mut self, c: &Content, m: &Menu, bag: &Inventory, stats: &Vitals) {
        let shop = &m.trade;
        match m.inspected {
            Target::Row(Line::Task(task)) => {
                let quest = &c.data.quests[task.index];
                self.label("title", Vec2::ZERO, c.text(&quest.name_key()));
                let mut text = super::journal::quest_body(c, bag, quest);
                if let Some(action) = task.state.action() {
                    text.push((
                        format!("\n\n{}", c.pip(action)),
                        Color::srgb_u8(255, 153, 0),
                    ));
                }
                self.description("info", None, text, None);
            }
            Target::Clinic(_, row) => {
                let (key, _) = row.condition(stats);
                self.label("title", Vec2::ZERO, c.pip(&key));
                self.description("info", None, rich(c, &format!("info_pip/{key}")), None);
            }
            Target::Row(Line::Trade(id)) => self.detail(c, id, bag, stats),
            _ if shop.tab == Tab::Tasks => {}
            _ => {
                let title = c.text(&format!("unit/{}", shop.vendor));
                let title = if title.is_empty() && !shop.treating() {
                    c.text("unit/vendor")
                } else {
                    title
                };
                self.label("title", Vec2::ZERO, title);
            }
        }
    }

    fn clinic(&mut self, c: &Content, bag: &Inventory, stats: &Vitals, service: clinic::Service) {
        self.top(c, "usemed2");
        self.trade_number(-Vec2::Y * ROW_HEIGHT, 580., 752., c.pip("medprice"), MINT);
        for (by, treatment) in clinic::rows() {
            let Some(treatment) = treatment else {
                self.label("status_name", by, c.pip("organism"));
                continue;
            };
            self.art("row", by);
            self.label("status_name", by, c.pip(treatment.name()));
            let (value, max) = treatment.reading(stats);
            let value = if let Some(max) = max {
                let bar = by - Vec2::X * 246.;
                self.bar("status_hp", bar, value / max);
                self.art("status_hp_frame", bar);
                format!("{}/{}", value.round(), max.round())
            } else if matches!(treatment, clinic::Treatment::Radiation) {
                value.round().to_string()
            } else {
                crate::pip::status::round_tenth(value).to_string()
            };
            self.trade_number(by, 506., 620., &value, MINT);
            self.trade_number(
                by,
                625.,
                752.,
                &treatment.price(stats).round().to_string(),
                MINT,
            );
        }
        let label = match service {
            clinic::Service::Doctor => c.pip("caps"),
            _ => c.text(&format!("item/{}", service.currency())),
        };
        let count = c.count(bag, service.currency());
        self.line(
            "footer",
            Vec2::ZERO,
            &format!("{label}: "),
            MINT,
            [(count.to_string(), YELLOW)],
        );
    }
}
