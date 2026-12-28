//! Fixed species policy. Personal allegiances are read from the live object
//! so that a terminal, escort script or summon can override a prototype.
use super::Stats;
use crate::room::{Kind, Object, Room, WaveOrigin};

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
    Player,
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
    player: bool,
    pub(super) actors: Vec<Offender>,
    pub(super) reports: Vec<Offender>,
}

impl Object {
    pub(crate) fn generation(&self) -> u32 {
        self.actor.as_ref().map_or(0, |a| a.generation)
    }

    pub(crate) fn offender(&self, index: usize) -> Offender {
        Offender::Resident(index, self.generation())
    }
}

impl Hostility {
    pub(crate) fn hostile_to(&self, who: Offender) -> bool {
        match who {
            Offender::Player => self.player,
            _ => self.actors.contains(&who),
        }
    }

    pub(super) fn leave_room(&mut self) {
        self.actors
            .retain(|who| !matches!(who, Offender::Resident(..)));
        self.reports.clear();
    }

    pub(crate) fn player(&self) -> bool {
        self.player
    }
    pub(crate) fn remember(&mut self, offender: Offender, direct: bool) {
        if self.hostile_to(offender) {
            return;
        }
        match offender {
            Offender::Player => self.player = true,
            other => self.actors.push(other),
        }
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
    assert!(!memory.player() && memory.reports.is_empty());
    memory.remember(Offender::Player, true);
    memory.remember(Offender::Player, true);
    assert_eq!(memory.reports, [Offender::Player]);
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
            | (Robots, Turrets)
            | (Turrets, Robots) => Allied,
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
                    Raiders | Slavers | Griffons | Zebras | Enclave | Rangers
                )
                | (Raiders | Slavers, Zebras | Enclave | Rangers)
                | (Zebras, Enclave | Rangers)
                | (Enclave, Rangers)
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
                !obj.turret_sleeping() && Group::of(obj).is_some_and(|g| g.rival(Group::Player))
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
fn training_targets_are_rivals_only_to_the_player() {
    use Group::*;
    for id in ["training", "training_armor"] {
        let target = Group::of_id(id).unwrap();
        assert!(Player.rival(target) && target.rival(Player));
        assert_eq!(Companions.relation(target), Relation::Neutral);
        assert_eq!(target.relation(Raiders), Relation::Neutral);
        assert!(target.allied(Residents));
    }
}

#[test]
fn fixed_groups_are_reciprocal_but_vision_is_directional() {
    use Group::*;
    assert_eq!(Rodents.relation(Roaches), Relation::Neutral);
    assert_eq!(Roaches.relation(Rodents), Relation::Neutral);
    assert_eq!(Robots.relation(Rodents), Relation::Neutral);
    assert!(Robots.allied(Turrets));
    for id in [
        "encl1",
        "encl4",
        "bossencl3",
        "dron3",
        "roller2",
        "hellhound1",
        "thunderhead",
        "dront",
        "ttur",
        "destr1",
    ] {
        assert!(Enclave.allied(Group::of_id(id).unwrap()));
    }
    assert_eq!(Enclave.relation(Turrets), Relation::Neutral);
    assert_eq!(Turrets.relation(Enclave), Relation::Neutral);
    assert!(Residents.allied(Scorpions));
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
    let robot = &data.entries["roller"].stats;
    assert_eq!(rat.faction, roach.faction);
    assert_eq!(rat.group().relation(roach.group()), Relation::Neutral);
    assert_eq!(roach.group().relation(rat.group()), Relation::Neutral);
    assert_eq!(rat.group().relation(robot.group()), Relation::Neutral);
    assert_eq!(robot.group().relation(rat.group()), Relation::Neutral);
    assert_eq!(
        rat.group().relation(data.entries["molerat"].stats.group()),
        Relation::Allied
    );
    let lands: std::collections::BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let plant: crate::room::Region = postcard::from_bytes(&lands["src"]).unwrap();
    let mut guard = plant.rooms[&[0, 0, 0]]
        .objects
        .iter()
        .find(|o| o.kind == Kind::Creature && o.actor.as_ref().is_some_and(|a| a.player_guard))
        .unwrap()
        .clone();
    let soldier = &data.entries[&guard.id].stats;
    assert!(!soldier.combat_warning(&guard));
    guard.actor.as_mut().unwrap().player_guard = false;
    assert!(soldier.combat_warning(&guard));
}
