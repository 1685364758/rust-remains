//! The authority can open a shop for a player without a window or a menu.
//! Reopening discards the visitor's local copy and reads today's stock.
use super::*;
use crate::play::{ItemTaken, Prop, Trigger};

impl Trade {
    /// The host supplies the barter level used to roll an unvisited field shop.
    /// Prices, personal limits and payment always use the actual visitor.
    pub fn visit(world: &mut World, player: Entity, vendor: Entity, host_barter: f32) -> bool {
        world
            .run_system_cached_with(visit, (player, vendor, host_barter))
            .unwrap()
    }

    pub fn close(world: &mut World, player: Entity) {
        world.entity_mut(player).remove::<Trade>();
    }

    pub fn available(&self, id: Id) -> u32 {
        self.quotes.get(&id).map_or(0, |q| q.available)
    }

    pub fn buy(world: &mut World, player: Entity, id: Id, count: u32) -> Result<u32, &'static str> {
        world
            .run_system_cached_with(order, (player, Tab::Buy, id, count))
            .unwrap()
    }

    pub fn sell(
        world: &mut World,
        player: Entity,
        id: Id,
        count: u32,
    ) -> Result<u32, &'static str> {
        world
            .run_system_cached_with(order, (player, Tab::Sell, id, count))
            .unwrap()
    }
}

fn visit(
    In((player, vendor, host_barter)): In<(Entity, Entity, f32)>,
    mut commands: Commands,
    players: Query<(&PlayerId, &Inventory, &Vitals)>,
    vendors: Query<&Prop>,
    c: ItemData,
) -> bool {
    let (Ok((&owner, bag, stats)), Ok(prop)) = (players.get(player), vendors.get(vendor)) else {
        return false;
    };
    let actor = &c.room.objects[prop.0];
    let Some(shop) = actor.shop() else {
        return false;
    };
    let mut trade = Trade::default();
    if stats.health <= 0.
        || shop.retail.is_empty()
        || !trade.open(actor, shop, &c, (owner, host_barter), &mut commands)
    {
        return false;
    }
    trade.source = Some(vendor);
    trade.quote(Tab::Buy, &c, bag, stats);
    commands.entity(player).insert(trade);
    true
}

fn order(
    In((player, tab, id, count)): In<(Entity, Tab, Id, u32)>,
    mut commands: Commands,
    mut players: Query<(&mut Trade, &mut Inventory, &Vitals, &mut Focus)>,
    vendors: Query<(), With<Prop>>,
    c: ItemData,
    clock: Res<Time<Real>>,
    items: MessageWriter<ItemTaken>,
    triggers: MessageWriter<Trigger>,
) -> Result<u32, &'static str> {
    let (mut trade, mut bag, stats, mut focus) =
        players.get_mut(player).map_err(|_| "info/noAct")?;
    if stats.health <= 0. || !trade.source.is_some_and(|vendor| vendors.contains(vendor)) {
        return Err("info/noAct");
    }
    let quote = if tab == Tab::Sell {
        Quote::sale(c.entry(id), bag.quantity(id))
    } else {
        trade
            .stock
            .goods
            .get(&c.lot_key(id))
            .and_then(|lot| lot.quote(&trade.offers_key, id, &c, &bag, stats))
    };
    if let Some(q) = quote {
        trade.quotes.insert(id, q);
        let caps = c.count(&bag, "money");
        trade.select(tab, &c.catalog, id, Selection::Add(count), caps);
    }
    let quantity = trade.basket.get(&id).copied().unwrap_or(0);
    let mut received = Vec::new();
    let result = trade.transact(
        tab,
        &c,
        &mut bag,
        stats,
        clock.elapsed(),
        &mut commands,
        &mut received,
        &mut focus,
    );
    trade.clear();
    // Buying a weapon can also remove the matching plans and variants.
    trade.quote(Tab::Buy, &c, &bag, stats);
    let tables = (&*c.catalog, &*c.data);
    work::report_items(trade.owner, received, tables, items, triggers);
    Ok(if result? { quantity } else { 0 })
}
