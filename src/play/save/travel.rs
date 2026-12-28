//! Travel is prepared off to the side. Keep the old expedition and all
//! its return points until the new rooms, entry and outgoing snapshot exist.
use super::*;
use crate::room::expedition::Run;

// Game.Encounter redirects the first trip until the encounter exit succeeds.
pub(super) fn encounter<'a>(mission: &'a str, journey: &Journey) -> &'a str {
    match mission {
        "random_canter" if !journey.triggers.contains("encounter_way") => "way",
        "random_encl" if !journey.triggers.contains("encounter_post") => "post",
        "stable_pi" => match journey.trigger_value("storm") {
            4 => "stable_pi_atk",
            5 => "stable_pi_surf",
            _ => mission,
        },
        _ => mission,
    }
}

impl Journey {
    pub(crate) fn at_destination(&self, mission: &str, current: &str) -> bool {
        mission == current || encounter(mission, self) == current
    }

    // Land.enterLand gives an explicit entrance priority for this trip only.
    pub(in crate::play) fn arrival_feet(&self, room: &Room, explicit: bool) -> Option<Vec2> {
        self.checkpoint
            .filter(|_| !explicit)
            .map(|(_, feet)| feet)
            .or_else(|| room.spawn_point())
            .filter(|&feet| room.contains_point(feet))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapTravel {
    Available,
    Unavailable,
    Finale,
}

impl Atlas {
    pub(crate) fn can_start(
        &self,
        mission: &str,
        current: &str,
        journey: &Journey,
        data: &PipData,
    ) -> bool {
        self.map_travel(mission, current, journey, data) == MapTravel::Available
    }

    /// Selecting a mission and actually starting it must agree. An initial
    /// encounter needs both its own map and the intended destination.
    pub(crate) fn map_travel(
        &self,
        mission: &str,
        current: &str,
        journey: &Journey,
        data: &PipData,
    ) -> MapTravel {
        let arrival = encounter(mission, journey);
        let Some(land) = data.destinations.iter().find(|land| land.id == mission) else {
            return MapTravel::Unavailable;
        };
        let unlocked = if journey.visited_land(mission) {
            land.revisit
        } else {
            journey.triggers.contains(&format!("openland_{mission}"))
        };
        if !unlocked
            || journey.boss_fight()
            || journey.at_destination(mission, current)
            || !self.includes(mission)
            || !self.includes(arrival)
        {
            return MapTravel::Unavailable;
        }
        // Game.checkTravel limits the world map only. Scripted transfers
        // to the ship and the epilogue do not select a map pin.
        let allowed = match journey.trigger_value("fin") {
            1 => matches!(land.finale, Some(0 | 1)),
            2 => matches!(land.finale, Some(0 | 2)),
            3 => land.finale == Some(2),
            _ => true,
        };
        if !allowed || current == "grave" {
            MapTravel::Finale
        } else {
            MapTravel::Available
        }
    }

    pub(crate) fn rune_target<'a>(
        &self,
        journey: &'a Journey,
        current: &str,
        bag: &Inventory,
        catalog: &Catalog,
    ) -> Result<(&'a str, crate::catalog::Id), &'static str> {
        if bag.alicorn() {
            return Err("info/alicornNot");
        }
        if journey.exit_blocked() {
            return Err("info/noUseCombat");
        }
        let base = journey.base.as_deref().ok_or("info/noReturnBase")?;
        if base == current || !self.includes(base) || journey.triggers.contains("noreturn") {
            return Err("info/noReturnHere");
        }
        let rune = catalog
            .find(crate::catalog::Kind::Item, "retr", 0)
            .filter(|&id| bag.quantity(id) > 0)
            .ok_or("info/noReturnHere")?;
        Ok((base, rune))
    }
}

impl LandEntry {
    fn refills_reserves(&self, base: bool) -> bool {
        match self {
            Self::WorldMap | Self::Checkpoint | Self::ReturnRune => true,
            Self::Transfer(_) | Self::Exit(_) | Self::Encounter { .. } => base,
            Self::NextFloor => false,
        }
    }

    /// Game.beginMission starts a fresh visit only for a non-base map pin.
    /// Checkpoints return to the same floor even after its exit is unlocked.
    fn new_stage(&self, previous: Option<&Run>, base: bool) -> Result<Option<u8>, &'static str> {
        match self {
            Self::WorldMap if !base => Ok(Some(previous.map_or(0, Run::unlocked_stage))),
            Self::WorldMap
            | Self::Transfer(_)
            | Self::Exit(_)
            | Self::Encounter { .. }
            | Self::Checkpoint => Ok(previous.is_none().then_some(0)),
            Self::ReturnRune => Ok(None),
            Self::NextFloor => previous
                .filter(|r| r.cleared)
                .map(|r| Some(r.unlocked_stage()))
                .ok_or("unfinished stage"),
        }
    }
}

#[test]
fn reserve_refills_follow_teleports_and_base_transfers_not_floor_changes() {
    for via in [
        LandEntry::WorldMap,
        LandEntry::Checkpoint,
        LandEntry::ReturnRune,
    ] {
        assert!(via.refills_reserves(false));
    }
    assert!(LandEntry::Transfer(None).refills_reserves(true));
    assert!(!LandEntry::Transfer(None).refills_reserves(false));
    assert!(!LandEntry::NextFloor.refills_reserves(true));
}

// Land.lootLimit follows the character's level on entry, independently
// of whether this region also scales its encounters.
pub(super) fn loot_level(level: u32, triggers: &std::collections::BTreeSet<String>) -> u32 {
    if triggers.contains("firstroom") {
        crate::progression::land_difficulty(level)
    } else {
        0
    }
}

impl Journey {
    fn enter_loot(&mut self, level: u32, revisit: bool, procedural: bool) {
        if !revisit {
            self.loot_level = loot_level(level, &self.triggers);
        }
        // Game.enterToCurLand sets this only *after* constructing the land.
        if revisit || procedural {
            self.triggers.insert("firstroom".into());
        }
    }
}

impl Session<'_, '_> {
    fn change_land(
        &mut self,
        commands: &mut Commands,
        mission: &str,
        via: LandEntry,
        residents: &mut journey::Residents,
    ) -> Result<(), String> {
        if via == LandEntry::WorldMap {
            if !self
                .atlas
                .can_start(mission, &self.room.region, &self.journey, &self.data)
            {
                return Err("mission unavailable".into());
            }
            if let Some(key) =
                self.actor
                    .2
                    .departure_error(mission, self.journey.base.as_deref(), || {
                        self.actor.1.mass(&self.catalog, &self.data)
                    })
            {
                return Err(key.into());
            }
        }
        // beginMission checks the selected pin before Encounter redirects it.
        let is_base = |name: &str| {
            self.data
                .destinations
                .iter()
                .find(|land| land.id == name)
                .map(|land| land.base)
        };
        let selected_base = is_base(mission);
        // The script is leaving the detour. Its flag is still pending, so
        // routing it through the first-visit check would send it back inside.
        let id = if matches!(via, LandEntry::Encounter { .. }) {
            mission
        } else {
            encounter(mission, &self.journey)
        };
        let arrival_base = if id == mission {
            selected_base
        } else {
            is_base(id)
        };
        let advance = via == LandEntry::NextFloor;
        if advance != (id == self.room.region) || advance && !self.atlas.1.contains_key(id) {
            return Err("invalid floor transition".into());
        }
        let entry = match via {
            LandEntry::Transfer(at) | LandEntry::Exit(at) => at,
            _ => None,
        };
        let fresh = if let Some(book) = self.atlas.1.get(id)
            && let Some(stage) =
                via.new_stage(self.journey.runs.get(id), selected_base == Some(true))?
        {
            // The first approach is consumed by rangerStory2, not merely
            // entering the area. A restored trip keeps the entrance it drew.
            let stage = if book.layout.conf == 4 {
                u8::from(self.journey.triggers.contains("mbase_visited"))
            } else {
                self.journey.stages.get(id).copied().unwrap_or(stage)
            };
            let run = book.start(self.actor.2.progress.level, stage);
            let plan = book.draw_trials(&run, &self.journey.triggers);
            Some((book, run, plan))
        } else {
            None
        };
        let mut region = if let Some((book, run, plan)) = &fresh {
            book.build_with_trials(run, plan)?
        } else {
            self.atlas
                .region(id, &self.journey.runs, self.journey.trial_plans.get(id))?
        }
        .for_campaign(self.actor.2.difficulty);
        let mut evacuation = self.journey.evacuation_snapshot()?;
        let old = if fresh.is_some() {
            None
        } else if evacuation.as_ref().is_some_and(|save| save.region == id) {
            evacuation.take()
        } else {
            self.journey.visited.get(id).cloned()
        };
        let revisit = old.is_some();
        let home = id == Journey::HOME;
        if self.journey.respawn_pending && !home {
            return Err("emergency return requires a base".into());
        }
        let (mut journey, mut room, mut vision, mut drops) = if let Some(mut old) = old {
            old.triggers.clone_from(&self.journey.triggers);
            old.resume_visit(region, &self.catalog, &self.data)?
        } else {
            region.scale_land(crate::progression::land_difficulty(
                self.actor.2.progress.level,
            ));
            let (mut journey, room) =
                Journey::enter_with_triggers(region, entry, &self.journey.triggers)?;
            journey.detect_metal(&room, &self.data, &self.actor.2);
            (journey, room, vision::Vision::default(), Vec::new())
        };
        if let Some(at) = entry {
            journey.arrive_at(at, &mut room, &mut drops)?;
        }
        let (player, down) = arrival(&journey, &room, entry.is_some())?;
        vision.enter(&room, journey.at, &player);
        let mut source = None;
        // The console gallery is a throwaway test session, never a map return point.
        let mut previous = if advance
            || self.room.region == crate::play::debug::QUEST_HALL && !self.journey.respawn_pending
        {
            None
        } else {
            let base =
                self.atlas
                    .baseline(&self.room.region, &self.journey, self.actor.2.difficulty)?;
            let snapshot = self.capture_against(&base, Some(&self.vision))?;
            if self.journey.respawn_pending {
                source = Some(base);
            }
            Some(snapshot)
        };
        // CheckPoint.teleport consumes a non-base return only under hardInv.
        // Change the outgoing snapshot once arrival is known to be possible.
        if via == LandEntry::Checkpoint
            && self.actor.2.progress.rules.limited_weight
            && self.journey.runs.contains_key(&self.room.region)
            && let Some(past) = &mut previous
        {
            past.spend_return()?;
        }
        // Only spend the rune after both the destination and the departing
        // room's snapshot have been validated. It never spends a checkpoint.
        if via == LandEntry::ReturnRune {
            let (target, rune) = self.atlas.rune_target(
                &self.journey,
                &self.room.region,
                &self.actor.1,
                &self.catalog,
            )?;
            if id != target || !self.actor.1.consume_one(rune) {
                return Err("invalid rune destination".into());
            }
        }
        // Every fallible step is complete. Publish exit rewards together with
        // the destination so a refused transfer cannot clear the source land.
        let (_, bag, stats, _) = &mut *self.actor;
        self.journey.claim_trial(
            &self.room,
            self.drops.iter().map(|(_, d)| d),
            (&self.catalog, &self.data, &mut self.rolls),
            (bag, stats),
            self.real.elapsed(),
            commands,
            player.feet,
        );
        let restocked = advance
            && self
                .journey
                .restock(&self.room, &self.catalog, &self.data, bag, stats);
        journey.visited = std::mem::take(&mut self.journey.visited);
        if let Some(save) = evacuation {
            journey.visited.insert(save.region.clone(), save);
        }
        let replaced = journey.visited.remove(id).is_some();
        let discarded = previous.is_none() || replaced && fresh.is_some();
        if let Some(mut past) = previous {
            past.clear_campaign_flags();
            journey.visited.insert(past.region.clone(), past);
        }
        journey.stages = std::mem::take(&mut self.journey.stages);
        journey.runs = std::mem::take(&mut self.journey.runs);
        journey.trial_plans = std::mem::take(&mut self.journey.trial_plans);
        journey.vendors = std::mem::take(&mut self.journey.vendors);
        journey.triggers = std::mem::take(&mut self.journey.triggers);
        if let LandEntry::Encounter { flag, .. } = &via {
            journey.set_trigger(flag, "1");
        }
        if matches!(
            via,
            LandEntry::Exit(_) | LandEntry::Encounter { passed: true, .. }
        ) {
            journey
                .triggers
                .insert(format!("passed_{}", self.room.region));
        }
        journey.enter_loot(self.actor.2.progress.level, revisit, fresh.is_some());
        if let Some((_, run, plan)) = fresh {
            journey.stages.remove(id);
            journey.runs.insert(id.into(), run);
            if self.atlas.random_floor(id) {
                journey.trial_plans.insert(id.into(), plan);
            }
            journey.reset_floor_stock(id);
        }
        journey.base = self.journey.base.take();
        journey.expedition = self.journey.expedition.take();
        if home {
            journey.reach_home();
            self.actor.2.medical = true;
        } else if arrival_base == Some(false) {
            // An evacuation from the outpost resumes there until its exit fires.
            journey.expedition = Some(id.into());
        } else if selected_base == Some(false) {
            journey.expedition = Some(mission.into());
        }
        journey.objectives = std::mem::take(&mut self.journey.objectives);
        journey.notes = std::mem::take(&mut self.journey.notes);
        journey.defeats = std::mem::take(&mut self.journey.defeats);
        if discarded {
            // Only unclaimed rolls on the abandoned instance lose their slots.
            journey.restore_loot_limits(&self.data, &mut drops);
        } else {
            journey.book_drops = std::mem::take(&mut self.journey.book_drops);
        }

        // Arrival creates a fresh Player with full stamina.
        let base = room.base || home || arrival_base == Some(true);
        let refill = via.refills_reserves(base) && source.is_none();
        if refill {
            let (_, bag, stats, _) = &mut *self.actor;
            stats.replenish_for_travel(bag, &self.catalog, &self.data);
        }
        self.actor.1.reset_action();
        // Game.enterToCurLand removes temporary wings on a land transfer.
        // Ordinary room crossings within the tower keep the timer running.
        let lost_flight = self.actor.2.remove_effect(&self.data, "potion_fly");
        self.actor.2.enter_room();
        // A clinic evacuation is still in the defeat blackout. Restore AP
        // at resurrection, not at the preceding land transfer.
        if refill {
            residents.sats.refill_for_transition(&self.actor.2);
        } else {
            residents.sats.enter_room();
        }
        let center = player.feet + Vec2::Y * room.player.height * 0.5;
        commands.entity(self.actor.0).insert((
            Position(center),
            Collider::rectangle(room.player.width, room.player.height),
            player,
        ));
        let mut story = StoryState::arrived(
            self.story.hud_after_scene(),
            &room.region,
            down,
            journey.floor(id),
        );
        if let Some(base) = source {
            journey.evacuate(
                &mut self.journey,
                &self.room,
                residents,
                &mut self.drops,
                base,
                self.vision.take_for_departure(),
            );
            // Preserve the original blackout and resurrection clock. Loading
            // a slot instead always starts from a fresh StoryState.
            story.defeat = self.story.defeat;
        }
        self.install_world(commands, (journey, room, vision, drops), story);
        if lost_flight {
            Focus::queue_effect_end(commands, "potion_fly", false, center);
        }
        if restocked {
            commands.queue(|world: &mut World| {
                world.resource_mut::<Focus>().notify("info/refill");
            });
        }
        Ok(())
    }
}

pub(super) fn arrival(
    journey: &Journey,
    room: &Room,
    explicit: bool,
) -> Result<(Player, bool), &'static str> {
    let feet = journey
        .arrival_feet(room, explicit)
        .ok_or("no return point")?;
    let mut player = Player::new(feet);
    // Land.setGGToSpawnPoint also gives an entrance a small forward step.
    player.velocity.x = 3. * SPEED_UNIT;
    // Place the area title opposite a high entrance (Game.enterToCurLand).
    let title_below = (room.rows as f32 - feet.y) * TILE < 300.;
    Ok((player, title_below))
}

#[test]
fn an_explicit_entrance_cannot_borrow_the_checkpoint() {
    let room = crate::creature::tests::arena();
    let feet = vec2(3., 1.);
    let mut journey = Journey::default();
    journey.checkpoint = Some((journey.at, feet));
    assert!(arrival(&journey, &room, true).is_err());
    assert_eq!(arrival(&journey, &room, false).unwrap().0.feet, feet);
}

pub(super) fn departed(
    journey: Res<Journey>,
    story: Res<StoryState>,
    screen: Option<Res<LoadScreen>>,
) -> bool {
    journey.travel.is_some()
        && (journey.respawn_pending || (story.departed() && screen.is_none_or(|s| s.ready)))
}

pub(super) fn travel(
    mut session: Session,
    mut commands: Commands,
    mut residents: journey::Residents,
) {
    let Some((id, via)) = session.journey.travel.take() else {
        return;
    };
    if let Err(error) = session.change_land(&mut commands, &id, via, &mut residents) {
        recovery::travel_failed(format_args!("Unable to enter {id}: {error}"));
        if !session.journey.respawn_pending {
            *session.story = StoryState::loaded(session.story.hud_after_scene());
        }
    }
}

#[test]
#[ignore = "requires the compiled camp and inventory"]
fn an_exit_marks_its_source_only_after_successful_arrival() {
    use crate::room::Effect;
    use bevy::ecs::system::RunSystemOnce;

    let (mut world, ..) = strike::mortal_target();
    world.init_resource::<Time<Real>>();
    world.init_resource::<Language>();
    world.init_resource::<StoryState>();
    world.init_resource::<Messages<StoryRequest>>();
    world.init_resource::<Messages<StoryCommand>>();
    world.init_resource::<Messages<quests::Change>>();
    world.init_resource::<Messages<Loaded>>();
    journey::init_transfer(&mut world);
    world.init_resource::<crate::input::Pending>();
    world.init_resource::<Controls>();
    let source = crate::play::debug::QUEST_HALL;
    let target = Journey::HOME;
    let flag = format!("passed_{source}");
    world.resource_mut::<Room>().region = source.into();
    world.resource_mut::<Room>().objects[0].actions =
        vec![Effect::GoToLand(target.into(), None), Effect::Passed];
    world.insert_resource(Atlas(
        BTreeMap::from([(target.into(), Vec::new())]),
        default(),
    ));
    let depart = |world: &mut World| {
        world.write_message(Trigger::Use(0));
        world.run_system_once(events::resolve).unwrap();
        let journey = world.resource::<Journey>();
        assert!(matches!(journey.travel, Some((_, LandEntry::Exit(None)))));
        assert!(!journey.triggers.contains(&flag));
        world.run_system_once(travel).unwrap();
    };
    depart(&mut world);
    assert_eq!(world.resource::<Room>().region, source);
    assert!(!world.resource::<Journey>().triggers.contains(&flag));

    let game = crate::content::test_game();
    world.insert_resource(read_regions(game).unwrap().0);
    depart(&mut world);
    assert_eq!(world.resource::<Room>().region, target);
    assert!(world.resource::<Journey>().triggers.contains(&flag));
}

#[test]
fn limited_drops_use_the_first_visit_not_the_latest_character_or_floor_level() {
    let mut land = Journey::default();
    land.enter_loot(4, false, false);
    assert_eq!(land.loot_level, 0);
    land.enter_loot(7, false, true);
    assert_eq!(land.loot_level, 0);
    land.enter_loot(20, false, false);
    assert_eq!(land.loot_level, 19);
    land.enter_loot(100, true, false);
    assert_eq!(land.loot_level, 19);
    for (level, expected) in [(1, 1), (29, 28), (30, 29), (31, 29), (100, 29)] {
        land.enter_loot(level, false, false);
        assert_eq!(land.loot_level, expected);
    }
}

#[test]
fn first_trips_detour_until_the_encounter_exit_succeeds() {
    let mut journey = Journey::default();
    assert_eq!(encounter("random_canter", &journey), "way");
    assert_eq!(encounter("covert", &journey), "covert");
    assert!(!journey.triggers.contains("encounter_way"));
    journey.triggers.insert("encounter_way".into());
    assert_eq!(encounter("random_canter", &journey), "random_canter");
    assert_eq!(encounter("random_encl", &journey), "post");
    assert!(!journey.triggers.contains("encounter_post"));
    journey.triggers.insert("encounter_post".into());
    assert_eq!(encounter("random_encl", &journey), "random_encl");

    // The same map pin changes its arrival with the main quest.
    for (flag, expected) in [
        ("storm", "stable_pi"),
        ("storm=3", "stable_pi"),
        ("storm=4", "stable_pi_atk"),
        ("storm=5", "stable_pi_surf"),
    ] {
        journey.triggers.insert(flag.into());
        assert_eq!(encounter("stable_pi", &journey), expected);
        journey.triggers.remove(flag);
    }
    assert_eq!(encounter("stable_pi", &journey), "stable_pi");
    assert_eq!(encounter("comm", &journey), "comm");
}

#[test]
fn only_non_base_map_pins_restart_a_visit() {
    use LandEntry::*;
    let mut run = Run {
        seed: 17,
        stage: 2,
        difficulty: 7.,
        cleared: false,
        entrance: None,
    };
    assert_eq!(WorldMap.new_stage(None, true), Ok(Some(0)));
    assert_eq!(WorldMap.new_stage(Some(&run), true), Ok(None));
    assert_eq!(WorldMap.new_stage(Some(&run), false), Ok(Some(2)));
    assert!(NextFloor.new_stage(Some(&run), false).is_err());
    run.cleared = true;
    assert_eq!(Checkpoint.new_stage(Some(&run), false), Ok(None));
    assert_eq!(ReturnRune.new_stage(Some(&run), true), Ok(None));
    assert_eq!(WorldMap.new_stage(Some(&run), false), Ok(Some(3)));
    assert_eq!(NextFloor.new_stage(Some(&run), false), Ok(Some(3)));
}

#[test]
#[ignore = "requires the compiled campaign atlas"]
fn travel_checks_the_real_first_encounter_and_rune_availability() {
    let (_, catalog, data, mut atlas) = debug::staged_data();
    let mut journey = Journey::default();
    journey.reach_home();
    let mission = "random_canter";
    assert!(journey.at_destination(mission, mission));
    assert!(journey.at_destination(mission, "way"));
    assert!(!journey.at_destination(mission, Journey::HOME));
    assert_eq!(
        atlas.map_travel(mission, Journey::HOME, &journey, &data),
        MapTravel::Unavailable
    );
    journey.triggers.insert(format!("openland_{mission}"));
    assert!(atlas.can_start(mission, Journey::HOME, &journey, &data));
    assert_eq!(
        atlas.map_travel(mission, mission, &journey, &data),
        MapTravel::Unavailable
    );
    atlas.0.remove("way").unwrap();
    assert!(!atlas.can_start(mission, Journey::HOME, &journey, &data));
    journey.triggers.insert("encounter_way".into());
    assert!(atlas.can_start(mission, Journey::HOME, &journey, &data));
    assert_eq!(
        atlas.map_travel(mission, "grave", &journey, &data),
        MapTravel::Finale
    );

    let mut bag = Inventory::default();
    let rune = catalog.find(crate::catalog::Kind::Item, "retr", 0).unwrap();
    assert_eq!(
        atlas.rune_target(&journey, mission, &bag, &catalog),
        Err("info/noReturnHere")
    );
    bag.add_stack(rune, 1);
    assert_eq!(
        atlas.rune_target(&journey, mission, &bag, &catalog),
        Ok((Journey::HOME, rune))
    );
    assert_eq!(
        atlas.rune_target(&journey, Journey::HOME, &bag, &catalog),
        Err("info/noReturnHere")
    );
    journey.triggers.insert("noreturn".into());
    assert_eq!(
        atlas.rune_target(&journey, mission, &bag, &catalog),
        Err("info/noReturnHere")
    );
    journey.triggers.remove("noreturn");
    journey.base = None;
    assert_eq!(
        atlas.rune_target(&journey, mission, &bag, &catalog),
        Err("info/noReturnBase")
    );
    journey.spotted(None);
    assert_eq!(
        atlas.rune_target(&journey, mission, &bag, &catalog),
        Err("info/noUseCombat")
    );
    bag.set_alicorn(&catalog, true);
    assert_eq!(
        atlas.rune_target(&journey, mission, &bag, &catalog),
        Err("info/alicornNot")
    );
    assert_eq!(bag.quantity(rune), 1);
}

#[test]
#[ignore = "requires the compiled factory and inventory"]
fn checkpoint_returns_and_depleted_doorway_reserves_survive_reentry() {
    let book = &crate::content::LIBRARIES["random_plant"];
    let (catalog, data) = crate::content::test_game().test_inventory();
    let run = Run {
        seed: 17,
        ..book.start(1, 0)
    };
    let make = |difficulty| book.build(&run).unwrap().for_campaign(difficulty);
    let points = |region: Region| -> Vec<_> {
        region
            .rooms
            .into_iter()
            .filter(|(key, _)| key[2] == 0)
            .flat_map(|(_, room)| room.objects)
            .filter(|o| o.kind == Kind::Checkpoint)
            .map(|o| o.teleporter)
            .collect()
    };
    assert!(points(make(1)).iter().all(|&on| on));
    assert_eq!(points(make(2)), points(make(2)));
    assert_eq!(points(make(3)).iter().filter(|&&on| on).count(), 1);

    let (mut journey, room) = Journey::enter(make(2), None).unwrap();
    let index = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Checkpoint)
        .unwrap();
    let point = &room.objects[index];
    let feet = point.checkpoint_feet();
    journey.reach_home();
    assert!(point.opened && point.offers_action(&journey));
    assert_eq!(journey.checkpoint, Some((journey.at, feet)));
    assert_eq!(point.checkpoint_destination(&journey), Some("rbl"));
    journey.triggers.insert("noreturn".into());
    assert!(point.checkpoint_destination(&journey).is_none());
    journey.triggers.remove("noreturn");

    let (&key, _) = journey
        .region
        .rooms
        .iter()
        .find(|(_, r)| r.objects.iter().any(|o| o.reinforcement.is_some()))
        .unwrap();
    let mut area = journey.region.rooms.remove(&key).unwrap();
    let gates: Vec<_> = area
        .objects
        .iter()
        .filter(|o| o.reinforcement.is_some())
        .collect();
    let quota = gates[0].reinforcement.as_ref().unwrap().limit;
    assert!((1..=2).contains(&quota));
    assert!(gates.iter().all(|o| {
        o.reinforcement.as_ref().unwrap().limit == quota
            && (o.center[0] == 1. || o.center[0] == (area.columns - 1) as f32)
    }));
    let mut rng = fastrand::Rng::with_seed(17);
    let mut world = World::new();
    for _ in 0..quota {
        assert!(spawn_reinforcement(
            &mut area,
            &mut journey,
            &mut world.commands(),
            &mut rng,
            crate::play::ReserveCall::Alarm,
        ));
    }
    let defeated = area.objects.last_mut().unwrap();
    defeated.hp = 0.;
    let code = defeated.code.clone();
    journey.region.rooms.insert(key, area);
    let mut save =
        JourneySave::snapshot_on_entry(&make(2), &journey, &room, &vision::Vision::default())
            .unwrap();
    save.spend_return().unwrap();
    let (mut restored, active, ..) = save.restore(make(2), &catalog, &data).unwrap();
    restored.base = Some("rbl".into());
    assert_eq!(restored.checkpoint, Some((journey.at, feet)));
    assert!(
        active.objects[index]
            .checkpoint_destination(&restored)
            .is_none()
    );
    let mut area = restored.region.rooms.remove(&key).unwrap();
    assert!(area.objects.iter().any(|o| o.code == code && o.hp == 0.));
    assert!(!spawn_reinforcement(
        &mut area,
        &mut restored,
        &mut world.commands(),
        &mut rng,
        crate::play::ReserveCall::Alarm,
    ));
}
