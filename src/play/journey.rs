//! Unloaded rooms keep their mutable world state. ECS identities are local to
//! one visit. Player entities and their inventories live across transitions.
use super::*;
use crate::{
    creature::{Brain, Emergence, Group, Pursuit, Remains, Resistance, Turret},
    room::{ActorSpec, BodyPlacement, Lock, Object, Region},
};
use bevy::ecs::{change_detection::Tick, system::SystemChangeTick};
use std::collections::{BTreeMap, BTreeSet};

mod alarm;
#[cfg(feature = "client")]
mod difficulty;
mod dynamics;
#[cfg(feature = "client")]
pub(crate) use difficulty::rescale_difficulty;
#[cfg(feature = "client")]
mod evacuation;
pub(super) mod offscreen;
mod rigid;
mod scheduler;
#[cfg(all(test, feature = "client"))]
mod settled;
pub(super) mod transfer;
use crate::room::RoomKey;
pub(crate) use transfer::depart_creature;
#[cfg(feature = "client")]
mod save;
mod supplies;
#[cfg(feature = "client")]
pub(crate) use save::JourneySave;

// Room-local entity handles are retired on departure. Active and sleeping
// offscreen rooms share the same component snapshot.
#[derive(Default)]
pub(super) struct ResidentsAtRest {
    pub creatures: BTreeMap<usize, SleepingCreature>,
    pub turrets: BTreeMap<usize, SleepingTurret>,
    // Only newly arrived units have a fade. Advance those few timers even
    // when every body in the room is at rest.
    pub arrivals: BTreeMap<usize, Emergence>,
    pub motion: RoomMotion,
    pub(super) after: offscreen::Window,
}

impl ResidentsAtRest {
    pub(super) fn resume_signals(&mut self, commands: &mut Commands) {
        for event in self.motion.pending.drain(..) {
            commands.write_message(event);
        }
    }

    pub(super) fn stop_pursuits(&mut self) {
        self.motion.scene = None;
        for projectile in &mut self.motion.projectiles {
            projectile.entrance = None;
        }
        self.after.forget_entrances();
        // A siren may have woken residents without a departure or a shot.
        for unit in self.creatures.values_mut() {
            unit.brain.rest_pursuit();
        }
    }
}

// The casing, once deployed, keeps its remaining HP even if lifted again.
struct ParkedToss {
    item: toss::Toss,
    hp: Option<Health>,
    entrance: Option<Pursuit>,
}

// Box.setNull leaves the ordinary body and Interact.move timers alone.
// Location.resetUnits also retains ordinary corpses until destroyed.
#[derive(Default, Resource)]
pub(super) struct RoomMotion {
    status_clock: hazards::ContactClock,
    scene: Option<Box<rigid::Scene>>,
    revision: Option<u32>,
    support_lost: bool,
    pub contacts: overlap::RoomContacts,
    pub resting: BTreeMap<usize, (boxes::rest::Pose, boxes::rest::Supports)>,
    pub boxes: BTreeMap<usize, (LinearVelocity, AngularVelocity, Falling)>,
    pub tracks: BTreeMap<usize, (Vec2, platforms::Travel)>,
    projectiles: Vec<ParkedToss>,
    pending: Vec<Trigger>,
    corpses: Vec<(Prop, SleepingCreature, Remains)>,
    pub sensors: BTreeMap<usize, hazards::Clock>,
    pub devices: BTreeMap<usize, devices::Clock>,
}

impl RoomMotion {
    fn add_projectile(&mut self, item: toss::Toss, hp: Option<Health>, entrance: Option<Pursuit>) {
        self.projectiles.push(ParkedToss { item, hp, entrance });
    }

    fn keep_body(
        &mut self,
        prop: Prop,
        position: Position,
        brain: Brain,
        resistance: Resistance,
        remains: Remains,
    ) {
        // Keep the original damage cursor: ordinary deaths have paid out,
        // while a reforming zombie still has an outstanding defeat.
        let unit = SleepingCreature {
            position,
            health: Health(0.),
            brain,
            resistance,
            exposure: None,
        };
        self.corpses.push((prop, unit, remains));
    }

    fn restore_bodies(&mut self, commands: &mut Commands, room: &Room) {
        self.corpses.retain(|(prop, _, _)| {
            room.objects
                .get(prop.0)
                .is_some_and(|obj| obj.kind == Kind::Creature && obj.enabled && obj.hp == 0.)
        });
        commands.spawn_batch(
            std::mem::take(&mut self.corpses)
                .into_iter()
                .map(|(prop, unit, body)| (prop, unit.components(), body)),
        );
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creatures and character rules"]
fn returning_corpse_keeps_its_pose_and_can_break_without_another_kill() {
    let (mut world, mut hit, target, pos) = strike::mortal_target();
    let body = strike::kill_target(&mut world, &mut hit, target, pos);

    let mut room = world.remove_resource::<Room>().unwrap();
    let obj = &mut room.objects[0];
    obj.enabled = true;
    let full = obj.full_health();
    let moved = Position(pos + Vec2::X);
    let mut motion = RoomMotion::default();
    let (brain, resistance) = world
        .entity_mut(target)
        .take::<(Brain, Resistance)>()
        .unwrap();
    let movable = resistance.available_for_lift();
    obj.remember_corpse();
    motion.keep_body(Prop(0), moved, brain, resistance, body);
    assert_eq!(motion.corpses.len(), 1);
    assert!(!obj.spawns_entity());
    assert_eq!(obj.full_health(), full);
    world.despawn(target);
    motion.restore_bodies(&mut world.commands(), &room);
    world.insert_resource(room);
    world.flush();
    assert!(motion.corpses.is_empty());
    let (entity, position, hp, restored, lift) = world
        .query::<(Entity, &Position, &Health, &Remains, &Resistance)>()
        .single(&world)
        .unwrap();
    assert!(!hp.alive());
    assert_eq!(position.0, moved.0);
    assert_eq!(restored.selection, body.selection);
    assert_eq!(lift.available_for_lift(), movable);
    support_hit(&mut world.commands(), entity, moved.0, 1000., 2);
    world.flush();
    hit.run(&mut world);
    assert!(world.get::<Remains>(entity).is_none());
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
    assert_eq!(world.resource::<Messages<Trigger>>().len(), 1);
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Boundary {
    Passage(crate::room::RoomKey, Vec2),
    Fall,
}

struct Passage {
    to: crate::room::RoomKey,
    feet: Vec2,
    arrival: Arrival,
}

#[derive(Clone, Copy)]
enum Arrival {
    Crossing,
    Door {
        kind: Kind,
        slot: usize,
        owner: PlayerId,
    },
    Recall,
    Script,
}

pub(super) struct SleepingCreature {
    pub position: Position,
    pub health: Health,
    pub brain: Brain,
    pub resistance: Resistance,
    pub exposure: Option<health::Susceptible>,
}

impl SleepingCreature {
    fn components(self) -> (Position, Health, Brain, Resistance) {
        (self.position, self.health, self.brain, self.resistance)
    }

    pub(super) fn spawn<'a>(
        self,
        commands: &'a mut Commands,
        prop: Prop,
    ) -> bevy::ecs::system::EntityCommands<'a> {
        let exposure = self.exposure;
        let mut actor = commands.spawn((prop, self.components()));
        if let Some(subject) = exposure {
            actor.insert(subject);
        }
        actor
    }
}

pub(super) struct SleepingTurret {
    pub position: Position,
    pub mount: Turret,
    pub resistance: Resistance,
    pub travel: Option<platforms::Travel>,
}

impl Lock {
    // Land.setLocDif scales locks and mechanisms differently.
    fn scaled_level(&self, roll: f32) -> i32 {
        let extra = match self.kind {
            1 | 2 => (0.3 + roll) * (self.difficulty * 0.7),
            _ => roll * (self.difficulty / 4.),
        };
        (self.base + extra).min(100.).floor() as i32
    }

    fn mastery_at(level: i32, roll: f32) -> u8 {
        ((level - 2).max(0) as f32 * roll / 3.2).round().min(5.) as u8
    }

    fn adjust_level(&self, level: i32, halve: bool, bonus: i32) -> i32 {
        match self.kind {
            // Only the authored lock can be key-only. Scaling and the
            // separate fractional roll can both push a random level to 100.
            1 | 2 if self.base < 100. && (self.difficulty > 0. || self.boost) => {
                let ordinary = if halve { (level + 1) / 2 } else { level };
                let extra = if self.boost && level > 0 && self.low == 0. {
                    bonus
                } else {
                    0
                };
                // 20 trained ranks plus four permanent equipment ranks.
                const MAX_SKILL: i32 = 24;
                (ordinary.min(MAX_SKILL - 2) + extra).min(MAX_SKILL)
            }
            _ if level >= 100 => 100,
            1 | 2 if halve => ((level + 1) / 2).min(24),
            1 | 2 => level.min(24),
            _ => level.min(7),
        }
    }

    fn generate(&mut self, rng: &mut fastrand::Rng) {
        if self.base == 0. && self.difficulty == 0. {
            return;
        }
        // Interact rolls fractional levels independently, even if the
        // lockch roll failed. A 1.5 lock can therefore yield 0, 1 or 2.
        let mut level = if rng.f32() < self.chance {
            self.scaled_level(rng.f32())
        } else {
            0
        };
        if rng.f32() < self.base.fract() {
            level += 1;
        }
        let bonus = if self.boost && rng.f32() < 0.2 {
            rng.i32(2..=3)
        } else {
            0
        };
        level = self.adjust_level(level, rng.f32() < self.low, bonus);
        if matches!(self.kind, 1 | 2) && (3..100).contains(&level) && self.mastery == 0 {
            self.mastery = Self::mastery_at(level, rng.f32());
        }
        self.initial = level as u8;
        self.level = level;
    }
}

/// The world map starts an expedition. A checkpoint or a scripted exit
/// re-enters the existing land. Neither one implies taking the next floor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LandEntry {
    Transfer(Option<crate::room::RoomKey>),
    Exit(Option<crate::room::RoomKey>),
    Encounter {
        flag: String,
        passed: bool,
    },
    Checkpoint,
    #[cfg(feature = "client")]
    WorldMap,
    #[cfg(feature = "client")]
    ReturnRune,
    NextFloor,
}

#[derive(Default, Resource)]
pub struct Journey {
    pub at: crate::room::RoomKey,
    pub region: Region,
    // The active room is removed from Region. A single-room land can
    // therefore have no remaining room from which to infer its name.
    region_id: String,
    /// Persistent story flags, including quest starts and one-shot item lessons.
    pub triggers: BTreeSet<String>,
    pub notes: Vec<String>,
    /// A recorded zero also reveals the entry for a rescued phoenix.
    pub defeats: BTreeMap<String, u32>,
    pub(crate) objectives: quests::QuestProgress,
    /// Current session reservations, including unclaimed rolls on the floor.
    /// Permanent pickup counts live in the corresponding trigger.
    pub(crate) book_drops: BTreeMap<String, u32>,
    /// Land level for limited drops stays constant across visits.
    pub(super) loot_level: u32,
    pub(crate) travel: Option<(String, LandEntry)>,
    // Keep the local respawn available until a transfer to the clinic commits.
    pub(super) respawn_pending: bool,
    cliff_rescue: Option<(RoomKey, Vec2)>,
    /// Unlocked floors loaded without a live expedition. Once entered, the
    /// running floor owns its progress until the next save.
    #[cfg(feature = "client")]
    pub(crate) stages: BTreeMap<String, u8>,
    pub(crate) runs: BTreeMap<String, crate::room::expedition::Run>,
    #[cfg(feature = "client")]
    pub(crate) trial_plans: BTreeMap<String, crate::room::expedition::TrialPlan>,
    pub(crate) base: Option<String>,
    pub(crate) expedition: Option<String>,
    #[cfg(feature = "client")]
    pub(crate) vendors: crate::pip::VendorLedger,
    passage: Option<Passage>,
    #[cfg(feature = "client")]
    pub(crate) visited: BTreeMap<String, JourneySave>,
    pub checkpoint: Option<(crate::room::RoomKey, Vec2)>,
    battle: f32,
    pub(crate) boss: Option<Entity>,
    surface_ambush: bool,
    pub(super) material_sounds: strike::MaterialSounds,
    last_spotted: Option<crate::room::RoomKey>,
    pub(crate) score: CombatScore,
    pub(super) alert: encounters::Alert,
    // Land.aliAlarm outlives the current room but not a new land instance.
    pub(crate) alicorn_alarm: bool,
    drops: BTreeMap<crate::room::RoomKey, Vec<Drop>>,
    // Only this expedition retains motion and fuses. A regenerated land
    // and a disk restore both start with a fresh Journey.
    rooms: BTreeMap<RoomKey, ResidentsAtRest>,
    // Terrain and velocity writeback observed by the active room's solver.
    last_solve: Option<(u32, Tick)>,
    // Reuse the initialized Avian schedules of the room just entered.
    // No live body or contact survives a return to the pool.
    idle_physics: Option<Box<rigid::Scene>>,
    schedule: scheduler::RoomSchedule,
    #[cfg(feature = "client")]
    evacuation: Option<Box<evacuation::Evacuation>>,
    traffic: transfer::Traffic,
    bosses: BTreeMap<crate::room::RoomKey, BTreeMap<usize, SleepingCreature>>,
}

impl Object {
    fn is_bystander(&self) -> bool {
        self.kind == Kind::Npc
            && !self.interactive
            && self.condition.is_empty()
            && self.id.starts_with("ponpon/")
    }

    fn remember_position(&mut self, center: [f32; 2]) {
        // An observed pose is authoritative even if it exactly equals the
        // authored one. Its support may have moved or just been removed.
        if self.body && matches!(self.placement, BodyPlacement::Original) {
            self.placement = BodyPlacement::Moved {
                origin: self.center,
            };
        }
        self.center = center;
    }

    // The dormant slot must stay dead. Postmortem damage and resurrection
    // still need its full, difficulty-adjusted HP on the next visit.
    fn remember_corpse(&mut self) {
        let full = self.full_health();
        self.hp = 0.;
        if let Some(actor) = &mut self.actor {
            actor.spawn_hp = Some(full);
        }
    }

    // A reforming corpse still owes its defeat, loot and script.
    fn progress_hp(&self, health: Option<&Health>, remains: Option<&Remains>) -> f32 {
        if remains.is_some_and(Remains::reforming) {
            self.full_health()
        } else {
            health.map_or(self.hp, |hp| hp.0)
        }
    }

    fn remember_health(&mut self, hp: f32) {
        // A practice hit can still be visible until the next actor tick.
        // It must never become the dummy's new maximum on a save or exit.
        if self.kind == Kind::Training {
            return;
        }
        if self.kind == Kind::Creature || self.is_turret() {
            let full = self.full_health();
            if let Some(actor) = &mut self.actor {
                actor.spawn_hp = (hp > 0. && hp < full).then_some(full);
            }
        }
        self.hp = hp;
    }

    // Unit.setNull restores ordinary residents after a longer absence.
    fn keeps_boss_wounds(&self, base: bool) -> bool {
        !base && self.is_boss() && self.actor.as_ref().is_none_or(|a| a.campaign < 2)
    }

    fn leave_alive(&mut self, hp: f32, base: bool) {
        let hp = if self.keeps_boss_wounds(base) {
            hp
        } else {
            if self.has_second_life() {
                self.triggered = false;
            }
            self.full_health()
        };
        self.remember_health(hp);
    }

    // Keep the authored anchor, alarm and loot, replacing only the body
    // chosen from Location.randomCid and its corresponding unit stats.
    fn use_species(&mut self, unit: &Object) {
        self.center[1] += (unit.size[1] - self.size[1]) * 0.5;
        self.id.clone_from(&unit.id);
        self.label.clone_from(&unit.label);
        self.size = unit.size;
        self.hp = unit.hp;
        self.xp = unit.xp;
        self.mass = unit.mass;
        // putLoc assigns the side of a mine from its location, after
        // randomCid has chosen the payload. Keep it on a saved reroll too.
        let robot_mine = self.hazard.as_ref().is_some_and(|h| h.robot_mine);
        self.hazard.clone_from(&unit.hazard);
        if let Some(hazard) = &mut self.hazard {
            hazard.robot_mine = robot_mine;
        }
        if let (Some(actor), Some(source)) = (&mut self.actor, &unit.actor) {
            if actor.ai.is_empty() {
                actor.ai.clone_from(&source.ai);
            }
            actor.guide = source.guide;
            actor.elite_names.clone_from(&source.elite_names);
            actor.gear.clone_from(&source.gear);
            actor
                .gear
                .retain(|choice| choice.difficulty <= actor.difficulty);
        }
    }
}

impl ActorSpec {
    pub(super) fn choose_gear(&mut self, rng: &mut fastrand::Rng) {
        self.equipped = self
            .gear
            .iter()
            .find(|choice| choice.chance >= 1. || rng.f32() < choice.chance)
            .map(|choice| {
                if self.hero == 1
                    && let Some(arm) = choice.elite
                    && rng.f32() < arm.chance
                {
                    arm.equip(&choice.item)
                } else {
                    choice.item.clone()
                }
            });
    }
}

impl Room {
    /// The camp keeps the state of its workstations and containers, but
    /// starts each visit with the authored furniture layout.
    fn resets_furniture(&self, index: usize) -> bool {
        let obj = &self.objects[index];
        self.camp_base() && obj.body && !obj.absent_body() && obj.path.is_none() && !obj.summoned
    }

    // The camp's selectable fights occupy their own planes inside rbl.
    // They share the clinic and the return point of the main camp.
    fn camp_challenge(&self) -> bool {
        self.region == Journey::HOME && self.trial.as_ref().is_some_and(|trial| trial.combat)
    }

    pub(crate) fn encounter_boss(&self, index: usize) -> bool {
        let obj = &self.objects[index];
        obj.boss_role()
            && obj.combat_target()
            && Group::of(obj).is_some_and(|g| g.rival(Group::Player))
    }

    /// For rooms at rest. In the foreground Health belongs to the ECS.
    pub(crate) fn has_live_boss(&self) -> bool {
        self.objects
            .iter()
            .enumerate()
            .any(|(i, obj)| obj.hp > 0. && self.encounter_boss(i))
    }

    // A destination may be cleared through another entrance. Empty rooms
    // and encounters with even one remaining commander still need their hint.
    fn completed_encounter(&self) -> bool {
        if let Some(trial) = &self.trial {
            return trial.closed;
        }
        let mut bosses = self.objects.iter().filter(|o| o.boss_role()).peekable();
        bosses.peek().is_some() && bosses.all(|o| o.hp <= 0.)
    }

    pub(super) fn refresh_residents(&mut self, journey: &Journey, returning: bool) {
        for obj in &mut self.objects {
            if obj.absent_body() {
                continue;
            }
            if obj.sign && journey.completed_entrance(obj) {
                obj.sign = false;
            }
            // Unit chooses an initial side once if the placement omitted
            // turn. Keep that choice on subsequent visits to this room.
            if obj.kind == Kind::Npc
                && let Some(actor) = &mut obj.actor
                && actor.facing == 0
            {
                actor.facing = if fastrand::bool() { 1 } else { -1 };
            }
            // Unit.addVisual checks @trig once on entry. A script may change
            // the flag during the encounter without removing its living actor.
            if obj.kind == Kind::Creature && !obj.condition.is_empty() {
                obj.enabled = journey.triggers.contains(&obj.condition);
            } else if !returning && obj.is_bystander() {
                // UnitPonPon.setNull keeps the crowd on an immediate round trip.
                obj.enabled = fastrand::f32() < 0.4;
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct CombatScore {
    current: Option<crate::creature::CombatTrack>,
    frames: f32,
    ending: bool,
}

impl CombatScore {
    fn sighted(&mut self, track: &crate::creature::CombatTrack) {
        if self.current.as_ref().is_some_and(|active| {
            active.name != track.name
                && (active.priority, active.boss) >= (track.priority, track.boss)
        }) {
            return;
        }
        if self
            .current
            .as_ref()
            .is_none_or(|active| active.name != track.name)
        {
            self.current = Some(track.clone());
        }
        self.ending = false;
        self.frames = if track.boss { 10_000. } else { 210. };
    }

    pub(crate) fn boss_defeated(&mut self, track: &crate::creature::CombatTrack) {
        self.current = Some(track.clone());
        self.frames = 90.;
        self.ending = true;
    }

    fn advance(&mut self, dt: f32) {
        if self.current.is_some() {
            self.frames -= dt;
            if self.frames <= 0. {
                *self = default();
            }
        }
    }

    #[cfg(any(feature = "client", test))]
    pub(crate) fn track(&self, fixed: bool) -> Option<&str> {
        self.current
            .as_ref()
            .filter(|_| !fixed || self.ending)
            .map(|t| t.name.as_str())
    }
}

#[test]
fn combat_music_requires_a_scored_sighting_and_resumes_after_the_tail() {
    use crate::creature::CombatTrack;
    let mut journey = Journey::default();
    let ordinary = CombatTrack {
        name: "combat_1".into(),
        priority: 1,
        boss: false,
    };
    let boss = CombatTrack {
        name: "boss_1".into(),
        priority: 1,
        boss: true,
    };
    journey.spotted(None);
    assert!(journey.in_battle());
    assert_eq!(journey.score.track(false), None);
    journey.spotted(Some(&ordinary));
    assert_eq!(journey.score.track(true), None);
    assert_eq!(journey.score.track(false), Some("combat_1"));
    journey.score.advance(209.);
    journey.spotted(Some(&ordinary));
    journey.score.advance(209.);
    assert_eq!(journey.score.track(false), Some("combat_1"));
    journey.score.advance(1.);
    assert_eq!(journey.score.track(false), None);
    journey.spotted(Some(&boss));
    journey.spotted(Some(&ordinary));
    journey.score.advance(300.);
    assert_eq!(journey.score.track(false), Some("boss_1"));
    journey.score.boss_defeated(&boss);
    journey.score.advance(89.);
    assert_eq!(journey.score.track(false), Some("boss_1"));
    journey.score.advance(1.);
    assert_eq!(journey.score.track(false), None);
}

/// Script flags use a bare key for 1 and key=value for later stages.
/// The sorted set also contains unnumbered event and supply markers.
fn trigger_value(flags: &BTreeSet<String>, key: &str) -> i32 {
    if flags.contains(key) {
        return 1;
    }
    use std::ops::Bound::{Excluded, Unbounded};
    flags
        .range::<str, _>((Excluded(key), Unbounded))
        .take_while(|flag| flag.starts_with(key))
        .find_map(|flag| flag.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
        .unwrap_or(0)
}

fn set_trigger(flags: &mut BTreeSet<String>, key: &str, value: &str) {
    flags.retain(|flag| flag != key && flag.split_once('=').is_none_or(|(id, _)| id != key));
    match value {
        "0" | "" => {}
        "1" => {
            flags.insert(key.to_owned());
        }
        _ => {
            flags.insert(format!("{key}={value}"));
        }
    }
}

pub(super) fn record_limited_pickup(flags: &mut BTreeSet<String>, name: &str) {
    let count = trigger_value(flags, name).saturating_add(1);
    set_trigger(flags, name, &count.to_string());
}

impl Journey {
    fn reforming_slots(&self) -> impl Iterator<Item = transfer::Slot> {
        self.rooms.iter().flat_map(|(&at, cache)| {
            cache
                .motion
                .corpses
                .iter()
                .filter_map(move |(p, _, body)| body.reforming().then_some((at, p.0)))
        })
    }

    pub(crate) fn trigger_value(&self, key: &str) -> i32 {
        trigger_value(&self.triggers, key)
    }

    pub(crate) fn set_trigger(&mut self, key: &str, value: &str) {
        set_trigger(&mut self.triggers, key, value);
    }

    // Game.prepare assigns baseId once. Other settlements have main
    // teleporters to the mission, but never become the evacuation target.
    pub(crate) const HOME: &str = "rbl";

    #[cfg(feature = "client")]
    pub(crate) fn unlocked_stage(&self, id: &str) -> Option<u8> {
        self.runs
            .get(id)
            .map(crate::room::expedition::Run::unlocked_stage)
            .or_else(|| self.stages.get(id).copied())
    }

    /// Flash records a visit independently of whether the floor can be restored.
    #[cfg(feature = "client")]
    pub(crate) fn visited_land(&self, id: &str) -> bool {
        self.visited.contains_key(id)
            || self.unlocked_stage(id).is_some()
            || self.triggers.contains(&format!("{id}_visited"))
    }

    /// The world map tracks the whole location, independent of individual floor exits.
    pub(crate) fn land_cleared(&self, id: &str) -> bool {
        self.triggers.contains(&format!("passed_{id}"))
    }

    pub(super) fn current_land_cleared(&self) -> bool {
        self.land_cleared(&self.region_id)
    }

    pub(super) fn reach_home(&mut self) {
        self.base = Some(Self::HOME.into());
        self.triggers.insert("rbl_visited".into());
        self.triggers.remove("noreturn");
        self.triggers.remove("nomed");
    }

    #[cfg(feature = "client")]
    fn emergency_base(&self, room: &Room, atlas: Option<&super::save::Atlas>) -> Option<&str> {
        let id = self.base.as_deref()?;
        (room.region != id && self.visited.contains_key(id) && atlas?.includes(id)).then_some(id)
    }

    /// Titles show the floor being entered. The world map shows the
    /// highest unlocked floor, which can be one ahead at an exit.
    #[cfg(feature = "client")]
    pub(crate) fn floor(&self, region: &str) -> Option<u32> {
        self.region.exit?;
        self.runs.get(region).map(|run| u32::from(run.stage) + 1)
    }

    pub(crate) fn exit_blocked(&self) -> bool {
        self.in_battle() || self.alert.active()
    }

    pub(crate) fn room_locked(&self) -> bool {
        self.boss_fight() || self.surface_ambush
    }

    pub(crate) fn boss_fight(&self) -> bool {
        self.boss.is_some()
    }

    pub(crate) fn in_battle(&self) -> bool {
        self.battle > 0. || self.boss_fight()
    }

    /// A pursuit or remembered target can sustain combat without a new
    /// sighting. In particular it must not spend another room's bonus.
    pub(crate) fn engage(&mut self, music: Option<&crate::creature::CombatTrack>) {
        if self.cliff_rescue.is_some() {
            return;
        }
        self.battle = 120.;
        if let Some(track) = music {
            self.score.sighted(track);
        }
    }

    /// Record the room where contact was confirmed, independent of the
    /// observer's spawn room. An actual boss engagement also counts.
    pub(crate) fn spotted(&mut self, music: Option<&crate::creature::CombatTrack>) {
        if self.cliff_rescue.is_some() {
            return;
        }
        self.engage(music);
        if self.last_spotted != Some(self.at) {
            self.last_spotted = Some(self.at);
            self.triggers
                .insert(Self::discovery_key(&self.region_id, self.at));
        }
    }

    // Room contact and its music end here. Pursuit can keep the battle
    // timer alive across an exit.
    fn clear_encounter(&mut self) {
        self.boss = None;
        self.last_spotted = None;
        self.score = default();
    }

    pub(crate) fn enemy_died(&mut self) {
        self.battle = self.battle.min(30.);
    }

    pub fn enter(
        region: Region,
        start: Option<crate::room::RoomKey>,
    ) -> Result<(Self, Room), &'static str> {
        Self::enter_with_triggers(region, start, &BTreeSet::new())
    }

    fn populate_room(
        room: &mut Room,
        encounters: &BTreeMap<String, Object>,
        triggers: &BTreeSet<String>,
        rng: &mut fastrand::Rng,
    ) -> Result<Vec<Drop>, &'static str> {
        let mut surfaces = Vec::new();
        for (index, obj) in room.objects.iter_mut().enumerate() {
            if let Some(item) = Drop::on_surface(obj, room.template.is_some(), room.base, rng) {
                surfaces.push((index, item));
            }
            if !obj.condition.is_empty() {
                obj.enabled = false;
            }
            obj.lock.generate(rng);
            if let Some(trap) = &mut obj.trap {
                trap.generate(rng);
            }
            if obj.kind == Kind::Door && obj.opened {
                obj.disarm_open_door();
            } else {
                obj.select_terminal_security();
            }
            if let Some(device) = &mut obj.device {
                device.generate(rng);
            }
            if let Some(actor) = &obj.actor
                && !actor.variants.is_empty()
            {
                let choice = if obj.kind == Kind::Mine {
                    usize::from(rng.f32() < (actor.difficulty / 20.).min(0.75))
                } else if obj.id == "zombie5" {
                    let form = crate::room::population::canter_ghoul(actor.difficulty, rng);
                    (form - 5) as usize
                } else {
                    rng.usize(..actor.variants.len())
                };
                let id = actor
                    .variants
                    .get(choice)
                    .ok_or("missing resident variant")?;
                let species = encounters.get(id).ok_or("unknown resident variant")?;
                obj.use_species(species);
            }
            if obj.kind == Kind::Mine {
                // Mine rolls its independent mechanism after choosing a variant.
                let difficulty = obj
                    .actor
                    .as_ref()
                    .map_or(0., |a| a.difficulty)
                    .clamp(0., 5.);
                let rank = if matches!(obj.id.as_str(), "zebmine" | "balemine") {
                    rng.u8(5..=7)
                } else {
                    (1. + rng.f32() * (difficulty + 1.)).round() as u8
                };
                obj.trap = Some(crate::room::Trap::mine(rank));
            }
            obj.initialize_unit(None);
            if let Some(actor) = &mut obj.actor {
                actor.choose_gear(rng);
                // Location.createUnit checks @trigger when generating the
                // land. Preserve the slot and gear roll for saved rooms.
                if actor
                    .exclude_trigger
                    .as_deref()
                    .is_some_and(|flag| triggers.contains(flag))
                {
                    obj.enabled = false;
                }
            }
        }
        trials::prepare(room, triggers);
        // Location.createSur uses the table's final top. Resolve it before
        // the first checkpoint, including rooms not yet visited.
        if !surfaces.is_empty() {
            let positions = boxes::rest_positions(room, &default());
            let items = surfaces.into_iter().map(|(index, mut item)| {
                item.feet += positions[index] - Vec2::from(room.objects[index].center);
                item
            });
            return Ok(items.collect());
        }
        Ok(Vec::new())
    }

    pub(super) fn enter_with_triggers(
        mut region: Region,
        start: Option<crate::room::RoomKey>,
        triggers: &BTreeSet<String>,
    ) -> Result<(Self, Room), &'static str> {
        // A direct start in a level-scaled land (including a skipped
        // tutorial) has no previous location. Apply the same zero-level
        // rules as restore before rolling any of its locks or traps.
        if region.scaled_level == Some(0) {
            region.scale_land(0);
        }
        let at = start.unwrap_or(region.start);
        let mut rng = fastrand::Rng::new();
        let mut drops = BTreeMap::<_, Vec<Drop>>::new();
        for (&key, room) in &mut region.rooms {
            let items = Self::populate_room(room, &region.encounters, triggers, &mut rng)?;
            if !items.is_empty() {
                drops.insert(key, items);
            }
        }
        #[cfg(feature = "client")]
        let plan = region
            .rooms
            .iter()
            .filter_map(|(&[x, y, _], room)| {
                room.trial.as_ref().map(|trial| ([x, y], trial.id.clone()))
            })
            .collect();
        region.name_elites();
        let mut room = region.rooms.remove(&at).ok_or("unknown entry room")?;
        let spawn = room.spawn_point().ok_or("entry room has no player start")?;
        let procedural = region.run.is_some();
        // Location.createCheck(true) registers the entrance before the first
        // area scan. Only walking into a new point grants activation rewards.
        let mut checkpoint = None;
        if procedural
            && at == region.start
            && let Some(point) = room.objects.iter_mut().find(|o| {
                o.kind == Kind::Checkpoint
                    && o.enabled
                    && !o.main
                    && o.lock.level == 0
                    && o.active_trap().is_none()
                    && o.center == [spawn.x, spawn.y + o.size[1] * 0.5]
            })
        {
            point.opened = true;
            point.interactive = false;
            checkpoint = Some((at, point.checkpoint_feet()));
        }
        let runs = region
            .run
            .take()
            .map(|run| (room.region.clone(), run))
            .into_iter()
            .collect();
        let mut journey = Self {
            at,
            checkpoint,
            region_id: room.region.clone(),
            loot_level: region.scaled_level.unwrap_or(0),
            #[cfg(feature = "client")]
            trial_plans: region
                .exit
                .is_some()
                .then(|| (room.region.clone(), plan))
                .into_iter()
                .collect(),
            runs,
            drops,
            expedition: procedural.then(|| room.region.clone()),
            region,
            ..default()
        };
        if room.region == Self::HOME {
            journey.reach_home();
        }
        Ok((journey, room))
    }

    /// A detector affects only a newly generated floor. Once placed,
    /// these items follow the same transfer and save path as surface loot.
    #[cfg(feature = "client")]
    pub(super) fn detect_metal(
        &mut self,
        active: &Room,
        data: &crate::pip_data::PipData,
        stats: &Vitals,
    ) {
        let chance = stats.bonuses.value("modMetal", 0.);
        if chance <= 0. {
            return;
        }
        let Some(run) = self.runs.get(&active.region) else {
            return;
        };
        let mut rng = fastrand::Rng::new();
        for (&at, room) in self
            .region
            .rooms
            .iter()
            .chain(std::iter::once((&self.at, active)))
        {
            if rng.f32() >= chance {
                continue;
            }
            let level = run.room_difficulty(room, at, self.region.difficulty_per_row);
            if let Some(drop) = super::loot::detected_metal(room, level, data, stats, &mut rng) {
                self.drops.entry(at).or_default().push(drop);
            }
        }
    }

    /// The active room transfers its floor items to ECS exactly once.
    pub(super) fn take_floor(&mut self) -> Vec<Drop> {
        self.drops.remove(&self.at).unwrap_or_default()
    }

    pub(super) fn take_residents(&mut self, at: RoomKey) -> ResidentsAtRest {
        self.rooms.remove(&at).unwrap_or_default()
    }

    #[cfg(feature = "client")]
    pub(super) fn reset_visit(&mut self, id: &str, color: Option<String>) {
        let at = self.at;
        self.rooms.remove(&at);
        self.bosses.remove(&at);
        self.drops.remove(&at);
        self.passage = None;
        self.checkpoint = self.checkpoint.filter(|(key, _)| *key != at);
        self.clear_encounter();
        self.triggers.remove(&Self::discovery_key(id, at));
        self.alert = default();
        self.battle = 0.;
        self.surface_ambush = false;
        self.region.colors.remove(&at);
        if let Some(color) = color {
            self.region.colors.insert(at, color);
        }

        // Transfers commit in FixedLast. Discard foreign slots in the room
        // being replaced. Retire any exported copy of its restored objects
        // without shifting another room's indices or waking its neighbours.
        self.traffic.origins.retain(|&(to, index), origin| {
            if to == at {
                return false;
            }
            if origin.0 == at {
                let obj = &mut self.region.rooms.get_mut(&to).unwrap().objects[index];
                obj.placement = BodyPlacement::Fallen;
                obj.enabled = false;
                obj.raised_rank = None;
                if let Some(cache) = self.rooms.get_mut(&to) {
                    cache.creatures.remove(&index);
                    cache.motion.remove_body(index);
                    cache.motion.sensors.remove(&index);
                    cache.motion.corpses.retain(|(p, ..)| p.0 != index);
                }
            }
            true
        });
    }

    pub(super) fn set_power(&mut self, room: &mut Room, power: crate::room::GridPower) {
        room.set_power(power);
        self.region.colors.insert(self.at, power.color().into());
    }

    #[cfg(feature = "client")]
    pub fn tint(&self) -> Color {
        let [r, g, b] =
            crate::room::tint_rgb(self.region.colors.get(&self.at).map_or("", String::as_str));
        Color::srgb(r, g, b)
    }

    pub(crate) fn other_floor(&self) -> RoomKey {
        let [x, y, z] = self.at;
        [x, y, 1 - z]
    }

    fn gate_destination(&self, door: &Object) -> Option<RoomKey> {
        match door.kind {
            Kind::Trial => self.region.trial_destination(self.at, &door.label),
            Kind::StageGate => self.region.exit,
            _ => None,
        }
    }

    fn completed_entrance(&self, door: &Object) -> bool {
        let to = if door.kind == Kind::Passage && door.id == "doorboss" {
            Some(self.other_floor())
        } else {
            self.gate_destination(door)
        };
        to.and_then(|key| self.region.rooms.get(&key))
            .is_some_and(Room::completed_encounter)
    }

    // Door sound, rewards and gate changes commit with the transition.
    // Two players can use the same door in a step, but open it only once.
    pub(super) fn use_door(
        &mut self,
        room: &Room,
        slot: usize,
        owner: PlayerId,
        size: Vec2,
    ) -> bool {
        let door = &room.objects[slot];
        if self.passage.is_some() {
            return true;
        }
        let Some((to, feet)) = self.door_entry(room, door, size) else {
            return false;
        };
        self.passage = Some(Passage {
            to,
            feet,
            arrival: Arrival::Door {
                kind: door.kind,
                slot,
                owner,
            },
        });
        true
    }

    pub(super) fn door_entry(
        &self,
        room: &Room,
        door: &Object,
        size: Vec2,
    ) -> Option<(RoomKey, Vec2)> {
        if !door.enabled || self.room_locked() {
            return None;
        }
        // Indoor doors keep their local coordinates and check the other
        // floor's clearance, just like an opening at a room boundary.
        if door.kind == Kind::Passage {
            if room.open_sky {
                return None;
            }
            let to = self.other_floor();
            let dest = self.region.rooms.get(&to)?;
            return Some((to, Self::entry_feet(dest, door.threshold(), size)?));
        }
        let trial = room.trial.as_ref().map(|t| t.id.as_str());
        let to = match door.kind {
            Kind::Backtrack if trial.is_some() => *self.region.trial_origins.get(&self.at)?,
            Kind::Backtrack => self.runs.get(&room.region)?.entrance?,
            Kind::StageGate if !self.runs.contains_key(&room.region) => return None,
            _ => self.gate_destination(door)?,
        };
        let dest = self.region.rooms.get(&to)?;
        let feet = if door.kind == Kind::Backtrack {
            dest.objects
                .iter()
                .find(|o| match trial {
                    Some(id) => o.kind == Kind::Trial && o.label == id,
                    None => o.kind == Kind::StageGate,
                })?
                .threshold()
        } else {
            dest.spawn_point()?
        };
        Some((to, feet))
    }

    #[cfg(feature = "client")]
    pub(super) fn debug_passage(&mut self, to: RoomKey, feet: Vec2) -> bool {
        if self.passage.is_some()
            || to == self.at
            || !self.region.rooms.contains_key(&to)
            || self.boss_fight() && self.region_id != super::debug::QUEST_HALL
        {
            return false;
        }
        self.passage = Some(Passage {
            to,
            feet,
            arrival: Arrival::Recall,
        });
        true
    }

    // Land.gotoXY is a scripted transfer to the area's spawn marker. Use
    // the regular crossing so objects, checkpoint and floor drops survive.
    pub(super) fn go_to(&mut self, [x, y]: [i32; 2]) -> bool {
        let to = [x, y, 0];
        let Some(feet) = self.region.rooms.get(&to).and_then(Room::spawn_point) else {
            return false;
        };
        self.passage = Some(Passage {
            to,
            feet,
            arrival: Arrival::Script,
        });
        true
    }

    pub(super) fn sweeping_prizes(&self, room: &Room, players: &loot::Recipients) -> bool {
        let Some(passage) = &self.passage else {
            return false;
        };
        // A request at a trial door is not yet a departure. Don't vacuum
        // remote loot while the rest of the party is still in the room.
        room.cleared_trial()
            && (players.iter().len() == 1
                || players.iter().all(|p| {
                    passage
                        .accompany(room, self, *p.id, p.actor, p.stats, p.focus)
                        .is_some()
                }))
    }

    // An explicit land coordinate takes priority over the current checkpoint
    // for this arrival only. Keep the checkpoint for ordinary returns.
    #[cfg(any(feature = "client", test))]
    pub(super) fn arrive_at(
        &mut self,
        at: crate::room::RoomKey,
        room: &mut Room,
        floor: &mut Vec<Drop>,
    ) -> Result<(), &'static str> {
        if at != self.at {
            let next = self
                .region
                .rooms
                .remove(&at)
                .ok_or("unknown arrival room")?;
            self.region
                .rooms
                .insert(self.at, std::mem::replace(room, next));
            let next = self.drops.remove(&at).unwrap_or_default();
            let previous = std::mem::replace(floor, next);
            if !previous.is_empty() {
                self.drops.insert(self.at, previous);
            }
            self.at = at;
        }
        Ok(())
    }

    pub(super) fn cliff_below(&self, room: &Room) -> bool {
        let [x, y, z] = self.at;
        !room.open_sky
            && (!self.boss_fight() || room.camp_challenge())
            && (room.trial.is_some() || !self.region.rooms.contains_key(&[x, y + 1, z]))
            && self.recall_point(room).is_some()
    }

    fn recall_point(&self, room: &Room) -> Option<(crate::room::RoomKey, Vec2)> {
        self.checkpoint
            .filter(|(key, _)| {
                !room.camp_challenge() || !self.region.trial_origins.contains_key(key)
            })
            .or_else(|| {
                let start = self.region.start;
                let entrance = if start == self.at {
                    room
                } else {
                    self.region.rooms.get(&start)?
                };
                Some((start, entrance.spawn_point()?))
            })
    }

    // Land.gotoLoc allows two pixels of clearance per side. Keep that
    // tolerance, but seat the full body flush with the jamb before the
    // first movement step. A narrow probe alone can leave feet in a wall.
    fn entry_feet(dest: &Room, feet: Vec2, size: Vec2) -> Option<Vec2> {
        if dest.clear_for(feet, size) {
            return Some(feet);
        }
        let half = size.x * 0.5;
        let left = (feet.x - half).ceil() + half;
        let right = (feet.x + half).floor() - half;
        [left, right]
            .into_iter()
            .filter(|x| {
                (feet.x - 2. / TILE..=feet.x + 2. / TILE).contains(x)
                    && *x >= half
                    && *x + half <= dest.columns as f32
            })
            .map(|x| vec2(x, feet.y))
            .find(|&at| dest.clear_for(at, size))
    }

    fn exit(&self, room: &Room, actor: &Player, focus: &Focus) -> Option<Boundary> {
        // The ship interior is entered by the defeat script alone.
        if room.open_sky || actor.fetter.is_some() {
            return None;
        }
        self.boundary(room, actor.feet, actor.size(room), actor.outward)
            .filter(|edge| *edge == Boundary::Fall || !focus.busy_at_passage(actor))
    }

    pub(crate) fn boundary(
        &self,
        room: &Room,
        mut feet: Vec2,
        size: Vec2,
        outward: Vec2,
    ) -> Option<Boundary> {
        let half = size.x * 0.5;
        let [x, y, z] = self.at;
        // Land.gotoLoc treats each trial as a separate map. Its entrance
        // coordinates must never connect two unrelated trial interiors.
        let neighbor = |key| self.region.rooms.get(&key).filter(|_| room.trial.is_none());
        // Unit.run tests horizontal motion first. A blocked side exit must
        // still allow the same step's fall or jump through a corner shaft.
        if outward.x != 0. {
            let target = [x + outward.x.signum() as i32, y, z];
            if let Some(dest) = neighbor(target) {
                let inset = half + 9. / TILE;
                let entry_x = if target[0] > x {
                    inset
                } else {
                    dest.columns as f32 - inset
                };
                let entry = vec2(entry_x, feet.y + 1. / TILE);
                if let Some(entry) = Self::entry_feet(dest, entry, size) {
                    return Some(Boundary::Passage(target, entry));
                }
            }
        }
        if outward.y == 0. {
            return None;
        }
        let target = [x, y - outward.y.signum() as i32, z];
        let Some(dest) = neighbor(target) else {
            return (target[1] > y).then_some(Boundary::Fall);
        };
        feet.y = if target[1] > y {
            dest.rows as f32 - size.y - 10. / TILE
        } else {
            10. / TILE
        };
        Self::entry_feet(dest, feet, size).map(|at| Boundary::Passage(target, at))
    }
}

impl Room {
    // Restored walls and narrow entrances can invalidate a player's old
    // position. Keep it if possible, otherwise find the nearest clear spot.
    pub(super) fn safe_feet(&self, feet: Vec2, size: Vec2) -> Option<Vec2> {
        self.nearest_feet(feet, |at| self.clear_for(at, size).then_some(at))
    }

    // Shared doors and spawn points have only one marker. Prefer the same
    // ledge, but never search past a wall or into a pit to separate players.
    pub(super) fn beside_entry(&self, feet: Vec2, size: Vec2) -> Vec2 {
        let offset = Vec2::X * size.x;
        [feet - offset, feet + offset]
            .into_iter()
            .find(|&at| {
                self.clear_for(at, size)
                    && self
                        .vertical_contact(at, size, -2. / TILE, crate::terrain::Platforms::All)
                        .support
                        .is_some()
            })
            .unwrap_or(feet)
    }

    // A hovering teammate can be directly above the same cliff. Respawning
    // cancels flight, so prefer a real floor over an empty patch of air.
    fn rescue_feet(&self, feet: Vec2, size: Vec2) -> Option<Vec2> {
        self.nearest_feet(feet, |at| {
            let hit = self.vertical_contact(at, size, -1., crate::terrain::Platforms::All);
            let landing = vec2(at.x, hit.y);
            (hit.support.is_some() && hit.y > 0. && self.clear_for(landing, size))
                .then_some(landing)
        })
        .or_else(|| self.safe_feet(feet, size))
    }

    fn nearest_feet(&self, feet: Vec2, place: impl Fn(Vec2) -> Option<Vec2>) -> Option<Vec2> {
        if let Some(at) = place(feet) {
            return Some(at);
        }
        (1..self.rows)
            .flat_map(|y| (1..self.columns).map(move |x| vec2(x as f32, y as f32)))
            .filter_map(place)
            .min_by(|a, b| {
                a.distance_squared(feet)
                    .total_cmp(&b.distance_squared(feet))
            })
    }
}

#[test]
fn cliff_rescue_avoids_an_airborne_teammates_pit() {
    let mut room = crate::creature::tests::arena();
    room.tiles[..6].fill(default());
    let anchor = vec2(2., 2.);
    let size = vec2(1.25, 1.75);
    assert_eq!(room.safe_feet(anchor, size), Some(anchor));
    assert_eq!(room.rescue_feet(anchor, size), Some(vec2(6., 1.)));
}

impl Focus {
    // A pending kick or a held interaction belongs to its original room.
    // Equipment changes can finish on either side of the passage.
    pub(super) fn busy_at_passage(&self, actor: &Player) -> bool {
        actor.strike.is_some() || self.working.is_some()
    }
}

#[test]
fn narrow_entry_seats_the_whole_body_without_crossing_a_wall() {
    let mut room = crate::creature::tests::arena();
    room.tiles[room.columns as usize + 2].solid = true;
    let size = vec2(30. / TILE, 17. / TILE);
    for (edge, side) in [(2., -1.), (3., 1.)] {
        let flush = vec2(edge + side * size.x * 0.5, 1.);
        let entry =
            |px: f32| Journey::entry_feet(&room, flush - Vec2::X * (side * px / TILE), size);
        assert_eq!(entry(0.), Some(flush));
        assert_eq!(entry(1.), Some(flush));
        assert_eq!(entry(2.), Some(flush));
        assert_eq!(entry(3.), None);
    }
}

#[test]
fn a_blocked_side_exit_does_not_catch_a_fall_at_the_corner() {
    let mut room = crate::creature::tests::arena();
    room.tiles.fill(default());
    let mut journey = Journey::default();
    let mut actor = Player::new(vec2(room.player.width * 0.5, 0.));
    actor.outward = -Vec2::ONE;
    let focus = Focus::default();
    assert!(matches!(
        journey.exit(&room, &actor, &focus),
        Some(Boundary::Fall)
    ));
    let neighbors = &mut journey.region.rooms;
    neighbors.insert([0, 1, 0], room.clone());
    neighbors.insert([-1, 0, 0], crate::creature::tests::arena());
    assert!(matches!(
        journey.exit(&room, &actor, &focus),
        Some(Boundary::Passage([0, 1, 0], _))
    ));
    journey.region.rooms.insert([-1, 0, 0], room.clone());
    assert!(matches!(
        journey.exit(&room, &actor, &focus),
        Some(Boundary::Passage([-1, 0, 0], _))
    ));
    actor.feet = vec2(
        room.columns as f32 - room.player.width * 0.5,
        room.rows as f32 - actor.height(&room),
    );
    actor.outward = Vec2::ONE;
    journey.region.rooms.insert([0, -1, 0], room.clone());
    assert!(matches!(
        journey.exit(&room, &actor, &focus),
        Some(Boundary::Passage([0, -1, 0], _))
    ));
}

#[test]
fn unfinished_actions_stop_at_a_passage_but_not_a_cliff() {
    use crate::motor::{HoofStroke, Strike};
    let mut room = crate::creature::tests::arena();
    room.tiles.fill(default());
    let mut journey = Journey::default();
    journey.region.rooms.insert([1, 0, 0], room.clone());
    let mut actor = Player::new(vec2(7., 1.));
    actor.outward = Vec2::X;
    let mut focus = Focus::default();
    actor.strike = Some(Strike {
        stroke: HoofStroke::Front,
        facing: 1,
        elapsed: 0.,
    });
    assert_eq!(journey.exit(&room, &actor, &focus), None);
    actor.strike = None;
    focus.working = Some(Work {
        entity: Entity::PLACEHOLDER,
        started: default(),
        remaining: 1.,
        duration: 1.,
        sound: None,
        action: interaction::WorkAction::Use,
    });
    assert_eq!(journey.exit(&room, &actor, &focus), None);
    actor.outward = Vec2::NEG_Y;
    assert_eq!(journey.exit(&room, &actor, &focus), Some(Boundary::Fall));
    focus.working = None;
    actor.outward = Vec2::X;
    assert!(matches!(
        journey.exit(&room, &actor, &focus),
        Some(Boundary::Passage(..))
    ));
}

#[cfg(all(test, feature = "client"))]
pub(super) fn init_transfer(world: &mut World) {
    world.init_resource::<LootRolls>();
    world.init_resource::<Time<Real>>();
    world.init_resource::<ContactGraph>();
    world.init_resource::<ranged::Flights>();
    world.init_resource::<Messages<burst::Burst>>();
}

#[cfg(all(test, feature = "client"))]
fn adjoining_rooms() -> (World, Entity, Entity, RoomKey) {
    use crate::creature::{
        CreatureData,
        tests::{alerted_walker, arena},
    };
    let (mut world, _, target, _) = strike::mortal_target();
    init_transfer(&mut world);
    let mut source = arena();
    source.tiles.fill(default());
    let obj = world.resource::<Room>().objects[0].clone();
    let (brain, resistance) =
        alerted_walker(&world.resource::<CreatureData>().entries[&obj.id].stats);
    source.objects.push(obj);
    world.entity_mut(target).insert((brain, resistance));
    let checkpoint = [1, 0, 0];
    let mut journey = Journey::default();
    journey.checkpoint = Some((checkpoint, vec2(3., 1.)));
    journey.region.rooms.insert(checkpoint, arena());
    world.insert_resource(journey);
    world.insert_resource(source);
    world.init_resource::<StoryState>();
    world.init_resource::<Messages<Cue>>();
    let avatar = world
        .query_filtered::<Entity, With<Player>>()
        .single(&world)
        .unwrap();
    world
        .entity_mut(avatar)
        .insert((Position(Vec2::ZERO), Collider::rectangle(1., 1.)));
    (world, avatar, target, checkpoint)
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature tables"]
fn rapid_round_trip_only_displays_shots_from_the_final_visit() {
    use crate::{
        creature::view::ElectricArc,
        pulse::{Gunner, PulseFx},
    };
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, avatar, _, east) = adjoining_rooms();
    world.init_resource::<Messages<ElectricArc>>();
    world.init_resource::<Messages<CombatNumber>>();
    world.init_resource::<RoomVisit>();
    world.clear_trackers();
    // Same room name and resident index, two fixed updates, no draw between.
    let flash = |x| PulseFx::Cast {
        gunner: Gunner::Resident(0),
        symbol: "laser".into(),
        at: vec2(x, 2.),
        angle: 0.,
    };
    for (x, direction, to) in [(7., Vec2::X, east), (1., Vec2::NEG_X, [0; 3])] {
        let mut actor = Player::new(vec2(x, 1.));
        actor.outward = direction;
        world.entity_mut(avatar).insert(actor);
        world.write_message(flash(x));
        world.write_message(CombatNumber {
            kind: NumberKind::Periodic,
            center: vec2(x, 2.),
            amount: 5.,
            time: 0.,
        });
        world.write_message(ElectricArc::Column {
            center: vec2(x, 1.),
            height: 2.,
        });
        world.run_system_once(cross).unwrap();
        assert_eq!(world.resource::<Journey>().at, to);
    }
    world.write_message(flash(3.));
    let pulses = world.resource::<Messages<PulseFx>>();
    assert_eq!(pulses.len(), 1);
    assert!(
        matches!(pulses.iter_current_update_messages().next(), Some(PulseFx::Cast { at, .. }) if at.x == 3.)
    );
    assert!(world.resource::<Messages<ElectricArc>>().is_empty());
    assert!(world.resource::<Messages<CombatNumber>>().is_empty());
    assert_eq!(world.resource::<RoomVisit>().0, 2);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature and weapon tables"]
fn party_crosses_one_opening_once_with_independent_positions_and_controls() {
    use crate::creature::{Senses, Thrown};
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, first, _, east) = adjoining_rooms();
    let mut rat = Player::new(Vec2::ZERO);
    rat.reshape(vec2(7.5, 1.), true);
    rat.outward = Vec2::X;
    world.entity_mut(first).insert(rat);
    let other = strike::spawn_guest(&mut world, vec2(4., 1.));
    world
        .entity_mut(other)
        .insert((Position::default(), Collider::rectangle(1.25, 1.75)));
    world.init_resource::<RoomVisit>();
    // A cliff is a local rescue. The partner does not leave this room.
    let at = world.resource::<Journey>().at;
    for player in [first, other] {
        world
            .entity_mut(player)
            .insert((Senses::alerted(), Thrown::repelled(at)));
    }
    world.get_mut::<Player>(other).unwrap().outward = Vec2::NEG_Y;
    let health = world.get::<Vitals>(other).unwrap().health;
    world.run_system_once(cross).unwrap();
    assert_eq!(world.resource::<StoryState>().defeat, 0.);
    assert_eq!(world.get::<Vitals>(other).unwrap().health, health);
    assert_eq!(world.get::<Player>(other).unwrap().feet, vec2(7., 1.));
    assert_eq!(world.get::<Senses>(other).unwrap().indicator(), Some(0.));
    assert_eq!(world.get::<Senses>(first).unwrap().indicator(), Some(1.));
    assert!(world.get::<Thrown>(other).is_none());
    assert!(world.get::<Thrown>(first).is_some());
    // Two openings on the same edge, separated by a wall. The lower opening
    // fits the rat but not the standing teammate.
    world
        .resource_mut::<Journey>()
        .region
        .rooms
        .get_mut(&east)
        .unwrap()
        .tiles[16]
        .solid = true;
    for at in [vec2(4., 1.), vec2(7., 3.), vec2(7., 1.)] {
        world.get_mut::<Player>(other).unwrap().feet = at;
        world.run_system_once(cross).unwrap();
        assert_eq!(world.resource::<RoomVisit>().0, 0);
    }
    world
        .resource_mut::<Journey>()
        .region
        .rooms
        .get_mut(&east)
        .unwrap()
        .tiles[16]
        .solid = false;
    let mut follower = world.get_mut::<Player>(first).unwrap();
    follower.outward = Vec2::ZERO;
    follower.velocity.x = 4.;
    world.get_mut::<Player>(other).unwrap().outward = Vec2::X;
    for entity in [first, other] {
        let hand = world.get::<Player>(entity).unwrap().feet + Vec2::Y;
        world.get_mut::<ranged::Aim>(entity).unwrap().move_to(hand);
        world.get_mut::<swing::Swing>(entity).unwrap().move_to(hand);
        world
            .entity_mut(entity)
            .insert(Controls::pressing(&[KeyCode::Space, KeyCode::KeyF]));
        world.get_mut::<ShortcutWait>(entity).unwrap().0[0] = true;
        world.get_mut::<Pointer>(entity).unwrap().0 = Some(hand);
    }
    world.run_system_once(cross).unwrap();
    assert_eq!(world.resource::<RoomVisit>().0, 1);
    assert_eq!(world.resource::<Journey>().at, east);
    assert_eq!(world.get::<Player>(first).unwrap().velocity.x, 4.);
    assert_eq!(world.get::<Player>(other).unwrap().velocity.x, 1.);
    for entity in [first, other] {
        let actor = world.get::<Player>(entity).unwrap();
        let expected_x = actor.size(world.resource::<Room>()).x * 0.5 + 9. / TILE;
        assert!((actor.feet.x - expected_x).abs() < 1e-5);
        let hand = actor.feet + Vec2::Y;
        assert!(
            world
                .get::<ranged::Aim>(entity)
                .unwrap()
                .primary()
                .origin
                .distance(hand)
                < 1e-5
        );
        assert!(
            world
                .get::<swing::Swing>(entity)
                .unwrap()
                .display
                .distance(hand)
                < 1e-5
        );
        let controls = world.get::<Controls>(entity).unwrap();
        assert!(controls.held(Action::Jump) && !controls.pressed(Action::Jump));
        assert!(!controls.active(Action::Punch));
        assert!(!world.get::<ShortcutWait>(entity).unwrap().0[0]);
        assert!(world.get::<Pointer>(entity).unwrap().0.is_none());
    }
    // A kick in its wind-up must not land after the owner goes down.
    world.get_mut::<Player>(first).unwrap().strike = Some(crate::motor::Strike {
        stroke: crate::motor::HoofStroke::Front,
        facing: 1,
        elapsed: 0.,
    });
    world.get_mut::<Focus>(first).unwrap().carried = Some(Entity::PLACEHOLDER);
    world.get_mut::<Player>(first).unwrap().riding = Some((Entity::PLACEHOLDER, Vec2::ZERO));
    world.get_mut::<Vitals>(first).unwrap().health = 0.;
    world.run_system_once(cross).unwrap();
    assert!(world.get::<Downed>(first).is_some());
    assert!(world.get::<Player>(first).unwrap().strike.is_none());
    assert!(world.get::<Player>(first).unwrap().riding.is_none());
    assert!(world.get::<Focus>(first).unwrap().carried.is_none());
    world.get_mut::<Player>(other).unwrap().outward = Vec2::NEG_X;
    world.run_system_once(cross).unwrap();
    assert_eq!(world.resource::<RoomVisit>().0, 2);
    assert_eq!(world.resource::<Journey>().at, [0; 3]);
    let revived = world.get::<Vitals>(first).unwrap();
    assert!(revived.health > 0. && world.get::<Downed>(first).is_none());
    assert_eq!(revived.progress.perk("dead"), 1);
    assert_eq!(world.get::<Vitals>(other).unwrap().progress.perk("dead"), 0);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled mines and creature tables"]
fn room_mine_keeps_scanning_until_reentry_and_remembers_light_step() {
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, _, _, east) = adjoining_rooms();
    let game = crate::content::test_game();
    let region: Region = game.decode("region").unwrap();
    let data = &crate::content::PIP;
    let mut mine = region
        .encounters
        .into_values()
        .find(|o| o.kind == Kind::Mine && data.toss[&o.id].sensor > 0.)
        .unwrap();
    mine.enabled = true;
    mine.opened = false;
    mine.center = [3.5, 1.5];
    let spec = &data.toss[&mine.id];
    let sample = |clock: &mut hazards::Clock| {
        clock.mine_tripped(1., &mine, spec, |scan| {
            scan.trips(hazards::proximity::PLAYER, 1, 1.)
        })
    };
    // Fifty wake frames and forty frames of exposure use up Light Step.
    let mut clock = hazards::Clock::default();
    assert!((0..90).all(|_| !sample(&mut clock)));
    world.resource_mut::<Room>().objects.push(mine.clone());
    world.spawn((Prop(1), Position(mine.center.into()), Health(1.), clock));
    let cross_to = |world: &mut World, to| {
        assert!(
            world
                .resource_mut::<Journey>()
                .debug_passage(to, vec2(3., 1.))
        );
        world.run_system_once(cross).unwrap();
        assert_eq!(world.resource::<Journey>().at, to);
    };
    cross_to(&mut world, east);
    let journey = world.resource_mut::<Journey>().into_inner();
    let sensors = &mut journey.rooms.get_mut(&[0; 3]).unwrap().motion.sensors;
    let parked = sensors.get_mut(&1).unwrap();
    assert!(parked.mine_tripped(1., &mine, spec, |_| true));
    cross_to(&mut world, [0; 3]);
    let mut sensors = world.query::<&mut hazards::Clock>();
    let mut clock = sensors.single_mut(&mut world).unwrap();
    // Re-entry only restarts the wake delay.
    assert!((0..50).all(|_| !sample(&mut clock)));
    assert!(sample(&mut clock));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature tables"]
fn leaving_a_room_releases_lifts_in_place_and_keeps_only_free_spin() {
    use bevy::ecs::system::RunSystemOnce;
    for (held, spin, expected) in [(true, 0., 0.), (true, 1., 0.), (false, 1., 1.)] {
        let (mut world, avatar, item, to) = adjoining_rooms();
        let mut room = world.resource_mut::<Room>();
        let obj = &mut room.objects[0];
        obj.kind = Kind::Movable;
        obj.body = true;
        obj.actor = None;
        obj.size = [1., 1.];
        let at = vec2(5., 3.);
        world.entity_mut(item).insert((
            Position(at),
            Rotation::IDENTITY,
            if held {
                Layer::carried()
            } else {
                Layer::prop(false, false)
            },
            LinearVelocity::default(),
            AngularVelocity(spin),
            Falling {
                grounded: true,
                turning: held && spin != 0.,
                ..default()
            },
        ));
        let mut player = Player::new(vec2(7., 1.));
        player.outward = Vec2::X;
        world.entity_mut(avatar).insert(player);
        world.get_mut::<Focus>(avatar).unwrap().carried = held.then_some(item);
        world.run_system_once(cross).unwrap();
        let journey = world.resource::<Journey>();
        assert_eq!(journey.at, to);
        assert!(world.get::<Focus>(avatar).unwrap().carried.is_none());
        assert!(!journey.boss_fight());
        assert_eq!(
            journey.region.rooms[&[0; 3]].objects[0].center,
            at.to_array()
        );
        let (velocity, spin, fall) = &journey.rooms[&[0; 3]].motion.boxes[&0];
        assert_eq!(velocity.0, Vec2::ZERO);
        assert_eq!(spin.0, expected);
        assert_eq!(fall.grounded, !held);
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature and weapon tables"]
fn crossing_before_and_after_reload_transfers_rounds_once() {
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, avatar, _, east) = adjoining_rooms();
    let catalog = world.resource::<Catalog>();
    let pip = world.resource::<crate::pip_data::PipData>();
    let mut bag = Inventory::new_game(catalog, true);
    bag.finish_switch();
    let gun = bag.held().unwrap();
    assert!(bag.reload(catalog, pip, None));
    let rounds = bag.ammo_id(gun).unwrap();
    let stock = bag.quantity(rounds);
    world
        .entity_mut(avatar)
        .insert((bag, Player::new(vec2(7., 1.))));
    world.get_mut::<Focus>(avatar).unwrap().pickup_time = 0.25;
    let advance = |world: &mut World, ms| {
        world
            .resource_mut::<Time<Fixed>>()
            .advance_by(std::time::Duration::from_millis(ms));
        world.run_system_once(crate::magazine::tick).unwrap();
    };
    for (ms, direction, to, loaded) in [(500, Vec2::X, east, 0), (750, Vec2::NEG_X, [0; 3], 5)] {
        advance(&mut world, ms);
        let progress = world
            .get::<Inventory>(avatar)
            .unwrap()
            .reload_progress()
            .unwrap();
        world.get_mut::<Player>(avatar).unwrap().outward = direction;
        world.run_system_once(cross).unwrap();
        assert_eq!(world.resource::<Journey>().at, to);
        let bag = world.get::<Inventory>(avatar).unwrap();
        assert_eq!(bag.reload_progress(), Some(progress));
        assert_eq!(bag.loaded(gun), loaded);
        assert_eq!(world.get::<Focus>(avatar).unwrap().pickup_time, 0.25);
    }
    world.resource_scope(|world, mut journey: Mut<Journey>| {
        let mut room = world.resource_mut::<Room>();
        let door = &mut room.objects[0];
        door.kind = Kind::Passage;
        door.center = [4., 1. + door.size[1] * 0.5];
        let room = world.resource::<Room>();
        let inside = journey.other_floor();
        journey
            .region
            .rooms
            .insert(inside, crate::creature::tests::arena());
        assert!(journey.use_door(
            room,
            0,
            PlayerId::HOST,
            world.get::<Player>(avatar).unwrap().size(room)
        ));
    });
    world.run_system_once(cross).unwrap();
    assert_eq!(world.resource::<Journey>().at, [0, 0, 1]);
    assert!(
        world
            .get::<Inventory>(avatar)
            .unwrap()
            .reload_progress()
            .is_some()
    );
    advance(&mut world, 500);
    let bag = world.get::<Inventory>(avatar).unwrap();
    assert!(bag.reload_progress().is_none());
    assert_eq!((bag.loaded(gun), bag.quantity(rounds)), (5, stock - 5));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature and weapon tables"]
fn collapse_allows_committed_shots_and_reload_to_finish() {
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, avatar, _, checkpoint) = adjoining_rooms();
    let catalog = world.resource::<Catalog>();
    let pip = world.resource::<crate::pip_data::PipData>();
    let mut bag = Inventory::new_game(catalog, true);
    bag.finish_switch();
    let gun = bag.held().unwrap();
    assert!(bag.reload(catalog, pip, None));
    let mut flights = ranged::Flights::default();
    flights.companion(
        (PlayerId::HOST, Entity::PLACEHOLDER),
        "p10mm",
        &pip.ranged["p10mm"][0],
        vec2(2., 2.),
        0.,
    );
    world.insert_resource(flights);
    world.entity_mut(avatar).insert(bag);
    world.get_mut::<Vitals>(avatar).unwrap().health = 0.;
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_secs(2));
    world.run_system_once(cross).unwrap();
    world.run_system_once(crate::magazine::tick).unwrap();
    assert_eq!(world.get::<Inventory>(avatar).unwrap().loaded(gun), 5);
    world.resource_mut::<StoryState>().defeat = 100.;
    world.run_system_once(cross).unwrap();
    let journey = world.resource::<Journey>();
    assert_eq!(journey.at, checkpoint);
    assert_eq!(journey.rooms[&[0; 3]].after.shots.len(), 1);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature tables"]
fn defeat_breaks_contact_in_both_rooms_but_keeps_a_siren_route() {
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, avatar, guard, east) = adjoining_rooms();
    let obj = world.resource::<Room>().objects[0].clone();
    let resistance = world.get::<Resistance>(guard).unwrap().clone();
    let mut witness = world.get::<Brain>(guard).unwrap().clone();
    witness.provoke_player(crate::play::PlayerId::HOST);
    let route = Pursuit::through(east, vec2(8., 1.5));
    let mut listener = Brain::default();
    listener.respond_to_siren(&obj, route, Vec2::X);
    world.resource_mut::<Room>().objects.push(obj.clone());
    let body = (Position(vec2(5., 1.5)), Health(1.), resistance);
    world.spawn((Prop(1), body.clone(), listener));
    let mut player = Player::new(vec2(7., 1.));
    player.outward = Vec2::X;
    world.entity_mut(avatar).insert(player);
    world.run_system_once(cross).unwrap();
    let origin = &world.resource::<Journey>().rooms[&[0; 3]].creatures;
    assert!(origin[&0].brain.following().unwrap().follows_player());

    // The checkpoint is in this room. A witness that just lost sight must
    // not follow another exit without first finding the player again.
    world.resource_mut::<Room>().objects.push(obj.clone());
    let guard = world.spawn((Prop(0), body, witness)).id();
    world.get_mut::<Vitals>(avatar).unwrap().health = 0.;
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_secs(5));
    world.run_system_once(cross).unwrap();
    assert_eq!(world.get::<Player>(avatar).unwrap().feet, vec2(3., 1.));
    let origin = &world.resource::<Journey>().rooms[&[0; 3]].creatures;
    assert!(origin[&0].brain.following().is_none());
    assert!(origin[&1].brain.investigating());
    let mut witness = world.get_mut::<Brain>(guard).unwrap();
    witness.follow_exit(&obj, Some(Pursuit::through([0; 3], Vec2::Y)));
    assert!(witness.following().is_none() && witness.hostility.player(crate::play::PlayerId::HOST));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature tables"]
fn adjacent_checkpoint_recall_schedules_the_origin_without_a_pursuit() {
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, avatar, guard, checkpoint) = adjoining_rooms();
    let mut falling = Player::new(vec2(4., 0.));
    falling.outward = Vec2::NEG_Y;
    world.entity_mut(avatar).insert(falling);
    let hp = world.get::<Vitals>(avatar).unwrap().health;
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_millis(10));
    // Outside a camp challenge, a boss bounces the same fall that would
    // otherwise start a checkpoint recall.
    world.resource_mut::<Journey>().boss = Some(guard);
    world.run_system_once(cross).unwrap();
    assert!(world.get::<Player>(avatar).unwrap().velocity.y > 0.);
    world.resource_mut::<Journey>().boss = None;
    world.get_mut::<Player>(avatar).unwrap().outward = Vec2::NEG_Y;
    world.run_system_once(cross).unwrap();
    assert_ne!(world.resource::<Journey>().at, checkpoint);
    assert!(world.resource::<StoryState>().control_locked());
    world.resource_mut::<StoryState>().defeat = 149.9;
    world.run_system_once(cross).unwrap();
    assert_eq!(world.get::<Vitals>(avatar).unwrap().health, hp);
    let journey = world.resource::<Journey>();
    assert_eq!(journey.at, checkpoint);
    assert!(journey.schedule.active());
    let cached = &journey.rooms[&[0, 0, 0]];
    assert!(cached.creatures[&0].brain.following().is_none());
    assert!(!journey.discovered(""));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled camp challenges"]
fn camp_boss_injury_defeat_and_fall_return_to_the_camp() {
    use bevy::ecs::system::RunSystemOnce;
    for cause in ["injury", "defeat", "fall"] {
        let camp = crate::content::test_land(Journey::HOME);
        let arena = *camp
            .trial_origins
            .keys()
            .find(|at| {
                camp.rooms[*at]
                    .trial
                    .as_ref()
                    .is_some_and(|t| t.id == "bossraider1")
            })
            .unwrap();
        let entrance = camp.start;
        assert_ne!(arena, entrance);
        let (mut world, avatar, target, _) = adjoining_rooms();
        world.init_resource::<Messages<StoryRequest>>();
        let (mut journey, room) = Journey::enter(camp, Some(arena)).unwrap();
        journey.spotted(None);
        let index = room.objects.iter().position(Object::is_boss).unwrap();
        world.entity_mut(target).insert(Prop(index));
        let mut actor = Player::new(room.spawn_point().unwrap());
        world.resource_scope(|world, pip: Mut<crate::pip_data::PipData>| {
            let mut stats = world.get_mut::<Vitals>(avatar).unwrap();
            stats.add_effect(&pip, "stealth_armor", 0.);
            stats.add_effect(&pip, "curse", 0.);
        });
        if cause == "fall" {
            actor.outward = Vec2::NEG_Y;
            actor.feet.y = 0.;
        } else {
            let mut stats = world.get_mut::<Vitals>(avatar).unwrap();
            if cause == "injury" {
                stats.medical = true;
                stats.apply_injury(10_000., 7);
                assert!(stats.emergency());
            } else {
                stats.health = 0.;
            }
        }
        world.entity_mut(avatar).insert(actor);
        world.insert_resource(journey);
        world.insert_resource(room);
        world
            .get_mut::<sats::Sats>(avatar)
            .unwrap()
            .set_available(7.);
        world.run_system_once(track_encounter).unwrap();
        assert!(world.resource::<Journey>().boss_fight());
        world
            .resource_mut::<Time<Fixed>>()
            .advance_by(std::time::Duration::from_millis(10));
        world.run_system_once(cross).unwrap();
        assert_eq!(world.resource::<Journey>().at, arena);
        world.resource_mut::<StoryState>().defeat = 149.9;
        world.run_system_once(cross).unwrap();
        let journey = world.resource::<Journey>();
        assert_eq!(journey.at, entrance, "{cause}");
        assert!(!journey.boss_fight() && journey.travel.is_none());
        assert!(world.resource::<Room>().trial.is_none());
        assert_eq!(
            world.get::<sats::Sats>(avatar).unwrap().points(),
            7.,
            "{cause}"
        );

        // The move at frame 150 is not itself a resurrection. The same
        // blackout clock must leave the reserve alone after a cliff fall.
        world.resource_mut::<StoryState>().defeat = 199.9;
        world.run_system_once(cross).unwrap();
        let stats = world.get::<Vitals>(avatar).unwrap();
        assert!(stats.effects.iter().any(|e| e.id == "curse"));
        assert_eq!(
            stats.effects.iter().any(|e| e.id == "stealth_armor"),
            cause == "fall"
        );
        assert_eq!(
            stats.progress.perk("dead"),
            u16::from(cause == "defeat"),
            "{cause}"
        );
        let expected = if cause == "fall" {
            7.
        } else {
            stats.bonuses.value("maxOd", crate::pip_data::SATS_MAX_OD)
        };
        assert_eq!(
            world.get::<sats::Sats>(avatar).unwrap().points(),
            expected,
            "{cause}"
        );
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled boss rooms"]
fn entrance_hints_follow_the_whole_encounter_on_return() {
    for id in ["nio", "comm", "mtn"] {
        let mut journey = Journey {
            region: crate::content::test_land(id),
            ..default()
        };
        let at = *journey
            .region
            .rooms
            .iter()
            .find(|(_, r)| r.objects.iter().any(|o| o.id == "doorboss" && o.sign))
            .unwrap()
            .0;
        journey.at = at;
        let mut lobby = journey.region.rooms.remove(&at).unwrap();
        let door = lobby
            .objects
            .iter()
            .position(|o| o.id == "doorboss" && o.sign)
            .unwrap();
        let arena = journey.other_floor();
        let bosses: Vec<_> = journey.region.rooms[&arena]
            .objects
            .iter()
            .enumerate()
            .filter_map(|(i, o)| o.boss_role().then_some(i))
            .collect();
        assert!(!bosses.is_empty(), "{id}");
        for i in bosses {
            lobby.refresh_residents(&journey, false);
            assert!(lobby.objects[door].sign, "{id}");
            journey.region.rooms.get_mut(&arena).unwrap().objects[i].hp = 0.;
        }
        lobby.refresh_residents(&journey, true);
        assert!(!lobby.objects[door].sign, "{id}");
        assert!(lobby.objects[door].interactive);
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled ministry interior"]
fn indoor_passage_keeps_its_anchor_and_checks_destination_clearance() {
    let region = crate::content::test_land("minst");
    let (mut journey, _) = Journey::enter(region, None).unwrap();
    let (&at, source) = journey
        .region
        .rooms
        .iter()
        .find(|(_, r)| r.objects.iter().any(|o| o.id == "doorboss"))
        .unwrap();
    let slot = source
        .objects
        .iter()
        .position(|o| o.id == "doorboss")
        .unwrap();
    let feet = source.objects[slot].threshold();
    let size = Player::new(feet).size(source);
    journey.at = at;
    let source = journey.region.rooms.remove(&at).unwrap();
    assert!(journey.use_door(&source, slot, PlayerId::HOST, size));
    journey.passage.take();
    journey.battle = 30.;
    assert!(!journey.boss_fight());
    assert!(journey.exit_blocked());
    assert!(journey.use_door(&source, slot, PlayerId::HOST, size));
    let passage = journey.passage.take().unwrap();
    assert_eq!(passage.feet, feet);
    assert_eq!(passage.to, [at[0], at[1], 1 - at[2]]);
    assert!(matches!(
        passage.arrival,
        Arrival::Door {
            kind: Kind::Passage,
            ..
        }
    ));
    // A fall while waiting for the other player cancels the request.
    let mut fallen = Vitals::new(crate::content::PIP.physiology);
    fallen.health = 0.;
    let mut actor = Player::new(feet);
    actor.crouched = true;
    let arrival = |id| passage.accompany(&source, &journey, id, &actor, &fallen, &Focus::default());
    assert_eq!(arrival(PlayerId::HOST), None);
    assert!(journey.region.rooms[&passage.to].clear_for(arrival(coop::GUEST).unwrap(), size));
    let destination = journey.region.rooms.get_mut(&passage.to).unwrap();
    let cell = (feet + Vec2::Y * (size.y * 0.5)).as_ivec2();
    destination.tiles[(cell.y * destination.columns + cell.x) as usize].solid = true;
    assert!(!journey.use_door(&source, slot, PlayerId::HOST, size));
    assert!(journey.passage.is_none());
}

pub(super) fn record_solve(room: Res<Room>, mut journey: ResMut<Journey>, tick: SystemChangeTick) {
    journey.last_solve = Some((room.sight.revision, tick.this_run()));
}

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct Controller {
    brain: &'static mut Brain,
    resistance: &'static Resistance,
    exposure: Option<&'static health::Susceptible>,
}

impl ControllerItem<'_, '_> {
    // Both a resident crossing a seam and a player leaving the room retire
    // the entity. Capture any pursuit before clearing its local targets.
    fn retire(self, position: Position, health: Health) -> SleepingCreature {
        let mut brain = std::mem::take(self.brain.into_inner());
        brain.forget_lift();
        SleepingCreature {
            position,
            health,
            brain,
            resistance: self.resistance.clone(),
            exposure: self.exposure.copied(),
        }
    }
}

#[derive(QueryData)]
#[query_data(mutable)]
struct LeavingProp {
    active: ActiveProp,
    creature: Option<Controller>,
    turret: Option<(&'static mut Turret, &'static Resistance)>,
    travel: Option<&'static platforms::Travel>,
    sensor: Option<&'static hazards::Clock>,
    device: Option<&'static devices::Clock>,
    body: Option<rigid::Body>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Residents<'w, 's> {
    #[cfg(feature = "client")]
    atlas: Option<Res<'w, super::save::Atlas>>,
    flights: ResMut<'w, ranged::Flights>,
    bursts: ResMut<'w, Messages<burst::Burst>>,
    pip: Res<'w, crate::pip_data::PipData>,
    terrain: Query<'w, 's, Entity, With<Terrain>>,
    projectiles: Query<'w, 's, (&'static toss::Toss, Option<&'static Health>)>,
    tails: Query<'w, 's, &'static burst::Tail>,
    bells: Query<'w, 's, &'static traps::Ringing>,
    mines: Query<'w, 's, (&'static Prop, &'static Health), With<hazards::Clock>>,
    contacts: rigid::Contacts<'w, 's>,
    tick: SystemChangeTick,
    velocities: Query<'w, 's, (Ref<'static, LinearVelocity>, Ref<'static, AngularVelocity>)>,
    props: Query<'w, 's, LeavingProp, Without<Player>>,
}

impl Residents<'_, '_> {
    // Strike damage follows both mine updates. Resolve the blast and any
    // chain reaction in this room before consuming an exit.
    fn pending_blast(&self, room: &Room) -> bool {
        self.projectiles
            .iter()
            .any(|(_, hp)| hp.is_some_and(|hp| !hp.alive()))
            || self.mines.iter().any(|(prop, hp)| {
                let obj = &room.objects[prop.0];
                obj.kind == Kind::Mine && obj.enabled && !obj.broken && !hp.alive()
            })
    }

    fn forget_player(&mut self, journey: &mut Journey, id: PlayerId) {
        for prop in &mut self.props {
            if let Some(mut unit) = prop.creature {
                unit.brain.player_vanished(id);
            }
            if let Some((mut turret, _)) = prop.turret {
                turret.player_vanished(id);
            }
        }
        for cache in journey.rooms.values_mut() {
            for unit in cache.creatures.values_mut() {
                unit.brain.player_vanished(id);
            }
        }
    }
}

// Both crossing a seam and leaving for the clinic retire the same ECS state.
fn park(
    journey: &mut Journey,
    room: &mut Room,
    residents: &mut Residents,
    drops: &mut loot::FloorItems,
    trail: Option<Pursuit>,
    held: &[Entity],
) {
    let from = journey.at;
    let mut leaving = ResidentsAtRest::default();
    let motion = &mut leaving.motion;
    if !room.train {
        for (item, hp) in &residents.projectiles {
            if (room.trial.is_none() || hp.is_some())
                && let Some(item) = item.for_departure()
            {
                motion.add_projectile(item, hp.copied(), None);
            }
        }
    }
    // Location.reactivate forces a reset inside unfinished trials even
    // after an immediate round trip. Killed residents remain dead.
    let stacking = room.stacking_trial();
    let reset_trial = room.trial.as_ref().is_some_and(|trial| !trial.closed);
    let flights = std::mem::take(&mut *residents.flights);
    let free = !room.train && room.trial.is_none();
    let trail = trail.filter(|_| free);
    if free {
        leaving.after = offscreen::Window::depart(residents);
        flights.park(&mut leaving.after.shots);
        leaving.after.alert = std::mem::take(&mut journey.alert);
    }
    // A fracture after landing invalidates support for the next step. Its
    // impulse updates Avian velocities before Sleeping is removed, so only
    // carry writes newer than the solve, never residual sleeping drift.
    let now = residents.tick.this_run();
    let (revision, since) = journey
        .last_solve
        .take()
        .unwrap_or((room.sight.revision, now));
    motion.revision = Some(revision);
    let terrain_changed = motion.terrain_changed(room);
    let impulse = |entity| {
        if !terrain_changed {
            return None;
        }
        let (velocity, spin) = residents.velocities.get(entity).ok()?;
        (velocity.last_changed().is_newer_than(since, now)
            || spin.last_changed().is_newer_than(since, now))
        .then_some((velocity.0, spin.0))
    };
    let base = room.base;
    let reset_ring = room
        .objects
        .iter()
        .any(|actor| actor.is_blood_moon() && !actor.keeps_boss_wounds(base));
    for prop in &mut residents.props {
        let active = prop.active;
        let entity = active.entity;
        let index = active.prop.0;
        let pos = *active.position;
        let reset_pose =
            room.resets_furniture(index) && !journey.traffic.origins.contains_key(&(from, index));
        let obj = &mut room.objects[index];
        if room.train && (obj.body || obj.kind == Kind::Training)
            || stacking && matches!(obj.kind, Kind::Movable | Kind::Platform | Kind::Button)
        {
            continue;
        }
        if obj.in_wave() {
            // The wave is removed during room deactivation. Its slots must
            // not supply dormant actors when a new attempt reuses them.
            continue;
        }
        if reset_ring && obj.bound_blade() {
            // The reset restores the first life. Its old orbit must not
            // survive or occupy a slot when the shield breaks again.
            obj.remember_health(0.);
            continue;
        }
        let alive = active.health.copied().filter(Health::alive);
        if !reset_trial
            && let Some(timer) = active.emergence
            && alive.is_some()
        {
            leaving.arrivals.insert(index, timer.for_return());
        }
        if obj.is_turret()
            && let Some(health) = alive
            && let Some((ref mount, resistance)) = prop.turret
        {
            if reset_trial {
                obj.remember_health(obj.full_health());
                continue;
            }
            leaving.turrets.insert(
                index,
                SleepingTurret {
                    position: pos,
                    mount: mount.for_return(),
                    resistance: resistance.clone(),
                    travel: prop.travel.cloned(),
                },
            );
            // A severed turret also needs the rigid body's pose and motion
            // below. Its cached controller alone never enters a land save.
            if !obj.severed() {
                obj.remember_health(health.0);
                continue;
            }
        }
        if obj.kind == Kind::Creature
            && let Some(mut controller) = prop.creature
        {
            if let Some(health) = alive {
                let displaced = journey.respawn_pending || controller.brain.home().is_some();
                if displaced {
                    obj.remember_health(health.0);
                } else {
                    obj.leave_alive(health.0, base);
                }
                // A shelf transmitter may have fallen or ridden a moved crate.
                // Keep that location even after the short-term AI cache expires.
                if displaced || obj.shelf_transmitter() {
                    obj.remember_position(pos.0.into());
                }
                let persistent = obj.keeps_boss_wounds(base);
                if persistent || !reset_trial {
                    controller.brain.follow_exit(obj, trail);
                    let mut unit = controller.retire(pos, health);
                    if obj.is_boss() {
                        unit.brain.reenter_boss(obj, &mut unit.position, health.0);
                    }
                    let units = if persistent {
                        journey.bosses.entry(from).or_default()
                    } else {
                        &mut leaving.creatures
                    };
                    units.insert(index, unit);
                }
                continue;
            }
            if let Some(body) = active.remains.filter(|body| body.intact()) {
                obj.remember_corpse();
                motion.keep_body(
                    *active.prop,
                    pos,
                    std::mem::take(controller.brain.into_inner()),
                    controller.resistance.clone(),
                    *body,
                );
                continue;
            }
        }
        if let Some(health) = active.health {
            obj.remember_health(health.0);
        }
        if reset_pose {
            // Only the live ECS pose changed. Keep authored positions
            // and don't let a released or settling body carry momentum.
            continue;
        }
        // A bite removes the collider after physics. Its fragments can
        // still be present when leaving before the next contact pass.
        if obj.kind == Kind::Snare && obj.broken {
            motion.support_lost = true;
        } else if matches!(obj.kind, Kind::Mine | Kind::Snare)
            && !obj.broken
            && alive.is_some()
            && let Some(clock) = prop.sensor
        {
            motion.sensors.insert(index, clock.clone());
        }
        if obj.timed_device()
            && let Some(clock) = prop.device
        {
            motion.devices.insert(index, clock.clone());
        }
        if obj.path.is_some()
            && prop.turret.is_none()
            && let Some(track) = prop.travel.and_then(|travel| travel.for_return(pos.0))
        {
            motion.tracks.insert(index, track);
        }
        if obj.body || obj.kind == Kind::Npc {
            obj.remember_position(pos.0.into());
        }
        obj.raised_rank = active.depth.filter(|_| obj.has_body()).map(|d| d.0);
        if obj.body
            && let Some(rotation) = active.rotation
        {
            obj.angle = rotation.as_radians();
            if let Some(body) = prop.body {
                residents.contacts.capture(
                    motion,
                    obj,
                    &active,
                    body,
                    Some(rigid::Departure {
                        held: held.contains(&entity),
                        impulse: impulse(entity).is_some(),
                    }),
                );
            }
        }
    }
    journey.rooms.insert(from, leaving);
    if room.cleared_trial() {
        trials::retire_prizes(room);
    }
    room.reset_stack();
    events::clear_transient_switches(room);
    trials::waves::reset(room);
    if !drops.is_empty() {
        let floor = journey.drops.entry(from).or_default();
        floor.extend(
            drops
                .iter_mut()
                .filter(|(_, drop)| room.keeps_drop(drop))
                .map(|(entity, mut drop)| {
                    if let Some((velocity, spin)) = impulse(entity) {
                        drop.read_impulse(velocity, spin);
                    }
                    drop.retire(held.contains(&entity))
                }),
        );
        floor.sort_unstable_by_key(|drop| drop.stack);
    }
}

/// AI sightings and player hits enter the same encounter. Retain its
/// identity across attack pauses and phase changes, but never across rooms.
pub(super) fn track_encounter(
    mut journey: ResMut<Journey>,
    room: Res<Room>,
    units: Query<(Entity, &Prop, &Brain, &Health)>,
) {
    if journey.cliff_rescue.is_some() {
        return;
    }
    // The surface ambush ends on the last defeat, even when the raiders
    // lose sight of the player or Calamity lands behind cover.
    let ambush = room.region == "surf"
        && !journey.triggers.contains("passed_surf")
        && room.objects.iter().any(|o| o.uid == "surfCalam");
    journey.surface_ambush = false;
    let mut first = None;
    let mut engaged =
        journey.boss_fight() || journey.last_spotted == Some(journey.at) && journey.battle > 0.;
    for (entity, prop, brain, hp) in &units {
        if !hp.alive() {
            continue;
        }
        if ambush {
            let obj = &room.objects[prop.0];
            journey.surface_ambush |= obj.kind == Kind::Creature
                && obj.combat_target()
                && Group::of(obj).is_some_and(|g| g.rival(Group::Player));
        }
        if !room.encounter_boss(prop.0) {
            continue;
        }
        // Some scripted attacks track a player before the next sight
        // check. A fight between residents must not break player stealth.
        if !engaged && brain.tracks_player() {
            journey.spotted(None);
            engaged = true;
        }
        if first.is_none_or(|(index, _)| prop.0 < index) {
            first = Some((prop.0, entity));
        }
    }
    journey.boss = first.filter(|_| engaged).map(|(_, entity)| entity);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled surface ambush"]
fn surface_ambush_releases_on_last_defeat_without_a_boss_or_sighting() {
    use bevy::ecs::system::RunSystemOnce;
    let region = crate::content::test_land("surf");
    let (mut journey, _) = Journey::enter(region, None).unwrap();
    let at = journey
        .region
        .rooms
        .iter()
        .find(|(_, r)| r.objects.iter().any(|o| o.uid == "surfCalam"))
        .map(|(k, _)| *k)
        .unwrap();
    journey.at = at;
    let room = journey.region.rooms.remove(&at).unwrap();
    let mut world = World::new();
    let mut enemies = Vec::new();
    for (i, obj) in room.objects.iter().enumerate() {
        if obj.kind == Kind::Creature {
            enemies.push(world.spawn((Prop(i), Brain::default(), Health(1.))).id());
        }
    }
    assert_eq!(enemies.len(), 6);
    world.insert_resource(room);
    world.insert_resource(journey);
    for id in enemies {
        world.run_system_once(track_encounter).unwrap();
        let run = world.resource::<Journey>();
        assert!(run.room_locked() && !run.in_battle());
        world.get_mut::<Health>(id).unwrap().0 = 0.;
    }
    world.resource_mut::<Journey>().engage(None);
    world.run_system_once(track_encounter).unwrap();
    let run = world.resource::<Journey>();
    assert!(run.in_battle() && !run.room_locked());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled camp challenges"]
fn bloat_king_locks_on_sighting_and_leaves_stealth_broken_after_death() {
    use bevy::ecs::system::RunSystemOnce;
    let camp = crate::content::test_land("rbl");
    let (mut journey, _) = Journey::enter(camp, None).unwrap();
    let at = *journey
        .region
        .rooms
        .iter()
        .find(|(_, room)| {
            room.trial
                .as_ref()
                .is_some_and(|trial| trial.id == "bloatking")
        })
        .unwrap()
        .0;
    let room = journey.region.rooms.remove(&at).unwrap();
    journey.at = at;
    let index = room.trial.as_ref().unwrap().goals[0];
    assert!(room.has_live_boss() && room.encounter_boss(index));
    let mut world = World::new();
    let king = world
        .spawn((Prop(index), Brain::default(), Health(100.)))
        .id();
    world.insert_resource(journey);
    world.insert_resource(room);
    world.run_system_once(track_encounter).unwrap();
    let run = world.resource::<Journey>();
    assert!(!run.boss_fight() && !run.discovered("rbl"));
    world.resource_mut::<Journey>().spotted(None);
    world.run_system_once(track_encounter).unwrap();
    let run = world.resource::<Journey>();
    assert_eq!(run.boss, Some(king));
    assert!(run.boss_fight() && run.discovered("rbl"));
    world.resource_mut::<Journey>().battle = 0.;
    world.run_system_once(track_encounter).unwrap();
    assert!(world.resource::<Journey>().boss_fight());
    world.get_mut::<Health>(king).unwrap().0 = 0.;
    world.run_system_once(track_encounter).unwrap();
    let run = world.resource::<Journey>();
    assert!(!run.boss_fight() && run.discovered("rbl"));
}

// Solo defeat has a scene clock. In a party the world keeps running, so
// remember which players have already left combat until the next crossing.
#[derive(Component)]
pub(crate) struct Downed;

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct Passenger {
    entity: Entity,
    id: &'static PlayerId,
    downed: Has<Downed>,
    actor: &'static mut Player,
    position: &'static mut Position,
    stats: &'static mut Vitals,
    collider: &'static mut Collider,
    inventory: &'static mut Inventory,
    input: &'static mut Controls,
    focus: &'static mut Focus,
    pointer: &'static mut Pointer,
    waiting: &'static mut ShortcutWait,
    aim: &'static mut ranged::Aim,
    swing: &'static mut swing::Swing,
    sats: &'static mut sats::Sats,
}

impl Object {
    fn threshold(&self) -> Vec2 {
        Vec2::from(self.center) - Vec2::Y * self.size[1] * 0.5
    }
}

impl Passage {
    fn door_owner(&self) -> Option<PlayerId> {
        match self.arrival {
            Arrival::Door { owner, .. } => Some(owner),
            _ => None,
        }
    }

    // The first outward step is the request. Recheck everyone else's
    // clearance on that step, never latch votes when someone walks away.
    fn accompany(
        &self,
        room: &Room,
        journey: &Journey,
        id: PlayerId,
        actor: &Player,
        stats: &Vitals,
        focus: &Focus,
    ) -> Option<Vec2> {
        let dest = &journey.region.rooms[&self.to];
        let owner = self.door_owner();
        let place = |feet, size| match owner {
            Some(other) if other != id => dest.beside_entry(feet, size),
            _ => feet,
        };
        if stats.health <= 0. {
            // A pending door request dies with its author. A fallen teammate
            // rejoins standing, even if they went down while crawling.
            if owner == Some(id) {
                return None;
            }
            let size = actor.standing_size(dest);
            return Some(place(dest.rescue_feet(self.feet, size)?, size));
        }
        let size = actor.size(room);
        let door = match self.arrival {
            Arrival::Door { slot, .. } => Some(room.objects[slot].threshold()),
            Arrival::Crossing => None,
            Arrival::Recall | Arrival::Script => return Some(self.feet),
        };
        if actor.fetter.is_some() || focus.busy_at_passage(actor) {
            return None;
        }
        if let Some(door) = door {
            if actor.feet.distance_squared(door) > REACH * REACH
                || !room.line_open(actor.feet + Vec2::Y * size.y * 0.5, door + Vec2::Y * 0.5)
            {
                return None;
            }
            return Some(place(Journey::entry_feet(dest, self.feet, size)?, size));
        }

        // A teammate may wait up to one tile back from the same opening.
        // Project the full body onto the rim, then probe the other room
        // with its own stance, including small forms and low passages.
        let dir = vec2(
            (self.to[0] - journey.at[0]) as f32,
            (journey.at[1] - self.to[1]) as f32,
        );
        let extent = vec2(room.columns as f32, room.rows as f32);
        let outer = actor.feet + Vec2::Y * size.y * 0.5 + dir * size * 0.5;
        let gap = (extent * dir.max(Vec2::ZERO) - outer).dot(dir);
        if gap > 1. || !room.clear_for(actor.feet + dir * gap, size) {
            return None;
        }
        let Boundary::Passage(_, feet) = journey.boundary(room, actor.feet, size, dir)? else {
            return None;
        };
        // Several gaps can lead to the same room. A wall separating them
        // must keep players on their respective sides of the boundary.
        let rim = |map: &Room, outward: Vec2, feet: Vec2| {
            let last = vec2(map.columns as f32, map.rows as f32) - 1.;
            let edge = last * outward.max(Vec2::ZERO);
            edge + feet.floor() * (Vec2::ONE - outward.abs()) + 0.5
        };
        for (map, edge) in [(room, dir), (dest, -dir)] {
            if !map.line_open(rim(map, edge, feet), rim(map, edge, self.feet)) {
                return None;
            }
        }
        Some(feet)
    }
}

pub(super) fn cross(
    mut commands: Commands,
    mut sounds: MessageWriter<Cue>,
    mut room: ResMut<Room>,
    mut journey: ResMut<Journey>,
    clock: (Res<Time<Fixed>>, Res<Time<Real>>, ResMut<StoryState>),
    catalog: Res<Catalog>,
    mut rolls: ResMut<LootRolls>,
    mut residents: Residents,
    mut drops: loot::FloorItems,
    mut players: Query<Passenger>,
    mut pets: Query<(&mut summon::pet::Pet, &summon::Shield)>,
) {
    let (time, real, mut story) = clock;
    let party = players.iter().len() > 1;
    let pending = journey.passage.is_some() || journey.cliff_rescue.is_some() || story.defeat > 0.;
    let door_owner = journey.passage.as_ref().and_then(Passage::door_owner);
    let mut first = None;
    for mut player in &mut players {
        let recovered = player.stats.finish_rescue(&residents.pip, |id| {
            Focus::queue_effect_end(&mut commands, player.entity, id, false, player.position.0);
        });
        if let Some(number) = CombatNumber::healing(recovered, player.position.0, &time) {
            commands.write_message(number);
        }
        if party && player.stats.health <= 0. {
            if !player.downed {
                player.leave_combat(&mut journey, &mut residents);
                player.actor.release_anchors();
                commands.entity(player.entity).insert(Downed);
            }
            continue;
        }
        if player.stats.health > 0. && !pending && player.actor.outward == Vec2::ZERO {
            continue;
        }
        let exit = if journey.passage.is_none() && player.actor.outward != Vec2::ZERO {
            journey.exit(&room, &player.actor, &player.focus)
        } else {
            None
        };
        // Resolve a fall before any ordinary crossing. Stable IDs break ties
        // between simultaneous requests, regardless of ECS iteration order.
        let key = (
            exit != Some(Boundary::Fall),
            exit.is_none() && door_owner != Some(*player.id),
            *player.id,
        );
        if first.is_none_or(|(old, _, _)| key < old) {
            first = Some((key, player.entity, exit));
        }
    }
    if journey.travel.is_some() || story.game_over() {
        return;
    }
    let from = journey.at;
    let dt = time.delta_secs() * REFERENCE_HZ;
    journey.battle = (journey.battle - dt).max(0.);
    journey.score.advance(dt);
    let Some((_, lead, exit)) = first else { return };
    let mut leader = players.get_mut(lead).unwrap();
    let defeating = story.defeat > 0. || leader.stats.health <= 0.;
    if !defeating
        && (journey.passage.is_some() || leader.actor.outward != Vec2::ZERO)
        && residents.pending_blast(&room)
    {
        return;
    }
    if !defeating && exit == Some(Boundary::Fall) {
        if journey.boss_fight() && !room.camp_challenge() {
            leader.block_exit(&room, true);
            return;
        }
        if party {
            // Only the falling player disappears. The rest of the team stays
            // in this room, including ongoing fights and their cooldowns.
            let anchor = players
                .iter()
                .filter(|p| p.entity != lead && p.stats.health > 0. && p.actor.feet.y > 0.)
                .min_by_key(|p| *p.id)
                .map(|p| p.actor.feet)
                .or_else(|| room.spawn_point())
                .unwrap_or(vec2(room.columns as f32, room.rows as f32) * 0.5);
            let mut fallen = players.get_mut(lead).unwrap();
            let Some(at) = room.rescue_feet(anchor, fallen.actor.standing_size(&room)) else {
                return;
            };
            residents.forget_player(&mut journey, *fallen.id);
            commands
                .entity(lead)
                .remove::<crate::creature::Thrown>()
                .entry::<crate::creature::Senses>()
                .and_modify(|mut senses| senses.clear_detection());
            // The room key stays the same. Let pet::enter place just
            // this player's follower at the rescue point.
            if let Some((mut pet, _)) = pets.iter_mut().find(|(_, body)| body.owner == *fallen.id) {
                pet.room = None;
            }
            fallen.clear_input();
            fallen.rejoin(&room, at);
            return;
        }
        let Some(point) = journey.recall_point(&room) else {
            leader.actor.stop_at_bottom();
            return;
        };
        journey.cliff_rescue = Some(point);
        leader.actor.velocity = Vec2::ZERO;
        leader.actor.outward = Vec2::ZERO;
    }
    let recalling = defeating || journey.cliff_rescue.is_some();
    let passage = if recalling {
        let Some(passage) = leader.advance_recall(
            &room,
            &mut journey,
            &mut residents,
            &mut story,
            dt,
            &mut commands,
            &mut sounds,
        ) else {
            return;
        };
        passage
    } else if let Some(destination) = journey.passage.take() {
        if journey.room_locked() && !matches!(destination.arrival, Arrival::Script) {
            leader.focus.notify("info/noOutLoc");
            return;
        }
        destination
    } else if let Some(Boundary::Passage(to, feet)) = exit {
        if journey.room_locked() {
            leader.block_exit(&room, to[1] > from[1]);
            return;
        }
        Passage {
            to,
            feet,
            arrival: Arrival::Crossing,
        }
    } else {
        for mut player in &mut players {
            player.actor.stop_at_bottom();
        }
        return;
    };
    let arrivals = players
        .iter()
        .map(|p| {
            let at = if !party || p.entity == lead && matches!(passage.arrival, Arrival::Crossing) {
                passage.feet
            } else {
                passage.accompany(&room, &journey, *p.id, p.actor, p.stats, p.focus)?
            };
            Some((p.entity, at))
        })
        .collect::<Option<smallvec::SmallVec<[_; 2]>>>();
    let Some(arrivals) = arrivals else {
        for mut player in &mut players {
            if player.entity == lead {
                player.focus.notify("info/partyExit");
            }
            player.actor.stop_at_bottom();
        }
        return;
    };
    let Passage { to, feet, arrival } = passage;
    if let Arrival::Door { kind, slot, .. } = arrival {
        let door = &room.objects[slot];
        if !door.open_sound.is_empty()
            && (kind != Kind::Passage || door.action_time <= 0. || door.all_action != "comein")
        {
            commands.write_message(SpatialCue(
                Cue(door.open_sound.clone(), 1.),
                door.center.into(),
            ));
        }
        match kind {
            Kind::StageGate => journey.runs.get_mut(&room.region).unwrap().entrance = Some(from),
            Kind::Backtrack => room.close_trial_exits(),
            _ => {}
        }
    }
    let held = Focus::held_entities(players.iter().map(|p| p.focus));
    let mut requester = players.get_mut(lead).unwrap();
    journey.claim_trial(
        &room,
        drops.iter().map(|(_, d)| d),
        (&catalog, &residents.pip, &mut rolls),
        (
            *requester.id,
            &mut requester.inventory,
            &mut requester.stats,
        ),
        real.elapsed(),
        &mut commands,
        feet,
    );
    // Indoor doors continue the player's actions, but have no edge to climb
    // through or leave as a pursuit target.
    let passage_dy = matches!(arrival, Arrival::Crossing).then(|| to[1] - from[1]);
    let trail =
        passage_dy.map(|_| Pursuit::at_edge(&room, from, to, requester.actor.center(&room)));
    for entity in &residents.terrain {
        commands.entity(entity).despawn();
    }
    let mut returning = journey.take_residents(to);
    let backtracking = returning.motion.revision.is_some();
    returning.motion.recycle(&mut journey);
    if let Some(bosses) = journey.bosses.remove(&to) {
        returning.creatures.extend(bosses);
    }
    park(
        &mut journey,
        &mut room,
        &mut residents,
        &mut drops,
        trail,
        &held,
    );
    journey.schedule.enter(from, to);
    for entity in residents
        .props
        .iter()
        .map(|p| p.active.entity)
        .chain(drops.iter().map(|d| d.0))
    {
        commands.entity(entity).despawn();
    }
    let next = journey.region.rooms.remove(&to).expect("verified neighbor");
    let returning_to_base = next.base && !room.base && !recalling;
    let old = std::mem::replace(room.as_mut(), next);
    journey.region.rooms.insert(from, old);
    journey.at = to;
    room.prepare_deliveries(&journey, &requester.inventory, &catalog, &residents.pip);
    room.refresh_residents(&journey, backtracking);
    journey.clear_encounter();
    journey.surface_ambush = false;
    for unit in returning.creatures.values_mut() {
        // Seeing the room is not a stimulus for its residents. Only a chase
        // after the player loses its obsolete exit when the player returns.
        if !unit.brain.investigating() {
            unit.brain.stop_following();
        }
    }
    journey.alert = std::mem::take(&mut returning.after.alert);
    {
        let motion = &mut returning.motion;
        returning
            .after
            .finish_charges(motion, &residents.pip, &catalog);
        for ParkedToss { item, hp, .. } in motion.projectiles.drain(..) {
            if let Some(hp) = hp {
                if let Some((item, hp)) = item.for_return(hp) {
                    commands.spawn((Terrain, item, hp));
                }
            } else {
                commands.spawn((Terrain, item));
            }
        }
        motion.restore_bodies(&mut commands, &room);
    }
    spawn_environment(&mut commands, &room, &journey, returning);
    let floor = journey.take_floor();
    loot::restore_floor(&mut commands, floor);
    for (entity, at) in arrivals {
        let mut player = players.get_mut(entity).unwrap();
        if party {
            player.clear_input();
            if player.stats.health <= 0. {
                commands.entity(entity).remove::<Downed>();
                player.rejoin(&room, at);
                player.revive(&residents.pip, &mut sounds);
                continue;
            }
        }
        player.enter(&room, at, arrival, passage_dy);
        if returning_to_base {
            player.actor.refill_stamina();
            player
                .stats
                .replenish_for_travel(&player.inventory, &catalog, &residents.pip);
            player.sats.refill_for_transition(&player.stats);
        }
    }
    if let Some(trial) = &room.trial {
        // Probation.over uses the land-title layer on each entry, including
        // a second visit after the objective has already been completed.
        commands.write_message(StoryRequest::Message {
            id: format!("map/{}", trial.id),
            down: (room.rows as f32 - players.get(lead).unwrap().actor.feet.y) * TILE < 300.,
        });
    }
}

impl PassengerItem<'_, '_> {
    fn block_exit(&mut self, room: &Room, descending: bool) {
        // A locked exit bounces a fall, but lets a climber wait or reverse.
        let hanging = descending && self.actor.ladder != 0;
        if !hanging || self.actor.previous.y > 0. || self.input.pressed(Action::Down) {
            self.focus.notify("info/noOutLoc");
        }
        if descending && !hanging {
            self.actor.jump_from_edge(room);
        }
    }

    fn advance_recall(
        &mut self,
        room: &Room,
        journey: &mut Journey,
        residents: &mut Residents,
        story: &mut StoryState,
        dt: f32,
        _commands: &mut Commands,
        sounds: &mut MessageWriter<Cue>,
    ) -> Option<Passage> {
        // World.ggDieStep counts 300 original frames. At 150 the camera is
        // black, at 200 the resurrection starts. Inventory survives the trip.
        let rescue = journey.cliff_rescue;
        let died = rescue.is_none();
        let last = story.defeat;
        if last == 0. {
            journey.passage = None;
            #[cfg(feature = "client")]
            if died
                && self.stats.progress.rules.hardcore.is_none()
                && self.stats.emergency()
                && (room.camp_challenge()
                    || journey
                        .emergency_base(room, residents.atlas.as_deref())
                        .is_some())
            {
                _commands.write_message(StoryRequest::Message {
                    id: "gameover".into(),
                    down: false,
                });
            }
            journey.battle = 0.;
            journey.clear_encounter();
            self.leave_combat(journey, residents);
        }
        if died && self.stats.progress.rules.hardcore.is_some() {
            // UnitPlayer.animate still finishes its 205 -> 70 fade. There
            // is no World.t_die countdown, checkpoint transfer or revival.
            story.defeat = (last + dt).min(135.);
            return None;
        }
        story.defeat += dt;
        let blackout = last < 150. && story.defeat >= 150.;
        if blackout && died && self.stats.alicorn {
            story.fail_finale();
            return None;
        }
        if died && last < 200. && story.defeat >= 200. {
            self.revive(&residents.pip, sounds);
        }
        if story.defeat >= 299. {
            story.defeat = 0.;
            journey.cliff_rescue = None;
        }
        if blackout {
            journey.respawn_pending = true;
            #[cfg(feature = "client")]
            if died
                && self.stats.emergency()
                && let Some(id) = journey.emergency_base(room, residents.atlas.as_deref())
            {
                journey.travel = Some((id.to_owned(), LandEntry::Transfer(None)));
                return None;
            }
        }
        // A successful evacuation replaces Journey. If the transfer failed,
        // the old world is still live and reaches this fallback next tick.
        if !std::mem::take(&mut journey.respawn_pending) {
            return None;
        }
        // World.ggDieStep evacuates a collapsed player to the base. When
        // the challenge is already inside that land, use the normal local
        // recall without reloading the land or resetting the defeat clock.
        let (target, foot) = rescue
            .or_else(|| {
                if room.camp_challenge() {
                    journey.recall_point(room)
                } else {
                    journey.checkpoint
                }
            })
            .unwrap_or_else(|| (journey.at, room.spawn_point().unwrap_or(self.actor.feet)));
        self.respawn(room, foot);
        if target == journey.at {
            self.inventory.reset_primary();
            return None;
        }
        Some(Passage {
            to: target,
            feet: foot,
            arrival: Arrival::Recall,
        })
    }

    fn revive(&mut self, pip: &crate::pip_data::PipData, sounds: &mut MessageWriter<Cue>) {
        if self.stats.resurrect() {
            let perk = pip.progression.find("dead").expect("ERS perk");
            self.focus
                .grant_perk(&mut self.stats.progress, perk, sounds);
        }
        self.sats.refill_for_transition(&self.stats);
    }

    // A downed player and one awaiting recall both lose their actions
    // and pursuers. Existing shots and a reload can still finish.
    fn leave_combat(&mut self, journey: &mut Journey, residents: &mut Residents) {
        self.sats.clear();
        self.inventory.finish_switch();
        *self.aim = default();
        *self.swing = default();
        self.actor.fall_on_defeat();
        *self.focus = default();
        residents.forget_player(journey, *self.id);
        if journey.cliff_rescue.is_none() {
            self.stats.begin_defeat(&residents.pip);
        }
    }

    fn clear_input(&mut self) {
        self.input.retain_movement();
        *self.waiting = default();
        self.pointer.0 = None;
    }

    fn respawn(&mut self, room: &Room, at: Vec2) {
        self.actor.respawn(at);
        let size = self.actor.size(room);
        *self.collider = Collider::rectangle(size.x, size.y);
        self.position.0 = at + Vec2::Y * size.y * 0.5;
    }

    fn rejoin(&mut self, room: &Room, at: Vec2) {
        self.respawn(room, at);
        self.enter(room, at, Arrival::Recall, None);
    }

    fn enter(&mut self, room: &Room, feet: Vec2, arrival: Arrival, passage_dy: Option<i32>) {
        let Self {
            actor,
            position,
            inventory,
            stats,
            sats,
            focus,
            aim,
            swing,
            input,
            ..
        } = self;
        let old_feet = actor.feet;
        actor.enter_room(room, feet, passage_dy);
        let walking = match arrival {
            Arrival::Crossing => true,
            // UnitPlayer.outLoc(5) keeps vertical velocity and steps forward.
            Arrival::Door {
                kind: Kind::Passage,
                ..
            } => {
                actor.velocity.x = f32::from(actor.facing) * 3. * SPEED_UNIT;
                true
            }
            Arrival::Recall
            | Arrival::Door {
                kind: Kind::Backtrack,
                ..
            } => false,
            // Land.gotoXY calls setGGToSpawnPoint, never the ladder exit logic.
            Arrival::Door { .. } | Arrival::Script => {
                actor.velocity = Vec2::X * 3. * SPEED_UNIT;
                false
            }
        };
        if !walking || room.base {
            sats.clear();
        }
        stats.enter_room();
        position.0 = actor.center(room);
        if walking {
            // Practice bursts and swings cannot finish in a no-attack room.
            // Keep reload progress and hand positions as on any other walk.
            if room.base {
                aim.stop_firing();
                swing.stop_attack();
            }
            // Translate after attaching to the new ladder or landing on the sill.
            let delta = actor.feet - old_feet;
            aim.translate(delta, sats);
            swing.translate(delta);
        } else {
            inventory.reset_primary();
            aim.move_to(position.0);
            swing.move_to(position.0);
            focus.pickup_time = 0.;
        }
        **focus = Focus {
            pickup_time: focus.pickup_time,
            notices: std::mem::take(&mut focus.notices),
            used: input.held(Action::Interact),
            tele_key: focus.tele_key,
            ..default()
        };
    }
}

#[test]
fn random_locks_stay_within_learnable_skill_range() {
    for kind in [1, 2] {
        let mut lock = Lock {
            kind,
            level: 0,
            initial: 0,
            mastery: 0,
            base: 2.,
            chance: 1.,
            low: 0.,
            difficulty: 200.,
            boost: true,
            health: 1.,
            attempts: 1,
            failures: Default::default(),
            no_block: false,
            no_bypass: false,
        };
        let level = lock.scaled_level(0.99);
        assert_eq!(lock.adjust_level(level, false, 0), 22);
        assert_eq!(lock.adjust_level(level, false, 3), 24);
        let stats = Vitals::new(default());
        for (bonus, probability) in [(0, 0.9), (2, 0.5), (3, 0.5)] {
            lock.level = lock.adjust_level(level, false, bonus);
            assert_eq!(lock.base_chance(&stats, 24), probability);
        }
        assert_eq!(lock.adjust_level(101, false, 2), 24);
        lock.base = 100.;
        assert_eq!(lock.adjust_level(100, false, 2), 100);
        lock.base = 23.;
        lock.boost = false;
        lock.difficulty = 0.;
        assert_eq!(lock.adjust_level(23, false, 0), 23);
    }
}
