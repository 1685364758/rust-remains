//! Population rolls for expedition biomes. The generated room owns the final
//! objects; entering, saving or revisiting it never selects a new species.
use super::{DeviceKind, Kind, Object, Region, Reinforcement, Room, RoomKey, TILE};
use fastrand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Population {
    pub enemy: Option<u8>,
    pub points: Vec<Point>,
    /// Authored box indices eligible for Location.createTransmitter.
    pub transmitters: Vec<usize>,
    /// Non-wall shelves with enough headroom, in placement order.
    pub perches: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Point {
    pub code: String,
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub span: u8,
    pub variant: Option<i16>,
    pub dig: u8,
    pub facing: i8,
    pub group: String,
}

impl Point {
    // Location.setNoObj reserves two rows at a side entrance and three
    // rows at a shaft. A taller side door does not extend this exclusion.
    fn at_opening(&self, [width, height]: [i32; 2], openings: &[u8; 22], mirror: bool) -> bool {
        let x = self.x + if mirror { i32::from(self.span) - 1 } else { 0 };
        openings.iter().enumerate().any(|(slot, &size)| {
            if size == 0 {
                return false;
            }
            let n = (slot % 11) as i32;
            if n < 6 {
                let side = if slot < 11 { width - 1 - x } else { x };
                side < 6 && (2..=3).contains(&(self.y - 4 * n))
            } else {
                let depth = if slot < 11 {
                    height - 1 - self.y
                } else {
                    self.y
                };
                let columns = if size > 2 { 0..4 } else { 1..3 };
                depth < 3 && columns.contains(&(x - 4 - (n - 6) * 9))
            }
        })
    }
}

// Location.tipEn and Land.setLocDif. The third value is an extra 20% roll
// added to a uniform inclusive count. Each point may be selected only once.
const GROUPS: [&str; 5] = ["enl1", "enl2", "enf1", "enc1", "lov"];
const COUNTS: [[(usize, usize, usize); 5]; 3] = [
    [(3, 5, 2), (2, 4, 0), (3, 4, 2), (1, 2, 0), (1, 4, 2)],
    [(3, 6, 2), (2, 5, 0), (3, 5, 2), (2, 3, 1), (2, 4, 2)],
    [(4, 6, 2), (3, 6, 0), (4, 7, 2), (2, 4, 1), (3, 6, 2)],
];

#[derive(Clone, Copy)]
pub(super) struct Habitat {
    enemy: u8,
    biome: u8,
    difficulty: f32,
    even: bool,
    ranger_rank: u8,
}

/// Location.randomCid weights the third drone twice only in Enclave groups.
pub(crate) fn drone(enemy: u8, rng: &mut Rng) -> &'static str {
    let kinds = ["dron1", "dron2", "dron3", "dron3"];
    kinds[rng.usize(..if enemy == 9 { 4 } else { 2 })]
}

pub(crate) const BLOATS: [&str; 7] = [
    "bloat0", "bloat1", "bloat2", "bloat3", "bloat4", "bloat5", "bloat6",
];

// Location.randomCid also selects hatchlings and container ambushes.
pub(crate) fn bloat_pool(difficulty: f32, biome: u8) -> &'static [&'static str] {
    if biome == 5 {
        &BLOATS[4..]
    } else if difficulty >= 10. {
        &BLOATS[..5]
    } else if difficulty >= 4. {
        &BLOATS[..4]
    } else if difficulty >= 2. {
        &BLOATS[..3]
    } else {
        &BLOATS[..1]
    }
}

pub(crate) fn slaver_max(difficulty: f32) -> i16 {
    4 + i16::from(difficulty >= 15.) + i16::from(difficulty >= 18.)
}

fn merc_max(difficulty: f32) -> i16 {
    if difficulty >= 19. {
        5
    } else if difficulty >= 15. {
        4
    } else {
        2
    }
}

pub(crate) fn ant_max(difficulty: f32, biome: u8) -> i16 {
    1 + i16::from(difficulty >= 3.) + i16::from(biome >= 1 && difficulty >= 6.)
}

/// Res.namesArr draws a localized name without replacement. A personal
/// name from a quest is authoritative. Only the label changes, leaving
/// the species, guide, quest, loot and persistent placement keys intact.
pub(crate) fn name_elites<'a>(objects: impl IntoIterator<Item = &'a mut Object>, seed: u64) {
    let mut decks: BTreeMap<u16, Vec<u16>> = BTreeMap::new();
    let mut rng = Rng::with_seed(seed);
    for obj in objects {
        let Some(actor) = obj.actor.as_ref().filter(|a| a.hero != 0) else {
            continue;
        };
        let Some(pool) = actor.elite_names.as_ref() else {
            continue;
        };
        if obj.label != obj.id {
            continue;
        }
        let deck = decks.entry(pool.start).or_default();
        if deck.is_empty() {
            deck.extend(pool.clone());
            rng.shuffle(deck);
        }
        if let Some(index) = deck.pop() {
            obj.label = format!("elite_{index}");
        }
    }
}

impl Region {
    pub(crate) fn name_elites(&mut self) {
        let seed = self.run.as_ref().map_or_else(
            || {
                self.rooms
                    .values()
                    .next()
                    .map_or(0, |room| u64::from(crc32fast::hash(room.name.as_bytes())))
            },
            |run| run.seed,
        );
        name_elites(self.rooms.values_mut().flat_map(|r| &mut r.objects), seed);
    }

    /// Game.enterToCurLand passes the initial level only once. Loading the
    /// same location later must keep the original encounter and lock rolls.
    pub(crate) fn scale_land(&mut self, level: u32) {
        let Some(saved) = &mut self.scaled_level else {
            return;
        };
        *saved = level;
        for room in self.rooms.values_mut() {
            room.scale_placements(level as f32, false);
        }
    }
}

impl Object {
    fn roll_elite(&mut self, room_seed: u64, difficulty: f32) {
        let Some(actor) = self
            .actor
            .as_mut()
            .filter(|a| a.hero == 0 && a.elite_names.is_some())
        else {
            return;
        };
        let seed = room_seed | u64::from(crc32fast::hash(self.code.as_bytes()));
        let mut rng = Rng::with_seed(seed);
        if rng.f32() < (difficulty / 100. + 0.02).min(0.05) {
            actor.hero = rng.u8(1..=4);
            // Reinforcements can be absent from a later snapshot. Drawing
            // from the initial deck here would rename surviving residents.
            if self.summoned {
                name_elites([self], seed);
            }
        }
    }
}

impl Room {
    /// Location.createUnit rolls only on random floors outside trials.
    /// A private stream per placement preserves layout, gear and loot RNG.
    fn elite_seed(&self) -> Option<u64> {
        (self.template.is_some() && self.trial.is_none())
            .then(|| u64::from(crc32fast::hash(self.name.as_bytes())) << 32)
    }

    pub(super) fn roll_elites(&mut self, difficulty: f32) {
        if let Some(seed) = self.elite_seed() {
            for obj in &mut self.objects {
                obj.roll_elite(seed, difficulty);
            }
        }
    }

    pub(crate) fn roll_arrival(&self, obj: &mut Object, difficulty: f32) {
        if let Some(seed) = self.elite_seed() {
            obj.roll_elite(seed, difficulty);
        }
    }

    pub(super) fn scale_placements(&mut self, difficulty: f32, boost_locks: bool) {
        for o in &mut self.objects {
            // Explicit residents (such as grouped trial targets) bypass
            // the population rolls but use the same location level.
            if o.gains_levels()
                && let Some(actor) = &mut o.actor
            {
                actor.difficulty = difficulty;
            }
            if o.lock.boost {
                o.lock.difficulty = difficulty;
                o.lock.boost = boost_locks;
            }
            if let Some(trap) = &mut o.trap {
                trap.difficulty = difficulty;
            }
            if let Some(device) = &mut o.device {
                device.difficulty = difficulty;
            }
        }
    }

    /// A door reserves its whole travel space even when it starts open.
    fn device_fits(&self, x: f32, feet: f32, [width, height]: [f32; 2]) -> bool {
        let mut columns = (x - width * 0.5).floor() as i32..(x + width * 0.5).ceil() as i32;
        let rows = feet.floor() as i32..(feet + height).ceil() as i32;
        columns.all(|i| {
            rows.clone().all(|j| {
                let tile = self.tile(i, j);
                !tile.solid && tile.door.is_none()
            })
        })
    }

    /// Fixed locations have no campaign floor seed. Compile gate quotas
    /// and linked fixtures once, keeping the original script indices.
    pub fn prepare_fixed_placements(
        &mut self,
        [x, y, z]: RoomKey,
        encounters: &BTreeMap<String, Object>,
    ) {
        let seed = (u64::from(x as u32) << 32) | u64::from(y as u32);
        let mut rng = Rng::with_seed(seed.rotate_left(z as u32));
        let mut quota = None;
        for gate in self
            .objects
            .iter_mut()
            .filter_map(|o| o.reinforcement.as_deref_mut())
        {
            if gate.limit == 0 {
                gate.limit = *quota.get_or_insert_with(|| gate.default_limit(&mut rng));
            }
        }
        let seed = u64::from(crc32fast::hash(self.name.as_bytes())) << 32;
        for i in 0..self.objects.len() {
            if let Some(linked) = companion(&self.objects[i], self, encounters, seed) {
                self.objects[i].link_companion(&linked);
                self.objects.push(linked);
            }
        }
    }
}

impl Reinforcement {
    // Land.setLocDif supplements an omitted kolspawn only. Alicorn
    // locations may have no reserves at all, even above level ten.
    fn default_limit(&self, rng: &mut Rng) -> u16 {
        match self.enemy {
            5 if self.difficulty < 10. || rng.f32() <= 0.4 => 0,
            5 => rng.u16(1..=3),
            _ if self.difficulty < 4. => rng.u16(1..=2),
            _ if self.difficulty < 10. => rng.u16(2..=3),
            _ => rng.u16(2..=4),
        }
    }

    fn habitat(&self) -> Habitat {
        Habitat {
            enemy: self.enemy,
            biome: self.biome,
            difficulty: self.difficulty,
            even: false,
            ranger_rank: self.ranger_rank,
        }
    }

    pub(crate) fn roll(&self, rng: &mut Rng) -> String {
        self.habitat().species(&self.family, None, false, rng)
    }

    #[cfg(feature = "client")]
    pub(crate) fn accepts(&self, id: &str, slot: u16) -> bool {
        if slot >= self.limit {
            return false;
        }
        let habitat = self.habitat();
        let matches = |family: &str| {
            let (prefix, forms) = habitat.variants(family);
            match forms {
                None => id == prefix,
                Some(forms) => id
                    .strip_prefix(prefix)
                    .and_then(|n| n.parse::<i16>().ok())
                    .is_some_and(|n| forms.contains(&n)),
            }
        };
        if self.family != "enl2" {
            return matches(&self.family);
        }
        // Check the same alternatives without consuming a draw.
        let family = habitat.garrison(|_, choices| choices.iter().copied().find(|f| matches(f)));
        self.enemy <= 11 && matches(family)
    }
}

// UnitZombie rolls once at construction, independently of the room stream.
pub(crate) fn digs(difficulty: f32, placement_seed: u64) -> bool {
    Rng::with_seed(placement_seed).f32() < (difficulty / 20. + 0.25).min(0.75)
}

// Location.randomCid rolls the exceptional form before choosing one of
// the four ordinary forms. Both fixed placements and expeditions use it.
pub(crate) fn canter_ghoul(difficulty: f32, rng: &mut Rng) -> i16 {
    if difficulty >= 20. && rng.f32() < 0.1 {
        9
    } else {
        rng.i16(5..=8)
    }
}

fn zombie_max(difficulty: f32, biome: u8) -> i16 {
    if biome >= 1 && difficulty >= 8. {
        6
    } else if difficulty >= 5. {
        4
    } else if difficulty >= 2. {
        3
    } else {
        0
    }
}

pub(super) fn raider_max(d: f32) -> i16 {
    if d >= 5. {
        9
    } else if d >= 2. {
        5
    } else {
        2
    }
}

pub(super) fn scorp_max(difficulty: f32) -> i16 {
    if difficulty >= 5. { 2 } else { 1 }
}

impl Habitat {
    pub(super) fn gate(self, rng: &mut Rng) -> Reinforcement {
        let mut gate = Reinforcement {
            family: "enl2".into(),
            tile_chance: 0.,
            limit: 0,
            ranger_rank: self.ranger_rank,
            enemy: self.enemy,
            biome: self.biome,
            difficulty: self.difficulty,
        };
        gate.limit = gate.default_limit(rng);
        gate
    }

    fn counts(self, rng: &mut Rng) -> [usize; 5] {
        let band = usize::from(self.difficulty >= 4.) + usize::from(self.difficulty >= 10.);
        let mut rolls = COUNTS[band];
        if self.biome == 11 {
            rolls[1] = (5, 8, 0);
        } else if matches!(self.enemy, 5 | 10) {
            // Land.setLocDif limits the large groups of alicorns and hounds.
            rolls[1] = (1, 3, 1);
        } else if band > 0 && rng.f32() < 0.15 {
            rolls[1] = (1, band, 0);
        } else if self.enemy == 6 {
            rolls[1] = [(1, 3, 0), (2, 3, 0), (3, 4, 0)][band];
        }
        rolls.map(|(lo, hi, extra)| {
            let n = rng.usize(lo..=hi);
            if extra != 0 && rng.f32() < 0.2 {
                n + extra
            } else {
                n
            }
        })
    }

    // Location.randomCid tests these alternatives in order. The last
    // member of each group is unconditional and costs no random draw.
    fn garrison(
        self,
        mut choose: impl FnMut(f32, &[&'static str]) -> Option<&'static str>,
    ) -> &'static str {
        if self.biome == 10 {
            return "stabpon";
        }
        let d = self.difficulty;
        match self.enemy {
            0 => "zombie",
            2 => {
                for (enabled, chance, family) in [
                    (self.biome == 2 && d >= 12., (d / 100.).min(0.15), "eqd"),
                    (d >= 5., 0.1, "turret1"),
                    (d >= 6., (d / 40.).min(0.3), "gutsy"),
                    (d >= 2., (d / 10.).min(0.5), "protect"),
                ] {
                    if enabled && let Some(found) = choose(chance, &[family]) {
                        return found;
                    }
                }
                "robot"
            }
            3 => "slaver",
            4 => "merc",
            5 => "alicorn",
            6 => "zebra",
            7 => choose(0.4, &["gutsy", "protect"]).unwrap_or("ranger"),
            8 => choose(0.75, &["zombie"]).unwrap_or("necros"),
            9 => choose(0.1, &["hellhound"])
                .or_else(|| choose(0.07, &["turret1"]))
                .unwrap_or("encl"),
            10 => "hellhound",
            11 => choose(0.3, &["hellhound"]).unwrap_or("encl"),
            _ => "raider",
        }
    }

    // The on-disk name is either exact, or a prefix with a numbered form.
    // Weighting those forms is a spawn-time choice only.
    fn variants(self, family: &str) -> (&str, Option<std::ops::RangeInclusive<i16>>) {
        let d = self.difficulty;
        let forms = match family {
            "robot" => return ("robobrain", None),
            "hellhound" => return ("hellhound1", None),
            "gutsy" if self.enemy == 7 => return ("gutsy1", None),
            "protect" if self.enemy == 7 => return ("protect1", None),
            "transm" => return ("transmitter", None),
            "stabpon" => return ("stabpon/", Some(1..=33)),
            "zombie" if self.biome == 5 => 5..=8 + i16::from(d >= 20.),
            "zombie" => 0..=zombie_max(d, self.biome),
            "raider" => 1..=raider_max(d),
            "ranger" => 1..=self.ranger_rank.into(),
            "encl" => 1..=4,
            "slaver" => 1..=slaver_max(d),
            "merc" => 1..=merc_max(d),
            "alicorn" => 1..=3,
            "zebra" if d >= 25. => 1..=5,
            "zebra" if d >= 15. => 1..=4,
            "zebra" => 1..=2,
            "scorp" => 1..=scorp_max(d),
            "ant" => 1..=ant_max(d, self.biome),
            "fish" => 1..=2,
            _ => return (family, None),
        };
        (family, Some(forms))
    }

    // These are sequential conditional rolls. A failed roll falls through
    // to the next test, not to another equally weighted choice.
    fn family<'a>(self, id: &'a str, submerged: bool, rng: &mut Rng) -> &'a str {
        let d = self.difficulty;
        match id {
            "enl1" | "lov" if matches!(self.biome, 10 | 11) => "",
            "enc1" if self.biome == 10 => "turret0",
            "enf1" if self.biome == 10 => "",
            "enl1" | "enf1" | "enc1" if matches!(self.biome, 1 | 5) && submerged => "fish",
            "enl1" if self.biome == 5 && rng.f32() < 0.3 => "scorp3",
            "enl1" if self.biome == 5 => "slime",
            "enf1" if self.biome == 5 => "bloat",
            "enc1" if self.biome == 5 && self.even => "bloodwing",
            "enc1" if self.biome == 5 => "slime",
            "lov" if self.biome == 5 => "slmine",
            "enl1" if self.biome == 6 => "roller",
            "enl1" if self.biome == 1 => {
                let species = if d >= 2. && rng.f32() < (d / 30.).min(0.5) {
                    "scorp"
                } else if self.even {
                    "slime"
                } else {
                    "ant"
                };
                if rng.f32() < 0.25 { "rat" } else { species }
            }
            "enl1" => match self.enemy {
                2 | 7 if d >= 4. || self.enemy == 7 => {
                    if self.even {
                        "roller"
                    } else {
                        "msp"
                    }
                }
                0 | 5 | 6 if d >= 2. && rng.f32() < (d / 30.).min(0.5) => "scorp",
                0 | 5 | 6 => {
                    if self.even {
                        "slime"
                    } else {
                        "ant"
                    }
                }
                _ if d >= 2. && rng.f32() < (d / 30.).min(0.5) => "molerat",
                _ if rng.f32() < 0.6 => "tarakan",
                _ => "rat",
            },
            "enl2" => self.garrison(|chance, choices| {
                (rng.f32() < chance).then(|| match *choices {
                    [_, second] if !rng.bool() => second,
                    _ => choices[0],
                })
            }),
            "enf1" => match self.enemy {
                0 | 5 => "bloat",
                1 | 3 | 4 | 6 if d >= 3. => "vortex",
                2 if d >= 3. => "spritebot",
                7 | 9..=11 => "dron",
                _ => "",
            },
            "enc1" if matches!(self.biome, 4 | 6) => "turret4",
            "enc1" if self.biome == 1 && rng.f32() < 0.6 => "slime",
            "enc1" if matches!(self.enemy, 0 | 5 | 6) => "bloodwing",
            "enc1" => "turret0",
            "lov" => match self.enemy {
                0 if self.even => "slmine",
                0 => "mtrap",
                1 | 3 | 4 | 6 if self.even && d >= 10. && rng.f32() < 0.5 => "trigridge",
                1 | 3 | 4 | 6 if self.even && rng.f32() < 0.5 => "trigplate",
                1 | 3 | 4 | 6 if self.even => "trigcans",
                2 if self.biome == 2 && self.even => "triglaser",
                7 | 9 if self.even => "triglaser",
                _ => "mine",
            },
            _ => id,
        }
    }

    fn species(self, id: &str, fixed: Option<i16>, submerged: bool, rng: &mut Rng) -> String {
        let d = self.difficulty;
        let family = self.family(id, submerged, rng);
        match family {
            "roller" if fixed.unwrap_or(if self.biome == 6 { 2 } else { 1 }) == 2 => {
                "roller2".into()
            }
            "dron" => fixed.map_or_else(|| drone(self.enemy, rng).into(), |n| format!("dron{n}")),
            "bloodwing" if fixed.unwrap_or(if self.biome == 5 { 2 } else { 1 }) == 2 => {
                "bloodwing2".into()
            }
            "fish" if self.biome == 5 => format!("fish{}", fixed.unwrap_or(3)),
            "zombie" if self.biome == 5 => {
                let form = fixed.unwrap_or_else(|| canter_ghoul(d, rng));
                format!("zombie{form}")
            }
            "bloat" => {
                if let Some(index) = fixed {
                    format!("bloat{}", index.max(0))
                } else {
                    let forms = bloat_pool(d, self.biome);
                    forms[rng.i16(0..forms.len() as i16) as usize].into()
                }
            }
            "slime" => match fixed {
                Some(1 | 11) => "cryoslime",
                Some(2 | 12) => "pinkslime",
                None if self.biome == 5 => "pinkslime",
                _ => "slime",
            }
            .into(),
            "mine" => match fixed {
                Some(1) => "hmine",
                Some(2) => "mine",
                Some(3) => "plamine",
                Some(4) => "impmine",
                Some(5) => "zebmine",
                Some(6) => "balemine",
                Some(_) => "",
                None if self.biome == 4 => "plamine",
                None if self.biome == 2 && rng.f32() < (d / 20.).min(0.4) => "plamine",
                None if rng.f32() < (d / 20.).min(0.75) => "mine",
                None => "hmine",
            }
            .into(),
            _ => {
                let (prefix, forms) = self.variants(family);
                let Some(forms) = forms else {
                    return prefix.into();
                };
                let form = match (family, fixed) {
                    ("zebra", _) if *forms.end() == 5 && rng.f32() < 0.1 => 5,
                    ("zebra", _) => i16::from(rng.u8(1..=(*forms.end() as u8).min(4))),
                    (_, Some(form)) => form,
                    // Half the mercenary rolls at levels 15–18 use the first pair.
                    ("merc", _) if *forms.end() == 4 && rng.f32() <= 0.5 => rng.i16(1..=2),
                    _ => rng.i16(forms),
                };
                format!("{prefix}{form}")
            }
        }
    }
}

impl Object {
    pub(crate) fn shelf_transmitter(&self) -> bool {
        self.id == "transmitter" && self.actor.as_ref().is_some_and(|actor| actor.ai == "box")
    }
}

impl Population {
    pub(super) fn place_phoenixes(&self, room: &mut Room, seed: u64, total: &mut usize) {
        // The generated name contains the run and location. Keep this roll
        // independent of room links, residents, loot and optional trials.
        let mut rng = Rng::with_seed(seed ^ u64::from(crc32fast::hash(room.name.as_bytes())));
        let mut occupied = false;
        for &i in &self.perches {
            let support = &mut room.objects[i];
            // An explicit ph=1 bypasses both limits but counts against them
            // before Location.createObj considers the next random placement.
            if support.phoenix || !occupied && *total < 3 && rng.f32() < 0.02 {
                support.phoenix = true;
                occupied = true;
                *total += 1;
            }
        }
    }

    /// Location.createTransmitter uses the measured box top, before the
    /// completed template is reflected. A private roll per shelf keeps the
    /// rest of an expedition reproducible when a shelf is added or removed.
    fn add_transmitters(
        &self,
        room: &mut Room,
        encounters: &BTreeMap<String, Object>,
        difficulty: f32,
        seed: u64,
    ) {
        for &index in &self.transmitters {
            let shelf = &room.objects[index];
            let mut roll = Rng::with_seed(seed ^ u64::from(crc32fast::hash(shelf.code.as_bytes())));
            if !shelf.enabled || shelf.broken || roll.f32() < 0.5 {
                continue;
            }
            let template = &encounters["transmitter"];
            let [width, height] = template.size;
            let x = shelf.center[0];
            let feet = shelf.center[1] + shelf.size[1] * 0.5 + 1. / TILE;
            let y = feet + height * 0.5;
            if !room.device_fits(x, feet, template.size) {
                continue;
            }
            if room.objects.iter().any(|other| {
                other.id == template.id
                    && (other.center[0] - x).abs() * 2. < width + other.size[0]
                    && (other.center[1] - y).abs() * 2. < height + other.size[1]
            }) {
                continue;
            }
            let mut unit = template.clone();
            unit.code = format!("{}.transm", shelf.code);
            unit.center = [x, y];
            let actor = unit.actor.as_mut().expect("transmitter prototype");
            actor.ai = "box".into();
            actor.difficulty = difficulty;
            room.objects.push(unit);
        }
    }

    pub(super) fn habitat(
        &self,
        key: RoomKey,
        difficulty: f32,
        biome: u8,
        conf: u8,
        rng: &mut Rng,
    ) -> Habitat {
        let mut enemy = if biome == 0 && rng.f32() < 0.25 {
            1
        } else {
            self.enemy.unwrap_or_else(|| rng.u8(0..=2))
        };
        if biome == 1 {
            enemy = 0;
        } else if biome == 2 && enemy == 1 && rng.f32() < difficulty / 20. {
            enemy = 3;
        } else if biome == 3 {
            enemy = rng.u8(3..=5);
        } else if biome == 4 {
            enemy = 7;
        } else if biome == 5 {
            enemy = if rng.f32() < 0.3 { 5 } else { 8 };
        } else if biome == 6 {
            enemy = if rng.f32() > 0.3 { 9 } else { 10 };
        } else if biome == 11 {
            enemy = 11;
        }
        if difficulty > 12. && matches!(biome, 0 | 2 | 3) && rng.f32() < 0.1 {
            enemy = 6;
        }
        Habitat {
            enemy,
            biome,
            difficulty,
            even: (key[0] + key[1]) % 2 == 0,
            ranger_rank: if conf == 7 {
                3
            } else if key[1] == 0 {
                1
            } else {
                2
            },
        }
    }

    pub(super) fn apply(
        &self,
        room: &mut Room,
        encounters: &BTreeMap<String, Object>,
        habitat: Habitat,
        openings: &[u8; 22],
        mirror: bool,
        rng: &mut Rng,
    ) {
        let counts = habitat.counts(rng);
        let mut reserve = None;
        for gate in room
            .objects
            .iter_mut()
            .filter_map(|obj| obj.reinforcement.as_deref_mut())
        {
            gate.ranger_rank = habitat.ranger_rank;
            if gate.limit == 0 || matches!(habitat.biome, 3..=6 | 11) {
                gate.enemy = habitat.enemy;
                gate.difficulty = habitat.difficulty;
            }
            gate.biome = habitat.biome;
            if gate.limit == 0 {
                gate.limit =
                    *reserve.get_or_insert_with(|| gate.default_limit(&mut rng.clone().fork()));
            }
        }
        let dimensions = [room.columns, room.rows];
        let mut groups: [Vec<&Point>; 5] = Default::default();
        let mut place = |point: &Point, rng: &mut Rng| {
            // Location.createUnit only rolls ordinary transmitters. Named,
            // explicitly switched-on fixtures stay in the template.
            if point.id == "transm" && rng.f32() < 0.5 {
                return;
            }
            let submerged = room.tile(point.x, room.rows - point.y - 1).water;
            let id = habitat.species(&point.id, point.variant, submerged, rng);
            let disguised =
                id == "slmine" || point.id == "slime" && point.variant.is_some_and(|tr| tr >= 10);
            let key = match id.as_str() {
                "slmine" if habitat.biome == 5 => "pinkslime",
                "slmine" => "slime",
                key => key,
            };
            // Do not replace unsupported species or scripted ambush types
            // with ordinary residents.
            let Some(prototype) = encounters.get(key).filter(|_| point.dig <= 2) else {
                return;
            };
            let mut obj = prototype.clone();
            obj.code.clone_from(&point.code);
            let span = ((obj.size[0] * TILE - 1.) / TILE).floor() + 1.;
            // Location mirrors the marker before choosing a body. Here
            // Room::reflect runs afterwards, so anchor at its right edge.
            let offset = if mirror {
                f32::from(point.span) - span * 0.5
            } else {
                span * 0.5
            };
            obj.center = [
                point.x as f32 + offset,
                (room.rows - point.y - 1) as f32 + 1. / TILE + obj.size[1] * 0.5,
            ];
            obj.group.clone_from(&point.group);
            if let Some(actor) = &mut obj.actor {
                if point.facing != 0 {
                    actor.facing = point.facing;
                }
                actor.difficulty = habitat.difficulty;
                if key.starts_with("zombie") {
                    // UnitZombie rolls the digger trait at creation. Keep
                    // that roll independent of subsequent population draws.
                    let seed = rng.get_seed() ^ u64::from(crc32fast::hash(point.code.as_bytes()));
                    if point.dig == 2 {
                        let feet = bevy::math::Vec2::from(obj.center)
                            - bevy::math::Vec2::Y * obj.size[1] * 0.5;
                        if !room.supports_ambush(feet) {
                            return;
                        }
                        actor.ai = "listen".into();
                    } else if point.dig == 1 || digs(habitat.difficulty, seed) {
                        actor.ai = "dig".into();
                    }
                }
                if disguised {
                    // UnitSlime subtracts ten from tr to select the model.
                    // A floor trap starts motionless at 1% health.
                    actor.ai = "slmine".into();
                    obj.hp *= 0.01;
                }
                actor
                    .gear
                    .retain(|choice| choice.difficulty <= habitat.difficulty);
            }
            if let Some(device) = &mut obj.device {
                device.difficulty = habitat.difficulty;
                if habitat.enemy == 2 && device.faction == 2 {
                    device.faction = 4;
                }
                if let Some(linked) = companion(&obj, room, encounters, rng.get_seed()) {
                    obj.link_companion(&linked);
                    room.objects.push(linked);
                }
            }
            room.objects.push(obj);
        };
        for point in &self.points {
            if let Some(group) = GROUPS.iter().position(|&id| id == point.id) {
                if !point.at_opening(dimensions, openings, mirror) {
                    groups[group].push(point);
                }
            } else {
                place(point, rng);
            }
        }
        for (mut points, count) in groups.into_iter().zip(counts) {
            rng.shuffle(&mut points);
            for point in points.into_iter().take(count) {
                place(point, rng);
            }
        }
        self.add_transmitters(room, encounters, habitat.difficulty, rng.get_seed());
        // Mine.putLoc runs for both fixed placements and rolled encounters.
        if habitat.enemy == 2 {
            for obj in &mut room.objects {
                if obj.kind == Kind::Mine
                    && let Some(hazard) = &mut obj.hazard
                {
                    hazard.robot_mine = true;
                }
            }
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled Canterlot rooms"]
fn shelf_devices_are_rolled_once_per_box_with_seeded_terrain_clearance() {
    let books: BTreeMap<String, crate::room::expedition::Library> =
        crate::content::test_game().decode("libraries").unwrap();
    let book = &books["random_canter"];
    let mut rolled = false;
    let mut skipped = false;
    for template in book
        .templates
        .iter()
        .filter(|t| !t.population.transmitters.is_empty())
    {
        let mut room = template.room.clone();
        for &i in &template.population.transmitters {
            assert!(room.objects[i].body && room.objects[i].size[0] >= 1.);
        }
        let authored = room.objects.len();
        template
            .population
            .add_transmitters(&mut room, &book.encounters, 20., 17);
        let count = room.objects.len();
        rolled |= count != authored;
        skipped |= count - authored < template.population.transmitters.len();
        template
            .population
            .add_transmitters(&mut room, &book.encounters, 20., 17);
        assert_eq!(room.objects.len(), count);
        for receiver in &room.objects[authored..] {
            assert!(receiver.shelf_transmitter());
            assert!(template.population.transmitters.iter().any(|&index| {
                let shelf = &room.objects[index];
                shelf.center[0] == receiver.center[0]
                    && (shelf.center[1] + shelf.size[1] * 0.5 + 1. / TILE - receiver.center[1]
                        + receiver.size[1] * 0.5)
                        .abs()
                        < 1e-5
            }));
        }
    }
    assert!(rolled && skipped);
}

#[cfg(all(test, feature = "client"))]
#[test]
fn tower_resident_and_reinforcement_rolls_survive_save_validation() {
    let mut rng = Rng::with_seed(17);
    let mut groups = std::collections::BTreeSet::new();
    for _ in 0..128 {
        let area = Population::default().habitat([0, 4, 0], 15., 3, 3, &mut rng);
        groups.insert(area.enemy);
        let expected = match area.enemy {
            3 => "slaver",
            4 => "merc",
            5 => "alicorn",
            6 => "zebra",
            _ => panic!("unexpected tower population"),
        };
        assert_eq!(area.family("enl2", false, &mut rng), expected);
        if area.enemy == 5 {
            assert!((1..=4).contains(&area.counts(&mut rng)[1]));
            assert_eq!(area.family("enf1", false, &mut rng), "bloat");
            assert_eq!(area.family("enc1", false, &mut rng), "bloodwing");
        }
        for family in [expected, "enl2"] {
            let gate = super::Reinforcement {
                family: family.into(),
                limit: 1,
                tile_chance: 0.,
                enemy: area.enemy,
                ranger_rank: area.ranger_rank,
                biome: area.biome,
                difficulty: area.difficulty,
            };
            let id = gate.roll(&mut rng);
            assert!(id.starts_with(expected) && gate.accepts(&id, 0));
            assert!(!gate.accepts(&id, 1));
            assert!(!gate.accepts("merc5", 0));
        }
    }
    assert_eq!(groups, [3, 4, 5, 6].into());
}

impl Object {
    fn link_companion(&mut self, linked: &Object) {
        self.group.clone_from(&linked.group);
        let device = self.device.as_mut().unwrap();
        // UnitTrigger.setDamager replaces the laser's robot call with a
        // gun command when the ceiling has no room for a hidden mount.
        if device.kind == DeviceKind::Beam && !linked.is_turret() {
            device.kind = DeviceKind::ControlBeam;
        }
    }
}

/// UnitTrigger.putLoc supplies a weapon only when the author did not link one.
/// Consecutive explicit markers can share the same floor RNG state. Give each
/// its own roll without advancing the stream that selects later rooms.
fn companion(
    trigger: &Object,
    room: &Room,
    encounters: &BTreeMap<String, Object>,
    seed: u64,
) -> Option<Object> {
    let device = trigger.device.as_deref()?;
    let kind = device.kind;
    if !trigger.group.is_empty()
        || !matches!(
            kind,
            DeviceKind::Link | DeviceKind::Plate | DeviceKind::Beam
        )
    {
        return None;
    }
    let charge_roll =
        || Rng::with_seed(seed ^ u64::from(crc32fast::hash(trigger.code.as_bytes()))).f32();
    let x = trigger.center[0];
    let foot = trigger.center[1] - trigger.size[1] * 0.5;
    let terrain = |dx: i32, dy: i32| {
        let (i, j) = (x.floor() as i32 + dx, foot.floor() as i32 + dy);
        let tile = room.tile(i, j);
        ((0..room.columns).contains(&i) && (0..room.rows).contains(&j) && tile.door.is_none())
            .then_some(tile)
    };
    let place = |id: &str, dx: i32, dy: i32| {
        let prototype = encounters.get(id)?;
        let (x, feet) = (x + dx as f32, foot + dy as f32);
        room.device_fits(x, feet, prototype.size).then_some((
            prototype,
            dx,
            [x, feet + prototype.size[1] * 0.5],
        ))
    };

    // A shelf between a tripwire and its charge is a valid floor.
    let mut placement = None;
    if kind == DeviceKind::Link && charge_roll() < 0.25 && foot > 100. / TILE {
        placement = place("damexpl1", 0, -2);
    }
    if placement.is_none() && kind != DeviceKind::Plate {
        let id = if kind == DeviceKind::Beam {
            "turret0"
        } else {
            "damgren"
        };
        for dy in 1..=10 {
            let Some(above) = terrain(0, dy) else { break };
            if above.solid {
                if dy > 1 {
                    placement = place(id, 0, dy - 1);
                }
                break;
            }
            if kind == DeviceKind::Beam {
                placement = [-1, 1]
                    .into_iter()
                    .filter(|&dx| terrain(dx, dy).is_some_and(|t| t.solid))
                    .find_map(|dx| place(id, dx, dy - 1));
                if placement.is_some() {
                    break;
                }
            }
        }
    }
    let (prototype, dx, center) = placement.or_else(|| {
        (2..=10)
            .find_map(|step| {
                [-1, 1]
                    .into_iter()
                    .filter(|&side| terrain(side * step, 0).is_some_and(|t| t.solid))
                    .find_map(|side| place("damshot", side * (step - 1), 0))
            })
            .or_else(|| {
                let mut rng = Rng::with_seed(seed);
                let dx = rng.i32(3..=10) * if rng.bool() { 1 } else { -1 };
                place("damshot", dx, 0)
            })
    })?;
    let mut linked = prototype.clone();
    linked.center = center;
    if let Some(actor) = &mut linked.actor {
        actor.facing = -dx.signum() as i8;
        actor.difficulty = device.difficulty;
        if let Some(mount) = &mut actor.mount {
            // Folded turrets have no vision but still receive robot alarms.
            mount.concealment = 2;
        }
    }
    if let Some(effect) = &mut linked.device {
        effect.faction = device.faction;
        effect.difficulty = device.difficulty;
    }
    linked.group = format!("link-{}", trigger.code);
    linked.code = format!("{}-{}", trigger.code, linked.id);
    Some(linked)
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled Stable 88 templates"]
fn laser_trap_uses_the_ceiling_beside_a_sliding_door() {
    let books: BTreeMap<String, crate::room::expedition::Library> =
        crate::content::test_game().decode("libraries").unwrap();
    let book = &books["random_stable"];
    let corridor = book
        .templates
        .iter()
        .find(|t| t.name == "коридор3")
        .unwrap();
    let mut room = corridor.room.clone();
    let point = corridor
        .population
        .points
        .iter()
        .find(|p| p.id == "lov")
        .unwrap();
    let row = room.rows - 1 - point.y;
    let door = room.tile(point.x - 1, row).door_index().unwrap();
    let mut beam = book.encounters["triglaser"].clone();
    beam.center = [
        point.x as f32 + 0.5,
        row as f32 + 1. / TILE + beam.size[1] * 0.5,
    ];
    for open in [false, true] {
        room.set_door(door, open);
        let gun = companion(&beam, &room, &book.encounters, 0).unwrap();
        assert!(gun.is_turret());
        assert_eq!(gun.center[0], beam.center[0]);
        assert_eq!(gun.center[1].floor() as i32, row + 2);
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled ministry rooms and trap profiles"]
fn ungrouped_trigger_companions() {
    let lands: BTreeMap<String, Vec<u8>> = crate::content::test_game().decode("lands").unwrap();
    let mut ministry: Region = postcard::from_bytes(&lands["minst"]).unwrap();
    let mut room = ministry.rooms.remove(&[4, 2, 0]).unwrap();
    let mut wire = room
        .objects
        .iter()
        .find(|o| o.id == "trigridge")
        .unwrap()
        .clone();
    let profiles = &ministry.encounters;
    assert!(!wire.group.is_empty());
    assert_eq!(
        room.objects
            .iter()
            .filter(|o| o.group == wire.group)
            .count(),
        2
    );
    assert!(companion(&wire, &room, profiles, 0).is_none());

    wire.group.clear();
    let (seed, charge) = (0..64)
        .map(|seed| (seed, companion(&wire, &room, profiles, seed).unwrap()))
        .find(|(_, obj)| obj.terrain.is_some())
        .unwrap();
    let foot = |obj: &Object| obj.center[1] - obj.size[1] * 0.5;
    assert!((foot(&wire) - foot(&charge) - 2.).abs() < 1e-5);
    let tile = foot(&charge).floor() as i32 * room.columns + wire.center[0].floor() as i32;
    room.tiles[tile as usize].solid = true;
    let fallback = companion(&wire, &room, profiles, seed).unwrap();
    assert!(matches!(fallback.id.as_str(), "damgren" | "damshot"));

    let mut low = Room::test_grid(12, 4);
    let mut beam = profiles["triglaser"].clone();
    beam.center = [5.5, 1. + beam.size[1] * 0.5];
    low.tiles[2 * 12 + 5].solid = true;
    low.tiles[12 + 2].solid = true;
    low.objects.push(beam);
    low.prepare_fixed_placements([0; 3], profiles);
    assert_eq!(low.objects[1].id, "damshot");
    assert_eq!(
        low.objects[0].device.as_ref().unwrap().kind,
        DeviceKind::ControlBeam
    );
}

#[cfg(feature = "client")]
#[test]
fn alarm_reserve_uses_the_location_level_and_species() {
    let mut rng = Rng::with_seed(17);
    for (difficulty, band) in [(3., 1..=2), (4., 2..=3), (10., 2..=4), (18., 2..=4)] {
        for (biome, enemy) in [
            (0, 0),
            (1, 0),
            (2, 2),
            (2, 3),
            (3, 6),
            (4, 7),
            (5, 8),
            (6, 9),
            (6, 10),
            (6, 11),
            (10, 1),
        ] {
            let habitat = Habitat {
                enemy,
                biome,
                difficulty,
                even: true,
                ranger_rank: 1,
            };
            for _ in 0..64 {
                let gate = habitat.gate(&mut rng);
                assert!(band.contains(&gate.limit));
                let id = gate.roll(&mut rng);
                assert!(gate.accepts(&id, gate.limit - 1));
                assert!(!gate.accepts(&id, gate.limit));
            }
        }
    }
    let rare = Habitat {
        enemy: 5,
        biome: 3,
        difficulty: 9.,
        ranger_rank: 1,
        even: true,
    };
    assert_eq!(rare.gate(&mut rng).limit, 0);
}
