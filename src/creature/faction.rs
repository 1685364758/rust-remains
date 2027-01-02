//! Fixed species policy. Personal allegiances are read from the live object
//! so that a terminal, escort script or summon can override a prototype.
use super::Stats;
use crate::{
    play::PlayerId,
    room::{Kind, Object, Room, WaveOrigin},
};

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Allied,
    Rival,
    Neutral,
}

impl Relation {
    pub(crate) fn effective(self, pacified: bool, provoked: bool) -> Self {
        match self {
            Self::Allied => Self::Allied,
            _ if provoked => Self::Rival,
            Self::Rival if pacified => Self::Neutral,
            other => other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Offender {
    Player(PlayerId),
    // A room slot survives the despawn/respawn of its ECS entity.
    Resident(usize, u32),
    Companion(bevy::prelude::Entity),
}

impl Offender {
    /// A slow shot can outlive its shooter. A new occupant of the same
    /// nest or wave slot must not inherit the shot or its lingering effects.
    pub(crate) fn resident_in(self, room: &Room) -> Option<(usize, &Object)> {
        let Self::Resident(index, generation) = self else {
            return None;
        };
        let obj = room.objects.get(index)?;
        (obj.generation() == generation).then_some((index, obj))
    }
}

#[derive(Default, Clone)]
pub(crate) struct Hostility {
    pub(super) actors: Vec<Offender>,
    pub(super) reports: Vec<Offender>,
}

impl Object {
    // Fort Rocks deploys Legion zebras and Rangers alongside its security.
    pub(crate) fn assign_garrison(&mut self, region: &str) {
        if region == "art"
            && matches!(Group::of_id(&self.id), Some(Group::Zebras | Group::Rangers))
            && let Some(actor) = &mut self.actor
        {
            actor.deployed_by = Some(Group::FortGuard);
        }
    }

    // Direct fire, weapon strokes and targeting use the same allegiance.
    // Blasts and environmental hazards resolve their own area effects.
    pub(crate) fn direct_player_target(&self) -> bool {
        self.combat_target() && Group::assigned(self) != Some(Group::Player)
    }

    pub(crate) fn generation(&self) -> u32 {
        self.actor.as_ref().map_or(0, |a| a.generation)
    }

    pub(crate) fn offender(&self, index: usize) -> Offender {
        Offender::Resident(index, self.generation())
    }
}

impl Hostility {
    pub(crate) fn hostile_to(&self, who: Offender) -> bool {
        self.actors.contains(&who)
    }

    pub(super) fn leave_room(&mut self) {
        self.actors
            .retain(|who| !matches!(who, Offender::Resident(..)));
        self.reports.clear();
    }

    pub(crate) fn player(&self, id: PlayerId) -> bool {
        self.hostile_to(Offender::Player(id))
    }
    pub(crate) fn remember(&mut self, offender: Offender, direct: bool) {
        if self.hostile_to(offender) {
            return;
        }
        self.actors.push(offender);
        if direct {
            self.reports.push(offender);
        }
    }
}

#[test]
fn provocation_overrides_neutrality_but_never_alliance_or_species_identity() {
    use Relation::*;
    assert_eq!(Rival.effective(true, false), Neutral);
    assert_eq!(Rival.effective(true, true), Rival);
    assert_eq!(Neutral.effective(false, true), Rival);
    assert_eq!(Allied.effective(false, true), Allied);
    let mut memory = Hostility::default();
    memory.remember(Offender::Resident(3, 0), false);
    assert!(!memory.player(PlayerId::HOST) && memory.reports.is_empty());
    let attacker = Offender::Player(PlayerId(1));
    memory.remember(attacker, true);
    memory.remember(attacker, true);
    assert_eq!(memory.reports, [attacker]);
    assert!(memory.player(PlayerId(1)) && !memory.player(PlayerId::HOST));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Player,
    Companions,
    Residents,
    TrainingTargets,
    Alicorns,
    Rodents,
    Scorpions,
    Ants,
    Roaches,
    Bloatsprites,
    Bloodwings,
    Fish,
    Slimes,
    Ghouls,
    Occult,
    Raiders,
    Slavers,
    Griffons,
    Zebras,
    Enclave,
    Rangers,
    FortGuard,
    Robots,
    Turrets,
}

impl Group {
    pub fn of_id(id: &str) -> Option<Self> {
        Some(match id {
            "player" => Self::Player,
            "moon" | "owl" | "phoenix" => Self::Companions,
            "captive" | "doctor" | "npc" | "ponpon" | "vendor" => Self::Residents,
            "training" | "training_armor" => Self::TrainingTargets,
            "alicorn1" | "alicorn2" | "alicorn3" | "bossalicorn" | "scythe" => Self::Alicorns,
            "rat" | "molerat" => Self::Rodents,
            "scorp1" | "scorp2" | "scorp3" => Self::Scorpions,
            "ant1" | "ant2" | "ant3" | "eant" => Self::Ants,
            "tarakan" => Self::Roaches,
            "bloat0" | "bloat1" | "bloat2" | "bloat3" | "bloat4" | "bloat5" | "bloat6"
            | "bloat7" | "bloat8" | "bloat9" | "bloat10" | "ebloat" => Self::Bloatsprites,
            "bloodwing" | "bloodwing2" => Self::Bloodwings,
            "fish1" | "fish2" | "fish3" => Self::Fish,
            "slime" | "pinkslime" | "cryoslime" => Self::Slimes,
            "zombie0" | "zombie1" | "zombie2" | "zombie3" | "zombie4" | "zombie5" | "zombie6"
            | "zombie7" | "zombie8" | "zombie9" => Self::Ghouls,
            "bossnecr" | "necros" | "spectre" | "transmitter" => Self::Occult,
            "raider1" | "raider2" | "raider3" | "raider4" | "raider5" | "raider6" | "raider7"
            | "raider8" | "raider9" | "bossraider" | "bossraider1" | "vortex" => Self::Raiders,
            "slaver1" | "slaver2" | "slaver3" | "slaver4" | "slaver5" | "slaver6" => Self::Slavers,
            "merc1" | "merc2" | "merc3" | "merc4" | "merc5" => Self::Griffons,
            "zebra1" | "zebra2" | "zebra3" | "zebra4" | "zebra5" => Self::Zebras,
            "encl1" | "encl2" | "encl3" | "encl4" | "bossencl1" | "bossencl2" | "bossencl3"
            | "hellhound1" | "dron3" | "roller2" | "thunderhead" | "dront" | "ttur" | "destr1" => {
                Self::Enclave
            }
            "ranger1" | "ranger2" | "ranger3" => Self::Rangers,
            "eqd" | "gutsy" | "gutsy1" | "msp" | "protect" | "protect1" | "robobrain"
            | "roller" | "sentinel" | "spritebot" | "dron1" | "dron2" | "bossdron"
            | "bossultra" => Self::Robots,
            "turret0" | "turret1" | "turret2" | "turret3" | "turret4" | "turret5" => Self::Turrets,
            _ => return None,
        })
    }

    pub fn relation(self, other: Self) -> Relation {
        use Group::*;
        use Relation::*;
        match (self, other) {
            (a, b) if a == b => Allied,
            (Residents, _)
            | (_, Residents)
            | (Player, Companions)
            | (Companions, Player)
            | (FortGuard | Robots | Turrets, FortGuard | Robots | Turrets) => Allied,
            (Player, _) | (_, Player) => Rival,
            (TrainingTargets, _) | (_, TrainingTargets) => Neutral,
            (Companions, _) | (_, Companions) => Rival,
            (a, b) if a.opposes(b) || b.opposes(a) => Rival,
            _ => Neutral,
        }
    }

    // List each hostile pair once. The public relation is always reciprocal.
    fn opposes(self, other: Self) -> bool {
        use Group::*;
        matches!(
            (self, other),
            (
                Alicorns,
                Rodents | Scorpions | Ants | Roaches | Bloatsprites | Raiders | Slavers | Zebras
            ) | (Rodents, Scorpions | Ants | Bloatsprites | Bloodwings | Fish)
                | (Scorpions, Roaches | Ghouls)
                | (Ants, Roaches)
                | (
                    Rodents
                        | Scorpions
                        | Ants
                        | Roaches
                        | Bloatsprites
                        | Bloodwings
                        | Fish
                        | Ghouls
                        | Occult,
                    Raiders | Slavers | Griffons | Zebras | Enclave | Rangers | FortGuard
                )
                | (Raiders | Slavers, Zebras | Enclave | Rangers | FortGuard)
                | (Zebras, Enclave | Rangers)
                | (Enclave, Rangers | FortGuard)
        )
    }

    pub fn shares_sight_with(self, other: Self) -> bool {
        self.allied(other)
            && matches!(
                (self, other),
                (Self::Player, Self::Player | Self::Companions)
                    | (Self::Alicorns, Self::Alicorns)
                    | (Self::Robots | Self::Turrets, Self::Robots | Self::Turrets)
            )
    }

    pub fn of(obj: &Object) -> Option<Self> {
        if obj.turret_sleeping() {
            return None;
        }
        Self::assigned(obj)
    }

    // Power cuts remove a mount from AI targeting and communication.
    // Retain its owner for hit filtering, physical contact and XP.
    pub(super) fn assigned(obj: &Object) -> Option<Self> {
        if obj.kind.resident() {
            return Some(Self::Residents);
        }
        if obj.severed() {
            return None;
        }
        if obj.reprogrammed()
            || obj.actor.as_ref().is_some_and(|a| {
                a.player_guard || matches!(a.wave, Some(WaveOrigin::Conjured { faction: 100, .. }))
            })
        {
            return Some(Self::Player);
        }
        if obj.is_turret() {
            return Some(Self::Turrets);
        }
        match obj.kind {
            Kind::Creature => obj
                .actor
                .as_ref()
                .and_then(|actor| actor.deployed_by)
                .or_else(|| Self::of_id(&obj.id)),
            Kind::Training => Some(Self::TrainingTargets),
            _ => None,
        }
    }

    pub fn rival(self, other: Self) -> bool {
        self.relation(other) == Relation::Rival
    }

    // Only an explicit personal target (e.g. a slime which just hurt this
    // creature) can override neutrality. Never turn on allies or bystanders.
    pub(crate) fn can_attack(self, other: Self, locked: bool) -> bool {
        self.relation(other).effective(false, locked) == Relation::Rival
    }

    pub fn allied(self, other: Self) -> bool {
        self.relation(other) == Relation::Allied
    }
}

#[cfg(feature = "client")]
impl super::CreatureData {
    /// Both the caption and the crosshair describe the selected object.
    pub(crate) fn target_warning(
        &self,
        obj: &Object,
        hp: Option<&crate::play::Health>,
        pacified: bool,
    ) -> bool {
        if hp.is_some_and(|h| !h.alive()) {
            return obj.kind == Kind::Creature
                && Group::of(obj).is_some_and(|g| !g.allied(Group::Player));
        }
        if !obj.enabled || obj.broken {
            return false;
        }
        if pacified && !obj.is_boss() && (obj.is_turret() || obj.kind == Kind::Creature) {
            return false;
        }
        match obj.kind {
            Kind::Training => true,
            Kind::Mine => obj.revealed || obj.rearmed,
            Kind::Snare => !obj.rearmed && obj.revealed,
            Kind::Fixture if obj.is_turret() => {
                Group::of(obj).is_some_and(|g| g.rival(Group::Player))
            }
            Kind::Fixture => obj.device.is_some(),
            Kind::Creature => {
                hp.is_some()
                    && self
                        .entries
                        .get(&obj.id)
                        .is_some_and(|s| s.stats.combat_warning(obj))
            }
            _ => false,
        }
    }
}

impl Stats {
    pub(super) fn current_group(&self, allegiance: Option<Group>) -> Group {
        allegiance.unwrap_or_else(|| self.group())
    }

    /// Red marks a hostile allegiance. The placement or a
    /// script can assign an otherwise hostile soldier to the player's side.
    #[cfg(feature = "client")]
    pub(crate) fn combat_warning(&self, obj: &Object) -> bool {
        obj.kind == Kind::Creature
            && obj.combat_target()
            && self.faction_for(obj) != 100
            && Group::of(obj).is_some_and(|group| group.rival(Group::Player))
    }

    pub fn group(&self) -> Group {
        Group::of_id(&self.id).expect("validated creature group")
    }

    // Numeric owner codes remain part of AS traps, explosions and spells.
    pub(crate) fn faction_for(&self, obj: &crate::room::Object) -> i32 {
        obj.actor
            .as_ref()
            .map_or(self.faction, |actor| self.actor_faction(actor))
    }

    pub(super) fn actor_faction(&self, actor: &crate::room::ActorSpec) -> i32 {
        if actor.player_guard {
            100 // Unit.F_PLAYER
        } else if let Some(crate::room::WaveOrigin::Conjured { faction, .. }) = actor.wave {
            faction
        } else {
            self.faction
        }
    }
}

#[test]
fn fixed_groups_are_reciprocal_but_vision_is_directional() {
    use Group::*;
    assert!(Robots.shares_sight_with(Turrets));
    assert!(Alicorns.shares_sight_with(Alicorns));
    assert!(!Alicorns.shares_sight_with(Raiders));
    assert!(!Residents.shares_sight_with(Robots));
    assert!(Player.shares_sight_with(Companions));
    assert!(!Companions.shares_sight_with(Player));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled species table"]
fn faction_relationships_preserve_the_original_allegiance() {
    let game = crate::content::test_game();
    let data: super::CreatureData = game.decode("creatures").unwrap();
    let rat = &data.entries["rat"].stats;
    let roach = &data.entries["tarakan"].stats;
    assert_eq!(rat.faction, roach.faction);
    assert_eq!(rat.group().relation(roach.group()), Relation::Neutral);
    assert!(rat.group().allied(data.entries["molerat"].stats.group()));
    let plant = crate::content::test_land("src");
    let mut guard = plant.rooms[&[0, 0, 0]]
        .objects
        .iter()
        .find(|o| o.kind == Kind::Creature && o.actor.as_ref().is_some_and(|a| a.player_guard))
        .unwrap()
        .clone();
    let soldier = &data.entries[&guard.id].stats;
    assert!(!soldier.combat_warning(&guard));
    assert!(!guard.direct_player_target());
    guard.actor.as_mut().unwrap().player_guard = false;
    assert!(soldier.combat_warning(&guard));
    assert!(guard.direct_player_target());
}
