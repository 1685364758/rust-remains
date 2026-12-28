//! Inventory counters use the same reference clock as the character controller.
//! Menu actions can queue a change while only the fixed schedule transfers items.
use crate::{
    catalog::{Catalog, Id, Kind},
    input::{Action, ApplyControls, Controls},
    inventory::{Inventory, advance_switches},
    pip_data::{Entry, PipData},
    play::{AttackStep, Cue, Focus, SpatialCue, ranged::Aim},
    room::REFERENCE_HZ,
};
use bevy::prelude::*;
use std::collections::BTreeMap;

pub(crate) struct MagazinePlugin;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MagazineStep;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttackError {
    Busy,
    Reloading,
    Empty,
    Disabled,
    Broken,
    Misfire,
    Jammed,
}

pub(crate) enum FirePhase {
    Pull(f32),
    FollowUp(f32),
}

impl Plugin for MagazinePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostStartup, initialize)
            // Settle pickups before a following frame can open a paused menu.
            .add_systems(FixedPostUpdate, initialize)
            .add_systems(
                FixedUpdate,
                (
                    sync_held
                        .in_set(MagazineStep)
                        .after(ApplyControls)
                        .after(advance_switches),
                    // UnitPlayer.control checks attack before processing R.
                    tick.after(MagazineStep).after(AttackStep),
                ),
            )
            .add_systems(Update, feedback);
    }
}

#[derive(Debug, Clone, Copy)]
struct Counter {
    ammo: Id,
    amount: u32,
    charge: f32,
    jammed: bool,
}

#[derive(Debug, Clone)]
struct Reload {
    gear: Id,
    target: Id,
    duration: f32,
    elapsed: f32,
}

impl Reload {
    const TAIL: f32 = 10.;

    fn transfer(&self) -> f32 {
        self.duration - Self::TAIL
    }
}

#[derive(Debug, Default, Clone)]
struct ReloadKey {
    frames: f32,
    released: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum ReloadAction {
    Load,
    Unload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WeaponCue {
    Reload(Id),
    Failure(Id),
}

impl ReloadKey {
    fn step(&mut self, controls: &Controls, ticks: f32) -> Option<ReloadAction> {
        // UnitPlayer.control returns before checking R during a cover
        // turn. Weapon.actions still advances a reload already in progress.
        if controls.suppressed() {
            return None;
        }
        let held = controls.held(Action::Reload);
        let pressed = controls.pressed(Action::Reload);
        let released = std::mem::take(&mut self.released);
        // attackForever ends an existing gesture through the key-up branch.
        // Losing focus clears input without generating a release.
        let tap = self.frames < 10.
            && (self.frames > 0. || pressed)
            && (controls.released(Action::Reload)
                || !held && (released || controls.compulsion.is_some()));
        if pressed || !held {
            self.frames = 0.;
        }
        if held && self.frames < 30. {
            self.frames += ticks;
            if self.frames >= 30. {
                return Some(ReloadAction::Unload);
            }
        }
        tap.then_some(ReloadAction::Load)
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Magazines {
    counters: BTreeMap<Id, Counter>,
    pending: Vec<(Id, Option<Id>)>,
    cooldown: f32,
    // Only the hand that started recovery can keep the other hands busy.
    firing: Option<Id>,
    change: Option<Reload>,
    choice: Option<(Id, Id)>,
    key: ReloadKey,
    cues: Vec<WeaponCue>,
    notice: Option<(&'static str, Option<Id>)>,
}

impl Magazines {
    fn recover(&mut self, gear: Id, frames: f32) {
        // Carry the boundary crossing only into an immediate repeat. Rounding
        // every source frame up to five fixed ticks slows a sustained action.
        self.cooldown = (frames + self.cooldown.min(0.)).max(0.);
        self.firing = (self.cooldown > 0.).then_some(gear);
    }

    fn advance_recovery(&mut self, ticks: f32) -> f32 {
        if self.cooldown > 0. {
            self.cooldown -= ticks;
            if self.cooldown <= 0. {
                self.firing = None;
            }
            (-self.cooldown).max(0.)
        } else {
            self.cooldown = 0.;
            ticks
        }
    }

    // Catalog ids alone do not encode a capacity. Resolve settings when the
    // compiled PipData is available, once per newly acquired instance.
    pub(crate) fn register(&mut self, id: Id, previous: Option<Id>) {
        // An upgrade keeps the same weapon and ammunition family. A pending
        // choice or reload must follow the variant without restarting it.
        if let Some(old) = previous {
            if let Some((gear, _)) = &mut self.choice
                && *gear == old
            {
                *gear = id;
            }
            if let Some(reload) = &mut self.change
                && reload.gear == old
            {
                reload.gear = id;
            }
        }
        self.pending.push((id, previous));
    }
}

#[cfg(feature = "client")]
pub(crate) mod save {
    use super::*;
    use crate::{catalog::Role, inventory::ItemKey};
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Serialize, Deserialize)]
    pub(crate) struct LoadSave {
        pub ammo: ItemKey,
        pub amount: u32,
    }

    impl Magazines {
        pub(crate) fn save_load(&self, catalog: &Catalog, mut id: Id) -> Option<LoadSave> {
            // A pickup can precede FixedPostUpdate. An upgrade still has its
            // counter under the previous variant until initialize runs.
            for &(new, previous) in self.pending.iter().rev() {
                if new == id {
                    id = previous?;
                }
            }
            self.counters.get(&id).map(|counter| LoadSave {
                ammo: ItemKey::new(catalog, counter.ammo),
                amount: counter.amount,
            })
        }

        pub(crate) fn restore_load(
            &mut self,
            catalog: &Catalog,
            data: &PipData,
            id: Id,
            saved: Option<LoadSave>,
        ) -> Result<(), String> {
            let def = catalog.get(id);
            let entry = data.entry(def);
            let uses_ammo =
                def.role == Role::Equipment && catalog.find(Kind::Item, &entry.ammo, 0).is_some();
            let Some(load) = saved else {
                if uses_ammo {
                    self.register(id, None);
                }
                return Ok(());
            };
            let ammo = load.ammo.resolve(catalog, data)?;
            let item = catalog.get(ammo);
            if !uses_ammo
                || item.role.kind() != Kind::Item
                || data.entry(item).base != entry.ammo
                || load.amount > entry.magazine(def.variant).capacity
            {
                return Err(format!("invalid ammunition for {}", def.name));
            }
            self.counters.insert(
                id,
                Counter {
                    ammo,
                    amount: load.amount,
                    charge: 0.,
                    jammed: false,
                },
            );
            Ok(())
        }
    }
}

impl Inventory {
    /// A new workshop weapon includes a full magazine. Upgrades retain
    /// the existing counter and ordinary pickups use loose ammunition.
    #[cfg(feature = "client")]
    pub(crate) fn load_crafted_weapon(&mut self, catalog: &Catalog, data: &PipData, id: Id) {
        self.initialize_counters(catalog, data);
        if let Some(counter) = self.magazines.counters.get_mut(&id) {
            let def = catalog.get(id);
            counter.amount = data.entry(def).magazine(def.variant).capacity;
        }
    }

    fn initialize_counters(&mut self, catalog: &Catalog, data: &PipData) {
        for (id, previous) in self.magazines.pending.drain(..) {
            let def = catalog.get(id);
            let entry = data.entry(def);
            let Some(ammo) = catalog.find(Kind::Item, &entry.ammo, 0) else {
                continue;
            };
            let capacity = entry.magazine(def.variant).capacity;
            let mut counter = previous
                .and_then(|old| self.magazines.counters.remove(&old))
                .unwrap_or(Counter {
                    ammo,
                    amount: 0,
                    charge: 0.,
                    jammed: false,
                });
            if entry.charge_ticks > 0 {
                counter.amount = capacity;
            }
            self.magazines.counters.insert(id, counter);
        }
    }

    pub(crate) fn attack_cooldown(&self) -> f32 {
        self.magazines.cooldown.max(0.)
    }

    // Weapon.actions keeps t_attack running even when shoot has no round
    // left. The last live shot already paid for its own interval.
    pub(crate) fn finish_empty_burst(&mut self, left: std::num::NonZeroU8, rapid: f32) {
        self.magazines.cooldown += (f32::from(left.get()) + 1.) * rapid;
    }

    pub(crate) fn firing_weapon(&self) -> Option<Id> {
        self.magazines.firing
    }

    // Weapon.setNull cancels work, keeping any transfer already completed.
    pub(crate) fn reset_action(&mut self) {
        self.magazines.choice = None;
        self.magazines.change = None;
        self.magazines.cooldown = 0.;
        self.magazines.firing = None;
    }

    // Unit.teleport calls setNull on the main weapon, not on G and T.
    pub(crate) fn reset_primary(&mut self) {
        if self
            .firing_weapon()
            .is_none_or(|id| self.held() == Some(id))
        {
            self.reset_action();
        } else {
            self.magazines.change = None;
        }
    }

    fn sync_recovery(&mut self, attached: bool) {
        let held = self.held();
        if self
            .magazines
            .change
            .as_ref()
            .is_some_and(|c| Some(c.gear) != held)
        {
            self.magazines.change = None;
        }
        if let Some(id) = self.firing_weapon() {
            // changeWeaponNow sets the newly attached weapon to idle. The
            // previous weapon continues ticking only if still on a quick hand.
            let primary = held == Some(id);
            if primary && attached
                || !primary && ![self.slot(29), self.slot(30)].contains(&Some(id))
            {
                self.magazines.cooldown = 0.;
                self.magazines.firing = None;
            }
        }
    }

    /// WThrow pays from the carried stack, keeping the selected slot
    /// after the last use. The trigger, not the stack, knows if this was
    /// a primary throw or a shortcut during a switch.
    pub(crate) fn try_toss(
        &mut self,
        gear: Id,
        item: Id,
        rapid: f32,
        train: bool,
    ) -> Result<(), AttackError> {
        if self.magazines.change.is_some() || self.attack_cooldown() > 0. {
            return Err(AttackError::Busy);
        }
        if self.quantity(item) == 0 {
            return Err(AttackError::Empty);
        }
        if !train {
            self.consume_one(item);
        }
        self.magazines.recover(gear, rapid);
        Ok(())
    }

    /// WMagic uses a resource cost instead of an ammunition counter.
    pub(crate) fn reserve_cast(&mut self, gear: Id, rapid: f32) -> Result<(), AttackError> {
        // The caller checks switching on primary casts only. Both shortcut
        // slots still share the weapon's reload and attack clocks.
        if self.magazines.change.is_some() || self.attack_cooldown() > 0. {
            return Err(AttackError::Busy);
        }
        self.magazines.recover(gear, rapid);
        Ok(())
    }

    pub(crate) fn check_condition(&mut self, gear: Id) -> Result<(), AttackError> {
        if self.held() != Some(gear) || self.is_switching() {
            return Err(AttackError::Busy);
        }
        if self.durability(gear) == Some(0.) {
            self.magazines.notice = Some(("info/brokenWeapon", Some(gear)));
            return Err(AttackError::Broken);
        }
        Ok(())
    }

    /// One attempt at the emission point. Only Ok spends a unit of condition
    /// and the configured stock cost. The caller owns input repeat and visuals.
    pub(crate) fn try_attack(
        &mut self,
        catalog: &Catalog,
        data: &PipData,
        gear: Id,
        phase: FirePhase,
        training: bool,
        bonuses: &crate::progression::Bonuses,
    ) -> Result<(), AttackError> {
        self.pay_round(catalog, data, gear, phase, training, Some(bonuses))?;
        self.wear(catalog, data, gear, 1, training);
        Ok(())
    }

    // WClub spends power once at the start, then uses that cell's modifiers
    // for the entire stroke. Only contacts wear the tool.
    pub(crate) fn spend_charge<'a>(
        &mut self,
        catalog: &Catalog,
        data: &'a PipData,
        gear: Id,
        cooldown: f32,
        training: bool,
    ) -> Result<&'a Entry, AttackError> {
        let ammo = self.pay_round(
            catalog,
            data,
            gear,
            FirePhase::Pull(cooldown),
            training,
            None,
        )?;
        Ok(data.entry(catalog.get(ammo)))
    }

    fn pay_round(
        &mut self,
        catalog: &Catalog,
        data: &PipData,
        gear: Id,
        phase: FirePhase,
        training: bool,
        firearm: Option<&crate::progression::Bonuses>,
    ) -> Result<Id, AttackError> {
        // Weapon.actions finishes dkol while the barrel is still attached.
        // A requested reload waits for the last shot's recovery.
        let cooldown = match phase {
            FirePhase::Pull(ticks) => {
                self.check_condition(gear)?;
                if self.magazines.change.is_some() {
                    return Err(AttackError::Busy);
                }
                ticks
            }
            FirePhase::FollowUp(ticks) if self.held() == Some(gear) => ticks,
            FirePhase::FollowUp(_) => return Err(AttackError::Busy),
        };
        self.initialize_counters(catalog, data);
        let def = catalog.get(gear);
        let entry = data.entry(def);
        let Some(counter) = self.magazines.counters.get(&gear).copied() else {
            self.magazines.notice = Some(("info/disWeapon", None));
            return Err(AttackError::Disabled);
        };
        let cost = entry.magazine(def.variant).cost;
        // Weapon.attack checks stock first. An empty click requests a reload
        // even during recovery. With stock left, a held click stays live.
        if counter.amount < cost {
            return Err(if self.reload(catalog, data, None) {
                AttackError::Reloading
            } else {
                AttackError::Empty
            });
        }
        if counter.jammed && firearm.is_some() {
            let info = if entry.circuit {
                "info/weaponCircuit"
            } else {
                "info/weaponJammed"
            };
            self.magazines.notice = Some((info, None));
            self.magazines.cues.push(WeaponCue::Failure(gear));
            self.reload(catalog, data, None);
            return Err(AttackError::Jammed);
        }
        if self.attack_cooldown() > 0. {
            return Err(AttackError::Busy);
        }

        self.magazines.recover(gear, cooldown);
        if let Some(bonuses) = firearm {
            self.check_ignition(catalog, data, gear, bonuses.value("jammedMult", 1.))?;
            // Weapon.shoot uses the base class even with special ammunition.
            // A recycled round still wears the gun.
            if matches!(entry.ammo.as_str(), "batt" | "energ" | "crystal") {
                let recycle = bonuses.value("recyc", 0.);
                if recycle > 0. && fastrand::f32() < recycle {
                    return Ok(counter.ammo);
                }
            }
        }
        let active = self
            .magazines
            .counters
            .get_mut(&gear)
            .expect("active counter");
        active.jammed = false;
        active.amount -= cost;
        if training && entry.uses_reserves() {
            self.add_stack(counter.ammo, cost);
        }
        // Weapon.attack calls initReload on a single-shot weapon before
        // shoot spends the round. Its full holder rejects that request.
        Ok(counter.ammo)
    }

    // Weapon.shoot uses one roll below half condition. A persistent
    // fault is reported on the next attempt, a transient one immediately.
    fn check_ignition(
        &mut self,
        catalog: &Catalog,
        data: &PipData,
        gear: Id,
        jam_multiplier: f32,
    ) -> Result<(), AttackError> {
        let breaking = (1. - 2. * self.durability(gear).expect("held item")) * jam_multiplier;
        if breaking > 0. {
            let def = catalog.get(gear);
            let capacity = data.entry(def).magazine(def.variant).capacity;
            let roll = fastrand::f32();
            if roll < breaking / capacity.max(20) as f32 {
                self.magazines.counters.get_mut(&gear).unwrap().jammed = true;
                return Err(AttackError::Jammed);
            }
            if roll < breaking / 5. {
                // Weapon.shoot tests rapid, even on the last shot of a burst
                // whose recovery includes an extra interval.
                if data
                    .ranged_emitter(def)
                    .is_some_and(|(spec, _)| spec.rapid > 5.)
                {
                    self.magazines.notice = Some(("info/misfire", None));
                }
                self.magazines.cues.push(WeaponCue::Failure(gear));
                return Err(AttackError::Misfire);
            }
        }
        Ok(())
    }

    pub fn loaded(&self, id: Id) -> u32 {
        self.magazines.counters.get(&id).map_or(0, |c| c.amount)
    }

    pub fn ammo_id(&self, id: Id) -> Option<Id> {
        self.magazines.counters.get(&id).map(|c| c.ammo)
    }

    pub(crate) fn jammed(&self, id: Id) -> bool {
        self.magazines.counters.get(&id).is_some_and(|c| c.jammed)
    }

    pub fn reload_progress(&self) -> Option<f32> {
        self.magazines
            .change
            .as_ref()
            .map(|c| c.elapsed / c.duration)
    }

    pub(crate) fn cancel_ammo_choice(&mut self) {
        self.magazines.choice = None;
    }

    #[cfg(feature = "client")]
    pub(crate) fn selected_ammo(&self) -> Option<Id> {
        let gear = self.selected()?;
        self.magazines
            .choice
            .filter(|&(weapon, _)| weapon == gear)
            .map(|(_, id)| id)
            .or_else(|| {
                self.magazines
                    .change
                    .as_ref()
                    .filter(|r| r.gear == gear)
                    .map(|r| r.target)
            })
            .or_else(|| self.ammo_id(gear))
    }

    // One choice for the selected weapon. Nothing is transferred or played
    // until the simulation resumes and that hand actually attaches.
    #[cfg(feature = "client")]
    pub(crate) fn choose_ammo(&mut self, catalog: &Catalog, data: &PipData, id: Id) {
        let Some(gear) = self.selected() else { return };
        self.initialize_counters(catalog, data);
        let Some(counter) = self.magazines.counters.get(&gear) else {
            return;
        };
        if !Self::compatible(catalog, data, gear, id) {
            self.magazines.notice = Some(("info/imprAmmo", Some(id)));
            return;
        }
        if self
            .magazines
            .change
            .as_ref()
            .is_some_and(|r| r.gear == gear && r.target == id)
        {
            self.cancel_ammo_choice();
            return;
        }
        let def = catalog.get(gear);
        let entry = data.entry(def);
        let mag = entry.magazine(def.variant);
        if mag.capacity == 0 || entry.charge_ticks > 0 {
            return;
        }
        // The rounds already in the gun remain a valid choice even without
        // reserves. Re-selecting them can undo a pending type change.
        if id != counter.ammo && self.quantity(id) < mag.cost {
            return;
        }
        self.magazines.choice = Some((gear, id));
    }

    fn compatible(catalog: &Catalog, data: &PipData, gear: Id, target: Id) -> bool {
        let item = catalog.get(target);
        item.role.kind() == Kind::Item
            && data.entry(item).base == data.entry(catalog.get(gear)).ammo
    }

    fn commit_ammo(&mut self, catalog: &Catalog, data: &PipData) {
        let Some((gear, target)) = self.magazines.choice else {
            return;
        };
        if self.selected() != Some(gear) {
            self.cancel_ammo_choice();
        } else if self.held() == Some(gear) {
            self.cancel_ammo_choice();
            self.reload(catalog, data, Some(target));
        }
    }

    pub fn reload(&mut self, catalog: &Catalog, data: &PipData, ammo_id: Option<Id>) -> bool {
        let Some(gear) = self.held() else {
            return false;
        };
        self.initialize_counters(catalog, data);
        let Some(counter) = self.magazines.counters.get(&gear) else {
            return false;
        };
        let def = catalog.get(gear);
        let entry = data.entry(def);
        let mag = entry.magazine(def.variant);
        let target = ammo_id.unwrap_or(counter.ammo);
        if !counter.jammed && (mag.capacity == 0 || entry.charge_ticks > 0) {
            return false;
        }
        if !Self::compatible(catalog, data, gear, target) {
            self.magazines.notice = Some(("info/imprAmmo", Some(target)));
            return false;
        }
        let current = target == counter.ammo;
        let missing = entry.uses_reserves() && self.quantity(target) < mag.cost;
        if !current && missing {
            self.magazines.notice = Some(("info/noAmmo", Some(target)));
            return false;
        }
        // A reload owns one clock and one cue. Before transfer just change
        // the destination. During recovery exchange the rounds already loaded.
        if let Some(change) = &mut self.magazines.change
            && change.gear == gear
        {
            if ammo_id.is_none() || change.target == target {
                return false;
            }
            change.target = target;
            if change.elapsed >= change.transfer() && !current {
                self.fill(catalog, data, gear, target);
            }
        } else if !counter.jammed && current && (counter.amount >= mag.capacity || missing) {
            if ammo_id.is_none() && counter.amount < mag.capacity {
                self.magazines.notice = Some(("info/noAmmo", Some(target)));
            }
            return false;
        } else if mag.reload_ticks == 0 {
            self.fill(catalog, data, gear, target);
        } else {
            self.magazines.change = Some(Reload {
                gear,
                target,
                duration: f32::from(mag.reload_ticks),
                elapsed: 0.,
            });
            self.magazines.cues.push(WeaponCue::Reload(gear));
        }
        true
    }

    fn fill(&mut self, catalog: &Catalog, data: &PipData, gear: Id, target: Id) {
        let def = catalog.get(gear);
        let entry = data.entry(def);
        let capacity = entry.magazine(def.variant).capacity;
        let mut counter = self.magazines.counters[&gear];
        counter.jammed = false;
        if entry.charge_ticks > 0 {
            self.magazines.counters.insert(gear, counter);
            return;
        }
        if !entry.uses_reserves() {
            counter.amount = capacity;
        } else {
            if target != counter.ammo {
                self.add_stack(counter.ammo, counter.amount);
                counter.ammo = target;
                counter.amount = 0;
            }
            counter.amount += self.remove_up_to(target, capacity.saturating_sub(counter.amount));
        }
        self.magazines.counters.insert(gear, counter);
    }

    pub(crate) fn retire_load(&mut self, catalog: &Catalog, data: &PipData, gear: Id) {
        self.initialize_counters(catalog, data);
        if self
            .magazines
            .change
            .as_ref()
            .is_some_and(|active| active.gear == gear)
        {
            self.magazines.change = None;
        }
        if let Some(counter) = self.magazines.counters.remove(&gear)
            && data.entry(catalog.get(gear)).uses_reserves()
        {
            self.add_stack(counter.ammo, counter.amount);
        }
    }

    fn unload(&mut self, catalog: &Catalog, data: &PipData, gear: Id) {
        let Some(counter) = self.magazines.counters.get_mut(&gear) else {
            return;
        };
        let entry = data.entry(catalog.get(gear));
        if counter.amount > 0 && entry.uses_reserves() {
            let ammo = counter.ammo;
            let amount = std::mem::take(&mut counter.amount);
            self.add_stack(ammo, amount);
            self.magazines.cues.push(WeaponCue::Reload(gear));
            self.magazines.notice = Some(("info/unloadWeapon", Some(gear)));
        }
    }

    fn advance_magazine(
        &mut self,
        catalog: &Catalog,
        data: &PipData,
        gear: Id,
        ticks: f32,
        reload_mult: f32,
    ) {
        // Weapon.actions pauses transfer and charge during attack recovery.
        // Retain fractional time when a boundary falls between fixed ticks.
        let offhand = self.firing_weapon().is_some_and(|owner| owner != gear);
        let remaining = self.magazines.advance_recovery(ticks);
        let ticks = if offhand { ticks } else { remaining };
        if ticks <= 0. {
            return;
        }
        let def = catalog.get(gear);
        let entry = data.entry(def);
        if entry.charge_ticks > 0
            && let Some(counter) = self.magazines.counters.get_mut(&gear)
        {
            let capacity = entry.magazine(def.variant).capacity;
            if counter.amount < capacity {
                counter.charge += ticks;
                let period = f32::from(entry.charge_ticks);
                while counter.charge >= period && counter.amount < capacity {
                    counter.amount += 1;
                    counter.charge -= period;
                }
            }
        }
        if let Some(change) = &mut self.magazines.change {
            // Track both phases in base frames so a bonus expiring mid-reload
            // cannot repeat the transfer.
            let before = change.elapsed;
            let transfer = change.transfer();
            let tail = (Reload::TAIL * reload_mult).round().max(1.);
            let start = ((change.duration * reload_mult).round() - tail).max(1.);
            let until_transfer = (transfer - before).max(0.) * start / transfer.max(1.);
            if ticks < until_transfer {
                change.elapsed += ticks * transfer / start;
            } else {
                change.elapsed =
                    before.max(transfer) + (ticks - until_transfer) * Reload::TAIL / tail;
            }
            let target = change.target;
            let commit = before < transfer && change.elapsed >= transfer;
            if change.elapsed >= change.duration {
                self.magazines.change = None;
            }
            if commit {
                self.fill(catalog, data, gear, target);
            }
        }
    }
}

pub(crate) fn initialize(
    catalog: Res<Catalog>,
    data: Res<PipData>,
    mut players: Query<&mut Inventory>,
) {
    for mut bag in &mut players {
        if !bag.magazines.pending.is_empty() {
            bag.initialize_counters(&catalog, &data);
        }
    }
}

fn sync_held(
    mut bag: Single<&mut Inventory>,
    catalog: Res<Catalog>,
    data: Res<PipData>,
    controls: Res<Controls>,
    mut previous: Local<Option<Id>>,
) {
    let held = bag.held();
    if *previous != held || bag.is_added() {
        bag.magazines.key = default();
        if let Some(id) = held {
            bag.remember_hand(&catalog, &data, id);
        }
    } else if bag.magazines.key.frames > 0. && controls.released(Action::Reload) {
        // Read the real edge before route_cover_input masks this step.
        bag.magazines.key.released = true;
    }
    if bag.magazines.change.is_some() || bag.firing_weapon().is_some() {
        bag.sync_recovery(*previous != held && held.is_some());
    }
    if bag.magazines.choice.is_some() {
        bag.commit_ammo(&catalog, &data);
    }
    *previous = held;
}

pub(crate) fn tick(
    time: Res<Time<Fixed>>,
    controls: Res<Controls>,
    catalog: Res<Catalog>,
    data: Res<PipData>,
    sats: Res<crate::play::sats::Sats>,
    player: Single<(&mut Inventory, &crate::play::Vitals)>,
) {
    let (mut bag, stats) = player.into_inner();
    let ticks = time.delta_secs() * REFERENCE_HZ;
    let Some(gear) = bag.held() else {
        if bag.magazines.cooldown != 0. {
            bag.magazines.advance_recovery(ticks);
        }
        return;
    };
    if bag.magazines.key.frames > 0.
        || controls.held(Action::Reload)
        || controls.pressed(Action::Reload)
    {
        match bag.magazines.key.step(&controls, ticks) {
            Some(ReloadAction::Load) => {
                bag.reload(&catalog, &data, None);
            }
            Some(ReloadAction::Unload) => bag.unload(&catalog, &data, gear),
            None => {}
        }
    }
    if bag.magazines.cooldown != 0.
        || bag.magazines.change.is_some()
        || data.entry(catalog.get(gear)).charge_ticks > 0
    {
        let reload = stats.bonuses.value("reloadMult", 1.);
        // Tap/hold detection stays on the input clock. Advance only the
        // weapon that owns this recovery or the equipped reload.
        let owner = bag.firing_weapon().unwrap_or(gear);
        let ticks = sats.weapon_frames(owner, ticks);
        bag.advance_magazine(&catalog, &data, gear, ticks, reload);
    }
}

// Menu validation reports immediately. Reload cues originate in simulation time.
fn feedback(
    mut bag: Single<&mut Inventory>,
    catalog: Res<Catalog>,
    data: Res<PipData>,
    aim: Res<Aim>,
    mut spatial: MessageWriter<SpatialCue>,
    mut cues: MessageWriter<Cue>,
    mut focus: ResMut<Focus>,
) {
    if bag.magazines.notice.is_none() && bag.magazines.cues.is_empty() {
        return;
    }
    // A menu can switch gear before the next simulated pose.
    let held = bag.held();
    let hand = aim.primary();
    let origin = (held.is_some() && hand.id == held).then_some(hand.origin);
    if let Some((key, item)) = bag.magazines.notice.take() {
        let notice = focus.notify(key);
        notice.item = item;
        if matches!(key, "info/brokenWeapon" | "info/imprAmmo" | "info/noAmmo") {
            notice.at = origin;
        }
    }
    for event in bag.magazines.cues.drain(..) {
        let (gear, name) = match event {
            WeaponCue::Reload(id) => (id, data.entry(catalog.get(id)).reload_sound.as_str()),
            WeaponCue::Failure(id) => (id, "no_ammo"),
        };
        if name.is_empty() {
            continue;
        }
        let cue = Cue(name.into(), 1.);
        if let Some(at) = origin
            && held == Some(gear)
        {
            spatial.write(SpatialCue(cue, at));
        } else {
            cues.write(cue);
        }
    }
}

#[test]
fn cover_turn_defers_reload_input_without_restarting_a_hold() {
    let mut key = ReloadKey::default();
    let held = Controls::holding(&[Action::Reload]);
    let mut turn = Controls::holding(&[Action::Reload, Action::Left]);
    turn.suppress_step();
    let idle = Controls::default();

    assert_eq!(key.step(&held, 24.), None);
    assert_eq!(key.step(&turn, 12.), None);
    assert_eq!(key.step(&held, 6.), Some(ReloadAction::Unload));
    assert_eq!(key.step(&held, 12.), None);
    assert_eq!(key.step(&idle, 1.), None);

    assert_eq!(key.step(&held, 5.), None);
    key.released = true;
    assert_eq!(key.step(&turn, 12.), None);
    assert_eq!(key.step(&idle, 1.), Some(ReloadAction::Load));
    assert_eq!(key.step(&held, 5.), None);
    assert_eq!(key.step(&idle, 1.), None);

    let mut forced = Controls::holding(&[Action::Reload]);
    forced.compel(
        crate::input::Compulsion {
            aim: Vec2::ZERO,
            active: true,
        },
        false,
    );
    assert_eq!(key.step(&held, 5.), None);
    assert_eq!(key.step(&forced, 1.), Some(ReloadAction::Load));
    assert_eq!(key.step(&forced, 30.), None);
}

#[test]
fn sustained_actions_carry_fractional_source_frames_but_idle_time_does_not_bank() {
    use crate::catalog::{Definition, Detail, Role};
    let catalog = Catalog::build(vec![Definition {
        name: "mbul".into(),
        variant: 0,
        role: Role::Equipment,
        alicorn_only: false,
        detail: Detail::Hidden,
    }])
    .unwrap();
    let cast = catalog.find(Kind::Weapon, "mbul", 0).unwrap();
    let ticks = REFERENCE_HZ / crate::SIMULATION_HZ as f32;
    let mut bag = Inventory::default();
    let mut count = 0;
    for _ in 0..crate::SIMULATION_HZ {
        if bag.reserve_cast(cast, 1.).is_ok() {
            count += 1;
        }
        bag.magazines.advance_recovery(ticks);
    }
    assert_eq!(count, REFERENCE_HZ as u32);
    for _ in 0..crate::SIMULATION_HZ {
        bag.magazines.advance_recovery(ticks);
    }
    bag.reserve_cast(cast, 1.).unwrap();
    assert_eq!(bag.attack_cooldown(), 1.);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled 1.04 inventory and Pip-Buck metadata"]
fn checkpoint_keeps_loadout_and_spent_stacks_without_resuming_actions() {
    use crate::inventory::{InventorySave, SelectionRules};
    let (catalog, data) = crate::content::test_game().test_inventory();
    let roundtrip = |bag: &Inventory| {
        let bytes = postcard::to_allocvec(&bag.snapshot(&catalog)).unwrap();
        let save: InventorySave = postcard::from_bytes(&bytes).unwrap();
        save.restore(&catalog, &data).unwrap()
    };
    let mut bag = Inventory::default();
    let cast = catalog.find(Kind::Weapon, "mbul", 0).unwrap();
    let item = catalog.find(Kind::Item, "hgren", 0).unwrap();
    let gear = catalog.find(Kind::Weapon, "hgren", 0).unwrap();
    let shield = catalog.find(Kind::Item, "sp_cryst", 0).unwrap();
    let direct = catalog.find(Kind::Weapon, "sp_cryst", 0).unwrap();
    let rules = SelectionRules {
        action_blocked: true,
    };
    bag.take(&catalog, cast, rules).unwrap();
    bag.take(&catalog, item, rules).unwrap();
    bag.take(&catalog, shield, rules).unwrap();
    bag.initialize_counters(&catalog, &data);
    assert!(Inventory::accepts_slot(&catalog, &data, shield, 25));
    assert!(!Inventory::accepts_slot(&catalog, &data, direct, 30));
    assert!(bag.bind_shortcut(shield, 25));
    assert!(bag.bind_shortcut(cast, 30));
    assert!(bag.bind_shortcut(gear, 29));
    let rapid = data.ranged["mbul"][0].rapid;
    bag.reserve_cast(cast, rapid).unwrap();
    assert!(bag.attack_cooldown() > 0.);
    bag = roundtrip(&bag);
    assert_eq!(bag.attack_cooldown(), 0.);
    assert_eq!(bag.firing_weapon(), None);
    assert!(bag.mark(item).is_none());
    assert_eq!(bag.held(), None);
    assert_eq!(bag.spell(), None);
    assert_eq!(bag.slot(25), Some(direct));
    assert_eq!(bag.slot(30), Some(cast));
    let delay = data.toss["hgren"].rapid;
    bag.try_toss(gear, item, delay, false).unwrap();
    bag = roundtrip(&bag);
    assert_eq!(bag.slot(29), Some(gear));
    assert_eq!(bag.quantity(item), 0);
    assert_eq!(bag.attack_cooldown(), 0.);
    assert_eq!(
        bag.try_toss(gear, item, delay, false),
        Err(AttackError::Empty)
    );
    assert!(bag.magazines.notice.is_none());

    // G can throw during a weapon change. Neither a blink nor attaching
    // the pistol may erase a quick hand's remaining recovery.
    let gun = catalog.find(Kind::Weapon, "r32", 0).unwrap();
    bag.take(&catalog, gun, rules).unwrap();
    bag.take(&catalog, item, rules).unwrap();
    bag.select(&catalog, gun, default()).unwrap();
    assert!(bag.is_switching());
    let loaded = roundtrip(&bag);
    assert_eq!(loaded.held(), Some(gun));
    assert!(!loaded.is_switching());
    assert!(bag.is_switching());
    bag.try_toss(gear, item, delay, false).unwrap();
    bag.finish_switch();
    bag.sync_recovery(true);
    bag.reset_primary();
    assert_eq!(bag.firing_weapon(), Some(gear));
    assert_eq!(bag.attack_cooldown(), delay);

    // Equipping that same grenade calls setNull. A pistol put away
    // without a quick binding also stops owning the trigger.
    bag.select(&catalog, gear, default()).unwrap();
    bag.finish_switch();
    bag.sync_recovery(true);
    assert_eq!(bag.attack_cooldown(), 0.);
    bag.select(&catalog, gun, default()).unwrap();
    bag.finish_switch();
    bag.magazines.recover(gun, 16.);
    bag.select(&catalog, gear, default()).unwrap();
    bag.finish_switch();
    bag.sync_recovery(true);
    assert_eq!(bag.firing_weapon(), None);
    assert_eq!(bag.attack_cooldown(), 0.);
}

#[test]
#[ignore = "requires the compiled weapon and inventory tables"]
fn a_worn_ripper_spends_special_cells_once_per_stroke_without_firearm_faults() {
    use std::time::Duration;

    let (catalog, data) = crate::content::test_game().test_inventory();
    let tool = catalog.find(Kind::Weapon, "ripper", 0).unwrap();
    let cell = catalog.find(Kind::Item, "batt_6", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take_drop(&catalog, tool, 1, 0.25, Duration::ZERO, default())
        .unwrap();
    bag.add_stack(cell, 6);
    let mut app = App::new();
    let player = app.world_mut().spawn(bag).id();
    let mut clock = Time::<Fixed>::default();
    clock.advance_by(Duration::from_secs(1));
    app.insert_resource(clock)
        .add_systems(FixedUpdate, advance_switches);
    app.world_mut().run_schedule(FixedUpdate);
    let mut bag = app.world_mut().get_mut::<Inventory>(player).unwrap();
    assert!(bag.reload(&catalog, &data, Some(cell)));
    bag.advance_magazine(&catalog, &data, tool, 60., 1.);
    let stroke = |bag: &mut Inventory| {
        bag.spend_charge(&catalog, &data, tool, 3., false)
            .map(|ammo| (ammo.ammo_damage, ammo.ammo_armor))
    };
    assert_eq!(stroke(&mut bag), Ok((1.5, 0.5)));
    assert_eq!(stroke(&mut bag), Err(AttackError::Busy));
    assert_eq!(bag.loaded(tool), 4);
    assert!(!bag.jammed(tool) && !bag.magazines.cues.contains(&WeaponCue::Failure(tool)));
    assert_eq!(bag.durability(tool), Some(0.25));
    bag.advance_magazine(&catalog, &data, tool, 3., 1.);
    assert_eq!(stroke(&mut bag), Ok((1.5, 0.5)));
    assert_eq!(bag.loaded(tool), 2);
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires compiled weapon and ammunition tables"]
fn pip_ammo_choice_follows_the_pending_weapon_and_commits_once() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let rifle = catalog.find(Kind::Weapon, "zebr", 0).unwrap();
    let launcher = catalog.find(Kind::Weapon, "glau1", 0).unwrap();
    let grenade = catalog.find(Kind::Item, "gren40", 0).unwrap();
    let emp = catalog.find(Kind::Item, "gren40_9", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(&catalog, rifle, default()).unwrap();
    bag.finish_switch();
    bag.take(&catalog, launcher, default()).unwrap();
    bag.add_stack(grenade, 2);
    bag.add_stack(emp, 2);
    bag.select(&catalog, launcher, default()).unwrap();
    bag.choose_ammo(&catalog, &data, emp);
    assert_eq!(bag.selected_ammo(), Some(emp));
    bag.select(&catalog, rifle, default()).unwrap();
    assert_eq!(bag.selected(), Some(rifle));
    assert!(bag.magazines.choice.is_none());

    bag.select(&catalog, launcher, default()).unwrap();
    for id in [grenade, emp, emp] {
        bag.choose_ammo(&catalog, &data, id);
    }
    bag.commit_ammo(&catalog, &data);
    assert_eq!((bag.held(), bag.selected_ammo()), (Some(rifle), Some(emp)));
    assert!(bag.magazines.change.is_none() && bag.magazines.cues.is_empty());
    bag.finish_switch();
    for _ in 0..2 {
        bag.commit_ammo(&catalog, &data);
    }
    assert_eq!(bag.magazines.cues, [WeaponCue::Reload(launcher)]);
    bag.advance_magazine(&catalog, &data, launcher, 60., 1.);
    assert_eq!(
        (
            bag.ammo_id(launcher),
            bag.loaded(launcher),
            bag.quantity(emp)
        ),
        (Some(emp), 1, 1)
    );
    bag.magazines.cues.clear();
    for id in [emp, grenade, emp] {
        bag.choose_ammo(&catalog, &data, id);
    }
    bag.commit_ammo(&catalog, &data);
    assert!(bag.magazines.cues.is_empty() && bag.magazines.change.is_none());
    assert_eq!(bag.selected_ammo(), Some(emp));
    bag.unload(&catalog, &data, launcher);
    bag.magazines.cues.clear();
    let ammo = bag.ammo_id(launcher).unwrap();
    for _ in 0..2 {
        bag.choose_ammo(&catalog, &data, ammo);
    }
    assert!(bag.magazines.cues.is_empty());
    bag.commit_ammo(&catalog, &data);
    assert_eq!(bag.magazines.cues, [WeaponCue::Reload(launcher)]);
}

#[test]
#[ignore = "requires the compiled launcher and ammunition tables"]
fn a_fired_single_shot_stays_empty_until_the_next_reload_request() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let launcher = catalog.find(Kind::Weapon, "glau1", 0).unwrap();
    let grenade = catalog.find(Kind::Item, "gren40", 0).unwrap();
    let emp = catalog.find(Kind::Item, "gren40_9", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(&catalog, launcher, default()).unwrap();
    bag.finish_switch();
    bag.add_stack(grenade, 2);
    bag.add_stack(emp, 1);
    assert!(bag.reload(&catalog, &data, None));
    bag.advance_magazine(&catalog, &data, launcher, 30., 1.);
    bag.magazines.cues.clear();
    bag.try_attack(
        &catalog,
        &data,
        launcher,
        FirePhase::Pull(20.),
        false,
        &default(),
    )
    .unwrap();
    bag.advance_magazine(&catalog, &data, launcher, 60., 1.);
    assert_eq!((bag.loaded(launcher), bag.quantity(grenade)), (0, 1));
    assert!(bag.magazines.cues.is_empty());
    assert!(bag.reload(&catalog, &data, Some(emp)));
    bag.advance_magazine(&catalog, &data, launcher, 20., 1.);
    assert_eq!(bag.ammo_id(launcher), Some(emp));
    assert_eq!((bag.loaded(launcher), bag.quantity(emp)), (1, 0));
    assert_eq!(bag.magazines.cues, [WeaponCue::Reload(launcher)]);
    // Even after the transfer, redirecting the remaining animation
    // exchanges stock without restarting the clock or replaying the cue.
    let progress = bag.reload_progress();
    for target in [grenade, emp, grenade] {
        assert!(bag.reload(&catalog, &data, Some(target)));
        assert_eq!(bag.ammo_id(launcher), Some(target));
        assert_eq!(bag.reload_progress(), progress);
        assert_eq!(bag.loaded(launcher), 1);
    }
    assert_eq!(bag.magazines.cues, [WeaponCue::Reload(launcher)]);
    bag.advance_magazine(&catalog, &data, launcher, 10., 1.);
    assert!(bag.reload_progress().is_none());
    assert_eq!((bag.quantity(grenade), bag.quantity(emp)), (0, 1));
}

#[test]
#[ignore = "requires the compiled weapon and inventory tables"]
fn queued_reload_waits_for_the_remaining_burst_rounds() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let rifle = catalog.find(Kind::Weapon, "zebr", 0).unwrap();
    let ammo = catalog.find(Kind::Item, "p556", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(&catalog, rifle, default()).unwrap();
    bag.add_stack(ammo, 48);
    let mut app = App::new();
    let player = app.world_mut().spawn(bag).id();
    let mut clock = Time::<Fixed>::default();
    clock.advance_by(std::time::Duration::from_secs(1));
    app.insert_resource(clock)
        .add_systems(FixedUpdate, advance_switches);
    app.world_mut().run_schedule(FixedUpdate);
    let mut bag = app.world_mut().get_mut::<Inventory>(player).unwrap();
    assert!(bag.reload(&catalog, &data, None));
    bag.advance_magazine(&catalog, &data, rifle, 40., 1.);
    let fire = |bag: &mut Inventory, phase| {
        bag.try_attack(&catalog, &data, rifle, phase, false, &default())
    };
    fire(&mut bag, FirePhase::Pull(3.)).unwrap();
    assert!(bag.reload(&catalog, &data, None));
    for delay in [3., 6.] {
        bag.advance_magazine(&catalog, &data, rifle, 3., 1.);
        assert_eq!(fire(&mut bag, FirePhase::Pull(3.)), Err(AttackError::Busy));
        fire(&mut bag, FirePhase::FollowUp(delay)).unwrap();
    }
    assert_eq!(bag.loaded(rifle), 21);
    bag.advance_magazine(&catalog, &data, rifle, 6., 1.);
    assert_eq!(bag.reload_progress(), Some(0.));
    bag.advance_magazine(&catalog, &data, rifle, 30., 1.);
    assert_eq!((bag.loaded(rifle), bag.quantity(ammo)), (24, 21));
}

#[test]
#[ignore = "requires the compiled 1.04 inventory and Pip-Buck metadata"]
fn tap_transfers_once_at_the_reference_frame_and_hold_returns_stock() {
    use bevy::{
        input::{
            ButtonState,
            keyboard::{Key, KeyboardInput, NativeKey},
        },
        time::TimeUpdateStrategy,
        window::WindowEvent,
    };
    let (catalog, data) = crate::content::test_game().test_inventory();
    let first = catalog.find(Kind::Weapon, "r32", 0).unwrap();
    let second = catalog.find(Kind::Weapon, "rech", 0).unwrap();
    let reserve = catalog.find(Kind::Item, "p32", 0).unwrap();
    let mut app = App::new();
    let player = app
        .world_mut()
        .spawn((
            Inventory::new_game(&catalog, true),
            crate::play::Vitals::new(data.physiology),
        ))
        .id();
    let clock = Time::<Fixed>::from_hz(f64::from(crate::SIMULATION_HZ));
    app.add_plugins((MinimalPlugins, crate::input::ControlsPlugin, MagazinePlugin))
        .add_systems(FixedUpdate, advance_switches)
        .init_resource::<crate::play::sats::Sats>()
        .init_resource::<Aim>()
        .init_resource::<Focus>()
        .add_message::<SpatialCue>()
        .add_message::<Cue>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(clock.timestep()))
        .insert_resource(clock)
        .insert_resource(catalog)
        .insert_resource(data);
    app.finish();
    app.cleanup();
    app.update();
    let mut step = |count, events: &[ButtonState]| {
        for &state in events {
            app.world_mut()
                .write_message(WindowEvent::KeyboardInput(KeyboardInput {
                    key_code: KeyCode::KeyR,
                    logical_key: Key::Unidentified(NativeKey::Unidentified),
                    state,
                    repeat: false,
                    text: None,
                    window: Entity::PLACEHOLDER,
                }));
        }
        for _ in 0..count {
            app.update();
        }
        let bag = app.world().get::<Inventory>(player).unwrap();
        (bag.loaded(first), bag.quantity(reserve), bag.loaded(second))
    };
    use ButtonState::{Pressed, Released};
    assert_eq!(step(128, &[]), (0, 16, 20));
    assert_eq!(step(149, &[Pressed, Released]), (0, 16, 20));
    assert_eq!(step(1, &[]), (5, 11, 20));
    assert_eq!(step(128, &[Pressed]), (0, 16, 20));
    assert_eq!(step(192, &[Released]), (0, 16, 20));

    let mut bag = app
        .world_mut()
        .entity_mut(player)
        .take::<Inventory>()
        .unwrap();
    let catalog = app.world().resource::<Catalog>();
    let data = app.world().resource::<PipData>();
    let attempt = |bag: &mut Inventory, train| {
        bag.try_attack(
            catalog,
            data,
            first,
            FirePhase::Pull(16.),
            train,
            &default(),
        )
    };
    assert_eq!(attempt(&mut bag, false), Err(AttackError::Reloading));
    #[cfg(feature = "client")]
    let checkpoint = |bag: &Inventory| {
        let bytes = postcard::to_allocvec(&bag.snapshot(catalog)).unwrap();
        let saved: crate::inventory::InventorySave = postcard::from_bytes(&bytes).unwrap();
        saved.restore(catalog, data).unwrap()
    };
    bag.advance_magazine(catalog, data, first, 34., 1.);
    #[cfg(feature = "client")]
    {
        let before = checkpoint(&bag);
        assert_eq!((before.loaded(first), before.quantity(reserve)), (0, 16));
        assert!(before.reload_progress().is_none());
    }
    bag.advance_magazine(catalog, data, first, 1., 1.);
    assert_eq!(attempt(&mut bag, false), Err(AttackError::Busy));
    #[cfg(feature = "client")]
    {
        // The transfer has committed. Only the live session needs the tail.
        bag = checkpoint(&bag);
        assert_eq!((bag.loaded(first), bag.quantity(reserve)), (5, 11));
        assert!(bag.reload_progress().is_none());
    }
    #[cfg(not(feature = "client"))]
    bag.advance_magazine(catalog, data, first, 10., 1.);
    assert_eq!(attempt(&mut bag, false), Ok(()));
    assert_eq!(attempt(&mut bag, false), Err(AttackError::Busy));
    assert_eq!((bag.loaded(first), bag.quantity(reserve)), (4, 11));
    bag.advance_magazine(catalog, data, first, 16., 1.);
    assert_eq!(attempt(&mut bag, true), Ok(()));
    assert_eq!((bag.loaded(first), bag.quantity(reserve)), (3, 12));
    assert_eq!(bag.durability(first), Some(199. / 200.));
    for _ in 0..3 {
        bag.advance_magazine(catalog, data, first, 16., 1.);
        assert_eq!(attempt(&mut bag, false), Ok(()));
    }
    bag.advance_magazine(catalog, data, first, 4., 1.);
    assert_eq!(attempt(&mut bag, false), Err(AttackError::Reloading));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled workshop weapon variants"]
fn crafted_weapons_start_loaded_without_spending_loose_ammo() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let weapon = catalog.find(Kind::Weapon, "railway", 0).unwrap();
    let ammo = catalog.find(Kind::Item, "spikenail", 0).unwrap();
    let mut bag = Inventory::default();
    bag.add_stack(ammo, 5);
    bag.take(&catalog, weapon, default()).unwrap();
    bag.load_crafted_weapon(&catalog, &data, weapon);
    assert_eq!(bag.loaded(weapon), 12);
    assert_eq!(bag.quantity(ammo), 5);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled workshop weapon variants"]
fn upgrading_a_gun_keeps_its_ammo_choice_and_reload_clock() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let rifle = catalog.find(Kind::Weapon, "zebr", 0).unwrap();
    let upgrade = catalog.find(Kind::Weapon, "zebr", 1).unwrap();
    let standard = catalog.find(Kind::Item, "p556", 0).unwrap();
    let ammo = catalog.find(Kind::Item, "p556_1", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(&catalog, rifle, default()).unwrap();
    bag.finish_switch();
    bag.add_stack(standard, 1);
    bag.add_stack(ammo, 2);
    assert!(bag.reload(&catalog, &data, None));
    bag.advance_magazine(&catalog, &data, rifle, 1., 1.);
    let progress = bag.reload_progress().unwrap();
    bag.choose_ammo(&catalog, &data, ammo);
    assert!(bag.upgrade_weapon(&catalog, rifle, upgrade));
    bag.initialize_counters(&catalog, &data);
    assert_eq!(bag.selected_ammo(), Some(ammo));
    bag.sync_recovery(true);
    bag.commit_ammo(&catalog, &data);
    assert_eq!(bag.reload_progress(), Some(progress));
    bag.advance_magazine(&catalog, &data, upgrade, 60., 1.);
    assert_eq!(bag.magazines.cues.len(), 1);
    let loaded = bag.snapshot(&catalog).restore(&catalog, &data).unwrap();
    assert_eq!(
        (loaded.selected_ammo(), loaded.loaded(upgrade)),
        (Some(ammo), 2)
    );
    assert_eq!(loaded.quantity(ammo), 0);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled workshop weapon variants"]
fn workshop_upgrade_keeps_magazine_and_bindings() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut bag = Inventory::default();
    let mut tested = 0;
    for recipe in &data.recipes {
        if recipe.output != Kind::Weapon {
            continue;
        }
        let base = catalog.find(Kind::Weapon, &recipe.product, 0).unwrap();
        if data.entry(catalog.get(base)).skill != 3 {
            continue;
        }
        let next = catalog.find(Kind::Weapon, &recipe.product, 1).unwrap();
        bag.take(&catalog, base, default()).unwrap();
        bag.initialize_counters(&catalog, &data);
        assert!(bag.bind_shortcut(base, 1));
        bag.magazines.counters.get_mut(&base).unwrap().amount = 1;
        assert!(bag.upgrade_weapon(&catalog, base, next));
        assert!(!bag.upgrade_weapon(&catalog, base, next));
        bag.initialize_counters(&catalog, &data);
        assert_eq!(bag.loaded(next), 1);
        assert_eq!(bag.slot(1), Some(next));
        tested += 1;
    }
    assert_eq!(tested, 7);
}
