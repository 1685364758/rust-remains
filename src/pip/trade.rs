//! Purchases reserve a quantity in the menu. Only confirmation transfers
//! caps and goods. Restocking follows world events, never opening the page.
use super::*;
pub(super) use crate::play::TaskState;
use crate::{catalog::Role, pip_data::VendorOffer, play::PlayerId};
use serde::{Deserialize, Serialize};
use std::time::Duration;

mod flash;
mod menu;
mod repair;
mod session;
mod tasks;
pub(super) use tasks::Task;

#[derive(Message, Clone, Copy)]
pub(crate) struct OpenTrade(pub Entity, pub Shop, pub PlayerId);

pub(super) fn host_barter(owner: PlayerId, stats: &Vitals, journey: &Journey) -> f32 {
    if owner == PlayerId::HOST {
        stats.bonuses.value("barterLvl", 0.)
    } else {
        journey.campaign.host_barter
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Shop {
    initial: Tab,
    retail: Tabs,
}

impl Shop {
    pub(crate) fn prompt(self) -> &'static str {
        match self.initial {
            Tab::Clinic(_) => "gui/therapy",
            _ => "gui/trade",
        }
    }
}

impl crate::room::Object {
    pub(crate) fn shop(&self) -> Option<Shop> {
        use Tab::*;
        use clinic::Service::*;
        if self.kind != crate::room::Kind::Npc {
            return None;
        }
        let (initial, retail): (Tab, Tabs) = match self.all_action.as_str() {
            "v" => (Buy, &[(Buy, "vend1"), (Sell, "vend2")]),
            "vr" => (Buy, &[(Buy, "vend1"), (Sell, "vend2"), (Repair, "vend3")]),
            "doc" => (
                Clinic(Doctor),
                &[(Buy, "vend1"), (Sell, "vend2"), (Clinic(Doctor), "med1")],
            ),
            "adoc" => (Clinic(Machine), &[]),
            "vdoc" => (Clinic(Charity), &[]),
            _ => return None,
        };
        Some(Shop { initial, retail })
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub(crate) struct VendorLedger {
    shops: BTreeMap<String, Stock>,
}

impl VendorLedger {
    pub(crate) fn refill(&mut self, data: &PipData, stats: &Vitals) {
        // A shipment uses today's barter skill, even for shops not yet visited.
        // Travelling merchants belong to their individual room placements.
        let limit = stats.bonuses.value("limitBuys", 1.);
        let mut shops = BTreeMap::<&str, Vec<_>>::new();
        for offer in &data.vendors {
            if !offer.vendor.contains('/') {
                shops.entry(&offer.vendor).or_default().push(offer);
            }
        }
        for (name, offers) in shops {
            self.shops
                .entry(name.into())
                .or_default()
                .supply(&offers, Some(limit));
        }
    }

    pub(crate) fn discard_region(&mut self, region: &str) {
        let prefix = format!("{region}/");
        self.shops.retain(|name, _| !name.starts_with(&prefix));
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
struct Stock {
    goods: BTreeMap<(Kind, String, u8), Lot>,
    // Vendor.save persists goods only. Keep cash through visits to a live
    // shop, and roll it lazily after loading, never while previewing a slot.
    #[serde(skip)]
    till: Option<u32>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Lot {
    count: u32,
    condition: f32,
    level: u32,
    barter: u8,
}

impl VendorOffer {
    // Keep the stock keyed by item and variant across saves. Only the
    // displayed offer depends on the campaign's inventory rules.
    fn unlocked(&self, limited_weight: bool, journey: &Journey) -> bool {
        (!self.limited_weight || limited_weight)
            && (self.trigger.is_empty() || journey.campaign.triggers.contains(&self.trigger))
    }

    fn lot(&self) -> Lot {
        Lot {
            count: self.count as u32,
            condition: if self.used {
                0.6 + fastrand::f32() * 0.25
            } else {
                1.
            },
            level: self.level,
            barter: self.barter,
        }
    }
}

// Barter and Economy change the stock limit in whole percentages. Recover
// that rate before rounding stock up, or 25 * 1.2_f32 grants a 31st item.
fn refill_limit(base: f64, multiplier: f32) -> u32 {
    let percent = (f64::from(multiplier) * 100.).round();
    (base * percent / 100.).ceil() as u32
}

impl Stock {
    // PipPageVend.sell rounds the player's proceeds down but checks
    // the merchant's ceiling before transferring even one item.
    fn pay_sale(&mut self, subtotal: u64) -> Result<(), &'static str> {
        if let Some(till) = &mut self.till {
            let owed = subtotal.div_ceil(CAP);
            if owed > u64::from(*till) {
                return Err("info/noSell");
            }
            *till -= owed as u32;
        }
        Ok(())
    }

    fn supply(&mut self, offers: &[&VendorOffer], shipment: Option<f32>) {
        if offers.iter().any(|o| !o.group.is_empty()) {
            if shipment.is_some() || self.goods.is_empty() {
                self.randomize(offers, 30., 100., false);
            }
            return;
        }
        for o in offers {
            let lot = self
                .goods
                .entry((o.kind, o.id.clone(), o.variant))
                .or_insert_with(|| o.lot());
            if o.refill
                && let Some(limit) = shipment
            {
                let max = refill_limit(o.count, limit);
                if lot.count < max {
                    lot.count = lot.count.saturating_add(max.div_ceil(4)).min(max);
                }
            }
        }
    }

    fn randomize(&mut self, offers: &[&VendorOffer], budget: f32, difficulty: f32, doctor: bool) {
        self.goods.clear();
        let n = (budget * (0.5 + fastrand::f32() * 0.7)).round() as u32;
        let equipped = (n as f32 * (0.1 + fastrand::f32() * 0.3)) as u32;
        for i in 0..n {
            let group = if doctor {
                if fastrand::u8(0..110) < 70 {
                    "med"
                } else {
                    "him"
                }
            } else if i < equipped {
                "weapon"
            } else {
                match fastrand::u8(0..110) {
                    0..5 => "uniq",
                    5..10 => "scheme",
                    10..25 => "med",
                    25..35 => "him",
                    35..55 => "e",
                    55..60 => "compa",
                    60..65 => "compw",
                    65..70 => "compe",
                    70..75 => "compm",
                    _ => "a",
                }
            };
            let mut choices = offers.iter().copied().filter(|o| o.group == group);
            let mut eligible = choices.clone();
            let Some(first) = eligible.next() else {
                continue;
            };
            let o = if eligible.next().is_none() {
                first
            } else {
                let mut roll = fastrand::f32() * choices.clone().map(|o| o.weight).sum::<f32>();
                let Some(selected) = choices.find(|o| {
                    roll -= o.weight;
                    roll < 0.
                }) else {
                    continue;
                };
                selected
            };
            let unique = matches!(group, "weapon" | "uniq" | "scheme");
            self.goods
                .entry((o.kind, o.id.clone(), o.variant))
                .and_modify(|lot| {
                    if !unique {
                        lot.count += o.count as u32;
                    }
                })
                .or_insert_with(|| {
                    let mut lot = o.lot();
                    if group == "weapon" {
                        if fastrand::f32() < 0.2 {
                            lot.barter = (1. + fastrand::f32() * difficulty / 4.).min(5.) as u8;
                        }
                    } else if fastrand::f32() < 0.3 {
                        lot.level = (1. + fastrand::f32() * difficulty).min(5.) as u32;
                    }
                    if !unique {
                        let factor = if group == "a" {
                            3. + fastrand::f32() * 12.
                        } else {
                            1. + fastrand::f32() * 4.
                        };
                        lot.count = (lot.count as f32 * factor).round() as u32;
                    }
                    lot
                });
        }
    }
}

// Source prices use tenths and discounts use hundredths. Reserve four
// decimal places and round just once at checkout, even for mixed stacks.
const CAP: u64 = 10_000;

fn barter_rate(stats: &Vitals) -> u64 {
    // PipBuck.setPage replaces even Vendor.setRndBuys' initial multiplier.
    (f64::from(stats.bonuses.value("barterMult", 1.)) * CAP as f64).round() as u64
}

#[derive(Clone, Copy)]
pub(super) struct Quote {
    pub available: u32,
    price: u64,
    pub condition: f32,
}

impl Quote {
    fn new(available: u32, price: f64, condition: f32) -> Self {
        Self {
            available,
            price: ((price * CAP as f64).round() as u64).max(1),
            condition,
        }
    }

    fn sale(entry: &Entry, count: u32) -> Option<Self> {
        (count > 0 && entry.sell > 0. && entry.id != "money")
            .then(|| Self::new(count, f64::from(entry.sell), 1.))
    }

    pub fn shown_price(&self, gear: bool) -> f64 {
        // PipPageVend.setStatItem rounds gear to whole caps on the row.
        // Checkout always uses the unrounded quote.
        let scale = if gear { 1. } else { 10. };
        (self.price as f64 * scale / CAP as f64).round() / scale
    }
}

impl ItemData<'_> {
    fn lot_key(&self, id: Id) -> (Kind, String, u8) {
        let item = self.catalog.get(id);
        (item.role.kind(), item.name.to_string(), item.variant)
    }
}

impl Lot {
    fn quote(
        &self,
        vendor: &str,
        id: Id,
        c: &ItemData,
        bag: &Inventory,
        stats: &Vitals,
    ) -> Option<Quote> {
        if self.count == 0
            || self.level > stats.progress.level
            || self.barter > stats.bonuses.value("barterLvl", 0.) as u8
        {
            return None;
        }
        let available = self.count.min(bag.purchase_limit(&c.catalog, &c.data, id));
        if available == 0 {
            return None;
        }
        let item = c.entry(id);
        let variant = c.catalog.get(id).variant;
        let offer = c.data.vendors.iter().find(|o| {
            o.vendor == vendor && o.kind == item.kind && o.id == item.id && o.variant == variant
        });
        if offer.is_some_and(|o| !o.unlocked(stats.progress.rules.limited_weight, &c.journey)) {
            return None;
        }
        // A merchant can resell goods received from the player only when
        // the item definition includes a purchase price.
        let base = offer.map_or(f64::from(item.price), |o| o.price);
        if base <= 0. {
            return None;
        }
        let factor = if offer.is_some_and(|o| o.fixed) {
            1.
        } else {
            let floor = if item.price > 0. && item.sell > 0. {
                f64::from(item.sell) / f64::from(item.price)
            } else {
                0.1
            };
            (barter_rate(stats) as f64 / CAP as f64).max(floor)
        };
        let price = base * f64::from(self.condition) * factor;
        Some(Quote::new(available, price, self.condition))
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Buy,
    Sell,
    Repair,
    Clinic(clinic::Service),
    Tasks,
}

impl Tab {
    fn round_total(self, subtotal: u64) -> u64 {
        if self == Self::Sell {
            subtotal / CAP
        } else {
            subtotal.div_ceil(CAP)
        }
    }
}

type Tabs = &'static [(Tab, &'static str)];

enum Selection {
    Add(u32),
    Remove(u32),
}

impl Selection {
    fn click(button: MouseButton, ctrl: bool, shift: bool) -> Self {
        let step = batch_size(ctrl, shift).unwrap_or(if shift { u32::MAX } else { 1 });
        if button == MouseButton::Right {
            Self::Remove(step)
        } else {
            Self::Add(step)
        }
    }
}

/// One visit owns its quotes and stock. Guests never publish their copy.
#[derive(Component, Default)]
pub struct Trade {
    owner: PlayerId,
    pub(crate) source: Option<Entity>,
    pub(super) vendor: String,
    offers_key: String,
    stock_key: String,
    pub(super) tab: Tab,
    retail: Tabs,
    pub(super) tasks: Vec<Task>,
    pub(super) quotes: BTreeMap<Id, Quote>,
    pub(super) basket: BTreeMap<Id, u32>,
    pub(super) short: u32,
    valuables: bool,
    stock: Stock,
}

impl Inventory {
    // Apply the same ownership limit to a quote and to its eventual purchase.
    // Ordinary stacks are limited by stock, with space checked at checkout.
    fn purchase_limit(&self, catalog: &Catalog, data: &PipData, id: Id) -> u32 {
        let def = catalog.get(id);
        let item = data.entry(def);
        let allowed = match (def.role, item.category.as_str()) {
            (Role::Internal | Role::Spell, _) => false,
            (Role::Equipment | Role::Outfit | Role::Accessory, _) => self
                .owned_variant(id)
                .is_none_or(|owned| catalog.get(owned).variant < def.variant),
            (Role::SpellItem, _) | (_, "art" | "impl") => self.quantity(id) == 0,
            (_, "scheme") => {
                let product = item.id.trim_start_matches("s_");
                self.quantity(id) == 0
                    && catalog
                        .find(Kind::Weapon, product, 0)
                        .is_none_or(|gear| self.owned_variant(gear).is_none())
            }
            _ => return u32::MAX,
        };
        u32::from(allowed)
    }
}

fn local_vendor(vendor: &str) -> bool {
    matches!(vendor, "vendor" | "doctor")
}

impl Trade {
    pub(super) fn reachable(
        &self,
        c: &ItemData,
        props: &Query<crate::play::TargetBody>,
        owner: PlayerId,
        player: &Player,
    ) -> bool {
        let Some(actor) = self.source.and_then(|id| c.reachable(props, id, player)) else {
            return false;
        };
        self.owner == owner
            && self.vendor == actor.id
            && actor.shop().is_some_and(|shop| {
                shop.retail == self.retail && (!self.retail.is_empty() || self.tab == shop.initial)
            })
    }

    pub(super) fn treating(&self) -> bool {
        matches!(self.tab, Tab::Clinic(_))
    }

    pub fn till(&self) -> Option<u32> {
        self.stock.till
    }

    pub(super) fn collect(&mut self, paid: u32, commands: &mut Commands) {
        if let Some(till) = &mut self.stock.till
            && paid > 0
        {
            *till = till.saturating_add(paid);
            self.persist(commands);
        }
    }

    pub(super) fn open(
        &mut self,
        actor: &crate::room::Object,
        Shop {
            initial: tab,
            retail,
        }: Shop,
        c: &ItemData,
        (owner, host_barter): (PlayerId, f32),
        commands: &mut Commands,
    ) -> bool {
        let vendor = actor.id.as_str();
        if retail.is_empty() {
            *self = Self {
                owner,
                vendor: vendor.into(),
                tab,
                ..default()
            };
            return true;
        }
        // An unnamed NPC has a private stock for this placement. Generated
        // room names include the run seed and coordinates, even on repeats.
        let (room, journey, data) = (&c.room, &c.journey, &c.data);
        let local = local_vendor(vendor);
        let (offers_key, stock_key, difficulty) = if local {
            (
                format!("{}/{vendor}", room.region),
                format!("{}/{}", room.name, actor.code),
                journey.room_difficulty(room, data).floor(),
            )
        } else {
            (vendor.to_owned(), vendor.to_owned(), 100.)
        };
        let offers: Vec<_> = data
            .vendors
            .iter()
            .filter(|o| o.vendor == offers_key && o.min_difficulty <= difficulty)
            .collect();
        if offers.is_empty() {
            return false;
        }
        let ledger = &journey.campaign.vendors;
        let saved = ledger.shops.get(&stock_key);
        let mut stock = saved.cloned().unwrap_or_default();
        if local {
            if saved.is_none() {
                let doctor = vendor == "doctor";
                let budget = (5. + 3. * host_barter) * if doctor { 1. } else { 2. };
                stock.randomize(&offers, budget, difficulty, doctor);
            }
        } else {
            stock.supply(&offers, None);
        }
        if !room.base && stock.till.is_none() {
            let caps = (fastrand::f32() * 450. + 50.).round() as u32;
            stock.till = Some(if fastrand::f32() < 0.2 {
                caps * 2
            } else {
                caps
            });
        }
        *self = Self {
            owner,
            vendor: vendor.into(),
            offers_key,
            stock_key,
            stock,
            tab,
            retail,
            ..default()
        };
        self.persist(commands);
        true
    }

    fn persist(&self, commands: &mut Commands) {
        if self.owner != PlayerId::HOST {
            return;
        }
        let vendor = self.stock_key.clone();
        let stock = self.stock.clone();
        commands.queue(move |world: &mut World| {
            world
                .resource_mut::<Journey>()
                .campaign
                .vendors
                .shops
                .insert(vendor, stock);
        });
    }

    pub(super) fn clear(&mut self) {
        self.basket.clear();
        self.short = 0;
    }

    pub(super) fn refresh(
        &mut self,
        c: &Content,
        bag: &Inventory,
        stats: &Vitals,
        rows: &mut Vec<Id>,
    ) {
        self.quote(self.tab, c, bag, stats);
        if self.treating() {
            return;
        }
        self.refresh_tasks(c, bag, &stats.progress);
        if self.tab == Tab::Tasks {
            return;
        }
        if self.tab == Tab::Repair {
            self.repair_rows(c, bag, stats, rows);
            return;
        }
        rows.extend(self.quotes.keys().copied());
        rows.sort_by(|&a, &b| {
            let key = |id| {
                let item = c.entry(id);
                (
                    self.tab == Tab::Sell && item.category != "valuables",
                    c.category(item),
                )
            };
            key(a)
                .cmp(&key(b))
                .then_with(|| self.quotes[&a].price.cmp(&self.quotes[&b].price))
                .then_with(|| c.name(a).cmp(c.name(b)))
        });
    }

    fn quote(&mut self, tab: Tab, c: &ItemData, bag: &Inventory, stats: &Vitals) {
        self.quotes.clear();
        self.valuables = false;
        if !matches!(tab, Tab::Buy | Tab::Sell) {
            return;
        }
        if tab == Tab::Sell {
            for (id, available) in bag.stacks() {
                let entry = c.entry(id);
                if let Some(q) = Quote::sale(entry, available) {
                    self.valuables |= entry.category == "valuables";
                    self.quotes.insert(id, q);
                }
            }
        } else {
            for ((kind, name, variant), lot) in &self.stock.goods {
                if let Some(id) = c.catalog.find(*kind, name, *variant)
                    && let Some(q) = lot.quote(&self.offers_key, id, c, bag, stats)
                {
                    self.quotes.insert(id, q);
                }
            }
        }
        self.basket
            .retain(|id, n| self.quotes.get(id).is_some_and(|q| *n <= q.available));
    }

    fn subtotal(&self) -> u64 {
        self.basket
            .iter()
            .map(|(id, n)| self.quotes[id].price.saturating_mul(u64::from(*n)))
            .fold(0, u64::saturating_add)
    }

    fn current_quote(
        &self,
        tab: Tab,
        id: Id,
        c: &ItemData,
        bag: &Inventory,
        stats: &Vitals,
    ) -> Option<Quote> {
        match tab {
            Tab::Sell => Quote::sale(c.entry(id), bag.quantity(id)),
            Tab::Buy => {
                self.stock
                    .goods
                    .get(&c.lot_key(id))?
                    .quote(&self.offers_key, id, c, bag, stats)
            }
            _ => None,
        }
    }

    pub(super) fn total(&self) -> u64 {
        self.tab.round_total(self.subtotal())
    }

    // Inventory owns one slot per (kind, name). Variants of the same
    // equipment replace that slot, while equally named stacks stay separate.
    pub(super) fn conflicts(&self, catalog: &Catalog, id: Id) -> bool {
        catalog.get(id).role.kind() != Kind::Item
            && self
                .basket
                .keys()
                .any(|&other| other != id && other.base() == id.base())
    }

    fn valid_order(&self, catalog: &Catalog) -> bool {
        self.basket.iter().all(|(&id, &count)| {
            count > 0
                && self.quotes.get(&id).is_some_and(|q| count <= q.available)
                && !self.conflicts(catalog, id)
        })
    }

    fn select(&mut self, tab: Tab, catalog: &Catalog, id: Id, change: Selection, caps: u32) {
        use Selection::*;
        let Some(q) = self.quotes.get(&id) else {
            return;
        };
        self.short = 0;
        let current = self.basket.get(&id).copied().unwrap_or(0);
        let mut count = match change {
            Remove(n) => current.saturating_sub(n),
            Add(n) => current.saturating_add(n).min(q.available),
        };
        if count > current && tab == Tab::Buy {
            if self.conflicts(catalog, id) {
                return;
            }
            let remaining = (u64::from(caps) * CAP).saturating_sub(self.subtotal());
            let extra = (remaining / q.price).min(u64::from(u32::MAX)) as u32;
            if extra == 0 {
                self.short = (q.price - remaining).div_ceil(CAP) as u32;
            }
            count = count.min(current.saturating_add(extra));
        }
        if count == 0 {
            self.basket.remove(&id);
        } else {
            self.basket.insert(id, count);
        }
    }

    pub(super) fn transact(
        &mut self,
        tab: Tab,
        c: &ItemData,
        bag: &mut Inventory,
        stats: &Vitals,
        now: Duration,
        commands: &mut Commands,
        received: &mut Vec<(Id, u32)>,
        focus: &mut Focus,
    ) -> Result<bool, &'static str> {
        let (catalog, data) = (&*c.catalog, &*c.data);
        // The character can change while a live menu is open. Never charge
        // a different price or silently process only part of a stale basket.
        if self.basket.is_empty()
            || !self.valid_order(catalog)
            || self.basket.iter().any(|(&id, &n)| {
                self.current_quote(tab, id, c, bag, stats)
                    .is_none_or(|live| live.price != self.quotes[&id].price || n > live.available)
            })
        {
            return Ok(false);
        }
        let money = catalog.find(Kind::Item, "money", 0).expect("camp currency");
        let subtotal = self.subtotal();
        let Ok(total) = u32::try_from(tab.round_total(subtotal)) else {
            return Ok(false);
        };
        if tab == Tab::Sell {
            if total > bag.stack_space(money) {
                return Ok(false);
            }
            self.stock.pay_sale(subtotal)?;
            for (&id, &n) in &self.basket {
                let name = data.entry(catalog.get(id)).id.clone();
                let lot = self
                    .stock
                    .goods
                    .entry((Kind::Item, name, 0))
                    .or_insert(Lot {
                        count: 0,
                        condition: 1.,
                        level: 0,
                        barter: 0,
                    });
                lot.count = lot.count.saturating_add(n);
                bag.remove_up_to(id, n);
            }
            bag.add_stack(money, total);
        } else {
            if total > bag.quantity(money)
                || self.basket.iter().any(|(&id, &n)| n > bag.stack_space(id))
            {
                return Ok(false);
            }
            for (&id, &n) in &self.basket {
                let key = c.lot_key(id);
                let lot = self.stock.goods.get_mut(&key).expect("quoted lot");
                crate::play::ItemTaken {
                    owner: self.owner,
                    id,
                    count: n,
                    feet: None,
                }
                .acquire(
                    (catalog, data),
                    (stats, bag),
                    now,
                    focus,
                    crate::play::Acquisition::Purchase(lot.condition),
                )
                .expect("validated vendor item");
                lot.count -= n;
                received.push((id, n));
            }
            bag.remove_up_to(money, total);
            if let Some(till) = &mut self.stock.till {
                *till = till.saturating_add(total);
            }
        }
        self.persist(commands);
        self.clear();
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Definition, Detail};
    use avian2d::prelude::Position;

    fn field_market() -> (App, [OpenTrade; 2]) {
        let game = crate::content::test_game();
        let lang = crate::content::Pack::language(crate::content::TEST_ROOT, "zh").unwrap();
        let mut app = App::new();
        crate::story::load(&mut app, game, &lang).unwrap();
        let region = crate::play::save::install(&mut app, game).unwrap();
        let mut journey = Journey::default();
        let mut room = region.rooms[&region.start].clone();
        let (catalog, data) = game.test_inventory();
        let stats = Vitals::new(data.physiology);
        // Two placements share a pool, with different remaining stock and cash.
        room.region = "random_plant".into();
        room.name = "random_plant/market".into();
        room.objects.truncate(2);
        for (actor, count) in room.objects.iter_mut().zip([2, 3]) {
            actor.kind = crate::room::Kind::Npc;
            actor.interactive = true;
            actor.enabled = true;
            actor.size = [1., 1.];
            actor.id = "vendor".into();
            actor.all_action = "vr".into();
            actor.code = format!("shop{count}");
            let key = format!("{}/{}", room.name, actor.code);
            let stock = journey.campaign.vendors.shops.entry(key).or_default();
            stock.till = Some(100 * count);
            for name in ["pot1", "p32", "s_hsword"] {
                let lot = Lot {
                    count,
                    condition: 1.,
                    level: 0,
                    barter: 0,
                };
                stock.goods.insert((Kind::Item, name.into(), 0), lot);
            }
        }
        app.insert_resource(room)
            .insert_resource(journey)
            .insert_resource(catalog)
            .insert_resource(data)
            .init_resource::<Language>()
            .init_resource::<Bindings>()
            .init_resource::<Time<Virtual>>()
            .init_resource::<StoryState>()
            .init_resource::<Menu>()
            .add_message::<StoryCommand>()
            .add_message::<QuestUpdate>()
            .add_message::<OpenPanel>()
            .add_message::<OpenTrade>()
            .add_message::<OpenReturnRune>()
            .add_systems(Update, scripted_page);
        let world = app.world_mut();
        world.spawn(crate::hud::info::History::default());
        world.spawn((Inventory::default(), stats, Selector::default()));
        let vendors = [0, 1].map(|index| {
            let shop = world.resource::<Room>().objects[index].shop().unwrap();
            OpenTrade(
                world
                    .spawn((crate::play::Prop(index), Position::default()))
                    .id(),
                shop,
                PlayerId::HOST,
            )
        });
        (app, vendors)
    }

    #[test]
    #[ignore = "requires compiled field shops"]
    fn same_named_traders_keep_their_own_stock_and_till() {
        let (mut app, [first, second]) = field_market();
        let world = app.world_mut();
        let potion = world.resource::<Catalog>().grant_id("pot1").unwrap();
        for (request, count) in [(second, 3), (first, 2), (second, 3)] {
            world.write_message(request);
            world.run_schedule(Update);
            let trade = &world.resource::<Menu>().trade;
            assert_eq!(trade.till(), Some(100 * count));
            assert_eq!(trade.quotes[&potion].available, count);
        }
        *world.resource_mut::<Menu>() = default();
        world.write_message(first);
        world.despawn(first.0);
        world.run_schedule(Update);
        assert!(!world.resource::<Menu>().open);
    }

    #[test]
    #[ignore = "requires compiled field shops"]
    fn quest_dialogue_only_closes_the_hosts_trade_window() {
        let (mut app, [mut request, _]) = field_market();
        let world = app.world_mut();
        for owner in [PlayerId::HOST, PlayerId(1)] {
            world.resource_mut::<Menu>().owner = owner;
            request.2 = owner;
            world.write_message(request);
            world.run_schedule(Update);
            assert!(world.resource::<Menu>().open);
            world.write_message(QuestUpdate::Dialogue);
            world.run_schedule(Update);
            assert_eq!(world.resource::<Menu>().open, owner != PlayerId::HOST);
        }
    }

    #[test]
    #[ignore = "requires compiled field shops"]
    fn guest_checks_out_against_personal_stock_until_reopening() {
        let (mut app, [vendor, _]) = field_market();
        let world = app.world_mut();
        world.init_resource::<Time<Real>>();
        world.init_resource::<Messages<crate::play::ItemTaken>>();
        world.init_resource::<Messages<crate::play::Trigger>>();
        let [money, potion, ammo] =
            ["money", "pot1", "p32"].map(|id| world.resource::<Catalog>().grant_id(id).unwrap());
        let stock_key = "random_plant/market/shop2";
        world
            .resource_mut::<Journey>()
            .campaign
            .vendors
            .shops
            .get_mut(stock_key)
            .unwrap()
            .goods
            .get_mut(&(Kind::Item, "p32".into(), 0))
            .unwrap()
            .level = 2;
        let [host, guest] = [PlayerId::HOST, PlayerId(1)].map(|owner| {
            let mut bag = Inventory::default();
            bag.add_stack(money, 10_000);
            let mut stats = Vitals::new(world.resource::<PipData>().physiology);
            if owner != PlayerId::HOST {
                stats.progress.gain(5000);
            }
            world
                .spawn((owner, Player::new(Vec2::ZERO), bag, stats))
                .id()
        });
        assert!(Trade::visit(world, guest, vendor.0, 0.));
        assert_eq!(world.get::<Trade>(guest).unwrap().available(ammo), 2);
        // A moving shopkeeper can leave reach after the player opens a page.
        world.get_mut::<Position>(vendor.0).unwrap().0.x = crate::play::REACH + 1.;
        assert_eq!(Trade::buy(world, guest, potion, 1), Err("info/noAct"));
        assert!(!Trade::visit(world, guest, vendor.0, 0.));
        world.get_mut::<Position>(vendor.0).unwrap().0.x = 0.;
        assert_eq!(
            world.get::<Inventory>(guest).unwrap().quantity(money),
            10_000
        );
        // A teammate may hand over the weapon while the shop is open.
        let plan = world.resource::<Catalog>().grant_id("s_hsword").unwrap();
        assert_eq!(world.get::<Trade>(guest).unwrap().available(plan), 1);
        world.resource_scope(|world, catalog: Mut<Catalog>| {
            let sword = catalog.grant_id("hsword").unwrap();
            world
                .get_mut::<Inventory>(guest)
                .unwrap()
                .take(&catalog, sword, default())
                .unwrap();
        });
        assert_eq!(Trade::buy(world, guest, plan, 1), Ok(0));
        assert_eq!(world.get::<Trade>(guest).unwrap().available(plan), 0);
        assert_eq!(Trade::buy(world, guest, potion, 3), Ok(2));
        assert_eq!(Trade::buy(world, guest, potion, 1), Ok(0));
        assert_eq!(Trade::sell(world, guest, potion, 1), Ok(1));
        assert_eq!(world.get::<Inventory>(guest).unwrap().quantity(potion), 1);
        assert_eq!(
            world.resource::<Journey>().campaign.vendors.shops[stock_key].till,
            Some(200)
        );
        assert!(Trade::visit(world, host, vendor.0, 0.));
        assert_eq!(world.get::<Trade>(host).unwrap().available(ammo), 0);
        assert_eq!(world.get::<Trade>(host).unwrap().available(potion), 2);
        assert_eq!(Trade::buy(world, host, potion, 2), Ok(2));
        assert_eq!(world.get::<Trade>(guest).unwrap().available(potion), 1);
        Trade::close(world, guest);
        assert!(Trade::visit(world, guest, vendor.0, 0.));
        assert_eq!(world.get::<Trade>(guest).unwrap().available(potion), 0);
        assert!(!world.resource::<Time<Virtual>>().is_paused());
        let items = world.resource::<Messages<crate::play::ItemTaken>>();
        let owners = items
            .get_cursor()
            .read(items)
            .map(|i| i.owner)
            .collect::<Vec<_>>();
        assert_eq!(owners, [PlayerId(1), PlayerId::HOST]);
    }

    #[test]
    #[ignore = "requires compiled field shops"]
    fn selecting_valuables_arms_the_same_button_for_checkout() {
        use bevy::ecs::system::SystemState;
        let (mut app, [vendor, _]) = field_market();
        let world = app.world_mut();
        world.write_message(vendor);
        world.run_schedule(Update);
        let mut state = SystemState::<(
            Content,
            ResMut<Menu>,
            crate::LocalActor<(&mut Inventory, &Vitals)>,
        )>::new(world);
        let (c, mut menu, actor) = state.get_mut(world).unwrap();
        let (mut bag, stats) = actor.into_inner();
        let valuable = c
            .catalog
            .entries()
            .find_map(|(id, def)| {
                let item = c.data.entry(def);
                (item.category == "valuables" && item.sell > 0.).then_some(id)
            })
            .unwrap();
        bag.add_stack(valuable, 2);
        bag.add_stack(c.catalog.grant_id("pot1").unwrap(), 1);
        menu.trade.tab = Tab::Sell;
        let [x, y, w, h] = c.data.layout["ok"];
        menu.cursor = Some(vec2(x + w * 0.5, y + h * 0.5));
        menu.refresh(&c, &bag, stats);
        assert!(menu.hover == Target::SelectValuables);
        menu.select_valuables(&c);
        assert_eq!(menu.trade.basket, BTreeMap::from([(valuable, 2)]));
        assert_eq!(bag.quantity(valuable), 2);
        assert!(menu.hover == Target::Transaction);
    }

    #[test]
    #[ignore = "requires compiled field shops"]
    fn checkout_rejects_partial_credit_or_delivery_before_transferring_anything() {
        use bevy::ecs::system::SystemState;
        let (mut app, [vendor, _]) = field_market();
        let world = app.world_mut();
        world.write_message(vendor);
        world.run_schedule(Update);
        let mut trade = world.remove_resource::<Menu>().unwrap().trade;
        let mut state = SystemState::<(
            Content,
            Commands,
            crate::LocalActor<(&mut Inventory, &Vitals)>,
        )>::new(world);
        let (c, mut commands, actor) = state.get_mut(world).unwrap();
        let (mut bag, stats) = actor.into_inner();
        let [money, potion, ammo, plan, sword] = ["money", "pot1", "p32", "s_hsword", "hsword"]
            .map(|key| c.catalog.grant_id(key).unwrap());
        let mut focus = Focus::default();
        let mut checkout = |trade: &mut Trade, bag: &mut Inventory| {
            let mut received = Vec::new();
            trade
                .transact(
                    trade.tab,
                    &c,
                    bag,
                    stats,
                    default(),
                    &mut commands,
                    &mut received,
                    &mut focus,
                )
                .unwrap();
            received
        };
        bag.add_stack(money, u32::MAX);
        bag.add_stack(potion, u32::MAX);
        bag.set_stored(potion, 5);
        let caps = bag.quantity(money);
        let held = bag.quantity(potion);
        // A price displayed before a barter change needs a fresh confirmation.
        trade.basket.insert(ammo, 1);
        trade.quotes.get_mut(&ammo).unwrap().price += CAP;
        assert!(checkout(&mut trade, &mut bag).is_empty());
        trade.refresh(&c, &bag, stats, &mut Vec::new());
        trade.basket.extend([(ammo, 1), (potion, 1)]);
        assert!(checkout(&mut trade, &mut bag).is_empty());
        assert_eq!((bag.quantity(money), bag.quantity(ammo)), (caps, 0));

        // A plan is sold singly even if the shop holds several copies.
        // Receiving its weapon after selecting it invalidates the whole order.
        trade.clear();
        trade.select(trade.tab, &c.catalog, plan, Selection::Add(u32::MAX), caps);
        assert_eq!(trade.basket[&plan], 1);
        trade.basket.insert(ammo, 1);
        bag.take(&c.catalog, sword, default()).unwrap();
        assert!(checkout(&mut trade, &mut bag).is_empty());
        assert_eq!(
            (bag.quantity(money), bag.quantity(ammo), bag.quantity(plan)),
            (caps, 0, 0)
        );
        trade.refresh(&c, &bag, stats, &mut Vec::new());
        assert!(!trade.quotes.contains_key(&plan));

        trade.clear();
        trade.tab = Tab::Sell;
        trade.refresh(&c, &bag, stats, &mut Vec::new());
        trade.basket.insert(potion, 1);
        checkout(&mut trade, &mut bag);
        assert_eq!((bag.quantity(potion), trade.till()), (held, Some(200)));
        let price = trade.total() as u32;
        bag.remove_up_to(money, price);
        checkout(&mut trade, &mut bag);
        assert_eq!(
            (bag.quantity(potion), bag.quantity(money)),
            (held - 1, caps)
        );
        state.apply(world);
    }

    #[test]
    fn restock_rounds_only_fractional_units_up() {
        assert_eq!(refill_limit(25., 1.2), 30);
        assert_eq!(refill_limit(100., 2. + 0.4), 240);
        assert_eq!(refill_limit(6.3, 1.), 7);
        assert_eq!(refill_limit(6.3, 2.), 13);
    }

    #[test]
    #[ignore = "requires compiled 1.04 vendor data"]
    fn carrying_capacity_goods_require_limited_weight_and_stay_sold() {
        let data = &crate::content::PIP;
        let journey = Journey::default();
        for (vendor, item) in [
            ("vendor_weapon", "bag1"),
            ("vendor_sr", "bag2"),
            ("vendor_mage", "potion_consc"),
            ("vendor_zebr", "potion_consc"),
        ] {
            let selected = data
                .vendors
                .iter()
                .find(|o| o.vendor == vendor && o.id == item)
                .unwrap();
            assert_eq!(selected.level, 12);
            assert!(!selected.unlocked(false, &journey));
            assert!(selected.unlocked(true, &journey));
            let key = (selected.kind, selected.id.clone(), selected.variant);
            let mut stock = Stock::default();
            stock.supply(&[selected], None);
            assert_eq!(stock.goods[&key].count, 1);
            stock.goods.get_mut(&key).unwrap().count = 0;
            stock.supply(&[selected], Some(1.));
            assert_eq!(stock.goods[&key].count, 0);
        }
    }

    #[test]
    #[ignore = "requires compiled 1.04 item bonuses"]
    fn paused_transfers_update_capacity_without_resetting_stats_on_every_edit() {
        let (catalog, data) = crate::content::test_game().test_inventory();
        let pack = catalog.find(Kind::Item, "bag1", 0).unwrap();
        let caps = catalog.find(Kind::Item, "money", 0).unwrap();
        let rifle = catalog.find(Kind::Weapon, "zebr", 0).unwrap();
        let ammo = catalog.find(Kind::Item, "p556", 0).unwrap();
        let mut bag = Inventory::default();
        bag.take(&catalog, rifle, default()).unwrap();
        let mut stats = Vitals::new(data.physiology);
        stats.recalculate(&data);
        let base = stats.limits()[3];
        let mut world = World::new();
        world.insert_resource(catalog);
        world.insert_resource(data);
        let player = world.spawn((bag, stats)).id();
        let mut schedule = Schedule::default();
        schedule.add_systems((crate::magazine::initialize, crate::play::health::carried));
        world
            .get_mut::<Inventory>(player)
            .unwrap()
            .add_stack(pack, 1);
        schedule.run(&mut world);
        let bag = world.get::<Inventory>(player).unwrap();
        assert_eq!((bag.selected_ammo(), bag.loaded(rifle)), (Some(ammo), 0));
        assert_eq!(
            world.get::<Vitals>(player).unwrap().limits()[3],
            base + 500.
        );
        world.clear_trackers();
        world
            .get_mut::<Inventory>(player)
            .unwrap()
            .add_stack(caps, 1);
        schedule.run(&mut world);
        assert!(
            !world
                .entity(player)
                .get_ref::<Vitals>()
                .unwrap()
                .is_changed()
        );
        world
            .get_mut::<Inventory>(player)
            .unwrap()
            .consume_one(pack);
        schedule.run(&mut world);
        assert_eq!(world.get::<Vitals>(player).unwrap().limits()[3], base);
    }

    #[test]
    fn field_trader_checks_cash_before_sale_but_does_not_save_the_till() {
        let mut stock = Stock {
            till: Some(4),
            ..default()
        };
        assert_eq!(stock.pay_sale(4 * CAP + 1), Err("info/noSell"));
        assert_eq!(stock.till, Some(4));
        stock.pay_sale(3 * CAP + 1).unwrap();
        assert_eq!(stock.till, Some(0));

        let saved = postcard::to_allocvec(&stock).unwrap();
        let mut loaded: Stock = postcard::from_bytes(&saved).unwrap();
        assert_eq!(loaded.till, None);
        loaded.pay_sale(4 * CAP + 1).unwrap();
    }

    #[test]
    fn basket_clicks_apply_the_same_steps_in_both_directions() {
        let catalog = Catalog::fixture(&[("ammo", Role::Stack)]);
        let ammo = catalog.find(Kind::Item, "ammo", 0).unwrap();
        for tab in [Tab::Buy, Tab::Sell] {
            let mut trade = Trade { tab, ..default() };
            trade.quotes.insert(ammo, Quote::new(150, 1., 1.));
            let mut click = |button, ctrl, shift| {
                let change = Selection::click(button, ctrl, shift);
                trade.select(tab, &catalog, ammo, change, 125);
                trade.basket.get(&ammo).copied()
            };
            use MouseButton::{Left, Right};
            assert_eq!(click(Left, false, false), Some(1));
            assert_eq!(click(Left, true, false), Some(11));
            assert_eq!(click(Left, true, true), Some(111));
            assert_eq!(click(Right, true, false), Some(101));
            assert_eq!(click(Right, true, true), Some(1));
            assert_eq!(click(Right, false, false), None);
            let max = if tab == Tab::Buy { 125 } else { 150 };
            assert_eq!(click(Left, false, true), Some(max));
            assert_eq!(click(Right, false, true), None);
        }
    }

    #[test]
    fn variants_share_one_order_slot_but_stacks_do_not() {
        let row = |role, variant| Definition {
            name: "sample".into(),
            variant,
            role,
            alicorn_only: false,
            detail: Detail::Hidden,
        };
        let catalog = Catalog::build(vec![
            row(Role::Equipment, 0),
            row(Role::Equipment, 1),
            row(Role::Stack, 0),
        ])
        .unwrap();
        let base = catalog.find(Kind::Weapon, "sample", 0).unwrap();
        let upgraded = catalog.find(Kind::Weapon, "sample", 1).unwrap();
        let stack = catalog.find(Kind::Item, "sample", 0).unwrap();
        for (first, other) in [(base, upgraded), (upgraded, base)] {
            let mut trade = Trade::default();
            for id in [first, other] {
                trade.quotes.insert(id, Quote::new(1, 5., 1.));
            }
            trade.quotes.insert(stack, Quote::new(10, 0.7, 1.));
            trade.select(Tab::Buy, &catalog, first, Selection::Add(1), 12);
            trade.select(Tab::Buy, &catalog, other, Selection::Add(u32::MAX), 12);
            assert!(!trade.basket.contains_key(&other));
            trade.select(Tab::Buy, &catalog, stack, Selection::Add(u32::MAX), 12);
            assert_eq!(trade.total(), 12);
            assert!(trade.valid_order(&catalog));
            // The checkout guard also rejects a stale or malformed selection.
            trade.basket.insert(other, 1);
            assert!(!trade.valid_order(&catalog));
            trade.select(Tab::Buy, &catalog, first, Selection::Remove(1), 12);
            assert!(trade.valid_order(&catalog));
        }
    }
}
