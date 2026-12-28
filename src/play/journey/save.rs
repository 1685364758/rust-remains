//! The authored region is the baseline. Location.saveObjs keys state by
//! object code, including repeated instances of the same kind of container.
use super::{Journey, ResidentsAtRest};
#[cfg(test)]
use crate::content::LIBRARIES;
use crate::play::save::recovery;
use crate::play::{ActiveProp, spawn_room_props};
#[cfg(test)]
use crate::play::{Health, Prop, spawn_environment};
use crate::room::BodyPlacement;
use crate::{
    catalog::Catalog,
    motor::Player,
    pip_data::PipData,
    play::{
        ActivePropItem, Drop, Trigger,
        loot::DropSave,
        vision::{Exploration, Vision},
    },
    room::{
        ActorSpec, Brood, ContainerPool, FailedAttempts, GridPower, Kind, Lock, LootOrigin,
        LootSpec, Object, Region, Room, RoomKey, Trap,
    },
};
#[cfg(test)]
use avian2d::prelude::Position;
use bevy::prelude::{Vec2, World};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct JourneySave {
    pub(crate) region: String,
    pub(in crate::play) checkpoint: Option<(String, String)>,
    pub(in crate::play) triggers: BTreeSet<String>,
    loot_level: u32,
    scaled_level: Option<u32>,
    rooms: Vec<RoomChange>,
    /// Trial interiors and rooms with only transient changes never enter
    /// the file, even when a parked land is serialized directly.
    #[serde(skip)]
    session_rooms: Arc<Vec<RoomChange>>,
    #[serde(skip)]
    pits: BTreeSet<(RoomKey, String)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RoomChange {
    name: String,
    power: Option<GridPower>,
    objects: Vec<ObjectChange>,
    drops: Vec<DropSave>,
    pending: Vec<(Signal, String)>,
    #[serde(skip)]
    trial_closed: Option<bool>,
    #[serde(skip)]
    visit: Option<Arc<RoomMemory>>,
}

impl RoomChange {
    fn has_progress(&self) -> bool {
        self.power.is_some()
            || !self.objects.is_empty()
            || !self.drops.is_empty()
            || !self.pending.is_empty()
    }
}

// Damage and loot are committed immediately offscreen. The remaining links
// execute in order on entry, even if the land was parked or saved in between.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum Signal {
    Use,
    Destroy,
}

impl Signal {
    fn capture(event: &Trigger, base: &Room) -> Option<(Self, String)> {
        let (signal, index) = match *event {
            Trigger::Use(i) => (Self::Use, i),
            Trigger::Destroy(i) => (Self::Destroy, i),
            _ => return None,
        };
        // Summons and visiting units have no authored links in this room.
        let obj = base.objects.get(index)?;
        signal.linked(obj).then(|| (signal, obj.code.clone()))
    }

    fn linked(self, obj: &Object) -> bool {
        match self {
            Self::Use => {
                obj.impact.is_some()
                    || obj.signals_group()
                    || obj.kind == Kind::Container
                        && (!obj.script.is_empty()
                            || !obj.actions.is_empty()
                            || obj.link.is_some()
                            || obj.device.is_some()
                            || !obj.all_action.is_empty())
            }
            Self::Destroy => {
                !obj.on_die.is_empty()
                    || obj.terrain.is_some()
                    || !obj.barriers().is_empty()
                    || obj.kind == Kind::Creature && !obj.script.is_empty()
                    || obj
                        .actor
                        .as_ref()
                        .is_some_and(|actor| !actor.dialogue.is_empty())
            }
        }
    }
}

/// A parked visit keeps the matching geometry in this session only.
#[derive(Debug, Clone, Default)]
struct RoomMemory {
    exploration: Option<Exploration>,
    damage: Vec<(usize, f32)>,
    bodies: Vec<(usize, PropState)>,
}

impl RoomMemory {
    fn restore(self, room: &mut Room) -> Option<Exploration> {
        for (index, state) in self.bodies {
            let obj = &mut room.objects[index];
            obj.remember_position(state.center);
            obj.angle = state.angle;
            obj.raised_rank = state.raised_rank;
            obj.remember_health(state.hp);
        }
        for (index, hp) in self.damage {
            if hp == 0. {
                room.open_breach(index);
            } else {
                room.tiles[index].hp = hp;
            }
        }
        self.exploration
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ObjectChange {
    code: String,
    outcome: Outcome,
    at_stop: bool,
    brood: Option<Brood>,
    state: Option<Interaction>,
    lock: Option<SavedLock>,
}

/// Permanent changes to a placement. A severed mount becomes a loose body.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Outcome {
    Intact,
    Destroyed,
    Lost,
    Detached {
        center: [f32; 2],
        angle: f32,
        barrel_angle: f32,
    },
    Fired(u32),
}

impl Outcome {
    fn detached(obj: &Object, live: PropState) -> Option<Self> {
        (obj.severed() && !obj.absent_body()).then(|| Self::Detached {
            center: live.center,
            angle: live.angle,
            barrel_angle: obj.barrel_angle(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Interaction {
    enabled: bool,
    interactive: bool,
    flags: u8,
    opened: bool,
    broken: bool,
    empty: bool,
    disarm_failures: FailedAttempts,
}

const SIGN: u8 = 1;
const REVEALED: u8 = 2;
const REARMED: u8 = 4;
const SLEEP: u8 = 8;
const ALLY: u8 = 16;
const RELEASED: u8 = 32;

// The flags after SIGN are specific to the object type. Containers and
// terminals never share turret AI state. A randomly placed trap can roll zero.
const TRAP_RANK: u8 = 0b0011_1000;
const CLEARED: u8 = 0b0100_0000;
const SIGNAL: u8 = 0b1000_0000;
impl Trap {
    pub(in crate::play) fn import_rank(&mut self, level: u8) {
        let rank = level.min(Self::MAX_LEVEL);
        let alarm = self.alarm || self.alarm_chance == 1.;
        let flags = (rank << TRAP_RANK.trailing_zeros()) | (u8::from(alarm) * SIGNAL);
        // Flash stores the raw roll before capping. Out-of-range rolls from
        // another layout must not make an otherwise readable save invalid.
        let _ = self.restore(flags);
    }

    fn flags(&self) -> u8 {
        if self.initial == 0 {
            return 0;
        }
        (self.initial << TRAP_RANK.trailing_zeros())
            | (u8::from(!self.active()) * CLEARED)
            | (u8::from(self.alarm) * SIGNAL)
    }

    fn restore(&mut self, flags: u8) -> Result<(), &'static str> {
        let initial = (flags & TRAP_RANK) >> TRAP_RANK.trailing_zeros();
        let alarm = flags & SIGNAL != 0;
        if initial == 0 {
            return if flags & (CLEARED | SIGNAL) == 0 {
                Ok(())
            } else {
                Err("invalid saved interaction without a rank")
            };
        }
        let upper = (f32::from(self.base) + self.difficulty / 4.).ceil() as u8;
        if self.fixed && initial != self.base.min(Self::MAX_LEVEL)
            || !self.fixed && initial > upper.min(Self::MAX_LEVEL)
            || alarm && self.alarm_chance == 0.
            || !alarm && self.alarm_chance == 1.
        {
            return Err("unknown saved interaction variant");
        }
        self.initial = initial;
        self.level = if flags & CLEARED == 0 { initial } else { 0 };
        self.alarm = alarm;
        // Interact.save keeps saveMine and allDif. Its transient effect
        // strength is sampled again when the interaction is constructed.
        self.roll_damage(&mut fastrand::Rng::new());
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct SavedLock {
    level: i32,
    initial: u8,
    mastery: u8,
    health: f32,
    attempts: i32,
    failures: FailedAttempts,
}

impl Lock {
    pub(in crate::play) fn import_roll(&mut self, base: &Self, level: i32, mastery: u8) {
        let mut candidate = base.clone();
        let roll = SavedLock {
            initial: level as u8,
            level,
            mastery,
            ..base.snapshot()
        };
        if candidate.restore(roll).is_ok() {
            *self = candidate;
        }
    }

    fn snapshot(&self) -> SavedLock {
        SavedLock {
            level: self.level,
            initial: self.initial,
            mastery: self.mastery,
            health: self.health,
            attempts: self.attempts,
            failures: self.failures,
        }
    }

    fn allows_initial(&self, initial: u8) -> bool {
        if initial == self.initial {
            return true;
        }
        let possible = |level| {
            [false, true].into_iter().any(|halve| {
                let allowed = if halve { self.low > 0. } else { self.low < 1. };
                allowed
                    && [0, 2, 3]
                        .into_iter()
                        .any(|bonus| self.adjust_level(level, halve, bonus) == i32::from(initial))
            })
        };
        let extra = i32::from(self.base.fract() > 0.);
        // The random factor is in [0, 1), including at exact integer boundaries.
        let max = self.scaled_level(1_f32.next_down()) + extra;
        (self.chance < 1. && (0..=extra).any(possible))
            || (self.chance > 0. && (self.scaled_level(0.)..=max).any(possible))
    }

    fn restore(&mut self, saved: SavedLock) -> Result<(), &'static str> {
        let SavedLock {
            level,
            initial,
            mastery,
            health,
            attempts,
            failures,
        } = saved;
        let rolled_mastery = self.mastery == 0
            && matches!(self.kind, 1 | 2)
            && initial < 100
            && mastery <= Self::mastery_at(i32::from(initial), 1.);
        if (level != i32::from(initial) && !matches!(level, 0 | 100))
            || !self.allows_initial(initial)
            || (mastery != self.mastery && !rolled_mastery)
        {
            return Err("invalid saved lock level");
        }
        // Only terminals without an explicit limit inherit hackAtt (up to 5).
        let limit = if self.attempts == -100 && self.kind == 2 {
            5
        } else {
            self.attempts
        };
        // unlock() can overshoot zero on the attempt that breaks a lock.
        if !health.is_finite()
            || health > self.health
            || attempts != self.attempts && !(0..=limit).contains(&attempts)
        {
            return Err("invalid saved lock");
        }
        self.level = level;
        self.initial = initial;
        self.mastery = mastery;
        self.health = health;
        self.attempts = attempts;
        self.failures = failures;
        Ok(())
    }
}

impl From<&Object> for Interaction {
    fn from(o: &Object) -> Self {
        let control = if let Some(trap) = &o.trap {
            trap.flags()
        } else if let Some(device) = &o.device {
            device.rank << TRAP_RANK.trailing_zeros()
        } else if o.is_turret() {
            (u8::from(o.turret_sleeping()) * SLEEP)
                | (u8::from(o.reprogrammed()) * ALLY)
                | (u8::from(o.turret_loose()) * RELEASED)
        } else if (o.keeps_trigger() || o.kind == Kind::Checkpoint) && o.triggered {
            RELEASED
        } else {
            0
        };
        Self {
            // UnitPonPon saves the appearance variant but not its current presence.
            enabled: o.enabled || o.is_bystander(),
            interactive: o.interactive,
            flags: u8::from(o.sign)
                | (u8::from(o.revealed) * REVEALED)
                | (u8::from(o.rearmed) * REARMED)
                | control,
            // Timed presses, like area contacts, only last for the visit.
            opened: o.kind != Kind::Area
                && (o.auto_close == 0. || o.kind == Kind::Door)
                && o.opened
                && !o.pushed_open,
            broken: o.broken,
            empty: !o.has_loot(),
            disarm_failures: o
                .active_trap()
                .map(|trap| trap.failures)
                .unwrap_or_default(),
        }
    }
}

/// Runtime values sampled for the checkpoint. The door's temporary
/// state is discarded before the persistent delta is encoded.
#[derive(Debug, Clone, Copy)]
struct PropState {
    center: [f32; 2],
    angle: f32,
    raised_rank: Option<usize>,
    hp: f32,
}

impl From<&Object> for PropState {
    fn from(obj: &Object) -> Self {
        Self {
            center: obj.center,
            angle: obj.angle,
            raised_rank: obj.raised_rank,
            hp: obj.hp,
        }
    }
}

/// Only the room owned by ECS needs a live projection. An evacuated land
/// stores every placement and floor item in its Journey, including the room
/// at the player's last coordinates.
struct LiveRoom<'a> {
    room: &'a Room,
    props: Vec<Option<PropState>>,
    floor: Vec<DropSave>,
}

impl ActorSpec {
    // UnitRaider.save writes an empty weapon for an unarmed roll.
    // Placements without an equipment table omit the field altogether.
    pub(in crate::play) fn gear_code(&self) -> Option<String> {
        if self.gear.is_empty() {
            return None;
        }
        Some(self.equipped.as_ref().map_or_else(String::new, |item| {
            crate::room::loot_art_name(&item.id, item.variant)
        }))
    }

    fn saved_gear(&self, id: &str) -> Result<Option<LootSpec>, &'static str> {
        if self.gear.is_empty() {
            return Err("invalid gear owner");
        }
        if id.is_empty() && self.gear.iter().all(|c| c.chance < 1.) {
            return Ok(None);
        }
        let (name, variant) = id
            .split_once('^')
            .map_or((id, None), |(name, v)| (name, Some(v)));
        self.gear
            .iter()
            .filter(|c| c.item.id == name && c.chance > 0.)
            .find_map(|choice| match variant {
                None if choice.item.variant == 0 => Some(choice.item.clone()),
                Some("1") if choice.item.variant == 1 => Some(choice.item.clone()),
                Some("1") if self.hero == 1 => Some(choice.elite?.equip(&choice.item)),
                _ => None,
            })
            .map(Some)
            .ok_or("invalid saved equipment")
    }
}

impl Object {
    fn allows_species(&self, id: &str) -> bool {
        self.actor
            .as_ref()
            .is_some_and(|a| a.variants.iter().any(|v| v == id))
    }

    fn keeps_trigger(&self) -> bool {
        self.all_action == "robocell" || self.has_second_life()
    }

    // Platforms use their open state. A shuttle only pauses at the far end.
    fn scripted_stop(&self) -> Option<[f32; 2]> {
        let path = self.path?;
        (self.kind != Kind::Platform && !path.shuttle)
            .then(|| (Vec2::from(self.center) + Vec2::from(path.delta)).to_array())
    }

    pub(in crate::play) fn flash_species_variant(id: &str) -> Option<u8> {
        let prefix = id.trim_end_matches(|c: char| c.is_ascii_digit());
        id[prefix.len()..].parse().ok()
    }

    /// A variant must belong to this placement. Enemy weapon lists depend
    /// on the chosen species, so resolve the body before the equipment.
    pub(in crate::play) fn import_actor(
        &mut self,
        encounters: &BTreeMap<String, Object>,
        variant: Option<u8>,
        weapon: Option<&str>,
    ) {
        let Some(actor) = &self.actor else { return };
        if let Some(tr) = variant
            && let Some(unit) = actor
                .variants
                .iter()
                .filter(|id| Self::flash_species_variant(id) == Some(tr))
                .find_map(|id| encounters.get(id))
            && unit.id != self.id
        {
            self.use_species(unit);
            self.initialize_unit(None);
            self.actor
                .as_mut()
                .unwrap()
                .choose_gear(&mut fastrand::Rng::new());
        }
        let actor = self.actor.as_mut().unwrap();
        if let Some(mount) = &mut actor.mount
            && let Some(tr) = variant.filter(|tr| crate::room::TURRET_PROFILES.contains(tr))
        {
            mount.variant.get_or_insert(tr);
        }
        if let Some(id) = weapon
            && let Ok(item) = actor.saved_gear(id)
        {
            actor.equipped = item;
        }
    }
}

impl Room {
    // A repaired wall or a closed door can occupy the old resting place.
    // Check the barrel as well as the chassis, allowing normal solver slop.
    fn turret_in_wall(&self, obj: &Object) -> bool {
        use avian2d::{
            collision::collider::contact_query::intersection_test,
            prelude::{Collider, Rotation},
        };
        let rotation = Rotation::radians(obj.angle);
        let center = Vec2::from(obj.center);
        let bounds = obj.body_bounds(rotation);
        let lo = (center + bounds.min).floor().as_ivec2();
        let hi = (center + bounds.max).ceil().as_ivec2();
        let shape = obj.complete_collider();
        (lo.x..hi.x).any(|x| {
            (lo.y..hi.y).any(|y| {
                let tile = self.tile(x, y);
                if !tile.solid {
                    return false;
                }
                let h = 1. - f32::from(tile.cut) * 0.25;
                // A restored tile can completely enclose the barrel. No
                // contact normal is required, only overlap beyond solver slop.
                let inset = 2. / crate::room::TILE;
                intersection_test(
                    &shape,
                    center,
                    rotation,
                    &Collider::rectangle(1. - inset, h - inset),
                    Vec2::new(x as f32 + 0.5, y as f32 + h * 0.5),
                    Rotation::IDENTITY,
                )
                .unwrap_or(false)
            })
        })
    }

    fn settle_detached_turrets(&mut self) {
        let reset =
            self.train || self.camp_base() || self.trial.as_ref().is_some_and(|t| !t.closed);
        for i in 0..self.objects.len() {
            let obj = &self.objects[i];
            if let BodyPlacement::Moved { origin } = obj.placement
                && obj.severed()
                && (reset || self.turret_in_wall(obj))
            {
                // Let normal body placement find a new floor beneath the
                // original mount. Never reconnect power or the rail.
                let obj = &mut self.objects[i];
                obj.center = origin;
                obj.placement = BodyPlacement::Original;
                obj.angle = 0.;
                obj.set_barrel_angle(-std::f32::consts::FRAC_PI_2);
            }
        }
    }

    fn demolition_part(&self, obj: &Object) -> bool {
        if obj.terrain.is_some() {
            return true;
        }
        obj.kind == Kind::Button
            && obj.actions.iter().any(|effect| {
                let crate::room::Effect::Damage(id, _) = effect else {
                    return false;
                };
                self.objects.iter().any(|o| {
                    (o.terrain.is_some() || o.kind == Kind::Area) && o.is_script_target(id)
                })
            })
    }
}

impl ObjectChange {
    // A visitor can spawn a child in another room. Its temporary code is
    // local to the visit, so the child's path must follow its owner home.
    // A child of a transported container can itself have crossed a border.
    fn follow_owner(
        &mut self,
        aliases: &BTreeMap<&str, (RoomKey, &str)>,
    ) -> Result<Option<RoomKey>, &'static str> {
        let mut home = None;
        for _ in 0..=aliases.len() {
            let Some((source, _)) = self.code.split_once('/') else {
                break;
            };
            let Some(&(at, code)) = aliases.get(source) else {
                return Ok(home);
            };
            self.code.replace_range(..source.len(), code);
            home = Some(at);
        }
        Err("invalid encounter ancestry")
    }

    fn orphaned_hatchling(&self) -> bool {
        let Some((source, slot)) = self
            .code
            .strip_prefix('~')
            .and_then(|s| s.split_once("/bloat0/"))
        else {
            return false;
        };
        let mut origin = source.split(':');
        (0..3).all(|_| origin.next().is_some_and(|v| v.parse::<i32>().is_ok()))
            && origin.next().is_some_and(|v| v.parse::<usize>().is_ok())
            && origin.next().is_none()
            && slot
                .parse::<u8>()
                .is_ok_and(|i| i < crate::creature::nest::MAX_CLUTCH)
            && self.outcome == Outcome::Intact
            && !self.at_stop
            && self.state.is_none()
            && self.lock.is_none()
            && self.brood.is_none()
    }

    // A script may address a partition to show a hint or shatter the glass.
    // Its UID does not give it an open position.
    fn rebuild_fixed(mut self, base: &Object) -> Self {
        if base.kind != Kind::Door {
            return self;
        }
        if self.outcome == Outcome::Destroyed {
            self.outcome = Outcome::Intact;
            let state = self.state.get_or_insert_with(|| Interaction::from(base));
            state.opened =
                base.opened || base.interactive || !base.group.is_empty() || !base.uid.is_empty();
            state.broken = false;
            state.interactive = base.interactive;
        }
        if matches!(base.id.as_str(), "septum" | "window1" | "window2")
            && let Some(state) = &mut self.state
        {
            state.opened = base.opened;
        }
        self
    }

    // Only the rolled disarm difficulty survives reconstruction.
    fn rebuild_demolition(mut self, base: &Object) -> Option<Self> {
        base.device.as_ref()?;
        let initial = Interaction::from(base);
        if let Some(state) = &mut self.state {
            let rank = state.flags & TRAP_RANK;
            *state = initial;
            state.flags = (state.flags & !TRAP_RANK) | rank;
        }
        self.outcome = Outcome::Intact;
        self.at_stop = false;
        Some(self)
    }

    // Damage and displacement are transient in camp. Keep genuine progress
    // such as unlocking a door, using a terminal or repairing a workstation.
    fn persists_in(&self, room: &Room) -> bool {
        !room.camp_base()
            || matches!(self.outcome, Outcome::Intact | Outcome::Detached { .. })
                && !self.at_stop
                && !self.state.as_ref().is_some_and(|s| s.broken)
    }

    fn brood(obj: &Object) -> Option<Brood> {
        let state = obj.actor.as_ref()?.brood;
        (state != Brood::default()).then_some(state)
    }

    // The slot owns the code even when the actor is visiting another room.
    fn actor_code(slot: &str, obj: &Object) -> Option<String> {
        let actor = obj.actor.as_ref()?;
        let profile = actor.mount.and_then(|m| m.variant);
        let gear = actor.gear_code();
        if actor.variants.is_empty() && gear.is_none() && profile.is_none() {
            return None;
        }
        let mut code = slot.to_owned();
        if let Some(profile) = profile {
            code.push_str("/mount/");
            code.push_str(&profile.to_string());
        }
        if !actor.variants.is_empty() {
            code.push_str("/species/");
            code.push_str(&obj.id);
        }
        if let Some(gear) = gear {
            code.push_str("/gear/");
            code.push_str(&gear);
        }
        Some(code)
    }

    fn between(base: &Object, object: &Object, live: PropState) -> Option<Self> {
        // A pit is not a new stop, but a track completed before the fall
        // can still leave its established endpoint in the object record.
        let at_stop = base.scripted_stop() == Some(live.center)
            && !object.turret_loose()
            && (!matches!(object.placement, BodyPlacement::Pit) || object.path.is_none());
        let outcome = if matches!(object.placement, BodyPlacement::Fallen) {
            Outcome::Lost
        } else if live.hp == 0. && base.hp > 0. {
            Outcome::Destroyed
        } else if let Some(detached) = Outcome::detached(object, live) {
            detached
        } else if let Some(fired) = object.trap_shots(base) {
            Outcome::Fired(fired)
        } else {
            Outcome::Intact
        };
        let state = Interaction::from(object);
        let mut state = (state != Interaction::from(base)).then_some(state);
        // For residents the bit is a change relative to the original placement.
        if object.kind == Kind::Creature
            && let (Some(initial), Some(current)) = (&base.actor, &object.actor)
            && initial.player_guard != current.player_guard
        {
            state.get_or_insert_with(|| Interaction::from(object)).flags |= ALLY;
        }
        let lock = object.lock.snapshot();
        let lock = (base.lock.snapshot() != lock).then_some(lock);
        let brood = Self::brood(object);
        let code = if let Some(code) = Self::actor_code(&base.code, object) {
            code
        } else if !at_stop
            && outcome == Outcome::Intact
            && brood.is_none()
            && state.is_none()
            && lock.is_none()
        {
            return None;
        } else {
            base.code.clone()
        };
        Some(Self {
            code,
            outcome,
            at_stop,
            brood,
            state,
            lock,
        })
    }

    fn encounter(
        original: &Room,
        slot: &str,
        obj: &Object,
        live: PropState,
        lost: bool,
    ) -> Result<Option<Self>, &'static str> {
        if obj.kind != Kind::Creature && !obj.is_turret() {
            return Err("invalid encounter");
        }
        // Spent containers already record their release. A dead reinforcement
        // still uses up a slot, and a split parent's code anchors its children.
        let fallen = matches!(obj.placement, BodyPlacement::Fallen);
        if live.hp == 0.
            && !fallen
            && crate::creature::nest::next_form(obj).is_none()
            && !slot.split_once('/').is_some_and(|(source, _)| {
                original.objects.iter().any(|gate| {
                    gate.code == source
                        && (gate.reinforcement.is_some()
                            || gate.id == "thunderhead"
                            || obj.id == "vortex" && gate.deployment_limit() > 0)
                })
            })
        {
            return Ok(None);
        }
        Ok(Some(Self {
            code: Self::actor_code(slot, obj).unwrap_or_else(|| slot.to_owned()),
            outcome: if live.hp == 0. || fallen || lost {
                Outcome::Destroyed
            } else {
                Outcome::detached(obj, live).unwrap_or(Outcome::Intact)
            },
            at_stop: false,
            brood: Self::brood(obj),
            state: obj.is_turret().then(|| Interaction::from(obj)),
            lock: None,
        }))
    }

    fn apply(self, room: &mut Room, index: usize) -> Result<(), &'static str> {
        let o = &mut room.objects[index];
        if o.is_turret()
            && let Some(state) = &self.state
            && state.flags & RELEASED != 0
        {
            o.detach_turret();
            if !o.turret_loose() || o.severed() && state.flags & SLEEP == 0 {
                return Err("invalid detached turret");
            }
        }
        if self.at_stop {
            let stop = o.scripted_stop().ok_or("invalid scripted stop")?;
            o.path = None;
            o.remember_position(stop);
        }
        match self.outcome {
            Outcome::Destroyed => o.remember_health(0.),
            Outcome::Lost => {
                o.placement = BodyPlacement::Fallen;
                o.enabled = false;
            }
            Outcome::Detached {
                center,
                angle,
                barrel_angle,
            } => {
                if !o.severed() {
                    return Err("detached pose on an attached turret");
                }
                if room.contains_point(center.into())
                    && [angle, barrel_angle]
                        .into_iter()
                        .all(|a| a.abs() <= std::f32::consts::PI)
                {
                    let o = &mut room.objects[index];
                    o.remember_position(center);
                    o.angle = angle;
                    o.set_barrel_angle(barrel_angle);
                } else {
                    // Detachment is permanent. Only the pose is disposable.
                    recovery::warn(format_args!(
                        "{} {}: invalid turret pose for {}, dropping from mount",
                        room.region, room.name, self.code
                    ));
                }
            }
            Outcome::Intact | Outcome::Fired(_) => {}
        }
        let o = &mut room.objects[index];
        if let Some(lock) = self.lock {
            o.lock.restore(lock)?;
        }
        if let Some(brood) = self.brood {
            if o.kind != Kind::Creature || !crate::creature::nest::is_nest(&o.id) || !brood.valid()
            {
                return Err("invalid nest progress");
            }
            o.actor.as_mut().ok_or("missing nest controller")?.brood = brood;
        }
        if let Some(state) = self.state {
            let checkpoint = o.kind == Kind::Checkpoint && state.opened;
            if checkpoint {
                if o.lock.level != 0 {
                    return Err("locked active checkpoint");
                }
                // Activation replaces the mechanism with a return vial.
                o.trap = None;
            }
            let allowed = if o.kind == Kind::Mine {
                let rank = (state.flags & TRAP_RANK) >> TRAP_RANK.trailing_zeros();
                if rank == 0 {
                    return Err("missing saved mine rank");
                }
                let mut trap = Trap::mine(rank);
                if state.opened || state.flags & CLEARED != 0 {
                    trap.level = 0;
                }
                o.trap = Some(trap);
                SIGN | REVEALED | REARMED | TRAP_RANK | CLEARED
            } else if let Some(trap) = &mut o.trap {
                trap.restore(state.flags)?;
                SIGN | TRAP_RANK | CLEARED | SIGNAL
            } else if let Some(device) = &mut o.device {
                let rank = (state.flags & TRAP_RANK) >> TRAP_RANK.trailing_zeros();
                if !(1..=5).contains(&rank) {
                    return Err("invalid saved device skill");
                }
                device.rank = rank;
                SIGN | REVEALED | TRAP_RANK
            } else if o.kind == Kind::Snare {
                SIGN | REVEALED | REARMED
            } else if o.is_turret() {
                SIGN | SLEEP | ALLY | RELEASED
            } else if o.keeps_trigger() || checkpoint && !o.main {
                SIGN | RELEASED
            } else {
                SIGN
            };
            if let Some(trap) = o.trap.as_mut().filter(|trap| trap.active()) {
                trap.failures = state.disarm_failures;
            } else if state.disarm_failures != FailedAttempts::default() {
                return Err("saved attempts on an inactive trap");
            }
            let resident = o.kind == Kind::Creature && o.actor.is_some();
            let allowed = if resident { allowed | ALLY } else { allowed };
            // A scripted blast disables its source without dealing damage
            // to it. Other broken objects must have exhausted their HP.
            let destroyed = if o.terrain.is_some() {
                !state.enabled && !state.interactive && state.flags & SIGN == 0
            } else {
                matches!(
                    o.kind,
                    Kind::Door | Kind::Container | Kind::Snare | Kind::Mine
                ) && o.hp == 0.
            };
            if state.flags & !allowed != 0
                || state.flags & (REVEALED | REARMED) == REARMED
                || state.broken && !destroyed
                || state.opened && o.kind == Kind::Area
                || !state.empty && !o.has_loot()
            {
                return Err("invalid saved interaction");
            }
            o.enabled = state.enabled;
            o.interactive = state.interactive;
            o.sign = state.flags & SIGN != 0;
            o.revealed = o.kind != Kind::Terminal && state.flags & REVEALED != 0;
            o.rearmed = state.flags & REARMED != 0;
            if (o.keeps_trigger() || checkpoint) && state.flags & RELEASED != 0 {
                o.triggered = true;
            }
            if resident
                && state.flags & ALLY != 0
                && let Some(actor) = &mut o.actor
            {
                actor.player_guard = !actor.player_guard;
            }
            if o.is_turret() {
                let actor = o.actor.as_mut().ok_or("missing turret controller")?;
                let mount = actor.mount.as_mut().ok_or("missing turret mount")?;
                mount.powered_down = state.flags & SLEEP != 0;
                if state.flags & ALLY != 0 {
                    actor.ai = "ally".into();
                }
            }
            o.opened = state.opened;
            o.broken = state.broken;
            if state.empty {
                o.take_loot();
            }
        }
        if matches!(o.kind, Kind::Terminal | Kind::Checkpoint)
            && o.trap.is_some_and(|t| t.initial > 0)
            && (o.lock.initial >= 100 || !o.lock_key.is_empty() || o.lock.level > 0)
        {
            return Err("conflicting terminal security");
        }
        match o.kind {
            Kind::Door => {
                let opened = o.opened;
                room.set_door(index, opened);
            }
            _ if o.opened && (o.is_loot_container() || o.kind == Kind::Captive) => {
                o.interactive = false;
                o.clear_security();
            }
            Kind::Mine if self.outcome == Outcome::Destroyed => o.retire_mine(o.center.into()),
            _ => {}
        }
        Ok(())
    }
}

impl Journey {
    /// After loading or discarding a map, keep collected stacks and every
    /// unclaimed roll still reachable, including parked trial interiors.
    pub(in crate::play) fn restore_loot_limits(&mut self, data: &PipData, floor: &mut [Drop]) {
        let mut groups = BTreeMap::new();
        for pool in data.loot_pools.values().chain([&data.resident_items]) {
            for (id, (_, limit)) in &pool.fixed {
                if let Some(limit) = limit {
                    groups.insert(id, &limit.name);
                }
            }
            for candidate in pool.groups.values().flatten() {
                if let Some(limit) = &candidate.limit {
                    groups.insert(&candidate.id, &limit.name);
                }
            }
        }
        let mut counts = BTreeMap::new();
        for &name in groups.values() {
            let picked = self.trigger_value(name);
            if picked > 0 {
                counts.insert(name.clone(), picked as u32);
            }
        }
        let current = floor
            .iter_mut()
            .chain(self.drops.values_mut().flatten())
            .map(|drop| (&drop.id, &mut drop.origin));
        let past = self
            .visited
            .values_mut()
            .flat_map(|land| {
                land.rooms
                    .iter_mut()
                    .chain(Arc::make_mut(&mut land.session_rooms))
            })
            .flat_map(|room| &mut room.drops)
            .map(|drop| (&drop.id, &mut drop.origin));
        for (id, origin) in current.chain(past) {
            let LootOrigin::Limited(name) = origin else {
                continue;
            };
            if groups.get(id).copied() != Some(&*name) {
                recovery::warn(format_args!(
                    "Dropping unknown quota {name} from floor item {id}"
                ));
                *origin = LootOrigin::Ordinary;
                continue;
            }
            *counts.entry(name.clone()).or_default() += 1;
        }
        self.book_drops = counts;
    }
}

// Flash only records the authored object state. Loose pickups and the
// player's visibility grid belong to the native game.
#[derive(Clone, Copy)]
enum Restore<'a> {
    Load(&'a Catalog),
    Visit(&'a Catalog),
    Flash,
}

// Applying a record consumes its slot, but its code can still name the
// parent of another encounter. An opened container has already spent its pool.
#[derive(Default)]
struct EncounterSource {
    index: usize,
    applied: bool,
    released: Option<ContainerPool>,
}

impl JourneySave {
    /// Flash has one receipt for the entire source. A partially claimed
    /// group must replay rather than losing its remaining quest item.
    pub(in crate::play) fn unclaimed_rewards(&self) -> BTreeSet<&str> {
        self.rooms
            .iter()
            .flat_map(|room| &room.drops)
            .filter_map(|drop| match &drop.origin {
                LootOrigin::Important(code) => Some(code.as_str()),
                _ => None,
            })
            .collect()
    }

    pub(in crate::play) fn clear_campaign_flags(&mut self) {
        self.triggers.clear();
    }

    pub(in crate::play) fn spend_return(&mut self) -> Result<(), &'static str> {
        let (name, code) = self.checkpoint.as_ref().ok_or("missing return point")?;
        let point = self
            .rooms
            .iter_mut()
            .find(|r| &r.name == name)
            .and_then(|r| r.objects.iter_mut().find(|o| &o.code == code))
            .and_then(|o| o.state.as_mut())
            .filter(|state| state.opened)
            .ok_or("inactive return point")?;
        point.flags |= RELEASED;
        Ok(())
    }

    /// Build an initial save with the same placement checks as a live room.
    pub(crate) fn snapshot_on_entry(
        base: &Region,
        journey: &Journey,
        current: &Room,
        vision: &Vision,
    ) -> Result<Self, &'static str> {
        let mut world = World::new();
        spawn_room_props(
            &mut world.commands(),
            current,
            journey,
            &mut Default::default(),
        );
        world.flush();
        Self::snapshot(
            base,
            journey,
            current,
            Some(vision),
            world.query::<ActiveProp>().iter(&world),
            journey.drops.get(&journey.at).into_iter().flatten(),
        )
    }

    /// Only a live return needs the room geometry, exploration and trial state.
    pub(in crate::play) fn snapshot<'a, 's>(
        base: &Region,
        journey: &Journey,
        current: &Room,
        vision: Option<&Vision>,
        props: impl IntoIterator<Item = ActivePropItem<'a, 's>>,
        drops: impl IntoIterator<Item = &'a Drop>,
    ) -> Result<Self, &'static str> {
        if vision.is_none() && current.trial.is_some() {
            return Self::capture_rooms(base, journey, None, None);
        }
        let mut live = vec![None; current.objects.len()];
        for ActivePropItem {
            prop,
            position,
            rotation,
            depth,
            health,
            remains,
            ..
        } in props
        {
            let slot = live.get_mut(prop.0).ok_or("unknown live object")?;
            let object = &current.objects[prop.0];
            if object.has_health() != health.is_some()
                || health.is_some_and(|hp| !hp.0.is_finite() || hp.0 < 0.)
            {
                return Err("invalid live object health");
            }
            if slot
                .replace(PropState {
                    center: if object.body || object.path.is_some() {
                        position.0.to_array()
                    } else {
                        object.center
                    },
                    angle: rotation.map_or(object.angle, |r| r.as_radians()),
                    raised_rank: depth.map(|d| d.0),
                    // A reforming corpse still owes its defeat, loot and script.
                    // Restore that encounter alive rather than saving its timer.
                    hp: if remains.is_some_and(|body| body.reforming()) {
                        object.full_health()
                    } else {
                        health.map_or(object.hp, |hp| hp.0)
                    },
                })
                .is_some()
            {
                return Err("duplicate live object");
            }
        }
        let mut items: Vec<_> = drops
            .into_iter()
            .filter(|drop| current.keeps_drop(drop))
            .collect();
        items.sort_unstable_by_key(|drop| drop.stack);
        let current = LiveRoom {
            room: current,
            props: live,
            floor: items.into_iter().map(DropSave::snapshot).collect(),
        };
        Self::capture_rooms(base, journey, vision, Some(current))
    }

    pub(in crate::play) fn snapshot_dormant(
        base: &Region,
        journey: &Journey,
        vision: &Vision,
    ) -> Result<Self, &'static str> {
        Self::capture_rooms(base, journey, Some(vision), None)
    }

    /// Flash records have no live physics or exploration. The area may be
    /// visited later in the session without ever passing through Postcard.
    pub(in crate::play) fn from_flash(
        base: &Region,
        mut journey: Journey,
        current: Room,
        pending: Vec<(RoomKey, Drop)>,
    ) -> Result<Self, &'static str> {
        journey.region.rooms.insert(journey.at, current);
        for (at, drop) in pending {
            journey.drops.entry(at).or_default().push(drop);
        }
        Self::capture_rooms(base, &journey, None, None)
    }

    fn capture_rooms(
        base: &Region,
        journey: &Journey,
        vision: Option<&Vision>,
        mut current: Option<LiveRoom<'_>>,
    ) -> Result<Self, &'static str> {
        let region = &base.rooms.get(&journey.at).ok_or("unknown room")?.region;
        let mut rooms = Vec::new();
        let mut pits = BTreeSet::new();
        let mut checkpoint = None;
        let procedural = base.run.is_some();
        // Cached bodies live outside the actor table. Project outstanding
        // encounters in their current slot before resolving any transfers.
        let mut reforming = BTreeSet::new();
        for (&at, cache) in &journey.rooms {
            for (prop, _, body) in &cache.motion.corpses {
                if body.reforming() {
                    reforming.insert((at, prop.0));
                }
            }
        }
        let mut live_floor = current.as_mut().map(|live| std::mem::take(&mut live.floor));
        let live_at = |at| current.as_ref().filter(|_| at == journey.at);
        let room_at = |at| {
            live_at(at)
                .map(|live| live.room)
                .or_else(|| journey.region.rooms.get(&at))
        };
        let sample = |at, index: usize, obj: &Object, foreign: bool| {
            if let Some(live) = live_at(at) {
                return match live.props[index] {
                    Some(values) => Ok(values),
                    None if !obj.spawns_entity() => Ok(PropState::from(obj)),
                    None => Err("missing active room object"),
                };
            }
            let mut state = PropState::from(obj);
            // Only a foreign slot takes its HP from the travelling actor.
            // Residents keep the room's own healing rules on departure.
            if foreign
                && let Some(unit) = journey.rooms.get(&at).and_then(|r| r.creatures.get(&index))
            {
                state.hp = unit.health.0;
            } else if state.hp == 0. && reforming.contains(&(at, index)) {
                state.hp = obj.full_health();
            }
            Ok(state)
        };
        // Resolve foreign copies back to their authored slot. A crossing changes
        // where progress is read from, never where an object is reconstructed.
        let mut transfers = BTreeMap::new();
        let mut aliases = BTreeMap::new();
        let mut returned = BTreeMap::<RoomKey, Vec<ObjectChange>>::new();
        for (&(to, index), &origin) in &journey.traffic.origins {
            let room = room_at(to).ok_or("unknown transfer destination")?;
            let obj = room
                .objects
                .get(index)
                .ok_or("unknown transferred object")?;
            // A visitor may already have left again while its brood is alive.
            if let Some(source) = room_at(origin.0).and_then(|home| home.objects.get(origin.1)) {
                aliases.insert(obj.code.as_str(), (origin.0, source.code.as_str()));
            }
            if matches!(obj.placement, BodyPlacement::Fallen)
                || room.train && !matches!(obj.placement, BodyPlacement::Pit)
            {
                continue;
            }
            let hp = sample(to, index, obj, true)?.hp;
            if transfers.insert(origin, (obj, hp)).is_some() {
                return Err("duplicate transferred object");
            }
        }
        for (&at, original) in &base.rooms {
            if vision.is_none() && original.trial.is_some() {
                continue;
            }
            let room = room_at(at).ok_or("missing inactive room")?;
            let mut floor = live_floor.take_if(|_| at == journey.at).unwrap_or_else(|| {
                journey
                    .drops
                    .get(&at)
                    .into_iter()
                    .flatten()
                    .map(DropSave::snapshot)
                    .collect()
            });
            if &room.region != region
                || room.region != original.region
                || room.name != original.name
                || room.objects.len() < original.objects.len()
                || room.tiles.len() != original.tiles.len()
            {
                return Err("room does not match the installed region");
            }
            floor.retain(|item| item.valid_in(room));
            if let Some((cp, feet)) = journey.checkpoint
                && cp == at
            {
                checkpoint = room
                    .objects
                    .iter()
                    .find(|o| o.kind == Kind::Checkpoint && o.opened && o.checkpoint_feet() == feet)
                    .map(|point| (room.name.clone(), point.code.clone()));
            }
            let retry = room.trial.as_ref().is_some_and(|trial| !trial.closed);
            let mut visit = vision
                .filter(|_| !retry && !room.train)
                .map(|v| RoomMemory {
                    exploration: v.snapshot(at),
                    ..Default::default()
                });
            let mut objects = Vec::new();
            for (i, slot) in room.objects.iter().enumerate() {
                let base = original.objects.get(i);
                if let Some(base) = base {
                    if slot.code != base.code || slot.code.is_empty() {
                        return Err("unmatched room object");
                    }
                } else if slot.in_wave()
                    || room.trial.is_some() && slot.code.starts_with("wave/")
                    || journey.traffic.origins.contains_key(&(at, i))
                {
                    // Waves have no permanent slot. Visitors are sampled at home.
                    continue;
                }
                let transfer = transfers.get(&(at, i));
                let (object, current) = if let Some(&(target, hp)) = transfer {
                    (
                        target,
                        PropState {
                            hp,
                            ..PropState::from(slot)
                        },
                    )
                } else {
                    (slot, sample(at, i, slot, false)?)
                };
                if base.is_some()
                    && room.stacking_trial()
                    && matches!(object.kind, Kind::Movable | Kind::Platform | Kind::Button)
                {
                    continue;
                }
                // Puzzle furniture returns on load. A lost trap or severed
                // turret can stay gone without blocking progress.
                let pit = matches!(object.placement, BodyPlacement::Pit);
                let lost = pit
                    && !retry
                    && !room.train
                    && (matches!(object.kind, Kind::Mine | Kind::Snare) || object.severed());
                if pit && (!lost || base.is_none()) {
                    pits.insert((at, slot.code.clone()));
                }
                let Some(base) = base else {
                    if let Some(mut change) =
                        ObjectChange::encounter(original, &slot.code, object, current, lost)?
                    {
                        if let Some(home) = change.follow_owner(&aliases)? {
                            returned.entry(home).or_default().push(change);
                        } else {
                            objects.push(change);
                        }
                    }
                    continue;
                };
                let mut object = std::borrow::Cow::Borrowed(object);
                if lost {
                    let lost = object.to_mut();
                    lost.placement = BodyPlacement::Fallen;
                    lost.enabled = false;
                }
                let obj = object.as_ref();
                let mut chosen;
                let base = if base.id != obj.id && base.allows_species(&obj.id) {
                    chosen = base.clone();
                    chosen.use_species(
                        journey
                            .region
                            .encounters
                            .get(&obj.id)
                            .ok_or("unknown resident variant")?,
                    );
                    &chosen
                } else {
                    base
                };
                if room.train
                    && (obj.body || obj.kind == Kind::Training)
                    && !(obj.kind == Kind::Container && obj.opened && !obj.has_loot())
                {
                    continue;
                }
                // Latched switches, power and the machinery they control
                // survive an unfinished attempt. Entry seals and loose props reset.
                if retry && matches!(obj.kind, Kind::Backtrack | Kind::Movable) {
                    continue;
                }
                if let Some(visit) = &mut visit
                    && !procedural
                    && !room.camp_base()
                    && obj.has_body()
                    && !obj.scales_health()
                    && obj.path.is_none()
                    && transfer.is_none()
                    && (current.center != base.center
                        || current.hp != base.hp
                        || current.angle != 0.
                        || current.raised_rank.is_some())
                {
                    visit.bodies.push((i, current));
                }
                if let Some(change) = ObjectChange::between(base, obj, current)
                    && change.persists_in(room)
                {
                    objects.push(change);
                }
            }
            if let Some(visit) = &mut visit
                && !room.camp_base()
            {
                // Destroyed doors already restore their whole opening.
                for (i, (tile, base)) in room.tiles.iter().zip(&original.tiles).enumerate() {
                    if tile.hp < base.hp && (tile.hp > 0. || tile.broken && tile.door.is_none()) {
                        visit.damage.push((i, tile.hp));
                    }
                }
            }
            let mut change = RoomChange {
                power: room.power(),
                trial_closed: room.trial.as_ref().map(|trial| trial.closed),
                objects,
                drops: floor,
                pending: journey
                    .rooms
                    .get(&at)
                    .into_iter()
                    .flat_map(|cache| &cache.motion.pending)
                    .filter_map(|event| Signal::capture(event, original))
                    .collect(),
                ..Default::default()
            };
            if change.has_progress()
                || change.trial_closed.is_some()
                || visit.as_ref().is_some_and(|v| {
                    v.exploration.is_some() || !v.damage.is_empty() || !v.bodies.is_empty()
                })
            {
                change.name.clone_from(&room.name);
                change.visit = visit.map(Arc::new);
                rooms.push(change);
            }
        }
        // Rebuild reads parents before children regardless of room iteration order.
        for (at, objects) in returned {
            let name = &base.rooms.get(&at).ok_or("unknown encounter room")?.name;
            if let Some(room) = rooms.iter_mut().find(|r| r.name == *name) {
                room.objects.extend(objects);
            } else {
                rooms.push(RoomChange {
                    name: name.clone(),
                    objects,
                    ..Default::default()
                });
            }
        }
        if journey.checkpoint.is_some() && checkpoint.is_none() {
            recovery::warn(format_args!(
                "{region}: stale checkpoint omitted, using entrance"
            ));
        }
        let session_rooms = rooms
            .extract_if(.., |r| r.trial_closed.is_some() || !r.has_progress())
            .collect();
        Ok(Self {
            session_rooms: Arc::new(session_rooms),
            region: region.clone(),
            checkpoint,
            triggers: journey.triggers.clone(),
            loot_level: journey.loot_level,
            scaled_level: journey.region.scaled_level,
            rooms,
            pits,
        })
    }

    pub(crate) fn restore(
        self,
        region: Region,
        catalog: &Catalog,
        pip: &PipData,
    ) -> Result<(Journey, Room, Vision, Vec<Drop>), &'static str> {
        self.rebuild(region, pip, Restore::Load(catalog))
    }

    pub(in crate::play) fn resume_visit(
        self,
        region: Region,
        catalog: &Catalog,
        pip: &PipData,
    ) -> Result<(Journey, Room, Vision, Vec<Drop>), &'static str> {
        self.rebuild(region, pip, Restore::Visit(catalog))
    }

    pub(in crate::play) fn flash_objects(
        self,
        region: Region,
        pip: &PipData,
    ) -> Result<(Journey, Room), &'static str> {
        let (journey, room, ..) = self.rebuild(region, pip, Restore::Flash)?;
        Ok((journey, room))
    }

    fn rebuild(
        self,
        mut region: Region,
        pip: &PipData,
        purpose: Restore<'_>,
    ) -> Result<(Journey, Room, Vision, Vec<Drop>), &'static str> {
        let revisit = matches!(purpose, Restore::Visit(_));
        let mut names = BTreeMap::new();
        if self.scaled_level.is_some() != region.scaled_level.is_some() {
            return Err("inconsistent saved land level");
        }
        if let Some(level) = self.scaled_level {
            region.scale_land(level);
        }
        for (&at, room) in &mut region.rooms {
            if room.region != self.region
                || room.name.is_empty()
                || names.insert(room.name.clone(), at).is_some()
            {
                return Err("unknown or ambiguous saved region");
            }
            if room.trial.is_none() {
                for obj in &mut room.objects {
                    obj.initialize_unit(None);
                }
            }
        }
        // Loading returns to the last activated checkpoint, otherwise the
        // authored start. Never reroll locks or resume a visit's battle timer.
        let checkpoint_room = self
            .checkpoint
            .as_ref()
            .and_then(|(name, _)| names.get(name).copied());
        let mut vision = Vision::default();
        let mut drops = BTreeMap::new();
        let mut rooms = BTreeMap::<RoomKey, ResidentsAtRest>::new();
        let mut equipped = BTreeSet::new();
        let session = if revisit {
            Arc::unwrap_or_clone(self.session_rooms)
        } else {
            Vec::new()
        };
        for saved in self.rooms.into_iter().chain(session) {
            let key = names
                .remove(&saved.name)
                .ok_or("unknown or duplicate saved room")?;
            let room = region.rooms.get_mut(&key).ok_or("missing saved room")?;
            let visit = saved.visit.filter(|_| revisit);
            let rebuild_fixed = visit.is_none() && room.trial.is_none();
            let reset_demolition = rebuild_fixed || saved.trial_closed == Some(false);
            // Duplicate challenges can exist on different lands. Only this
            // instance determines whether its own exit and prizes are open.
            if let Some(closed) = saved.trial_closed {
                room.trial.as_mut().ok_or("unknown saved trial")?.closed = closed;
                for obj in &mut room.objects {
                    obj.initialize_unit(None);
                }
            } else if room.trial.is_some() {
                return Err("missing saved trial");
            }
            // Restoring light must not replay scripts or reactivate fields.
            if let Some(power) = saved.power {
                if room.power().is_some() {
                    return Err("duplicate saved room power");
                }
                room.set_power(power);
                region.colors.insert(key, power.color().into());
            }
            if let Restore::Load(catalog) | Restore::Visit(catalog) = purpose
                && !saved.drops.is_empty()
            {
                let mut floor = Vec::with_capacity(saved.drops.len());
                for item in saved.drops {
                    match item.restore(room, catalog, pip) {
                        Ok(drop) => floor.push(drop),
                        Err(reason) => recovery::warn(format_args!(
                            "Skipping floor item in {}/{}: {reason}",
                            room.region, room.name
                        )),
                    }
                }
                if !floor.is_empty() {
                    drops.insert(key, floor);
                }
            }
            let mut codes = BTreeMap::new();
            let authored = room.objects.len();
            for (index, obj) in room.objects.iter().enumerate() {
                let source = EncounterSource {
                    index,
                    ..Default::default()
                };
                if obj.code.is_empty() || codes.insert(obj.code.clone(), source).is_some() {
                    return Err("ambiguous room object");
                }
            }
            if !matches!(purpose, Restore::Flash) {
                for (signal, code) in saved.pending {
                    let index = codes.get(&code).ok_or("missing room signal target")?.index;
                    let obj = &room.objects[index];
                    if !signal.linked(obj) {
                        return Err("invalid room signal");
                    }
                    if reset_demolition && room.demolition_part(obj) {
                        continue;
                    }
                    rooms
                        .entry(key)
                        .or_default()
                        .motion
                        .pending
                        .push(match signal {
                            Signal::Use => Trigger::Use(index),
                            Signal::Destroy => Trigger::Destroy(index),
                        });
                }
            }
            let mut summoned = BTreeSet::new();
            let mut arrival_slots = BTreeSet::new();
            for change in saved.objects {
                if !change.persists_in(room) {
                    continue;
                }
                let (body, gear) = change
                    .code
                    .split_once("/gear/")
                    .map_or((change.code.as_str(), None), |(body, id)| (body, Some(id)));
                let (body, species) = body
                    .split_once("/species/")
                    .map_or((body, None), |(owner, id)| (owner, Some(id)));
                let (owner, profile) = body
                    .split_once("/mount/")
                    .map_or((body, None), |(owner, id)| (owner, Some(id)));
                let i = if let Some(slot) = codes.get_mut(owner).filter(|s| !s.applied) {
                    slot.applied = true;
                    let i = slot.index;
                    let obj = &mut room.objects[i];
                    if let Some(id) = species {
                        if !obj.allows_species(id) {
                            return Err("invalid saved species");
                        }
                        obj.use_species(region.encounters.get(id).ok_or("missing saved species")?);
                        obj.initialize_unit(None);
                    }
                    i
                } else if owner.contains('/') {
                    // Flash persists authored placements only. A temporary actor
                    // has no corresponding record, including its weapon and brood.
                    if matches!(purpose, Restore::Flash) {
                        continue;
                    }
                    // A summoned bloat3 can die and leave live offspring.
                    // The dead parent is omitted, but its source and slot
                    // still have to pass the same checks as a living spawn.
                    // Both slot numbers use the canonical decimal spelling.
                    let serial = |s: &str| s.parse::<u16>().ok().filter(|i| i.to_string() == s);
                    let (entry, offspring) = if let Some((parent, digit)) =
                        owner.rsplit_once("/bloat0/")
                        && parent.contains('/')
                    {
                        (parent, Some(serial(digit).ok_or("invalid brood slot")?))
                    } else {
                        (owner, None)
                    };
                    // Spawn records follow their parent, so a nested code
                    // identifies the actual previous form, not just its root.
                    let (path, tail) = entry.rsplit_once('/').ok_or("missing encounter source")?;
                    let (source, kind, slot) = if let Some((source, kind)) = path.rsplit_once('/') {
                        (
                            source,
                            kind,
                            Some(serial(tail).ok_or("invalid encounter slot")?),
                        )
                    } else {
                        (path, tail, None)
                    };
                    let Some(parent) = codes.get(source) else {
                        if change.orphaned_hatchling() {
                            crate::play::save::recovery::warn(format_args!(
                                "Skipping orphaned hatchling in {}/{}: {}",
                                room.region, room.name, change.code
                            ));
                            continue;
                        }
                        return Err("missing encounter source");
                    };
                    let index = parent.index;
                    let source = &room.objects[index];
                    let split = crate::creature::nest::next_form(source).is_some();
                    if index >= authored && !split {
                        return Err("invalid nested encounter");
                    }
                    let local = slot.map(u8::try_from).transpose();
                    let container = parent.released.is_some_and(|pool| {
                        local.is_ok_and(|i| crate::play::encounters::valid_release(pool, kind, i))
                    });
                    let nest = local
                        .ok()
                        .flatten()
                        .is_some_and(|i| crate::creature::nest::valid_child(source, kind, i));
                    let arrival = source.reinforcement.as_deref().filter(|source| {
                        slot.is_some_and(|i| source.accepts_arrival(room, kind, i))
                    });
                    if !(container || nest || arrival.is_some())
                        || species.is_some()
                        // Nests reuse slots while older clutches survive. A
                        // container releases one mother, which may be elite.
                        || offspring.is_some_and(|i| {
                            kind != "bloat3"
                                || !nest && i >= u16::from(crate::creature::nest::MAX_CLUTCH)
                        })
                        || !summoned.insert((index, slot, offspring))
                        || change.at_stop
                        || arrival.is_some() && !arrival_slots.insert(slot)
                        || change.lock.is_some()
                    {
                        return Err("invalid encounter source");
                    }
                    let kind = if offspring.is_some() { "bloat0" } else { kind };
                    let mut obj = region
                        .encounters
                        .get(kind)
                        .ok_or("unknown encounter")?
                        .clone();
                    obj.code = owner.to_owned();
                    obj.summoned = true;
                    if change.state.is_some() && !obj.is_turret() {
                        return Err("invalid encounter interaction");
                    }
                    let level = if let Some(gate) = arrival {
                        gate.difficulty
                    } else if nest && let Some(actor) = &source.actor {
                        actor.difficulty
                    } else {
                        region.run.as_ref().map_or_else(
                            || {
                                pip.loot_pools
                                    .get(&room.region)
                                    .map_or(0., |p| p.difficulty)
                            },
                            |run| run.room_difficulty(room, key, region.difficulty_per_row),
                        )
                    };
                    room.prepare_arrival(&mut obj, level);
                    if nest && kind == "vortex" {
                        obj.inherit_deployment(source);
                    }
                    let anchor = if source.reinforcement.is_some() {
                        crate::room::Reinforcement::anchor(source, &obj).into()
                    } else {
                        Vec2::from(source.center)
                    };
                    obj.center = room.resident_center(anchor, obj.size.into()).into();
                    let child = room.objects.len();
                    codes.entry(obj.code.clone()).or_insert(EncounterSource {
                        index: child,
                        applied: true,
                        released: None,
                    });
                    room.objects.push(obj);
                    if split {
                        crate::creature::nest::inherit_goal(room, index, child);
                    }
                    child
                } else {
                    return Err("unknown or duplicate saved object");
                };
                if let Some(profile) = profile {
                    let variant = profile
                        .parse::<u8>()
                        .map_err(|_| "invalid turret profile")?;
                    let mount = room.objects[i]
                        .actor
                        .as_mut()
                        .and_then(|a| a.mount.as_mut())
                        .ok_or("missing turret mount")?;
                    if !crate::room::TURRET_PROFILES.contains(&variant)
                        || mount.variant.is_some_and(|v| v != variant)
                    {
                        return Err("invalid turret profile");
                    }
                    mount.variant = Some(variant);
                }
                if let Some(id) = gear {
                    let actor = room.objects[i].actor.as_mut().ok_or("invalid gear owner")?;
                    actor.equipped = actor.saved_gear(id)?;
                    equipped.insert((key, i));
                }
                let pool = room.objects[i].pool;
                let base = &room.objects[i];
                // A rebuilt wall needs its charge back. Keep the rolled rank,
                // including in unfinished trials on procedural floors.
                let change = if reset_demolition && room.demolition_part(base) {
                    let Some(delta) = change.rebuild_demolition(base) else {
                        continue;
                    };
                    delta
                } else if rebuild_fixed {
                    change.rebuild_fixed(base)
                } else {
                    change
                };
                let outcome = change.outcome;
                change.apply(room, i)?;
                if let Outcome::Fired(fired) = outcome {
                    room.objects[i].restore_trap_shots(fired, pip)?;
                }
                let obj = &room.objects[i];
                let released = if obj.all_action == "robocell" {
                    obj.triggered
                } else {
                    obj.opened && !obj.has_loot()
                };
                if let Some(pool) = pool
                    && obj.kind == Kind::Container
                    && released
                {
                    codes.get_mut(&obj.code).unwrap().released = Some(pool);
                }
            }
            let exploration = visit.and_then(|v| Arc::unwrap_or_clone(v).restore(room));
            crate::play::events::clear_transient_switches(room);
            room.close_trial_exits();
            if matches!(purpose, Restore::Flash) {
                continue;
            }
            room.settle_detached_turrets();
            // Breaches determine the waterline before visibility is restored.
            room.advance_water(room.tiles.len() as f32);
            if let Some(field) = exploration {
                vision.remember(key, room, field);
            }
        }
        for (&key, room) in &mut region.rooms {
            if let Some(trial) = &room.trial {
                if names.contains_key(&room.name) {
                    let items = Journey::populate_room(
                        room,
                        &region.encounters,
                        &self.triggers,
                        &mut fastrand::Rng::new(),
                    )?;
                    if !items.is_empty() {
                        drops.insert(key, items);
                    }
                    continue;
                }
                if trial.closed {
                    crate::play::trials::retire_prizes(room);
                } else {
                    crate::play::trials::prepare(room, &self.triggers);
                }
            }
            for (i, object) in room.objects.iter().enumerate() {
                if object
                    .device
                    .as_ref()
                    .is_some_and(|device| device.rank == 0)
                    || object.kind == Kind::Mine && object.trap.is_none()
                {
                    return Err("missing saved mechanism");
                }
                if object.actor.as_ref().is_some_and(|a| !a.gear.is_empty())
                    && !equipped.contains(&(key, i))
                {
                    return Err("missing saved equipment");
                }
            }
        }
        if revisit {
            for (key, code) in self.pits {
                if let Some(room) = region.rooms.get_mut(&key)
                    && let Some(obj) = room.objects.iter_mut().find(|o| o.code == code)
                {
                    obj.fall_in_pit();
                }
            }
        }
        region.name_elites();
        let checkpoint = checkpoint_room.and_then(|at| {
            let (_, code) = self.checkpoint.as_ref()?;
            let room = region.rooms.get(&at)?;
            let point = room
                .objects
                .iter()
                .find(|o| &o.code == code && o.kind == Kind::Checkpoint && o.opened)?;
            let feet = point.checkpoint_feet();
            room.contains_point(feet).then_some((at, feet))
        });
        if let Some((name, code)) = self.checkpoint
            && checkpoint.is_none()
        {
            recovery::warn(format_args!(
                "{} {name}: checkpoint {code} unavailable, using entrance",
                self.region
            ));
        }
        let at = checkpoint.map_or(region.start, |(at, _)| at);
        let room = region.rooms.remove(&at).ok_or("unknown return room")?;
        let floor = drops.remove(&at).unwrap_or_default();
        let journey = Journey {
            at,
            region_id: room.region.clone(),
            loot_level: self.loot_level,
            region,
            checkpoint,
            triggers: self.triggers,
            rooms,
            drops,
            ..Journey::default()
        };
        if matches!(purpose, Restore::Load(_)) {
            let feet = journey
                .arrival_feet(&room, false)
                .ok_or("missing return point")?;
            vision.enter(&room, at, &Player::new(feet));
        }
        Ok((journey, room, vision, floor))
    }
}

#[cfg(test)]
fn staged_land(id: &str) -> (impl Fn() -> Region, Catalog, PipData) {
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let mut lands: BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let bytes = lands.remove(id).unwrap();
    (move || postcard::from_bytes(&bytes).unwrap(), catalog, pip)
}

#[cfg(test)]
fn disk_copy(save: &JourneySave) -> JourneySave {
    postcard::from_bytes(&postcard::to_allocvec(save).unwrap()).unwrap()
}

#[test]
#[ignore = "requires the compiled artillery base"]
fn nest_progress_survives_room_healing_and_a_save_roundtrip() {
    let game = crate::content::test_game();
    let lands: BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let region: Region = postcard::from_bytes(&lands["art"]).unwrap();
    for id in ["eant", "ebloat"] {
        let (room, index) = region
            .rooms
            .values()
            .find_map(|room| {
                room.objects
                    .iter()
                    .position(|obj| obj.id == id)
                    .map(|i| (room, i))
            })
            .unwrap();
        let base = &room.objects[index];
        let mut active = base.clone();
        let brood = Brood {
            spawned: 12,
            thresholds: 3,
            wait: Some(49),
        };
        active.actor.as_mut().unwrap().brood = brood;
        active.leave_alive(base.hp * 0.4, false);
        assert_eq!(active.hp, base.hp);
        let delta = ObjectChange::between(base, &active, PropState::from(&active)).unwrap();
        let encoded = postcard::to_allocvec(&delta).unwrap();
        let restored: ObjectChange = postcard::from_bytes(&encoded).unwrap();
        let mut loaded = room.clone();
        restored.apply(&mut loaded, index).unwrap();
        assert_eq!(
            ObjectChange::brood(&loaded.objects[index]),
            Some(Brood {
                wait: None,
                ..brood
            })
        );
    }
}

#[test]
#[ignore = "requires the compiled camp challenges"]
fn camp_keeps_doors_and_claims_but_rebuilds_trial_interiors() {
    use bevy::prelude::{IVec2, vec2};
    let (camp, catalog, pip) = staged_land("rbl");
    let mut base = camp();
    base.scale_land(16);
    let lobby = *base.trial_origins.values().next().unwrap();
    let mut initial = camp();
    initial.scale_land(16);
    let (mut journey, mut room) = Journey::enter(initial, None).unwrap();
    let mut floor = journey.take_floor();
    let entrance = (journey.at, room.spawn_point().unwrap());
    assert_eq!(journey.recall_point(&room), Some(entrance));
    assert!(room.camp_base());
    let store = &journey.region.rooms[&[-1, 0, 0]];
    assert!(store.practice() && !store.train && !store.camp_base());
    for dir in [IVec2::X, IVec2::NEG_X] {
        let x = if dir.x > 0 { room.columns as f32 } else { 0. };
        for y in 0..room.rows {
            assert!(
                journey
                    .passage(&room, vec2(x, y as f32 + 0.5), Vec2::splat(0.1), dir)
                    .is_none()
            );
        }
    }
    let door = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Door && o.hp > 0.)
        .unwrap();
    room.objects[door].broken = true;
    room.objects[door].hp = 0.;
    let station = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Station && o.body && o.interactive)
        .unwrap();
    let authored = room.objects[station].center;
    room.objects[station].center[0] += 1.;
    room.objects[station].angle = 0.25;
    room.objects[station].interactive = false;
    journey.arrive_at(lobby, &mut room, &mut floor).unwrap();
    assert_eq!(journey.recall_point(&room), Some(entrance));
    let point = (lobby, Vec2::new(3., 2.));
    journey.checkpoint = Some(point);
    assert_eq!(journey.recall_point(&room), Some(point));
    journey.checkpoint = None;
    assert!(room.train);
    let training = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Training && o.body)
        .unwrap();
    let start = room.objects[training].center;
    room.objects[training].angle = 0.75;
    room.objects[training].center[0] += 2.;
    let check = JourneySave::snapshot_on_entry(&base, &journey, &room, &Vision::default()).unwrap();
    let (restored, active, ..) = check.restore(camp(), &catalog, &pip).unwrap();
    assert!(!active.objects[door].broken && active.objects[door].hp > 0.);
    assert_eq!(active.objects.len(), base.rooms[&entrance.0].objects.len());
    let furniture = &active.objects[station];
    assert_eq!(furniture.center, authored);
    assert_eq!(furniture.angle, 0.);
    assert!(furniture.raised_rank.is_none() && !furniture.interactive);
    let restored = &restored.region.rooms[&lobby].objects[training];
    assert_eq!(restored.angle, 0.);
    assert_eq!(restored.center, start);
    let doors: Vec<_> = room
        .objects
        .iter()
        .filter(|o| o.kind == Kind::Trial)
        .cloned()
        .collect();
    let mut targets = BTreeSet::new();
    let mut counts = [0; 3];
    for door in &doors {
        assert!(door.lock.level > 0 && !door.lock_key.is_empty());
        assert!(journey.gate(&room.region, door, None), "{}", door.label);
        let entry = journey.passage.take().unwrap();
        assert!(targets.insert(entry.to));
        journey.arrive_at(entry.to, &mut room, &mut floor).unwrap();
        let rule = room.trial.as_deref().unwrap();
        assert_eq!(rule.id, door.label);
        assert_eq!(Some(entry.feet), room.spawn_point());
        assert!(room.sight.map_off && !room.protects_player());
        let back = room
            .objects
            .iter()
            .find(|o| o.kind == Kind::Backtrack && o.uid == "begin")
            .unwrap();
        assert_eq!(back.enabled, !rule.sealed);
        let mut released = back.clone();
        if rule.sealed {
            counts[0] += 1;
            assert!(!journey.gate(&room.region, back, Some(&rule.id)));
            for &index in &rule.goals {
                assert_eq!(room.objects[index].actor.as_ref().unwrap().difficulty, 16.);
            }
            released.enabled = true;
        } else if !rule.waves.is_empty() {
            counts[1] += 1;
        } else {
            counts[2] += 1;
        }
        assert!(journey.gate(&room.region, &released, Some(&rule.id)));
        let leave = journey.passage.take().unwrap();
        assert_eq!(leave.to, lobby);
        assert_eq!(leave.feet, door.checkpoint_feet());
        journey.arrive_at(lobby, &mut room, &mut floor).unwrap();
    }
    assert_eq!(counts, [7, 6, 1]);
    // The same challenge in an expedition has already been cleared.
    journey.triggers.insert("prob_w_raiders".into());
    let arena = journey
        .region
        .trial_destination(lobby, "w_raiders")
        .unwrap();
    let boss = journey.region.trial_destination(lobby, "bossencl").unwrap();
    journey
        .arrive_at(base.start, &mut room, &mut floor)
        .unwrap();
    journey.drops.insert(journey.at, floor);
    journey.loot_level = 3;
    let save = JourneySave::snapshot_on_entry(&base, &journey, &room, &Vision::default()).unwrap();
    assert!(!save.session_rooms.is_empty());
    let saved = disk_copy(&save);
    assert!(saved.session_rooms.is_empty());
    assert!(saved.rooms.iter().all(|delta| {
        !base
            .rooms
            .values()
            .any(|r| r.trial.is_some() && r.name == delta.name)
    }));
    let (restored, ..) = saved.restore(camp(), &catalog, &pip).unwrap();
    assert_eq!(restored.region.scaled_level, Some(16));
    assert_eq!(restored.loot_level, 3);
    assert!(restored.triggers.contains("prob_w_raiders"));
    assert!(!restored.region.rooms[&arena].trial.as_ref().unwrap().closed);
    let mut floor = journey.take_floor();
    journey.arrive_at(arena, &mut room, &mut floor).unwrap();
    room.trial.as_mut().unwrap().closed = true;
    // Saving while still in a trial must not depend on its active entities.
    let inside = JourneySave::snapshot(&base, &journey, &room, None, [], []).unwrap();
    let (reloaded, ..) = inside.restore(camp(), &catalog, &pip).unwrap();
    assert_eq!(reloaded.at, base.start);
    let challenge = &reloaded.region.rooms[&arena];
    assert!(!challenge.trial.as_ref().unwrap().closed);
    assert!(challenge.objects.iter().any(|o| o.prize));
    assert!(
        challenge
            .objects
            .iter()
            .filter(|o| o.prize)
            .all(|o| !o.has_loot())
    );
    assert!(
        restored.region.rooms[&boss]
            .objects
            .iter()
            .filter(|o| o.kind == Kind::Backtrack)
            .all(|o| !o.enabled)
    );
}

#[test]
#[ignore = "requires the compiled camp and floor item definitions"]
fn surface_pickup_on_entry_is_a_single_saved_display_at_base() {
    let (camp, catalog, pip) = staged_land("rbl");
    let (mut journey, room) = Journey::enter(camp(), None).unwrap();
    let save =
        JourneySave::snapshot_on_entry(&camp(), &journey, &room, &Vision::default()).unwrap();
    let initial = journey.take_floor();
    assert!(journey.take_floor().is_empty());
    let (mut loaded, _, _, restored) = save.restore(camp(), &catalog, &pip).unwrap();
    assert!(loaded.take_floor().is_empty());
    for items in [&initial, &restored] {
        let [fan] = items.as_slice() else {
            panic!("expected one display fan")
        };
        assert_eq!(fan.id, "fan");
        assert!(!fan.selectable() && !fan.available_for_lift());
        assert_eq!(fan.velocity, Vec2::ZERO);
    }
}

#[test]
fn rolled_locks_keep_their_challenge_after_unlocking() {
    let base = Lock {
        kind: 1,
        level: 1,
        initial: 1,
        mastery: 0,
        base: 1.5,
        chance: 0.85,
        low: 0.4,
        difficulty: 0.,
        boost: false,
        health: 10.,
        attempts: -100,
        failures: FailedAttempts::default(),
        no_block: false,
        no_bypass: false,
    };
    let mut rng = fastrand::Rng::with_seed(15);
    let stats = crate::play::Vitals::new(Default::default());
    let mut outcomes = BTreeSet::new();
    for _ in 0..128 {
        let mut rolled = base.clone();
        rolled.generate(&mut rng);
        if !outcomes.insert(rolled.level) {
            continue;
        }
        let challenge = rolled.challenge();
        rolled.failures.record();
        let mut retry = base.clone();
        retry.restore(rolled.snapshot()).unwrap();
        if retry.level > 0 && retry.mastery == 0 {
            assert_eq!(retry.success_chance(&stats, retry.level), 0.55);
            retry.mastery = 1;
            assert_eq!(retry.success_chance(&stats, retry.level), 0.);
        }
        rolled.level = 0;
        let mut loaded = base.clone();
        loaded.restore(rolled.snapshot()).unwrap();
        assert_eq!((loaded.level, loaded.challenge()), (0, challenge));
    }
    assert_eq!(outcomes, BTreeSet::from([0, 1, 2]));
    let mut invalid = base.snapshot();
    invalid.initial = 9;
    assert!(base.clone().restore(invalid).is_err());
    let mut jammed = base.clone();
    jammed.level = 100;
    let mut restored = base;
    restored.restore(jammed.snapshot()).unwrap();
    assert_eq!(restored.level, 100);
}

#[test]
#[ignore = "requires the compiled terminal placements"]
fn terminal_alarm_replaces_lock_and_clears_to_normal_access() {
    let (room, index) = LIBRARIES["random_stable"]
        .templates
        .iter()
        .find_map(|template| {
            let i = template.room.objects.iter().position(|o| {
                o.kind == Kind::Terminal && o.lock.level > 0 && o.trap.is_some_and(|t| t.fixed)
            })?;
            Some((&template.room, i))
        })
        .unwrap();
    let original = &room.objects[index];
    let mut guarded = original.clone();
    guarded
        .trap
        .as_mut()
        .unwrap()
        .generate(&mut fastrand::Rng::with_seed(0));
    let alarm = guarded.active_trap().unwrap();
    assert!(alarm.alarm);
    let conflict = ObjectChange::between(original, &guarded, PropState::from(&guarded)).unwrap();
    assert!(conflict.apply(&mut room.clone(), index).is_err());
    guarded.select_terminal_security();
    let change = ObjectChange::between(original, &guarded, PropState::from(&guarded)).unwrap();
    let mut restored = room.clone();
    change.clone().apply(&mut restored, index).unwrap();
    assert_eq!(restored.objects[index].lock.level, 0);
    assert_eq!(
        restored.objects[index].active_trap().unwrap().level,
        alarm.level
    );
    assert_eq!(guarded.lock.level, 0);
    assert_eq!(guarded.challenge(), 2 * u32::from(alarm.initial));
    guarded.trap.as_mut().unwrap().level = 0;
    let cleared = ObjectChange::between(original, &guarded, PropState::from(&guarded)).unwrap();
    let mut restored = room.clone();
    cleared.apply(&mut restored, index).unwrap();
    let loaded = &restored.objects[index];
    assert!(loaded.active_trap().is_none() && loaded.lock.level == 0);
    let mut gated = room.clone();
    gated.objects[index].lock_key = "key_encl".into();
    assert!(change.apply(&mut gated, index).is_err());
    guarded.lock.clone_from(&original.lock);
    guarded.lock_key = "key_encl".into();
    guarded.select_terminal_security();
    gated.objects[index] = guarded;
    let keyed = &mut gated.objects[index];
    assert_eq!(keyed.lock_key, "key_encl");
    assert!(keyed.active_trap().is_none() && keyed.lock.level > 0);
}

#[test]
#[ignore = "requires the compiled tutorial and inventory"]
fn guarded_containers_keep_both_stages() {
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let base: Region = game.decode("region").unwrap();
    let (mut journey, home) = Journey::enter(game.decode("region").unwrap(), None).unwrap();
    let mut expected = Vec::new();
    for (&key, room) in &mut journey.region.rooms {
        for (i, obj) in room.objects.iter_mut().enumerate() {
            let Some(t) = obj.trap.as_mut().filter(|t| t.fixed && t.active()) else {
                continue;
            };
            if expected.is_empty() {
                t.level = 0;
            } else {
                t.failures.record();
            }
            expected.push((key, i, t.flags(), t.failures, obj.lock.snapshot()));
        }
    }
    assert!(expected.len() >= 2);
    let save = JourneySave::snapshot_on_entry(&base, &journey, &home, &Vision::default()).unwrap();
    let saved = disk_copy(&save);
    let (loaded, _, _, _) = saved
        .restore(game.decode("region").unwrap(), &catalog, &pip)
        .unwrap();
    for (key, i, flags, failures, lock) in expected {
        let obj = &loaded.region.rooms[&key].objects[i];
        assert_eq!(obj.trap.unwrap().flags(), flags);
        assert_eq!(obj.trap.unwrap().failures, failures);
        assert_eq!(obj.lock.snapshot(), lock);
    }
}

#[test]
#[ignore = "requires the compiled tutorial"]
fn only_loading_restores_the_pit_crate_and_closes_the_timed_door() {
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let mut base: Region = game.decode("region").unwrap();
    let (mut journey, home) = Journey::enter(game.decode("region").unwrap(), None).unwrap();
    let (key, door, cargo) = journey
        .region
        .rooms
        .iter()
        .find_map(|(&key, room)| {
            let door = room
                .objects
                .iter()
                .position(|o| o.kind == Kind::Door && o.enabled && !o.broken && !o.opened)?;
            let cargo = room
                .objects
                .iter()
                .position(|o| o.kind != Kind::Container && o.has_body() && o.spawns_entity())?;
            Some((key, door, cargo))
        })
        .unwrap();
    base.rooms.get_mut(&key).unwrap().objects[door].auto_close = 1.;
    let cargo_interactive = !base.rooms[&key].objects[cargo].interactive;
    let room = journey.region.rooms.get_mut(&key).unwrap();
    room.objects[door].auto_close = 1.;
    room.set_door(door, true);
    let center = room.objects[door].center;
    room.objects[cargo].remember_position(center);
    room.objects[cargo].interactive = cargo_interactive;
    room.objects[cargo].fall_in_pit();
    assert!(!room.objects[cargo].spawns_entity());
    let save = JourneySave::snapshot_on_entry(&base, &journey, &home, &Vision::default()).unwrap();
    let mut visit: Region = game.decode("region").unwrap();
    visit.rooms.get_mut(&key).unwrap().objects[door].auto_close = 1.;
    let (revisited, ..) = save.clone().resume_visit(visit, &catalog, &pip).unwrap();
    assert!(!revisited.region.rooms[&key].objects[cargo].spawns_entity());
    let saved = disk_copy(&save);
    assert!(saved.pits.is_empty());
    let authored = base.rooms[&key].objects[cargo].center;
    let (loaded, _, _, _) = saved.restore(base, &catalog, &pip).unwrap();
    let room = &loaded.region.rooms[&key];
    assert_eq!(room.objects[cargo].center, authored);
    assert!(room.objects[cargo].spawns_entity());
    assert_eq!(room.objects[cargo].interactive, cargo_interactive);
    assert!(!room.objects[door].opened);
}

#[test]
#[ignore = "requires the compiled tutorial and inventory"]
fn fixed_map_rebuilds_terrain_and_both_spent_and_disarmed_charges() {
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let base: Region = game.decode("region").unwrap();
    let (mut journey, home) = Journey::enter(game.decode("region").unwrap(), None).unwrap();
    let find = |predicate: &dyn Fn(&Object) -> bool| {
        base.rooms
            .iter()
            .find_map(|(&at, room)| room.objects.iter().position(predicate).map(|i| (at, i)))
            .unwrap()
    };
    let (site, source) = find(&|o| o.terrain.is_some());
    let blast = &mut journey.region.rooms.get_mut(&site).unwrap().objects[source];
    blast.broken = true;
    blast.enabled = false;
    blast.interactive = false;
    blast.sign = false;
    assert!(blast.hp > 0.);
    let room = journey.region.rooms.get_mut(&site).unwrap();
    let salvaged = room
        .objects
        .iter()
        .enumerate()
        .find(|(i, o)| *i != source && o.terrain.is_some())
        .unwrap()
        .0;
    let charge = &mut room.objects[salvaged];
    charge.broken = true;
    charge.enabled = false;
    charge.interactive = false;
    charge.sign = false;
    let hole = room
        .tiles
        .iter()
        .position(|t| t.solid && t.hp > 0. && t.door.is_none())
        .unwrap();
    room.open_breach(hole);

    // The tutorial includes a living unit with reduced HP at its placement.
    let (at, index) = find(&|o| o.kind == Kind::Creature && o.hp < base.encounters[&o.id].hp);
    let resident = &mut journey.region.rooms.get_mut(&at).unwrap().objects[index];
    let full = resident.hp;
    resident.hp *= 0.5;
    let mut sight = Vision::default();
    sight.enter(&journey.region.rooms[&site], site, &Player::new(Vec2::ONE));
    sight.enter(&home, journey.at, &Player::new(home.spawn_point().unwrap()));
    let save = JourneySave::snapshot_on_entry(&base, &journey, &home, &sight).unwrap();
    let (visiting, _, sight, _) = save
        .clone()
        .resume_visit(game.decode("region").unwrap(), &catalog, &pip)
        .unwrap();
    let same_session = &visiting.region.rooms[&site];
    assert!(!same_session.tiles[hole].solid && same_session.tiles[hole].broken);
    assert!(same_session.objects[source].broken && same_session.objects[salvaged].broken);
    assert!(sight.snapshot(site).is_some());

    // An inactive land read from disk also goes through resume_visit when
    // approached from the map. Its old visibility must not survive the wall.
    let saved = disk_copy(&save);
    let (returned, _, sight, _) = saved
        .clone()
        .resume_visit(game.decode("region").unwrap(), &catalog, &pip)
        .unwrap();
    assert!(returned.region.rooms[&site].tiles[hole].solid);
    assert!(!returned.region.rooms[&site].objects[source].broken);
    assert!(sight.snapshot(site).is_none());
    let (mut loaded, home, vision, _) = saved
        .restore(game.decode("region").unwrap(), &catalog, &pip)
        .unwrap();
    let blast = &loaded.region.rooms[&site].objects[source];
    assert!(!blast.broken && blast.enabled && blast.interactive);
    let spent = &loaded.region.rooms[&site].objects[salvaged];
    assert!(!spent.broken && spent.enabled && spent.interactive);
    assert!(loaded.region.rooms[&site].tiles[hole].solid);
    assert_eq!(loaded.at, base.start);
    let resident = &mut loaded.region.rooms.get_mut(&at).unwrap().objects[index];

    assert_eq!(resident.hp, full);
    JourneySave::snapshot_on_entry(&base, &loaded, &home, &vision).unwrap();
}

#[test]
#[ignore = "requires the compiled tutorial"]
fn a_hint_target_is_a_partition_not_a_remotely_opened_door() {
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let base = || game.decode::<Region>("region").unwrap();
    let (mut journey, home) = Journey::enter(base(), None).unwrap();
    let key = [1, 0, 0];
    let room = journey.region.rooms.get_mut(&key).unwrap();
    let index = room
        .objects
        .iter()
        .position(|o| o.uid == "trSign2")
        .unwrap();
    let cell = room.objects[index].door_bounds().min;
    let hit = crate::breakable::WallHit {
        cell,
        damage: 100.,
        impulse: Vec2::ZERO,
        decal: 0,
        point: None,
        audible: false,
    };
    assert!(crate::breakable::apply_hit(room, &hit));
    let save =
        JourneySave::snapshot_on_entry(&base(), &journey, &home, &Vision::default()).unwrap();
    let (visiting, ..) = save.clone().resume_visit(base(), &catalog, &pip).unwrap();
    let room = &visiting.region.rooms[&key];
    assert!(room.objects[index].broken && !room.tile(cell.x, cell.y).solid);

    let saved = disk_copy(&save);
    let (mut loaded, ..) = saved.restore(base(), &catalog, &pip).unwrap();
    let room = loaded.region.rooms.get_mut(&key).unwrap();
    let board = &room.objects[index];
    assert!(!board.broken && !board.opened && board.hp > 0.);
    assert!(room.tile(cell.x, cell.y).solid);
    assert!(crate::breakable::apply_hit(room, &hit));
}

#[test]
#[ignore = "requires the compiled raiders land"]
fn fixed_reload_restores_soft_walls_and_leaves_breached_doors_open() {
    use crate::breakable::{WallHit, apply_hit};
    let (base, catalog, pip) = staged_land("raiders");
    let (mut journey, mut home) = Journey::enter(base(), None).unwrap();
    let break_soft_walls = |room: &mut Room| {
        let mut counts = [0, 0];
        for i in 0..room.tiles.len() {
            let tile = room.tiles[i];
            if !tile.solid
                || tile.door.is_some()
                || tile.threshold > 10.
                || !matches!(tile.mat, 3 | 4)
            {
                continue;
            }
            let cell = bevy::prelude::ivec2(i as i32 % room.columns, i as i32 / room.columns);
            let hit = WallHit {
                cell,
                impulse: Vec2::ZERO,
                damage: 150.,
                decal: 0,
                audible: false,
                point: None,
            };
            assert!(apply_hit(room, &hit), "{} {cell:?} {tile:?}", room.name);
            assert!(!room.tiles[i].solid);
            counts[usize::from(tile.mat - 3)] += 1;
        }
        counts
    };
    let mut counts = BTreeMap::new();
    let mut doors = BTreeSet::new();
    for room in journey.region.rooms.values_mut().chain([&mut home]) {
        counts.insert(room.name.clone(), break_soft_walls(room));
        for i in 0..room.objects.len() {
            let o = &mut room.objects[i];
            if o.kind == Kind::Door && o.hp > 0. && o.enabled && o.auto_close == 0. {
                doors.insert(o.code.clone());
                o.hp = 0.;
                o.broken = true;
                o.interactive = false;
                room.set_door(i, true);
            }
        }
    }
    assert!(!doors.is_empty());
    assert!((0..2).all(|i| counts.values().any(|n| n[i] > 0)));
    let save =
        JourneySave::snapshot_on_entry(&base(), &journey, &home, &Vision::default()).unwrap();
    let (visiting, entry, ..) = save.clone().resume_visit(base(), &catalog, &pip).unwrap();
    for room in visiting.region.rooms.values().chain([&entry]) {
        for o in room.objects.iter().filter(|o| doors.contains(&o.code)) {
            assert!(o.broken && o.opened && o.hp == 0., "{}", o.code);
        }
        let holes = room
            .tiles
            .iter()
            .filter(|t| t.broken && !t.solid && matches!(t.mat, 3 | 4) && t.door.is_none())
            .count();
        assert_eq!(holes, counts[&room.name].iter().sum::<usize>());
    }
    let (mut loaded, mut home, ..) = save.restore(base(), &catalog, &pip).unwrap();
    for room in loaded.region.rooms.values_mut().chain([&mut home]) {
        assert_eq!(break_soft_walls(room), counts[&room.name]);
        for i in 0..room.objects.len() {
            let o = &room.objects[i];
            if !doors.remove(&o.code) {
                continue;
            }
            assert!(!o.broken && o.hp > 0., "{}", o.code);
            if o.interactive {
                assert!(o.opened && o.lock.level == 0, "{}", o.code);
            }
            if matches!(o.id.as_str(), "window1" | "septum") {
                assert!(!o.opened);
                let cell = o.door_bounds().min;
                assert_eq!(room.tile(cell.x, cell.y).door_index(), Some(i));
                let hit = WallHit {
                    cell,
                    impulse: Vec2::ZERO,
                    damage: 30.,
                    decal: 0,
                    audible: false,
                    point: None,
                };
                assert!(apply_hit(room, &hit), "{} {cell:?}", room.name);
            }
        }
    }
    assert!(doors.is_empty());
}

#[test]
#[ignore = "requires the compiled tutorial and inventory"]
fn room_edges_and_fallen_boxes_keep_a_valid_checkpoint() {
    use crate::physics::Layer;
    use crate::play::{Depth, Focus, boxes};
    use avian2d::prelude::{LinearVelocity, Rotation};
    use bevy::ecs::system::RunSystemOnce;

    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let base: Region = game.decode("region").unwrap();
    let (mut journey, home) = Journey::enter(game.decode("region").unwrap(), None).unwrap();
    journey.region.rooms.insert(journey.at, home);
    let at = [2, 1, 0];
    journey.at = at;
    assert!(journey.region.shafts.contains(&journey.at));
    let mut room = journey.region.rooms.remove(&at).unwrap();
    let index = room.objects.iter().position(|o| o.body).unwrap();
    let object = &mut room.objects[index];
    let below = [2, 2, 0];
    object.remember_position([24., 3.]);
    object.raised_rank = Some(0);
    let mut world = World::new();
    spawn_environment(&mut world.commands(), &room, &journey, Default::default());
    world.flush();
    let entity = world
        .query::<ActiveProp>()
        .iter(&world)
        .find(|a| a.prop.0 == index)
        .unwrap()
        .entity;
    assert_eq!(world.get::<Depth>(entity).unwrap().0, 0);
    world.spawn((
        crate::play::Vitals::new(pip.physiology),
        crate::inventory::Inventory::default(),
        crate::motor::Player::new(Vec2::ZERO),
    ));
    world.init_resource::<crate::play::LootRolls>();
    world.init_resource::<bevy::prelude::Messages<crate::play::ItemTaken>>();
    world.init_resource::<bevy::prelude::Messages<crate::play::Trigger>>();
    world.insert_resource(catalog);
    world.insert_resource(pip);
    world.insert_resource(journey);
    world.insert_resource(room);
    world.insert_resource(Focus {
        carried: Some(entity),
        ..Default::default()
    });
    world.entity_mut(entity).insert((
        Layer::carried(),
        Position::from_xy(-0.5, 6.),
        Rotation::radians(std::f32::consts::FRAC_PI_6),
        LinearVelocity(Vec2::NEG_X),
    ));
    world.run_system_once(boxes::room_edges).unwrap();
    assert!(world.get::<Position>(entity).unwrap().x > 0.);
    assert_eq!(world.get::<LinearVelocity>(entity).unwrap().x, 0.);
    let right = world.resource::<Room>().columns as f32;
    world
        .entity_mut(entity)
        .insert((Position::from_xy(right, 6.), LinearVelocity(Vec2::X)));
    world.run_system_once(boxes::room_edges).unwrap();
    assert!(world.get::<Position>(entity).unwrap().x < right);
    assert_eq!(world.get::<LinearVelocity>(entity).unwrap().x, 0.);
    world.entity_mut(entity).insert((
        Position::from_xy(24., 0.),
        LinearVelocity(Vec2::NEG_Y),
        Layer::carried(),
    ));
    world.run_system_once(boxes::room_edges).unwrap();
    assert!(world.get::<Position>(entity).unwrap().y > 0.);
    assert_eq!(world.get::<LinearVelocity>(entity).unwrap().y, 0.);
    assert_eq!(world.resource::<Focus>().carried, Some(entity));
    world.resource_mut::<Focus>().carried = None;
    world.entity_mut(entity).insert(Layer::Movable.layers());
    world.run_system_once(boxes::room_edges).unwrap();
    assert!(world.get::<Prop>(entity).is_some());
    world.entity_mut(entity).insert(LinearVelocity(Vec2::NEG_Y));
    world.run_system_once(boxes::room_edges).unwrap();
    assert!(world.get::<Prop>(entity).is_none());
    assert!(world.resource::<Focus>().carried.is_none());
    world.resource_scope(|world, mut journey: bevy::prelude::Mut<Journey>| {
        world.resource_scope(|world, mut current: bevy::prelude::Mut<Room>| {
            journey.deliver(Some(&mut current), &mut world.commands());
        });
    });
    world.flush();
    let mut props = world.query::<ActiveProp>();
    let room = world.resource::<Room>();
    assert!(!room.objects[index].spawns_entity());
    assert_eq!(room.objects[index].raised_rank, None);
    let save = JourneySave::snapshot(
        &base,
        world.resource::<Journey>(),
        room,
        Some(&Vision::default()),
        props.iter(&world),
        [],
    )
    .unwrap();
    let (loaded, current, vision, _) = save
        .restore(
            game.decode("region").unwrap(),
            world.resource::<Catalog>(),
            world.resource::<PipData>(),
        )
        .unwrap();
    let restored = &loaded.region.rooms[&at].objects[index];
    assert!(restored.spawns_entity());
    assert_eq!(restored.center, base.rooms[&at].objects[index].center);
    assert_eq!(restored.raised_rank, None);
    assert!(loaded.traffic.origins.is_empty());
    assert_eq!(
        loaded.region.rooms[&below].objects.len(),
        base.rooms[&below].objects.len()
    );
    JourneySave::snapshot_on_entry(&base, &loaded, &current, &vision).unwrap();
}

#[test]
#[ignore = "requires compiled expedition libraries and inventory"]
fn trial_visit_keeps_latched_goals_and_power_but_expires_timed_switches() {
    let (catalog, pip) = crate::content::test_game().test_inventory();
    let book = &LIBRARIES["random_plant"];
    let mut run = book.start(12, 2);
    run.seed = 17;
    for name in ["buttons1", "generator", "tower2"] {
        let plan = BTreeMap::from([([1, 0], name.to_owned())]);
        let build = || book.build_with_trials(&run, &plan).unwrap();
        let (mut journey, current) = Journey::enter(build(), None).unwrap();
        let key = [1, 0, 3];
        let room = journey.region.rooms.get_mut(&key).unwrap();
        let mut expected = Vec::new();
        for (i, o) in room.objects.iter_mut().enumerate() {
            if (o.kind == Kind::Button
                && (o.uid == "buttons1F1" || o.auto_close > 0. || o.id == "generat"))
                || o.kind == Kind::Platform
            {
                o.opened = true;
                expected.push((i, name != "tower2" && o.auto_close == 0.));
            }
            if o.uid == "genA1" {
                o.enabled = true;
            }
        }
        assert!(expected.len() >= 2);
        if name == "generator" {
            room.set_power(GridPower::On);
        }
        let snapshot =
            JourneySave::snapshot_on_entry(&build(), &journey, &current, &Vision::default())
                .unwrap();
        let (loaded, ..) = snapshot.resume_visit(build(), &catalog, &pip).unwrap();
        let room = &loaded.region.rooms[&key];
        assert!(!room.trial.as_ref().unwrap().closed);
        for (index, pressed) in expected {
            assert_eq!(room.objects[index].opened, pressed, "{name} {index}");
        }
        if name == "generator" {
            assert_eq!(room.power(), Some(GridPower::On));
            assert!(room.objects.iter().any(|o| o.uid == "genA1" && o.enabled));
        }
    }
}

#[test]
#[ignore = "requires the compiled laser trial"]
fn a_destroyed_laser_can_still_send_its_door_command_after_a_map_visit() {
    let (catalog, pip) = crate::content::test_game().test_inventory();
    let book = &LIBRARIES["random_stable"];
    let mut run = book.start(12, 2);
    run.seed = 17;
    let plan = BTreeMap::from([([0, 1], "lasertag".into())]);
    let build = || book.build_with_trials(&run, &plan).unwrap();
    let (mut journey, current) = Journey::enter(build(), None).unwrap();
    let key = [0, 1, 3];
    let room = journey.region.rooms.get_mut(&key).unwrap();
    let laser = room
        .objects
        .iter()
        .position(|o| o.device.is_some() && o.all_action == "open" && o.group == "d1")
        .unwrap();
    let origin = room.objects[laser].center.into();
    crate::play::devices::spent_device(
        &mut room.objects[laser],
        origin,
        &pip,
        &mut fastrand::Rng::with_seed(17),
    );
    let pending = &mut journey.rooms.entry(key).or_default().motion.pending;
    crate::play::devices::activate_group(room, laser, |event| pending.push(event));
    assert!(matches!(pending[..], [Trigger::Use(i)] if i == laser));

    let snapshot =
        JourneySave::snapshot_on_entry(&build(), &journey, &current, &Vision::default()).unwrap();
    let (mut loaded, ..) = snapshot.resume_visit(build(), &catalog, &pip).unwrap();
    let pending = loaded.take_residents(key).motion.pending;
    assert!(matches!(pending[..], [Trigger::Use(i)] if i == laser));
}

#[test]
#[ignore = "requires compiled expedition libraries and inventory"]
fn expedition_keeps_wall_damage_and_openings_during_a_live_visit() {
    use crate::breakable::{WallHit, apply_hit};

    let (catalog, pip) = crate::content::test_game().test_inventory();
    let book = &LIBRARIES["random_plant"];
    let mut run = book.start(12, 2);
    run.seed = 17;
    let base = book.build(&run).unwrap();
    let (mut journey, mut here) = Journey::enter(book.build(&run).unwrap(), None).unwrap();
    let strike = |room: &mut Room, i: usize, damage| {
        let i = i as i32;
        let cell = bevy::prelude::ivec2(i % room.columns, i / room.columns);
        apply_hit(
            room,
            &WallHit {
                cell,
                damage,
                impulse: Vec2::ZERO,
                decal: 0,
                audible: false,
                point: None,
            },
        )
    };
    let mut wall = here
        .tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| t.solid && t.door.is_none() && t.hp > t.threshold.ceil().max(1.))
        .map(|(i, _)| i);
    let hole = wall.next().unwrap();
    let crack = wall.next().unwrap();
    let hit = here.tiles[crack].threshold.ceil().max(1.);
    assert!(!strike(&mut here, crack, hit));
    let hp = here.tiles[crack].hp;
    assert_eq!(hp, base.rooms[&journey.at].tiles[crack].hp - hit);
    assert!(strike(&mut here, hole, 1e6));

    // A door can be opened with one of its cells already weakened.
    let (&at, i) = journey
        .region
        .rooms
        .iter()
        .filter(|(_, room)| room.trial.is_none())
        .find_map(|(at, room)| {
            room.tiles
                .iter()
                .position(|t| t.door.is_some() && t.solid && t.hp > t.threshold.ceil().max(1.))
                .map(|i| (at, i))
        })
        .unwrap();
    let room = journey.region.rooms.get_mut(&at).unwrap();
    let door = room.tiles[i].door_index().unwrap();
    let hit = room.tiles[i].threshold.ceil().max(1.);
    assert!(!strike(room, i, hit));
    let door_hp = room.tiles[i].hp;
    assert_eq!(door_hp, base.rooms[&at].tiles[i].hp - hit);
    room.set_door(door, true);
    let saved = JourneySave::snapshot_on_entry(&base, &journey, &here, &Vision::default()).unwrap();
    let check = |map: &Journey, room: &Room| {
        let tile = room.tiles[hole];
        assert!(tile.broken && !tile.solid && tile.opacity == 0. && tile.hp == 0.);
        assert!(room.tiles[crack].solid && room.tiles[crack].hp == hp);
        assert_eq!(map.region.rooms[&at].tiles[i].hp, door_hp);
    };
    let (map, room, ..) = saved
        .resume_visit(book.build(&run).unwrap(), &catalog, &pip)
        .unwrap();
    check(&map, &room);
    let saved = JourneySave::snapshot_on_entry(&base, &map, &room, &Vision::default()).unwrap();
    let (map, room, ..) = saved.resume_visit(base, &catalog, &pip).unwrap();
    check(&map, &room);
}

#[test]
#[ignore = "requires compiled expedition libraries and inventory"]
fn unfinished_trial_restores_the_original_floor_and_water() {
    use crate::{
        breakable::{WallHit, apply_hit},
        play::events,
    };
    use bevy::ecs::system::RunSystemOnce;
    use bevy::prelude::Messages;
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let book = &LIBRARIES["random_plant"];
    let mut run = book.start(12, 2);
    run.seed = 17;
    let plan = BTreeMap::from([([1, 0], "sliv".to_owned())]);
    let base = book.build_with_trials(&run, &plan).unwrap();
    let (mut journey, current) =
        Journey::enter(book.build_with_trials(&run, &plan).unwrap(), None).unwrap();
    let at = [1, 0, 3];
    let count = |room: &Room| room.tiles.iter().filter(|t| t.water).count();
    let mut vision = Vision::default();
    vision.enter(
        &current,
        journey.at,
        &Player::new(current.spawn_point().unwrap()),
    );
    let room = journey.region.rooms.get_mut(&at).unwrap();
    assert_eq!(count(room), 428);
    let button = room
        .objects
        .iter()
        .position(|o| o.id == "detonator")
        .unwrap();
    let charge = room.objects.iter().position(|o| o.uid == "slivA2").unwrap();
    let rank = room.objects[charge].device.as_ref().unwrap().rank;
    let detonate = |room: &mut Room| {
        let control = &room.objects[button];
        assert!(control.interactive && control.enabled && !control.opened);
        assert_eq!(room.objects[charge].device.as_ref().unwrap().rank, rank);
        let mut world = events::switch_world(game, room.clone(), Vec2::ZERO);
        world.write_message(events::Trigger::Use(button));
        world.run_system_once(events::resolve).unwrap();
        assert_eq!(
            world
                .resource::<Messages<crate::play::burst::Burst>>()
                .len(),
            1
        );
        *room = world.remove_resource::<Room>().unwrap();
        assert!(room.objects[charge].broken);
    };
    detonate(room);
    let breach = |room: &mut Room, x| {
        let cell = bevy::prelude::ivec2(x, room.rows - 1 - 22);
        assert!(apply_hit(
            room,
            &WallHit {
                impulse: bevy::prelude::Vec2::ZERO,
                decal: 9,
                audible: true,
                cell,
                point: None,
                damage: 1000.,
            }
        ));
    };
    breach(room, 7);
    room.advance_water(1.);
    assert!(count(room) < 428 && count(room) > 261);
    room.advance_water(23.);
    assert_eq!(count(room), 261);
    let art = room.artwork();
    let source = art
        .strip_prefix('@')
        .and_then(|name| name.split_once('/'))
        .map_or(art, |(_, source)| source)
        .to_owned();
    room.set_power(GridPower::On);
    room.set_power(GridPower::Off);
    let expected = room.artwork().to_owned();
    assert!(expected.ends_with(&source) && !expected.contains("power-on"));
    let saved = JourneySave::snapshot_on_entry(&base, &journey, &current, &vision).unwrap();
    let (mut loaded, home, sight, _) = saved
        .resume_visit(book.build_with_trials(&run, &plan).unwrap(), &catalog, &pip)
        .unwrap();
    let room = loaded.region.rooms.get_mut(&at).unwrap();
    assert!(!room.trial.as_ref().unwrap().closed);
    assert_eq!(room.power(), Some(GridPower::Off));
    assert!(loaded.triggers.is_empty());
    assert_eq!(count(room), 428);
    detonate(room);
    breach(room, 7);
    for x in 23..=25 {
        breach(room, x);
    }
    room.advance_water(26.);
    assert_eq!(count(room), 0);
    room.trial.as_mut().unwrap().closed = true;
    let completed = JourneySave::snapshot_on_entry(&base, &loaded, &home, &sight).unwrap();
    let (again, ..) = completed.resume_visit(base, &catalog, &pip).unwrap();
    let finished = &again.region.rooms[&at];
    assert!(finished.objects[charge].broken);
    assert_eq!(count(finished), 0);
}

#[test]
#[ignore = "requires the compiled expedition library and inventory"]
fn factory_return_keeps_checkpoint_and_defeated_residents() {
    let (catalog, pip) = crate::content::test_game().test_inventory();
    let book = &LIBRARIES["random_plant"];

    let mut rolled_elite = false;
    let mut verify = |stage, seed, level| -> Result<(), String> {
        let mut run = book.start(level, stage);
        run.seed = seed;
        let base = book.build(&run)?;
        let repeated = book.build(&run)?;
        // Compare the generated baseline before the independent lock and
        // equipment rolls in Journey::enter. Both must survive a round trip.
        if postcard::to_allocvec(&base).unwrap() != postcard::to_allocvec(&repeated).unwrap() {
            return Err("same seed generated a different region".into());
        }
        let (mut journey, mut room) = Journey::enter(repeated, None)?;
        let shoe = room
            .objects
            .iter_mut()
            .find(|o| o.kind == Kind::Bonus)
            .ok_or("missing horseshoe")?;
        shoe.opened = true;
        let collected = shoe.code.clone();
        if seed == 17 {
            journey.spotted(None);
        }
        let point = room
            .objects
            .iter_mut()
            .find(|o| o.kind == Kind::Checkpoint)
            .ok_or("missing entry checkpoint")?;
        assert_eq!(point.teleporter, stage == 0);
        assert!(point.opened);
        let feet = point.checkpoint_feet();
        assert_eq!(journey.checkpoint, Some((journey.at, feet)));
        let mut vision = Vision::default();
        vision.enter(&room, journey.at, &Player::new(feet));

        let reload = |changes: JourneySave| -> Result<_, String> {
            let (loaded, here, vision, _) =
                changes.resume_visit(book.build(&run)?, &catalog, &pip)?;
            if loaded.at != base.start || loaded.checkpoint != Some((base.start, feet)) {
                return Err("lost the active checkpoint".into());
            }
            Ok((loaded, here, vision))
        };
        let first = JourneySave::snapshot_on_entry(&base, &journey, &room, &vision)?;
        let (mut loaded, entrance, vision) = reload(first)?;
        assert_eq!(loaded.discovered(&entrance.region), seed == 17);
        assert!(
            entrance
                .objects
                .iter()
                .any(|o| o.code == collected && o.opened)
        );
        assert_eq!(
            entrance
                .objects
                .iter()
                .filter(|o| o.kind == Kind::Bonus && !o.opened)
                .count(),
            4
        );
        let gear = |o: &Object| {
            o.actor
                .as_ref()?
                .equipped
                .as_ref()
                .map(|g| (g.id.clone(), g.variant))
        };
        for (at, original) in &journey.region.rooms {
            let restored = &loaded.region.rooms[at];
            for (a, b) in original.objects.iter().zip(&restored.objects) {
                if let Some(actor) = a.actor.as_ref().filter(|a| a.hero > 0) {
                    assert_eq!(b.actor.as_ref().unwrap().hero, actor.hero);
                    assert_eq!((&a.label, a.full_health()), (&b.label, b.full_health()));
                    if original.trial.is_none() && a.label.starts_with("elite_") {
                        rolled_elite = true;
                        let index: u16 = a.label["elite_".len()..].parse().unwrap();
                        assert!(actor.elite_names.as_ref().unwrap().contains(&index));
                    }
                }
                if a.lock.snapshot() != b.lock.snapshot() || gear(a) != gear(b) {
                    return Err(format!("rerolled lock or equipment at {at:?}/{}", a.code));
                }
            }
        }
        let (at, index) = loaded
            .region
            .rooms
            .iter()
            .find_map(|(&at, r)| {
                r.objects
                    .iter()
                    .position(|o| o.kind == Kind::Creature && o.hp > 0.)
                    .map(|index| (at, index))
            })
            .ok_or("no living resident away from the entrance")?;
        loaded.region.rooms.insert(loaded.at, entrance);
        loaded.at = at;
        let battle = loaded.region.rooms.remove(&at).unwrap();
        let mut world = World::new();
        spawn_environment(&mut world.commands(), &battle, &loaded, Default::default());
        world.flush();
        let target = world
            .query::<(bevy::prelude::Entity, &Prop, &Health)>()
            .iter(&world)
            .find(|(_, prop, _)| prop.0 == index)
            .unwrap()
            .0;
        if level > 30 {
            let full = world.get::<Health>(target).unwrap().0;
            world.get_mut::<Health>(target).unwrap().0 = full * 0.33;
            let injured = JourneySave::snapshot(
                &base,
                &loaded,
                &battle,
                Some(&vision),
                world.query::<ActiveProp>().iter(&world),
                [],
            )?;
            let (reentered, _, _) = reload(injured)?;
            assert_eq!(reentered.region.rooms[&at].objects[index].hp, full);
        }
        world.get_mut::<Health>(target).unwrap().0 = 0.;
        let after = JourneySave::snapshot(
            &base,
            &loaded,
            &battle,
            Some(&vision),
            world.query::<ActiveProp>().iter(&world),
            [],
        )?;
        let (returned, _, _) = reload(after)?;
        let defeated = &returned.region.rooms[&at].objects[index];
        if defeated.code != battle.objects[index].code || defeated.hp != 0. {
            return Err("defeated resident changed or respawned".into());
        }
        Ok(())
    };
    for stage in 0..=3 {
        for (seed, level) in [(0, 1), (17, 4), (u64::MAX, 11), (42, 100)] {
            verify(stage, seed, level)
                .unwrap_or_else(|error| panic!("factory stage {stage}, seed {seed}: {error}"));
        }
    }

    assert!(rolled_elite);

    let mut room = crate::creature::tests::arena();
    let index = 0;
    // A detached ceiling turret can be owned and offline at the same
    // time. Its linked trigger cannot restore a severed power supply.
    let ceiling = &book.encounters["turret0"];
    room.objects = vec![ceiling.clone()];
    let mut loose = ceiling.clone();
    loose.detach_turret();
    loose.angle = 0.45;
    loose.center = [3., 2.];
    assert!(loose.turret_xp_claimed() && !loose.reprogrammed());
    loose.actor.as_mut().unwrap().ai = "ally".into();
    let change = ObjectChange::between(ceiling, &loose, PropState::from(&loose)).unwrap();
    change.apply(&mut room, index).unwrap();
    let restored = &mut room.objects[index];
    assert!(restored.reprogrammed() && restored.severed());
    assert!(restored.body && restored.angle == loose.angle && restored.center == loose.center);
    assert!(restored.turret_sleeping());
    assert!(restored.turret_xp_claimed() && restored.path.is_none());

    // A portable unit can move without losing power.
    let floor = book.encounters["turret1"].clone();
    room.objects[index] = floor.clone();
    let mut moved = floor.clone();
    moved.detach_turret();
    let change = ObjectChange::between(&floor, &moved, PropState::from(&moved)).unwrap();
    change.apply(&mut room, index).unwrap();
    let restored = &mut room.objects[index];
    assert!(restored.turret_loose() && !restored.turret_sleeping());
}

#[test]
#[ignore = "requires the compiled artillery base and inventory"]
fn wall_turrets_keep_detachment_power_and_death_across_native_saves() {
    use avian2d::dynamics::joints::joint_graph::JointGraph;
    use avian2d::prelude::{Mass, Rotation};
    let (base, catalog, pip) = staged_land("art");
    let data: crate::creature::CreatureData =
        crate::content::test_game().decode("creatures").unwrap();
    let (mut journey, home) = Journey::enter(base(), None).unwrap();
    let key = [7, 0, 0];
    journey.region.rooms.insert(journey.at, home);
    journey.at = key;
    let mut room = journey.region.rooms.remove(&key).unwrap();
    let slots = |id: &str| -> [usize; 3] {
        room.objects
            .iter()
            .enumerate()
            .filter(|(_, obj)| obj.id == id)
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    };
    let [loose, offline, killed] = slots("turret2");
    let [pit, destroyed, ally] = slots("turret4");
    let rail = room.objects[loose].clone();
    let stop = Vec2::from(rail.center) + Vec2::from(rail.path.unwrap().delta);
    for i in [loose, pit, destroyed] {
        room.objects[i].detach_turret();
    }
    room.objects[pit].fall_in_pit();
    room.objects[offline].power_down_turret();
    for i in [loose, ally] {
        room.objects[i].actor.as_mut().unwrap().ai = "ally".into();
    }
    let mut world = World::new();
    world.init_resource::<JointGraph>();
    spawn_environment(&mut world.commands(), &room, &journey, Default::default());
    world.flush();
    let mut props = world.query::<ActiveProp>();
    let entities: BTreeMap<_, _> = props.iter(&world).map(|p| (p.prop.0, p.entity)).collect();
    for i in [killed, destroyed] {
        world.get_mut::<Health>(entities[&i]).unwrap().0 = 0.;
    }
    let off = &room.objects[offline];
    let end = Vec2::from(off.center) + Vec2::from(off.path.unwrap().delta);
    world.get_mut::<Position>(entities[&offline]).unwrap().0 = end;
    // Detaching exactly over a rail's stop must not require the removed rail.
    room.objects[loose].set_barrel_angle(0.);
    let obj = &room.objects[loose];
    let pose = PropState {
        center: stop.into(),
        ..PropState::from(obj)
    };
    let change = ObjectChange::between(&rail, obj, pose).unwrap();
    assert!(!change.at_stop);
    let mut original = base().rooms.remove(&key).unwrap();
    let mut reversal = ObjectChange::between(&rail, &rail, pose).unwrap();
    assert!(!reversal.at_stop);
    reversal.at_stop = true;
    assert!(reversal.apply(&mut original.clone(), loose).is_err());
    let mut powered = change.clone();
    powered.state.as_mut().unwrap().flags &= !SLEEP;
    assert!(powered.apply(&mut original.clone(), loose).is_err());
    for (center, angle, barrel_angle) in [
        ([-1., 1.], 0., 0.),
        (stop.into(), f32::NAN, 0.),
        (stop.into(), 0., f32::NAN),
    ] {
        let mut bad = change.clone();
        bad.outcome = Outcome::Detached {
            center,
            angle,
            barrel_angle,
        };
        let mut recovered = original.clone();
        bad.apply(&mut recovered, loose).unwrap();
        let turret = &recovered.objects[loose];
        assert!(turret.severed() && turret.turret_sleeping());
        assert_eq!(turret.center, original.objects[loose].center);
    }
    change.apply(&mut original, loose).unwrap();
    assert_eq!(original.objects[loose].center, stop.to_array());
    // Restored masonry can intersect just the extended barrel.
    let cell = stop.y.floor() as i32 * original.columns + stop.x.floor() as i32 + 1;
    assert!(!original.turret_in_wall(&original.objects[loose]));
    original.tiles[cell as usize].solid = true;
    assert!(original.turret_in_wall(&original.objects[loose]));
    original.settle_detached_turrets();
    let gun = &original.objects[loose];
    assert!(gun.severed() && gun.turret_sleeping() && gun.path.is_none());
    let placed = crate::play::boxes::rest_positions(&original, &Default::default());
    // The long barrel rests exactly on the closed grating here. Opening
    // it must release the loose body without reconnecting the mount.
    let bottom = placed[loose].y + gun.body_bounds(Rotation::IDENTITY).min.y;
    let support = original.tile(placed[loose].x.floor() as i32, bottom.ceil() as i32 - 1);
    let grate = usize::from(support.door.unwrap().get()) - 1;
    assert_eq!(original.objects[grate].id, "hgrate");
    assert_eq!(bottom, original.objects[grate].door_bounds().max.y as f32);
    original.set_door(grate, true);
    let released = crate::play::boxes::rest_positions(&original, &Default::default());
    assert!(released[loose].y < placed[loose].y);

    let position = Position::from_xy(16., 5.);
    let rotation = Rotation::radians(0.75);
    room.objects[loose].set_barrel_angle(-0.75);
    world
        .entity_mut(entities[&loose])
        .insert((position, rotation));
    let mut saved = JourneySave::snapshot(
        &base(),
        &journey,
        &room,
        Some(&Vision::default()),
        props.iter(&world),
        [],
    )
    .unwrap();
    // First load the active land, then save from the entrance and return
    // through the map. Neither path can rely on a cached combat controller.
    for revisit in [false, true] {
        let disk = disk_copy(&saved);
        let (loaded, here, vision, _) = if revisit {
            disk.resume_visit(base(), &catalog, &pip)
        } else {
            disk.restore(base(), &catalog, &pip)
        }
        .unwrap();
        let room = &loaded.region.rooms[&key];
        let gun = &room.objects[loose];
        assert!(gun.severed() && gun.turret_sleeping() && gun.reprogrammed());
        assert!(gun.path.is_none() && gun.has_body() && gun.turret_xp_claimed());
        assert_eq!(gun.center, position.0.to_array());
        assert_eq!(gun.angle, rotation.as_radians());
        assert_eq!(gun.barrel_angle(), -0.75);
        let off = &room.objects[offline];
        assert!(off.turret_sleeping() && !off.severed());
        assert!(off.path.is_some_and(|path| path.shuttle));
        assert!(room.objects[ally].reprogrammed() && !room.objects[ally].turret_sleeping());
        let mut returned = World::new();
        returned.init_resource::<JointGraph>();
        spawn_environment(&mut returned.commands(), room, &loaded, Default::default());
        returned.flush();
        let mut active = returned.query::<ActiveProp>();
        for i in [killed, destroyed, pit] {
            assert!(!room.objects[i].spawns_entity());
            assert!(!active.iter(&returned).any(|p| p.prop.0 == i));
        }
        let body = active.iter(&returned).find(|p| p.prop.0 == loose).unwrap();
        assert_eq!(*body.position, position);
        assert!((body.rotation.unwrap().as_radians() - gun.angle).abs() < 1e-6);
        let barrel = returned.get::<crate::play::GunBarrel>(body.entity).unwrap();
        let mass = returned.get::<Mass>(body.entity).unwrap().0
            + returned.get::<Mass>(barrel.entity()).unwrap().0;
        assert!((mass - data.turrets[&gun.id].loose_mass()).abs() < 1e-6);
        assert!(
            returned
                .get::<Rotation>(barrel.entity())
                .unwrap()
                .as_radians()
                .abs()
                < 1e-6
        );
        saved = JourneySave::snapshot_on_entry(&base(), &loaded, &here, &vision).unwrap();
    }
}

#[test]
#[ignore = "requires the compiled Enclave checkpoint"]
fn checkpoint_sentries_keep_their_switched_allegiance() {
    let game = crate::content::test_game();
    let lands: BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let mut post: Region = postcard::from_bytes(&lands["post"]).unwrap();
    let room = post.rooms.get_mut(&[1, 0, 0]).unwrap();
    for uid in ["postE1", "postE2"] {
        let index = room.objects.iter().position(|obj| obj.uid == uid).unwrap();
        let base = &room.objects[index];
        assert!(base.actor.as_ref().unwrap().player_guard);
        let mut hostile = base.clone();
        hostile.actor.as_mut().unwrap().player_guard = false;
        let delta = ObjectChange::between(base, &hostile, PropState::from(&hostile)).unwrap();
        delta.apply(room, index).unwrap();
        assert!(!room.objects[index].actor.as_ref().unwrap().player_guard);
    }
}

#[test]
#[ignore = "requires the compiled Enclave expedition"]
fn checkpoint_security_and_return_vial_share_no_active_state() {
    let book = &LIBRARIES["random_encl"];
    let mut run = book.start(27, 0);
    run.seed = 17;
    let mut region = book.build(&run).unwrap();
    let room = region.rooms.get_mut(&region.start).unwrap();
    let index = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Checkpoint)
        .unwrap();
    let plain = room.objects[index].clone();
    assert!(plain.trap.is_none() && plain.lock.level == 0);
    for n in 1..=5 {
        let profile = &book.encounters[&format!("checkpoint{n}")];
        let mut base = plain.clone();
        base.lock.clone_from(&profile.lock);
        base.trap = profile.trap;
        if let Some(trap) = &mut base.trap {
            trap.difficulty = run.difficulty;
            let mut armed = base.clone();
            let guard = armed.trap.as_mut().unwrap();
            // A rank of four occupies the same bit as a used return vial.
            guard.initial = 4;
            guard.level = 4;
            guard.alarm = guard.alarm_chance == 1.;
            room.objects[index] = base.clone();
            ObjectChange::between(&base, &armed, PropState::from(&armed))
                .unwrap()
                .apply(room, index)
                .unwrap();
            assert!(!room.objects[index].triggered);
            assert_eq!(room.objects[index].active_trap().unwrap().level, 4);
        }
        let mut open = base.clone();
        open.lock.level = 0;
        open.trap = None;
        open.opened = true;
        open.interactive = false;
        for used in [false, true] {
            open.triggered = used;
            room.objects[index] = base.clone();
            ObjectChange::between(&base, &open, PropState::from(&open))
                .unwrap()
                .apply(room, index)
                .unwrap();
            let loaded = &room.objects[index];
            assert!(loaded.opened && loaded.trap.is_none() && loaded.lock.level == 0);
            assert_eq!(loaded.triggered, used);
        }
    }
}

#[test]
#[ignore = "requires the compiled room doors"]
fn initially_open_doors_disarm_after_rolling_security() {
    let game = crate::content::test_game();
    let mut region: Region = game.decode("region").unwrap();
    let (&key, room) = region
        .rooms
        .iter_mut()
        .find(|(_, room)| {
            room.objects
                .iter()
                .any(|o| o.kind == Kind::Door && o.lock.kind == 1 && o.enabled)
        })
        .unwrap();
    let index = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Door && o.lock.kind == 1 && o.enabled)
        .unwrap();
    room.set_door(index, true);
    let door = &mut room.objects[index];
    door.lock.base = 1.;
    door.lock.chance = 1.;
    door.lock.low = 0.;
    door.trap = Some(Trap::mine(3));
    let (journey, entry) = Journey::enter(region, None).unwrap();
    let room = journey.region.rooms.get(&key).unwrap_or(&entry);
    let door = &room.objects[index];
    assert!(door.opened && door.lock.initial > 0);
    assert_eq!(door.lock.level, 0);
    assert!(door.active_trap().is_none());
}

#[test]
#[ignore = "requires the compiled room doors"]
fn a_pushed_door_changes_the_passage_without_saving_an_unlock() {
    use crate::play::{SpatialCue, interaction::push_door};
    use bevy::{ecs::system::RunSystemOnce, prelude::*};
    let game = crate::content::test_game();
    let region: Region = game.decode("region").unwrap();
    let (mut room, index) = region
        .rooms
        .into_values()
        .find_map(|room| {
            let i = room.objects.iter().position(|o| {
                o.kind == Kind::Door && o.enabled && o.interactive && !o.broken && !o.opened
            })?;
            Some((room, i))
        })
        .unwrap();
    let door = &mut room.objects[index];
    door.lock.level = 1;
    door.trap = Some(Trap::mine(3));
    let at = door.door_bounds().min;
    let mut world = World::new();
    world.init_resource::<Messages<SpatialCue>>();
    world.insert_resource(room);
    let entity = world.spawn_empty().id();
    let push = move |mut room: ResMut<Room>,
                     mut commands: Commands,
                     mut spatial: MessageWriter<SpatialCue>| {
        push_door(&mut room, index, entity, &mut commands, &mut spatial);
    };
    world.run_system_once(push).unwrap();
    assert!(!world.resource::<Room>().objects[index].opened);
    world.resource_mut::<Room>().objects[index].lock.level = 0;
    let base = world.resource::<Room>().objects[index].clone();
    world.run_system_once(push).unwrap();
    let room = world.resource::<Room>();
    assert!(room.objects[index].pushed_open);
    assert!(
        world
            .get::<avian2d::prelude::ColliderDisabled>(entity)
            .is_some()
    );
    assert!(!room.tile(at.x, at.y).solid);
    let current = &room.objects[index];
    assert!(current.opened);
    assert_eq!(current.trap.as_ref().unwrap().level, 3);
    assert!(ObjectChange::between(&base, current, PropState::from(current)).is_none());
    let mut room = world.resource_mut::<Room>();
    crate::play::events::clear_transient_switches(&mut room);
    assert!(room.objects[index].opened);
    room.set_door(index, true);
    assert!(!room.objects[index].pushed_open);
    assert_eq!(room.objects[index].trap.as_ref().unwrap().level, 0);
}

#[test]
#[ignore = "requires compiled raider prototypes"]
fn summoned_elites_keep_their_name_and_unique_weapon_outline() {
    let game = crate::content::test_game();
    let lands: BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let prototypes = postcard::from_bytes::<Region>(&lands["raiders"])
        .unwrap()
        .encounters;
    let mut room = crate::creature::tests::arena();
    room.template = Some(room.name.clone());
    let arrival = |slot| {
        let mut unit = prototypes["slaver2"].clone();
        unit.code = format!("gate/slaver2/{slot}");
        unit.summoned = true;
        room.prepare_arrival(&mut unit, 10.);
        unit
    };
    let (slot, mut unit) = (0..2048)
        .map(|slot| (slot, arrival(slot)))
        .find(|(_, obj)| obj.hero_type() == 1)
        .unwrap();
    let actor = unit.actor.as_mut().unwrap();
    let mut rng = fastrand::Rng::with_seed(6);
    for _ in 0..256 {
        actor.choose_gear(&mut rng);
        if actor
            .equipped
            .as_ref()
            .is_some_and(|g| g.id == "spear" && g.variant == 1)
        {
            break;
        }
    }
    let id = actor.gear_code().unwrap();
    assert_eq!(id, "spear^1");
    let mut restored = arrival(slot);
    assert_eq!(unit.label, restored.label);
    assert!(unit.label.starts_with("elite_"));
    assert_eq!(unit.hp, restored.hp);
    let actor = restored.actor.as_mut().unwrap();
    let unique = actor.saved_gear(&id).unwrap().unwrap();
    let plain = actor.saved_gear("spear").unwrap().unwrap();
    assert_eq!(unique.variant, 1);
    assert_ne!(unique.size, plain.size);
    assert!(actor.saved_gear("spear^2").is_err());
    actor.hero = 0;
    assert!(actor.saved_gear(&id).is_err());
    actor.equipped = None;
    assert_eq!(actor.gear_code().as_deref(), Some(""));
    actor.gear.clear();
    assert_eq!(actor.gear_code(), None);
}

#[test]
#[ignore = "requires the compiled Falls Springs region and inventory"]
fn raiders_devices_and_rolled_equipment_survive_reload() {
    use crate::breakable::{WallHit, apply_hit};
    let (base, catalog, pip) = staged_land("raiders");
    let (mut journey, mut home) = Journey::enter(base(), None).unwrap();
    let mut devices = 0;
    let mut rolled_gear = 0;
    for room in journey.region.rooms.values_mut().chain([&mut home]) {
        for obj in &mut room.objects {
            if let Some(device) = &obj.device {
                assert!((1..=5).contains(&device.rank));
                obj.revealed = true;
                obj.interactive = false;
                if device.kind == crate::room::DeviceKind::Burst {
                    obj.enabled = false;
                    assert_eq!(obj.take_loot().0.len(), 3);
                }
                devices += 1;
            }
            if obj
                .actor
                .as_ref()
                .is_some_and(|a| !a.variants.is_empty() && !a.gear.is_empty())
            {
                rolled_gear += 1;
            }
        }
    }
    assert_eq!(devices, 3);
    assert!(rolled_gear > 0);
    // Excavation can reach the last row without making a new abyss.
    let boss = [8, 1, 0];
    let room = journey.region.rooms.get_mut(&boss).unwrap();
    let mut dig = |y| {
        let hit = WallHit {
            impulse: bevy::prelude::Vec2::ZERO,
            cell: bevy::prelude::ivec2(20, y),
            damage: 5000.,
            decal: 9,
            audible: false,
            point: None,
        };
        apply_hit(room, &hit)
    };
    assert!(dig(2) && dig(1));
    assert!(!dig(0));
    // Leave an unlocked, reclosed door and a living reinforcement behind.
    // The gate's level also limits the equipment choices on reload.
    let at = [1, 1, 0];
    let mut unit = journey.region.encounters["slaver2"].clone();
    let room = journey.region.rooms.get_mut(&at).unwrap();
    let door = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Door && o.lock.level > 0)
        .unwrap();
    room.set_door(door, true);
    room.set_door(door, false);
    let (gate, rule) = room
        .objects
        .iter()
        .find_map(|o| Some((o, o.reinforcement.as_deref()?)))
        .unwrap();
    assert!(rule.accepts(&unit.id, 0));
    let difficulty = rule.difficulty;
    rule.spawn(room, gate, 0, &mut unit, &mut fastrand::Rng::with_seed(17));
    assert!(unit.actor.as_ref().unwrap().equipped.is_some());
    // The reinforcement crossed into the current room. Reload should bring
    // it back alive with its rolled weapon and leave no copy in this room.
    let origin = (at, room.objects.len());
    room.objects.push(unit.clone());
    room.objects[origin.1].placement = BodyPlacement::Fallen;
    room.objects[origin.1].enabled = false;
    let visitor = journey.traffic.install(&mut home, journey.at, origin, unit);
    let save =
        JourneySave::snapshot_on_entry(&base(), &journey, &home, &Vision::default()).unwrap();
    let save = disk_copy(&save);
    let (loaded, returned, ..) = save.restore(base(), &catalog, &pip).unwrap();
    assert!(loaded.region.rooms[&boss].tile(20, 0).solid);
    assert!(loaded.region.rooms[&boss].tile(20, 1).solid);
    let restored_room = &loaded.region.rooms[&at];
    assert!(!restored_room.objects[door].opened);
    assert_eq!(restored_room.objects[door].lock.level, 0);
    let reinforcement = &restored_room.objects[origin.1];
    assert!(reinforcement.spawns_entity());
    let actor = reinforcement.actor.as_ref().unwrap();
    assert_eq!(actor.difficulty, difficulty);
    assert!(
        actor
            .gear
            .iter()
            .all(|choice| choice.difficulty <= actor.difficulty)
    );
    let from = journey
        .region
        .rooms
        .values()
        .map(|r| r.objects.as_slice())
        .chain([&home.objects[..visitor]]);
    let to = loaded.region.rooms.values().chain([&returned]);
    for (a, b) in from.zip(to) {
        assert_eq!(a.len(), b.objects.len());
        for (original, restored) in a.iter().zip(&b.objects) {
            let gear = |o: &Object| {
                o.actor
                    .as_ref()?
                    .equipped
                    .as_ref()
                    .map(|g| (g.id.clone(), g.variant))
            };
            assert_eq!(original.id, restored.id);
            assert_eq!(original.code, restored.code);
            assert_eq!(gear(original), gear(restored));
            if original.device.is_some() {
                assert_eq!(Interaction::from(original), Interaction::from(restored));
            }
        }
    }
}

#[test]
#[ignore = "requires the compiled ministry, creatures and inventory"]
fn checkpoint_keeps_reforming_ghouls_pending_in_their_original_slots() {
    use crate::creature::{Brain, CreatureData, Death, tests::arena};

    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let lands: BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let ministry: Region = postcard::from_bytes(&lands["minst"]).unwrap();
    let data: CreatureData = game.decode("creatures").unwrap();
    let mut spawn = ministry.rooms[&ministry.start]
        .objects
        .iter()
        .find(|o| o.kind == Kind::Spawn)
        .unwrap()
        .clone();
    spawn.center = [2., 1.];
    let mut ghoul = ministry.encounters["zombie9"].clone();
    ghoul.enabled = true;
    ghoul.code = "ghoul".into();
    ghoul.center = [4., 2.];
    let mut dead = ghoul.clone();
    dead.code = "defeated".into();
    let mut room = arena();
    room.name = "home".into();
    room.region = "minst".into();
    room.objects = vec![spawn, ghoul, dead];
    let mut source = room.clone();
    source.name = "source".into();
    let (here, away) = ([0, 0, 0], [1, 0, 0]);
    let base = || Region {
        start: here,
        rooms: [(here, room.clone()), (away, source.clone())].into(),
        ..Default::default()
    };
    let (mut journey, current) = Journey::enter(base(), None).unwrap();
    journey.region.rooms.insert(here, current);
    let mut world = World::new();
    for key in [here, away] {
        let mut brain = Brain::default();
        let (body, position, resistance) = Death::Physical
            .body_parts(Vec2::new(4., 1.), &data.entries["zombie9"], &mut brain, 0.)
            .unwrap();
        assert!(body.reforming());
        let room = journey.region.rooms.get_mut(&key).unwrap();
        room.objects[2].remember_health(0.);
        if key == here {
            room.objects[1].remember_corpse();
            journey.rooms.entry(here).or_default().motion.keep_body(
                Prop(1),
                position,
                brain,
                resistance,
                body,
            );
        } else {
            let unit = super::SleepingCreature {
                position,
                health: Health(0.),
                brain,
                resistance,
                exposure: None,
            };
            journey
                .traffic
                .send(room, (away, 1), here, position.0, unit, Some(body));
        }
    }
    journey.deliver(None, &mut world.commands());
    let vision = Vision::default();
    let cached = JourneySave::snapshot_dormant(&base(), &journey, &vision).unwrap();
    let current = journey.region.rooms.remove(&here).unwrap();
    let mut cache = journey.rooms.remove(&here).unwrap();
    cache.motion.restore_bodies(&mut world.commands(), &current);
    world.flush();
    assert_eq!(world.query::<ActiveProp>().iter(&world).count(), 2);
    let live = JourneySave::snapshot(
        &base(),
        &journey,
        &current,
        Some(&vision),
        world.query::<ActiveProp>().iter(&world),
        [],
    )
    .unwrap();
    for save in [cached, live] {
        let saved = disk_copy(&save);
        let (loaded, home, ..) = saved.restore(base(), &catalog, &pip).unwrap();
        for room in [&home, &loaded.region.rooms[&away]] {
            assert_eq!(room.objects.len(), 3);
            assert!(room.objects[1].spawns_entity());
            assert!(!room.objects[2].spawns_entity());
        }
    }
}

#[test]
#[ignore = "requires the compiled ministry and inventory"]
fn ministry_fixed_residents_keep_their_bodies_and_scaled_health_on_reload() {
    let (base, catalog, pip) = staged_land("minst");
    let (mut journey, home) = Journey::enter(base(), None).unwrap();
    let prototype = &journey.region.encounters["zombie9"];
    let (at, index) = journey
        .region
        .rooms
        .iter()
        .find_map(|(&at, room)| {
            room.objects
                .iter()
                .position(|obj| {
                    obj.actor.as_ref().is_some_and(|actor| {
                        actor.ai == "ambush" && actor.variants.contains(&prototype.id)
                    })
                })
                .map(|index| (at, index))
        })
        .unwrap();
    // Exercise the rare form regardless of this run's other draws.
    let resident = &mut journey.region.rooms.get_mut(&at).unwrap().objects[index];
    resident.use_species(prototype);
    resident.initialize_unit(None);
    let full = resident.hp;
    assert!(full > prototype.hp);
    resident.remember_health(full * 0.5);
    let snapshot =
        JourneySave::snapshot_on_entry(&base(), &journey, &home, &Vision::default()).unwrap();
    let (restored, ..) = snapshot.restore(base(), &catalog, &pip).unwrap();
    let loaded = &restored.region.rooms[&at].objects[index];
    assert_eq!(loaded.id, prototype.id);
    assert_eq!(loaded.hp, full);
    assert_eq!(loaded.full_health(), full);
    // Check both faces of a horizontal and a vertical seam in the Ministry.
    // Each has a solid stretch next to a passage present in the source map.
    for (key, [x, y], [open_x, open_y]) in [
        ([1, 0, 0], [47, 15], [47, 8]),
        ([2, 0, 0], [0, 15], [0, 8]),
        ([1, 1, 0], [20, 0], [5, 0]),
        ([1, 2, 0], [20, 24], [5, 24]),
    ] {
        let room = &restored.region.rooms[&key];
        let wall = room.tile(x, y);
        assert!(wall.solid && wall.hp == 0.);
        assert!(!room.tile(open_x, open_y).solid);
    }
}

#[test]
#[ignore = "requires the compiled military base and inventory"]
fn completed_encounter_stays_absent_on_regeneration_and_reload() {
    let (catalog, pip) = crate::content::test_game().test_inventory();
    let book = &LIBRARIES["random_mbase"];
    let mut run = book.start(22, 1);
    run.seed = 17;
    let build = || book.build(&run).unwrap();
    let base = build();
    let (at, index) = base
        .rooms
        .iter()
        .find_map(|(&at, room)| {
            room.objects
                .iter()
                .position(|obj| {
                    obj.actor
                        .as_ref()
                        .is_some_and(|a| a.exclude_trigger.as_deref() == Some("cold_death"))
                })
                .map(|index| (at, index))
        })
        .unwrap();
    assert!(base.rooms[&at].objects[index].spawns_entity());
    let flags = ["cold_death".to_owned(), "mbase_visited".to_owned()].into();
    let (mut journey, home) = Journey::enter_with_triggers(build(), None, &flags).unwrap();
    journey.triggers = flags;
    assert!(!journey.region.rooms[&at].objects[index].spawns_entity());
    let save = JourneySave::snapshot_on_entry(&base, &journey, &home, &Vision::default()).unwrap();
    let (loaded, ..) = save.restore(build(), &catalog, &pip).unwrap();
    assert!(!loaded.region.rooms[&at].objects[index].spawns_entity());
}

#[test]
#[ignore = "requires the compiled research department, inventory and loot"]
fn nio_boss_loot_and_key_survive_reload() {
    use crate::{
        inventory::Inventory,
        play::{LootRolls, Vitals},
    };

    let (base, catalog, pip) = staged_land("nio");
    let (mut journey, home) = Journey::enter(base(), None).unwrap();
    let variants = |j: &Journey| {
        j.region
            .rooms
            .values()
            .flat_map(|r| &r.objects)
            .filter(|o| o.actor.as_ref().is_some_and(|a| !a.variants.is_empty()))
            .map(|o| (o.code.clone(), o.id.clone(), o.hp))
            .collect::<Vec<_>>()
    };
    let initial = variants(&journey);
    assert!(!initial.is_empty());
    let (at, index) = journey
        .region
        .rooms
        .iter()
        .find_map(|(&at, r)| {
            r.objects
                .iter()
                .position(|o| o.id == "bossraider")
                .map(|i| (at, i))
        })
        .unwrap();
    // Reload heals the boss. Ordinary room changes keep its wounds.
    let prototype = base().rooms[&at].objects[index].hp;
    let full = journey.region.rooms[&at].objects[index].hp;
    assert!(full > prototype);
    let wound = prototype * 0.5;
    journey.region.rooms.get_mut(&at).unwrap().objects[index].hp = wound;
    let save =
        JourneySave::snapshot_on_entry(&base(), &journey, &home, &Vision::default()).unwrap();
    let (mut restored, ..) = save.restore(base(), &catalog, &pip).unwrap();
    let boss = &mut restored.region.rooms.get_mut(&at).unwrap().objects[index];
    assert_eq!(boss.hp, full);
    boss.leave_alive(wound * 0.5, false);
    assert_eq!(boss.hp, wound * 0.5);
    assert_eq!(boss.full_health(), full);
    boss.leave_alive(boss.hp, true);
    assert_eq!(boss.hp, full);
    let mut arena = journey.region.rooms.remove(&at).unwrap();
    arena.objects[index].hp = 0.;
    let mut world = World::new();
    LootRolls(fastrand::Rng::with_seed(1)).actor(
        &mut world.commands(),
        (&arena, &pip),
        index,
        arena.objects[index].center.into(),
        &Vitals::new(pip.physiology),
        &mut journey,
    );
    world.flush();
    let drops = world.query::<&Drop>().iter(&world).cloned().collect();
    journey.drops.insert(at, drops);
    journey.region.rooms.insert(at, arena);
    let reload = |j: &Journey, room: &Room| {
        let save = JourneySave::snapshot_on_entry(&base(), j, room, &Vision::default()).unwrap();
        let saved = disk_copy(&save);
        saved.restore(base(), &catalog, &pip).unwrap()
    };
    let (mut loaded, mut home, ..) = reload(&journey, &home);
    assert_eq!(initial, variants(&loaded));
    assert_eq!(loaded.region.rooms[&at].objects[index].hp, 0.);
    let floor = loaded.drops.get_mut(&at).unwrap();
    assert!(floor.iter().any(|d| d.art_name() == "flamer^1"));
    let key = floor.remove(floor.iter().position(|d| d.id == "key_sewer").unwrap());
    let id = catalog.find(key.kind, &key.id, key.variant).unwrap();
    let mut bag = Inventory::new_game(&catalog, false);
    let door = home
        .objects
        .iter_mut()
        .find(|o| o.lock_key == key.id && o.lock.level > 0)
        .unwrap();
    assert!(!door.unlock_with_key(&bag, &catalog));
    bag.take_drop(
        &catalog,
        id,
        key.count,
        key.condition,
        std::time::Duration::ZERO,
        Default::default(),
    )
    .unwrap();
    assert!(door.unlock_with_key(&bag, &catalog));
    let code = door.code.clone();
    assert_eq!(bag.quantity(id), 1);
    let objective = pip
        .quests
        .iter()
        .find(|q| q.id == "storyMain")
        .unwrap()
        .stages
        .iter()
        .find(|s| s.id == 3)
        .unwrap();
    assert_eq!(objective.progress(&loaded, &catalog, &bag), Some((1, 1)));
    let (returned, home, ..) = reload(&loaded, &home);
    assert!(
        home.objects
            .iter()
            .any(|o| o.code == code && o.lock.level == 0)
    );
    assert!(returned.drops[&at].iter().all(|d| d.id != key.id));
}

#[test]
#[ignore = "requires the compiled region and inventory"]
fn checkpoint_keeps_the_room_left_behind() {
    use crate::play::Depth;
    use avian2d::prelude::Rotation;

    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let region = game.read("region").unwrap();
    let base: Region = postcard::from_bytes(&region).unwrap();
    let (at, cp) = ([3, 0, 0], [2, 0, 0]);
    let (mut journey, mut room) =
        Journey::enter(postcard::from_bytes(&region).unwrap(), Some(at)).unwrap();
    let checkpoint = journey
        .region
        .rooms
        .get_mut(&cp)
        .unwrap()
        .objects
        .iter_mut()
        .find(|o| o.kind == Kind::Checkpoint)
        .unwrap();
    checkpoint.opened = true;
    checkpoint.interactive = false;
    journey.checkpoint = Some((cp, checkpoint.checkpoint_feet()));
    let mut vision = Vision::default();
    vision.enter(&room, at, &Player::new(room.spawn_point().unwrap()));
    let enemy = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Creature)
        .unwrap();
    let i = room
        .objects
        .iter()
        .position(|o| o.body && !o.contents.is_empty())
        .unwrap();
    let chest = &mut room.objects[i];
    chest.opened = true;
    let angle = std::f32::consts::FRAC_PI_2;
    let pos = Position::from_xy(chest.size[1] * 0.5, chest.center[1]);
    let spec = chest.take_loot().0.remove(0);
    let mut drop = Drop::spill(spec, pos.0, &mut fastrand::Rng::with_seed(1));
    drop.rotation = avian2d::prelude::Rotation::radians(0.75);
    drop.angular_velocity = -1.5;
    drop.grounded = false;
    let mut world = World::new();
    spawn_environment(&mut world.commands(), &room, &journey, Default::default());
    world.flush();
    for (prop, mut position, mut health, rotation) in world
        .query::<(&Prop, &mut Position, &mut Health, Option<&mut Rotation>)>()
        .iter_mut(&mut world)
    {
        if prop.0 == i {
            *position = pos;
            *rotation.unwrap() = Rotation::radians(angle);
        }
        if prop.0 == enemy {
            health.0 = 0.;
        }
    }
    let mut props = world.query::<ActiveProp>();
    let chest = props.iter(&world).find(|p| p.prop.0 == i).unwrap().entity;
    world.entity_mut(chest).insert(Depth(0));
    let save = JourneySave::snapshot(
        &base,
        &journey,
        &room,
        Some(&vision),
        props.iter(&world),
        [&drop],
    )
    .unwrap();
    let (visiting, _, sight, _) = save
        .clone()
        .resume_visit(game.decode("region").unwrap(), &catalog, &pip)
        .unwrap();
    let chest = &visiting.region.rooms[&at].objects[i];
    assert_eq!(chest.center, pos.0.to_array());
    assert!((chest.angle - angle).abs() < 1e-5);
    assert_eq!(chest.raised_rank, Some(0));
    assert!(chest.opened && !chest.has_loot());
    assert!(sight.snapshot(at).is_some());
    let mut missing = save.clone();
    missing.checkpoint.as_mut().unwrap().1 = "unavailable".into();
    let entrance = base.start;
    let recovered = missing
        .restore(game.decode("region").unwrap(), &catalog, &pip)
        .unwrap()
        .0;
    assert_eq!(recovered.at, entrance);
    assert!(recovered.checkpoint.is_none());
    assert!(
        JourneySave::snapshot(
            &base,
            &journey,
            &room,
            Some(&vision),
            props.iter(&world).filter(|p| p.prop.0 != enemy),
            [&drop]
        )
        .is_err()
    );
    let saved = disk_copy(&save);
    let (loaded, _, vision, here) = saved.restore(base, &catalog, &pip).unwrap();
    assert_eq!(loaded.at, cp);
    assert_eq!(loaded.checkpoint, journey.checkpoint);
    assert!(here.is_empty() && vision.snapshot(at).is_none());
    let objects = &loaded.region.rooms[&at].objects;
    assert_eq!(objects[enemy].hp, 0.);
    assert_eq!(objects[i].center, room.objects[i].center);
    assert_eq!(objects[i].angle, 0.);
    assert_eq!(objects[i].raised_rank, None);
    assert!(objects[i].opened && !objects[i].has_loot());
    let restored = &loaded.drops[&at][0];
    assert_eq!(restored.art_name(), drop.art_name());
    assert_eq!(restored.rotation, Rotation::IDENTITY);
    assert_eq!(restored.angular_velocity, 0.);
    assert!(!restored.grounded);
    assert_eq!(restored.velocity, Vec2::ZERO);
}

#[test]
fn only_transient_hatchlings_can_be_discarded_without_their_owner() {
    let mut child = ObjectChange {
        code: "~1:-2:0:4/bloat0/1".into(),
        outcome: Outcome::Intact,
        at_stop: false,
        brood: None,
        state: None,
        lock: None,
    };
    assert!(child.orphaned_hatchling());
    let aliases = BTreeMap::from([
        ("~1:-2:0:4", ([1, -2, 0], "~0:0:0:7/bloat3")),
        ("~0:0:0:7", ([0, 0, 0], "fridge")),
    ]);
    assert_eq!(child.follow_owner(&aliases), Ok(Some([0, 0, 0])));
    assert_eq!(child.code, "fridge/bloat3/bloat0/1");
    for invalid in ["~bad/bloat0/0", "~1:2:0:4/vortex/0", "nest/bloat0/0"] {
        child.code = invalid.into();
        assert!(!child.orphaned_hatchling());
    }
    child.code = "~1:2:0:4/bloat0/0".into();
    child.outcome = Outcome::Destroyed;
    assert!(!child.orphaned_hatchling());
}

#[test]
#[ignore = "requires the compiled camp and split-form encounter prototypes"]
fn trial_revisit_resolves_each_split_from_its_dead_parent_once() {
    let (camp, catalog, pip) = staged_land("rbl");
    let (mut journey, home) = Journey::enter(camp(), None).unwrap();
    let lobby = *journey.region.trial_origins.values().next().unwrap();
    let key = journey
        .region
        .trial_destination(lobby, "bloatking")
        .unwrap();
    let mut arena = journey.region.rooms.remove(&key).unwrap();
    let mut births = World::new();
    let mut parent = arena.trial.as_ref().unwrap().goals[0];
    for _ in 0..2 {
        arena.objects[parent].hp = 0.;
        let child = arena.objects.len();
        crate::creature::nest::divide(&mut arena, &journey, &mut births.commands(), parent, || {
            None
        });
        parent = child;
    }
    let goals = arena.trial.as_ref().unwrap().goals.clone();
    journey.region.rooms.insert(key, arena);
    journey.region.rooms.insert(journey.at, home);
    let save = JourneySave::snapshot_dormant(&camp(), &journey, &Vision::default()).unwrap();
    let (loaded, ..) = save.resume_visit(camp(), &catalog, &pip).unwrap();
    let arena = &loaded.region.rooms[&key];
    assert_eq!(arena.trial.as_ref().unwrap().goals, goals);
    assert_eq!(arena.objects[parent].id, "bloat8");
}

#[test]
#[ignore = "requires the compiled Surface and creature packs"]
fn an_elite_brood_follows_its_spent_container_after_the_mother_crosses_rooms() {
    let (surface, catalog, pip) = staged_land("surf");
    let (mut journey, mut away) = Journey::enter(surface(), None).unwrap();
    let home = [2, 1, 0];
    let house = journey.region.rooms.get_mut(&home).unwrap();
    let fridge = house
        .objects
        .iter_mut()
        .find(|obj| matches!(obj.pool, Some(crate::room::ContainerPool::Fridge)))
        .unwrap();
    fridge.opened = true;
    let _ = fridge.take_loot();
    let container = fridge.code.clone();
    let mut mother = journey.region.encounters["bloat3"].clone();
    let actor = mother.actor.as_mut().unwrap();
    assert!(actor.elite_names.is_some());
    actor.hero = 1;
    mother.summoned = true;
    mother.code = format!("{}/bloat3", fridge.code);
    let expected = format!("{}/bloat0/3", mother.code);
    let origin = (home, house.objects.len());
    house.objects.push(mother.clone());
    house.objects[origin.1].placement = BodyPlacement::Fallen;
    house.objects[origin.1].enabled = false;
    mother.hp = 0.;
    let at = journey.at;
    let visitor = journey.traffic.install(&mut away, at, origin, mother);
    let mut child = journey.region.encounters["bloat0"].clone();
    child.code = format!("{}/bloat0/3", away.objects[visitor].code);
    child.summoned = true;
    away.objects.push(child);
    journey.region.rooms.insert(at, away);

    let save = JourneySave::snapshot_dormant(&surface(), &journey, &Vision::default()).unwrap();
    let mut duplicate = save.clone();
    let objects = &mut duplicate
        .rooms
        .iter_mut()
        .find(|room| room.name == journey.region.rooms[&home].name)
        .unwrap()
        .objects;
    let parent = objects.iter().find(|o| o.code == container).unwrap();
    objects.push(parent.clone());
    assert_eq!(
        duplicate.restore(surface(), &catalog, &pip).err(),
        Some("unknown or duplicate saved object")
    );
    let mut orphan = save.clone();
    let child = orphan
        .rooms
        .iter_mut()
        .flat_map(|room| &mut room.objects)
        .find(|obj| obj.code == expected)
        .unwrap();
    child.code = "missing/bloat3/bloat0/3".into();
    assert!(orphan.clone().restore(surface(), &catalog, &pip).is_err());
    orphan.flash_objects(surface(), &pip).unwrap();
    let (restored, start, ..) = save.restore(surface(), &catalog, &pip).unwrap();
    assert_eq!(start.objects.len(), visitor);
    let brood = &restored.region.rooms[&home].objects[origin.1..];
    assert_eq!(brood.len(), 1);
    assert_eq!(brood[0].code, expected);
}

#[test]
#[ignore = "requires the compiled Surface, inventory and creature packs"]
fn fridge_ambush_survives_reload_only_until_its_drop() {
    use crate::{creature, play, room::ContainerPool};
    use bevy::prelude::{App, Commands, Fixed, IntoScheduleConfigs, ResMut, Time, Update};

    let (surface, catalog, pip) = staged_land("surf");
    let at = [2, 1, 0];
    let (mut journey, start) = Journey::enter(surface(), None).unwrap();
    journey.region.rooms.insert(journey.at, start);
    let equipment = |region: &Region| {
        region
            .rooms
            .values()
            .flat_map(|room| &room.objects)
            .filter_map(|obj| {
                let actor = obj.actor.as_ref().filter(|a| !a.gear.is_empty())?;
                Some((
                    obj.code.clone(),
                    actor.equipped.as_ref().map(|g| g.id.clone()),
                ))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let initial = equipment(&journey.region);
    assert!(!initial.is_empty());
    journey.at = at;
    let room = journey.region.rooms.remove(&at).unwrap();
    assert_eq!(room.name, "surf/room_2_1");
    let authored = room.objects.len();
    let fridge = room
        .objects
        .iter()
        .position(|o| matches!(o.pool, Some(ContainerPool::Fridge)))
        .unwrap();
    let code = format!("{}/bloat0", room.objects[fridge].code);

    // Exercise the actual pool and Ambush system. This roll yields a young
    // bloatsprite without any cans, so the later floor drop is unambiguous.
    let open = move |mut commands: Commands,
                     mut room: ResMut<Room>,
                     mut journey: ResMut<Journey>,
                     catalog: bevy::prelude::Res<Catalog>,
                     mut tick: play::loot::LootContext| {
        assert!(room.objects[fridge].offers_action(&journey));
        room.objects[fridge].opened = true;
        let center = room.objects[fridge].center.into();
        let stats = play::Vitals::new(tick.data.physiology);
        play::loot::empty(
            &mut room,
            fridge,
            center,
            &mut commands,
            play::loot::Opener {
                stats: &stats,
                bag: &Default::default(),
                catalog: &catalog,
            },
            &mut tick,
            &mut journey,
        );
    };
    let mut app = App::new();
    spawn_environment(
        &mut app.world_mut().commands(),
        &room,
        &journey,
        Default::default(),
    );
    app.world_mut().flush();
    app.insert_resource(journey)
        .insert_resource(room)
        .insert_resource(pip)
        .insert_resource(catalog)
        .insert_resource(play::LootRolls(fastrand::Rng::with_seed(394)))
        .init_resource::<Time<Fixed>>()
        .init_resource::<play::Focus>()
        .init_resource::<play::Pointer>()
        .add_message::<play::SpatialCue>()
        .add_message::<creature::Alarm>()
        .add_message::<play::Trigger>()
        .add_message::<play::Ambush>()
        .add_systems(Update, (open, play::encounters::spawn).chain());
    app.update();
    let world = app.world_mut();
    let journey = world.remove_resource::<Journey>().unwrap();
    let room = world.remove_resource::<Room>().unwrap();
    let pip = world.remove_resource::<PipData>().unwrap();
    let catalog = world.remove_resource::<Catalog>().unwrap();
    let reload = |save: JourneySave| {
        let saved = disk_copy(&save);
        saved.restore(surface(), &catalog, &pip).unwrap()
    };
    let mut props = world.query::<(&Prop, &mut Position, &mut Health)>();
    let (_, mut position, mut health) = props
        .iter_mut(world)
        .find(|(prop, ..)| prop.0 == authored)
        .unwrap();
    position.0 += Vec2::Y;
    let center = position.0;
    health.hurt(1.);
    let remaining = health.0;
    assert_eq!(remaining, room.objects[authored].hp - 1.);
    let save = JourneySave::snapshot(
        &surface(),
        &journey,
        &room,
        Some(&Vision::default()),
        world.query::<ActiveProp>().iter(world),
        [],
    )
    .unwrap();
    let (mut loaded, start, vision, floor) = reload(save);
    assert_eq!(equipment(&loaded.region), initial);
    assert!(floor.is_empty());
    assert!(!loaded.region.rooms[&at].objects[fridge].offers_action(&loaded));
    let house = loaded.region.rooms.get_mut(&at).unwrap();
    assert_eq!(house.objects.len(), authored + 1);
    assert!(house.objects[fridge].opened && !house.objects[fridge].has_loot());
    let enemy = &mut house.objects[authored];
    assert_eq!(enemy.code, code);
    assert_ne!(enemy.center, center.to_array());
    assert_eq!(enemy.hp, remaining + 1.);
    assert_eq!(enemy.xp, journey.region.encounters[&enemy.id].xp);
    assert!(enemy.defeat_xp() > 0 && enemy.resident_xp() == 0);

    // The return point is outside the house. Save the now inactive room
    // with the rolled floor item and the dead dynamic object still present.
    enemy.hp = 0.;
    let crate::pip_data::DropSource::Item { id, .. } = &pip.resident_loot[&enemy.id][0].source
    else {
        panic!("the first bloat drop is a named ingredient");
    };
    let kind = crate::catalog::Kind::Item;
    let spec = crate::room::LootSpec {
        origin: Default::default(),
        kind,
        id: id.clone(),
        variant: 0,
        quantity: crate::room::Quantity::Fixed(pip.resident_items.fixed[id].0),
        fall_sound: pip.entries[&kind][id].fall.clone(),
        size: pip.pickup_sizes[id],
    };
    let drop = Drop::spill(spec, center, &mut fastrand::Rng::with_seed(1));
    loaded.drops.insert(at, vec![drop]);
    let save = JourneySave::snapshot_on_entry(&surface(), &loaded, &start, &vision).unwrap();
    let (loaded, _, _, _) = reload(save);
    let house = &loaded.region.rooms[&at];
    assert_eq!(house.objects.len(), authored);
    assert!(!house.objects[fridge].offers_action(&loaded));
    assert!(house.objects[fridge].opened && !house.objects[fridge].has_loot());
    assert_eq!(loaded.drops[&at].len(), 1);
    assert_eq!(loaded.drops[&at][0].id, *id);
}

#[test]
#[ignore = "requires the compiled Legion headquarters"]
fn offscreen_death_keeps_its_story_until_the_first_return() {
    use bevy::prelude::Messages;

    let (base, catalog, pip) = staged_land("hql");
    let (mut journey, home) = Journey::enter(base(), None).unwrap();
    let key = [7, 1, 0];
    let room = journey.region.rooms.get_mut(&key).unwrap();
    let i = room
        .objects
        .iter()
        .position(|o| o.script == "zebraKill")
        .unwrap();
    room.objects[i].remember_corpse();
    journey
        .rooms
        .entry(key)
        .or_default()
        .motion
        .pending
        .push(Trigger::Destroy(i));
    let save =
        JourneySave::snapshot_on_entry(&base(), &journey, &home, &Vision::default()).unwrap();

    for (mut loaded, ..) in [
        save.clone().resume_visit(base(), &catalog, &pip).unwrap(),
        disk_copy(&save).restore(base(), &catalog, &pip).unwrap(),
    ] {
        let mut world = World::new();
        world.init_resource::<Messages<Trigger>>();
        let mut cache = loaded.take_residents(key);
        cache.resume_signals(&mut world.commands());
        cache.resume_signals(&mut world.commands());
        world.flush();
        let mut events = world.resource_mut::<Messages<Trigger>>();
        let mut fired = events.drain();
        let Some(Trigger::Destroy(index)) = fired.next() else {
            panic!("missing defeat")
        };
        let target = &loaded.region.rooms[&key].objects[index];
        assert_eq!(target.script, "zebraKill");
        assert_eq!(target.hp, 0.);
        assert!(fired.next().is_none());
    }
}

#[test]
#[ignore = "requires the compiled headquarters traps"]
fn checkpoint_remembers_sprung_disarmed_and_lost_traps() {
    use crate::play::hazards;

    let (base, catalog, pip) = staged_land("hql");
    let (mut journey, mut room) = Journey::enter(base(), None).unwrap();
    let at = [3, 0, 0];
    journey.arrive_at(at, &mut room, &mut Vec::new()).unwrap();
    let indices = |kind| {
        room.objects
            .iter()
            .enumerate()
            .filter_map(|(i, obj)| (obj.kind == kind).then_some(i))
            .collect::<Vec<_>>()
    };
    let snares = indices(Kind::Snare);
    let mines = indices(Kind::Mine);
    let jaws = &mut room.objects[snares[0]];
    jaws.opened = true;
    jaws.revealed = true;
    let broken = &mut room.objects[snares[1]];
    hazards::retire(broken, broken.center.into());
    room.objects[mines[0]].arm_countdown();
    let spent = &mut room.objects[mines[1]];
    spent.retire_mine(spent.center.into());
    room.objects[mines[2]].finish_recovery(false, &pip).unwrap();
    room.objects[mines[3]].fall_in_pit();
    let pit = [2, 0, 0];
    let other = journey.region.rooms.get_mut(&pit).unwrap();
    let lost = other
        .objects
        .iter()
        .position(|o| o.kind == Kind::Snare)
        .unwrap();
    other.objects[lost].fall_in_pit();

    // Load at the entrance, then save again with the trap room dormant.
    let reload = |journey, room| {
        let save =
            JourneySave::snapshot_on_entry(&base(), journey, room, &Vision::default()).unwrap();
        let saved = disk_copy(&save);
        saved.restore(base(), &catalog, &pip).unwrap()
    };
    let (mut loaded, start, ..) = reload(&journey, &room);
    let objects = &mut loaded.region.rooms.get_mut(&at).unwrap().objects;
    let jaws = &mut objects[snares[0]];
    assert!(jaws.opened && jaws.revealed && jaws.interactive && jaws.spawns_entity());
    jaws.opened = false;
    jaws.rearmed = true;
    assert!(!objects[snares[1]].spawns_entity());
    let lit = &objects[mines[0]];
    assert!(lit.opened && lit.enabled && !lit.interactive && lit.active_trap().is_none());
    for &index in &mines[1..=2] {
        let spent = &mut objects[index];
        assert!(spent.broken && !spent.enabled && !spent.has_health());
        assert!(spent.finish_recovery(false, &pip).is_none());
    }
    let (loaded, ..) = reload(&loaded, &start);
    let objects = &loaded.region.rooms[&at].objects;
    let friendly = &objects[snares[0]];
    assert!(friendly.rearmed && friendly.revealed && !friendly.opened);
    assert!(!objects[mines[3]].spawns_entity());
    assert!(!loaded.region.rooms[&pit].objects[lost].spawns_entity());
    assert!(objects[mines[4]].active_trap().is_some());
}

#[test]
#[ignore = "requires the compiled headquarters weapon traps"]
fn triggered_weapon_traps_reload_only_unspent_rounds() {
    use crate::play::devices;

    let (base, catalog, pip) = staged_land("hql");
    let (mut journey, room) = Journey::enter(base(), None).unwrap();
    let at = [3, 0, 0];
    let objects = &mut journey.region.rooms.get_mut(&at).unwrap().objects;
    let gun = objects.iter().position(|o| o.id == "damshot").unwrap();
    let rack = objects.iter().position(|o| o.id == "damgren").unwrap();
    assert!(devices::trigger_payload(&mut objects[gun]));
    objects[gun].device.as_mut().unwrap().fired = 1;
    assert!(devices::trigger_payload(&mut objects[rack]));
    objects[rack].contents.pop().unwrap();
    let save =
        JourneySave::snapshot_on_entry(&base(), &journey, &room, &Vision::default()).unwrap();
    let mut saved = disk_copy(&save);
    let (loaded, ..) = saved.clone().restore(base(), &catalog, &pip).unwrap();
    let objects = &loaded.region.rooms[&at].objects;
    assert!(objects[gun].opened && !objects[gun].interactive);
    assert_eq!(objects[gun].device.as_ref().unwrap().fired, 1);
    assert!(objects[rack].opened && !objects[rack].interactive);
    assert_eq!(objects[rack].contents.len(), 2);
    let change = saved
        .rooms
        .iter_mut()
        .flat_map(|r| &mut r.objects)
        .find(|c| c.outcome == Outcome::Fired(1))
        .unwrap();
    change.outcome = Outcome::Fired(u32::MAX);
    assert!(saved.restore(base(), &catalog, &pip).is_err());
}

#[test]
#[ignore = "requires the compiled snare prototype and surface rooms"]
fn snare_restores_the_current_difficulty_limit() {
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let lands: BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let surface = || {
        let mut region: Region = postcard::from_bytes(&lands["surf"]).unwrap();
        for obj in region.rooms.values_mut().flat_map(|room| &mut room.objects) {
            if let Some(actor) = &mut obj.actor {
                actor.campaign = -2;
            }
        }
        region
    };
    let (mut journey, entry) = Journey::enter(surface(), None).unwrap();
    let (&at, index) = journey
        .region
        .rooms
        .iter()
        .find_map(|(key, room)| {
            let index = room
                .objects
                .iter()
                .position(|o| o.kind == Kind::Snare && o.enabled)?;
            Some((key, index))
        })
        .unwrap();
    let trap = &mut journey.region.rooms.get_mut(&at).unwrap().objects[index];
    let cap = trap.hp;
    let original = journey.region.encounters[&trap.id].hp;
    assert!(cap < original * 0.75);
    trap.hp = cap * 0.5;
    let saved =
        JourneySave::snapshot_on_entry(&surface(), &journey, &entry, &Vision::default()).unwrap();
    let (loaded, ..) = saved.restore(surface(), &catalog, &pip).unwrap();
    assert_eq!(loaded.region.rooms[&at].objects[index].hp, cap);
}

#[test]
#[ignore = "requires compiled room, item and floor art definitions"]
fn recovered_pickup_and_spent_prop_survive_reload_together() {
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let mut region: Region = game.decode("region").unwrap();
    let source = region
        .encounters
        .values()
        .find(|obj| obj.kind == Kind::Mine)
        .unwrap()
        .clone();
    let mut room = region.rooms.remove(&region.start).unwrap();
    let mut tutorial = source.clone();
    let feedback = tutorial.finish_recovery(true, &pip).unwrap();
    assert!(feedback.item.is_none());
    assert!(tutorial.finish_recovery(true, &pip).is_none());

    let feet = room.spawn_point().unwrap();
    let mut placed = source.clone();
    placed.hazard.as_mut().unwrap().robot_mine = true;
    placed.use_species(&source);
    assert_eq!(placed.mine_faction(), 4);
    placed.initialize_unit(Some(30.));
    let level = placed.encounter_level();
    assert!(level > 10.);
    assert_eq!(placed.hp, source.hp * (1. + 0.11 * level));
    placed.revealed = true;
    placed.trap = Some(Trap::mine(4));
    let live = ObjectChange::between(
        &source,
        &placed,
        PropState {
            hp: placed.hp - 1.,
            ..PropState::from(&placed)
        },
    )
    .unwrap();
    let index = room.objects.len();
    room.objects.push(source.clone());
    room.objects[index].initialize_unit(Some(30.));
    live.apply(&mut room, index).unwrap();
    assert_eq!(room.objects[index].hp, placed.hp);
    assert_eq!(room.objects[index].active_trap().unwrap().level, 4);
    assert!(room.objects[index].revealed);
    let reward = placed.finish_recovery(false, &pip).unwrap();
    let item = Drop::spill(
        reward.item.unwrap(),
        feet,
        &mut fastrand::Rng::with_seed(54),
    );
    let change = ObjectChange::between(&source, &placed, PropState::from(&placed)).unwrap();
    let bytes = postcard::to_allocvec(&(change, DropSave::snapshot(&item))).unwrap();
    let (change, drop): (ObjectChange, DropSave) = postcard::from_bytes(&bytes).unwrap();
    room.objects[index] = source;
    change.apply(&mut room, index).unwrap();
    let item = drop.restore(&room, &catalog, &pip).unwrap();
    let spent = &mut room.objects[index];
    assert_eq!(item.id, spent.id);
    assert_eq!(item.count, 1);
    assert!(spent.broken && !spent.enabled && !spent.interactive);
    assert!(spent.active_trap().is_none() && spent.hp == 0.);
    assert!(spent.finish_recovery(false, &pip).is_none());
}

#[test]
#[ignore = "requires the compiled Mane trial library"]
fn scripted_track_restores_only_the_authored_stop_without_opening_the_container() {
    let base = &LIBRARIES["random_mane"]
        .templates
        .iter()
        .find(|r| r.name == "away")
        .unwrap()
        .room;
    let index = base
        .objects
        .iter()
        .position(|obj| obj.script_on_touch)
        .unwrap();
    let original = &base.objects[index];
    assert_eq!(original.kind, Kind::Container);
    let target = Vec2::from(original.center) + Vec2::from(original.path.unwrap().delta);
    let mut room = base.clone();
    let delta = ObjectChange::between(
        original,
        original,
        PropState {
            center: target.to_array(),
            ..PropState::from(original)
        },
    )
    .unwrap();
    delta.clone().apply(&mut room, index).unwrap();
    let saved = &room.objects[index];
    assert_eq!(saved.center, target.to_array());
    assert!(saved.path.is_none() && !saved.opened);
    assert!(delta.apply(&mut room, index).is_err());
}
