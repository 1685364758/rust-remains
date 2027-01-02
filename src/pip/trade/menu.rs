//! Shared targets for PipPageVend and PipPageMed. The same tabs drive
//! drawing and hit testing, even when a service leaves a gap between them.
use super::*;

impl Menu {
    pub(in crate::pip) fn select_valuables(&mut self, c: &Content) {
        for (&id, q) in &self.trade.quotes {
            if c.entry(id).category == "valuables" {
                self.trade.basket.insert(id, q.available);
            }
        }
        // Keep the quotes. The next click at the same position checks out the basket.
        self.point(&c.data);
        self.dirty = true;
    }
}

impl Trade {
    pub(in crate::pip) fn confirmation(&self) -> Option<(Target, &'static str)> {
        match (self.tab, self.basket.is_empty()) {
            (Tab::Sell, true) if self.valuables => Some((Target::SelectValuables, "sellall")),
            (Tab::Buy | Tab::Sell, false) => Some((Target::Transaction, "transaction")),
            _ => None,
        }
    }

    pub(in crate::pip) fn tabs(&self) -> impl Iterator<Item = (Vec2, Tab, &'static str)> {
        use Tab::*;
        use clinic::Service::*;
        let tabs: Tabs = match self.tab {
            Clinic(Machine) => &[(Clinic(Machine), "med1")],
            Clinic(Charity) => &[(Clinic(Charity), "med1")],
            Clinic(Doctor) => &[(Clinic(Doctor), "med1"), (Buy, "med2")],
            _ => self.retail,
        };
        // PipPageVend hides the third tab on plain shops. Quests stay in
        // the fourth slot, even if this named actor currently has none.
        let tasks =
            (!self.treating() && self.owner == PlayerId::HOST && !local_vendor(&self.vendor))
                .then_some((Vec2::X * (3. * TAB_WIDTH), Tasks, "vend4"));
        tabs.iter()
            .enumerate()
            .map(|(i, &(tab, label))| (Vec2::X * (i as f32 * TAB_WIDTH), tab, label))
            .chain(tasks)
    }
}

impl Interaction<'_, '_> {
    pub(in crate::pip) fn trade_item(
        &mut self,
        c: &Content,
        m: &mut Menu,
        bag: &mut Inventory,
        stats: &mut Vitals,
        id: Id,
        button: MouseButton,
    ) {
        if m.trade.tab == Tab::Repair {
            if button == MouseButton::Left {
                let paid = m.trade.repair(c, bag, stats, id);
                if paid == 0 {
                    return;
                }
                m.trade.collect(paid, &mut self.commands);
            }
        } else {
            let change = Selection::click(button, m.control(), m.shift());
            m.trade
                .select(m.trade.tab, &c.catalog, id, change, c.count(bag, "money"));
        }
        self.cue(1);
        m.dirty = true;
    }
}
