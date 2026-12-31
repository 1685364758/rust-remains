//! PipPageVault. The list is the union of carried and stored stacks, so
//! moving a whole stack leaves its row in place for the opposite action.
use super::*;

#[derive(Default)]
pub(super) struct Vault {
    pub available: bool,
    pub tab: u8,
    pub editing: Option<Id>,
    typed: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Value,
    Up,
    Down,
}

impl Part {
    fn transfer(self, bag: &mut Inventory, id: Id, count: u32) {
        let stored = bag.stored(id);
        let desired = match self {
            Part::Value => return,
            Part::Up => stored.saturating_add(count),
            Part::Down => stored.saturating_sub(count),
        };
        bag.set_stored(id, desired);
    }
}

impl Menu {
    pub(super) fn vault_transfer(&self, bag: &mut Inventory, id: Id, button: MouseButton) {
        let count = batch_size(self.control(), self.shift()).unwrap_or(u32::MAX);
        let part = if button == MouseButton::Right {
            Part::Down
        } else {
            Part::Up
        };
        part.transfer(bag, id, count);
    }
}

// visPipVaultItem.ns at (380.9, 1.05) relative to the row registration.
// Its 80 x 22 source component has the scale (0.9075, 1.0091).
pub(super) const FIELD: [f32; 4] = [575.9, 173.05, 72.6, 22.2];
pub(super) const ARROW: f32 = 15.;

pub(super) fn count_part(local: Vec2) -> Option<Part> {
    let [x, y, w, h] = FIELD;
    let field = Rect::new(x, y, x + w, y + h);
    field.contains(local).then(|| {
        if local.x < field.max.x - ARROW {
            Part::Value
        } else if local.y < field.center().y {
            Part::Up
        } else {
            Part::Down
        }
    })
}

impl Vault {
    pub fn open(&mut self, page: u8) {
        self.available = true;
        self.tab = if page == 0 { self.tab.max(1) } else { page };
    }

    pub fn rows(&self, c: &Content, bag: &Inventory, rows: &mut Vec<Id>) {
        let carried = bag.stacks().map(|(id, _)| id);
        let stored = bag
            .vault_stacks()
            .filter_map(|(id, _)| (bag.quantity(id) == 0).then_some(id));
        rows.extend(
            carried
                .chain(stored)
                .filter(|&id| c.entry(id).vault_tab == self.tab),
        );
        rows.sort_by_key(|&id| {
            let entry = c.entry(id);
            (c.category(entry), entry.rank, c.name(id))
        });
    }

    pub fn step(&mut self, bag: &mut Inventory, id: Id, part: Part, count: u32) {
        self.editing = Some(id);
        self.typed = None;
        part.transfer(bag, id, count);
    }

    pub fn key(&mut self, bag: &mut Inventory, key: KeyCode) -> Option<Id> {
        use KeyCode::*;
        let id = self.editing?;
        let now = self.typed.unwrap_or(0);
        let count = match key {
            Enter | NumpadEnter => {
                self.editing = None;
                return Some(id);
            }
            ArrowUp | ArrowDown => {
                let part = if key == ArrowUp { Part::Up } else { Part::Down };
                self.step(bag, id, part, 1);
                return Some(id);
            }
            Backspace => self.typed.unwrap_or_else(|| bag.stored(id)) / 10,
            Delete | Home => 0,
            End => bag.materials(id),
            _ => {
                let numbers = [
                    [Digit0, Numpad0],
                    [Digit1, Numpad1],
                    [Digit2, Numpad2],
                    [Digit3, Numpad3],
                    [Digit4, Numpad4],
                    [Digit5, Numpad5],
                    [Digit6, Numpad6],
                    [Digit7, Numpad7],
                    [Digit8, Numpad8],
                    [Digit9, Numpad9],
                ];
                let digit = numbers.iter().position(|pair| pair.contains(&key))?;
                now.saturating_mul(10).saturating_add(digit as u32)
            }
        };
        bag.set_stored(id, count);
        self.typed = Some(bag.stored(id));
        Some(id)
    }
}

#[test]
fn vault_clicks_transfer_whole_stacks_or_ctrl_batches() {
    use MouseButton::{Left, Right};
    let catalog = Catalog::fixture(&[("ammo", Role::Stack)]);
    let id = catalog.grant_id("ammo").unwrap();
    let mut bag = Inventory::default();
    bag.add_stack(id, 125);
    let mut m = Menu::default();
    m.vault_transfer(&mut bag, id, Left);
    assert_eq!(bag.stored(id), 125);
    m.keys.insert(InputButton::Key(KeyCode::ControlLeft));
    m.vault_transfer(&mut bag, id, Right);
    assert_eq!(bag.stored(id), 115);
    m.keys.insert(InputButton::Key(KeyCode::ShiftRight));
    m.vault_transfer(&mut bag, id, Right);
    assert_eq!(bag.stored(id), 15);
    m.vault_transfer(&mut bag, id, Left);
    assert_eq!(bag.stored(id), 115);
    m.vault_transfer(&mut bag, id, Left);
    assert_eq!(bag.stored(id), 125);
    m.keys.clear();
    m.vault_transfer(&mut bag, id, Right);
    assert_eq!(bag.quantity(id), 125);
}

// PipPageVault.checkAmmo protects the whole ammo family for every visible
// weapon, including a carried throwable's own stack.
pub(super) fn keep(c: &Content, bag: &Inventory, id: Id) -> bool {
    let entry = c.entry(id);
    match entry.category.as_str() {
        "food" | "book" | "sphera" | "valuables" => true,
        _ if entry.keep => true,
        "a" | "e" | "compw" => {
            let key = if entry.category == "a" {
                &entry.base
            } else {
                &entry.id
            };
            bag.gear().any(|(gear, hidden)| {
                if hidden || c.catalog.get(gear).role.kind() != Kind::Weapon {
                    return false;
                }
                let weapon = c.entry(gear);
                weapon.ammo == *key || entry.category == "e" && weapon.id == *key
            })
        }
        _ => false,
    }
}
