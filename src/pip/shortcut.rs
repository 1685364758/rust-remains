//! UnitPlayer.control uses medicine before locomotion. A weapon selected
//! by a number key replaces the hand only after the current attack.
use super::*;
use crate::{
    inventory::quick::{QuickItems, QuickSlot},
    play::{DispatchShortcuts, ItemTaken, UseItems, UseShortcut, sats::Sats},
    story::StoryStep,
};
use SelectionSource::Ordinary;
use status::Remedy;

#[derive(Message)]
struct Equip(Entity, Id, ItemUse);

pub(super) fn install(app: &mut App) {
    app.add_message::<Equip>().add_systems(
        FixedUpdate,
        (
            use_shortcut.after(DispatchShortcuts).in_set(UseItems),
            equip
                .after(StoryStep)
                .after(UseItems)
                .run_if(on_message::<Equip>),
            pickup.after(StoryStep).run_if(on_message::<ItemTaken>),
        ),
    );
}

fn pickup(
    mut pickups: MessageReader<ItemTaken>,
    c: Content,
    items: Res<QuickItems>,
    time: Res<Time<Real>>,
    mut players: Query<(&crate::play::PlayerId, &mut QuickSlot)>,
) {
    for pickup in pickups.read() {
        if c.entry(pickup.id).refresh_quick
            && let Some((_, mut quick)) = players.iter_mut().find(|(id, _)| **id == pickup.owner)
        {
            quick.pickup(&items, pickup.id, time.elapsed_secs_f64());
        }
    }
}

fn equip(
    mut events: MessageReader<Equip>,
    story: Res<StoryState>,
    mut io: Interaction,
    c: Content,
    mut players: Query<(&Player, &mut Inventory, &mut Vitals, &mut Focus, &mut Sats)>,
) {
    for &Equip(actor, id, action) in events.read() {
        if !story.input_blocked()
            && let Ok((player, mut bag, mut stats, mut focus, mut sats)) = players.get_mut(actor)
            && let Activation::Painted =
                io.activate(&c, (id, action), player, &mut bag, &mut stats, &mut focus)
            && sats.queued() > 0
        {
            sats.clear();
        }
    }
}

#[derive(SystemParam)]
struct Shortcuts<'w, 's> {
    events: MessageReader<'w, 's, UseShortcut>,
    equipment: MessageWriter<'w, Equip>,
    items: Res<'w, QuickItems>,
}

fn use_shortcut(
    input: Shortcuts,
    story: Res<StoryState>,
    mut io: Interaction,
    c: Content,
    mut actors: Query<(
        Entity,
        Has<crate::input::Streamed>,
        &mut Selector,
        &Controls,
        &Player,
        &mut Inventory,
        &mut Vitals,
        &mut QuickSlot,
        &mut Sats,
        &mut Focus,
    )>,
) {
    let Shortcuts {
        mut events,
        mut equipment,
        items,
    } = input;
    let taps = events
        .read()
        .copied()
        .collect::<smallvec::SmallVec<[_; 2]>>();
    for (
        actor,
        streamed,
        mut selector,
        controls,
        player,
        mut bag,
        mut stats,
        mut quick,
        mut sats,
        mut focus,
    ) in &mut actors
    {
        let (bag, stats) = (&mut bag, &mut stats);
        let now = io.real.elapsed_secs_f64();
        if quick.is_added() && quick.selected(&items).is_none() {
            quick.cycle(&items, bag, false, now);
        }
        if story.input_blocked()
            || player.cover_blocks_actions(controls)
            || bag.rat_form()
            || stats.health <= 0.
        {
            selector.close();
            continue;
        }
        for &UseShortcut(slot, owner) in &taps {
            if owner != actor {
                continue;
            }
            selector.close();
            let Some(id) = bag.slot(slot) else { continue };
            // Inventory::slot already resolves a bound spell book to its cast.
            let (id, action) = c.data.item_use(&c.catalog, id, Ordinary);
            if matches!(action, ItemUse::Weapon(_) | ItemUse::Paint) {
                // A simultaneous trigger spends its click cancelling the queue
                // in Aim::primary_input, before changeWeapon in UnitPlayer.control.
                // Otherwise cancel now so actions cannot fire the next order.
                if !controls.attacking() && sats.queued() > 0 {
                    sats.clear();
                }
                equipment.write(Equip(actor, id, action));
            } else if streamed
                && matches!(
                    action,
                    ItemUse::ReturnRune | ItemUse::Station(_) | ItemUse::Read | ItemUse::Rollup
                )
            {
                // The factory session has no campaign screens to confirm these actions.
                continue;
            } else if let Activation::ConfirmReturn =
                io.activate(&c, (id, action), player, bag, stats, &mut focus)
            {
                io.commands.write_message(OpenReturnRune(id));
            }
        }
        let next = controls.pressed(Action::ItemNext);
        if next || controls.pressed(Action::ItemPrevious) {
            quick.cycle(&items, bag, !next, now);
        }
        if controls.pressed(Action::UseItem)
            && let Some(id) = quick.request(&items, bag, now)
        {
            let request = c.data.item_use(&c.catalog, id, Ordinary);
            io.activate(&c, request, player, bag, stats, &mut focus);
        }
        // UnitPlayer.control checks both quick actions independently of slots.
        for (action, remedy) in [
            (Action::QuickHeal, Remedy::Health),
            (Action::QuickMana, Remedy::Mana),
        ] {
            if controls.pressed(action) {
                io.treat(&c, remedy, (player, bag, stats), &mut focus);
            }
        }
        if bag.is_changed() && quick.spent(&items, bag) {
            quick.cycle(&items, bag, false, now);
        }
    }
}
