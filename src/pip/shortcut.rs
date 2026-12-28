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
struct Equip(Id, ItemUse);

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
    mut quick: Single<&mut QuickSlot>,
) {
    for pickup in pickups.read() {
        if c.entry(pickup.id).refresh_quick {
            quick.pickup(&items, pickup.id, time.elapsed_secs_f64());
        }
    }
}

fn equip(
    mut events: MessageReader<Equip>,
    story: Res<StoryState>,
    mut focus: ResMut<Focus>,
    mut io: Interaction,
    c: Content,
    actor: Single<(&Player, &mut Inventory, &mut Vitals)>,
) {
    let (player, mut bag, mut stats) = actor.into_inner();
    for &Equip(id, action) in events.read() {
        if !story.input_blocked() {
            io.activate(&c, (id, action), player, &mut bag, &mut stats, &mut focus);
        }
    }
}

#[derive(SystemParam)]
struct Shortcuts<'w, 's> {
    events: MessageReader<'w, 's, UseShortcut>,
    equipment: MessageWriter<'w, Equip>,
    controls: Res<'w, Controls>,
    items: Res<'w, QuickItems>,
    selector: ResMut<'w, selector::Selector>,
}

fn use_shortcut(
    input: Shortcuts,
    story: Res<StoryState>,
    mut sats: ResMut<Sats>,
    mut focus: ResMut<Focus>,
    mut io: Interaction,
    c: Content,
    mut actor: Single<(&Player, &mut Inventory, &mut Vitals, &mut QuickSlot)>,
) {
    let Shortcuts {
        mut events,
        mut equipment,
        controls,
        items,
        mut selector,
    } = input;
    let (player, bag, stats, quick) = &mut *actor;
    let now = io.real.elapsed_secs_f64();
    if quick.is_added() && quick.selected(&items).is_none() {
        quick.cycle(&items, bag, false, now);
    }
    if story.input_blocked()
        || player.cover_blocks_actions(&controls)
        || bag.rat_form()
        || stats.health <= 0.
    {
        selector.close();
        events.clear();
        return;
    }
    for UseShortcut(slot) in events.read() {
        selector.close();
        let Some(id) = bag.slot(*slot) else { continue };
        // Inventory::slot already resolves a bound spell book to its cast.
        let (id, action) = c.data.item_use(&c.catalog, id, Ordinary);
        if matches!(action, ItemUse::Weapon(_) | ItemUse::Paint) {
            // A simultaneous trigger spends its click cancelling the queue
            // in Aim::primary_input, before changeWeapon in UnitPlayer.control.
            // Otherwise cancel now so actions cannot fire the next order.
            if !controls.attacking() && sats.queued() > 0 {
                sats.clear();
            }
            equipment.write(Equip(id, action));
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
