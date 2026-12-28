//! The camp display shows the whole collection, including empty silhouettes.
//! Ownership and storage remain the same state the inventory uses.
use super::*;
use crate::catalog::Role;

pub(super) const PAGES: u8 = 9;
pub(super) const COLUMNS: u8 = 6;

#[derive(Default)]
pub(super) struct Stand {
    pub page: u8,
    pub exhibits: Vec<Exhibit>,
}

pub(super) struct Exhibit {
    pub id: Id,
    pub origin: Vec2,
    pub owned: bool,
    pub hidden: bool,
}

impl Stand {
    // The button clip on the authored stage is the close button. Each
    // category is another instance at the offset assigned by Stand.
    pub fn tab_offset(page: u8, data: &PipData) -> Vec2 {
        if page == 0 {
            return Vec2::ZERO;
        }
        vec2(
            0.,
            25. + 75. * f32::from(page - 1) - data.layout["stand_tab"][1],
        )
    }

    pub fn refresh(&mut self, c: &Content, bag: &Inventory) {
        self.page = self.page.max(1);
        self.exhibits.clear();
        for (base, def) in c.catalog.entries() {
            if def.variant != 0 {
                continue;
            }
            let entry = c.data.entry(def);
            if entry.stand_page != self.page {
                continue;
            }
            let slot = entry.stand_slot;
            let col = f32::from(slot % COLUMNS);
            let row = f32::from(slot / COLUMNS);
            let y = match self.page {
                6 => 40. + (row + 1.) * 140.,
                7 | 8 => row * 180.,
                9 => 40.,
                _ => 40. + (row + 1.) * 100.,
            };
            let id = match def.role {
                Role::Stack => (bag.quantity(base) > 0).then_some(base),
                Role::Spell if c.count(bag, &entry.id) == 0 => None,
                _ => bag.owned_variant(base),
            };
            self.exhibits.push(Exhibit {
                id: id.unwrap_or(base),
                origin: vec2(280. + col * 160., y),
                owned: id.is_some(),
                hidden: id
                    .is_some_and(|id| bag.gear().any(|(other, hidden)| id == other && hidden)),
            });
        }
    }

    pub fn hit(&self, data: &PipData, pos: Vec2) -> Target {
        let [x, y, w, h] = data.layout["stand_tab"];
        for page in 0..=PAGES {
            if Rect::new(x, y, x + w, y + h).contains(pos - Self::tab_offset(page, data)) {
                return if page == 0 {
                    Target::Close
                } else {
                    Target::Tab(page)
                };
            }
        }
        // All three collectible pages use the wider, read-only art card.
        let (top, bottom) = match self.page {
            9 => (0., 282.),
            7 | 8 => (102., 282.),
            6 => (-95., 36.),
            _ => (-62., 36.),
        };
        let card = Rect::new(-75., top, 75., bottom);
        self.exhibits
            .iter()
            .find(|e| e.owned && card.contains(pos - e.origin))
            .map_or(Target::Outside, |e| Target::Exhibit(e.id))
    }

    pub fn toggle(&self, c: &Content, bag: &mut Inventory, id: Id) {
        if self.page <= 6
            && let Some(item) = self.exhibits.iter().find(|e| e.owned && e.id == id)
        {
            let _ = bag.set_hidden(&c.catalog, id, !item.hidden);
        }
    }
}
