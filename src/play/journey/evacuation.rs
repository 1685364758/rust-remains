//! Clinic transfers have no shared coordinates or sight lines. Keep the
//! departing region only while its physical aftermath is still running.
use super::*;
use crate::play::vision::Vision;

pub(super) struct Evacuation {
    land: Journey,
    base: Region,
    sight: Vision,
}

impl Evacuation {
    pub(super) fn rescale(&mut self, campaign: i8, data: &crate::creature::CreatureData) {
        self.land.rescale_rooms(campaign, data);
    }

    fn snapshot(&self) -> Result<JourneySave, &'static str> {
        let mut save = JourneySave::snapshot_dormant(&self.base, &self.land, &self.sight)?;
        save.clear_campaign_flags();
        Ok(save)
    }
}

impl Journey {
    pub(crate) fn evacuated_room(&mut self, key: RoomKey) -> Option<&mut Journey> {
        let old = &mut self.evacuation.as_mut()?.land;
        old.schedule.contains(key).then_some(old)
    }

    pub(in crate::play) fn evacuate(
        &mut self,
        source: &mut Journey,
        current: &Room,
        residents: &mut Residents,
        drops: &mut loot::FloorItems,
        base: Region,
        sight: Vision,
    ) {
        // No new scene is published until the destination and the ordinary
        // rollback snapshot have both passed validation.
        let mut land = std::mem::take(source);
        let mut room = current.clone();
        park(&mut land, &mut room, residents, drops, None, &[]);
        for cache in land.rooms.values_mut() {
            cache.stop_pursuits();
        }
        if let Some(run) = self.campaign.runs.get(&room.region) {
            land.campaign.runs.insert(room.region.clone(), run.clone());
        }
        land.region.rooms.insert(land.scene.at, room);
        land.schedule.touch(land.scene.at);
        self.evacuation = Some(Box::new(Evacuation { land, base, sight }));
    }

    pub(super) fn step_evacuation(
        &mut self,
        slots: usize,
        mut simulate: impl FnMut(&mut Journey, &scheduler::Batch),
    ) {
        let Some(old) = self.evacuation.as_deref_mut() else {
            return;
        };
        let land = &mut old.land;
        // If neither snapshot was usable, retain the source for diagnostics
        // and fail subsequent saves explicitly. Do not retry every fixed tick.
        if !land.schedule.active() && !land.traffic.pending() {
            return;
        }
        let batch = land.schedule.select(None, slots);
        // A delayed blast can both cancel a first-sighting line and roll
        // limited loot. Both changes belong to the current campaign.
        std::mem::swap(&mut land.campaign.triggers, &mut self.campaign.triggers);
        std::mem::swap(&mut land.campaign.book_drops, &mut self.campaign.book_drops);
        simulate(land, &batch);
        std::mem::swap(&mut land.campaign.book_drops, &mut self.campaign.book_drops);
        std::mem::swap(&mut land.campaign.triggers, &mut self.campaign.triggers);
        if !land.schedule.active() && !land.traffic.pending() {
            match self.evacuation_snapshot() {
                Ok(Some(save)) => {
                    self.campaign.visited.insert(save.region.clone(), save);
                }
                Ok(None) => {}
                Err(reason) => {
                    error!("Missing evacuation rollback: {reason}");
                    return;
                }
            }
            self.evacuation = None;
        }
    }

    /// Saving and leaving the clinic both use the latest valid state. Preparing
    /// a transfer must not stop the simulation if its destination fails to load.
    pub(in crate::play) fn evacuation_snapshot(&self) -> Result<Option<JourneySave>, &'static str> {
        let Some(old) = self.evacuation.as_deref() else {
            return Ok(None);
        };
        let id = &old.land.region_id;
        let can_revert = self
            .campaign
            .visited
            .get(id)
            .is_some_and(|saved| &saved.region == id);
        match old.snapshot() {
            Ok(save) => Ok(Some(save)),
            Err(reason) if can_revert => {
                crate::play::save::recovery::warn(format_args!(
                    "Keeping the validated evacuation snapshot for {id}: {reason}"
                ));
                Ok(None)
            }
            Err(reason) => Err(reason),
        }
    }

    pub(in crate::play) fn saved_visits(
        &self,
        keep: impl Fn(&str) -> bool,
    ) -> Result<BTreeMap<String, JourneySave>, &'static str> {
        let mut visits = BTreeMap::new();
        if self
            .evacuation
            .as_ref()
            .is_some_and(|old| keep(&old.land.region_id))
            && let Some(save) = self.evacuation_snapshot()?
        {
            visits.insert(save.region.clone(), save);
        }
        for (id, saved) in &self.campaign.visited {
            if keep(id) {
                visits.entry(id.clone()).or_insert_with(|| saved.clone());
            }
        }
        Ok(visits)
    }
}

#[cfg(test)]
fn evacuated_field() -> Evacuation {
    let mut room = crate::creature::tests::arena();
    room.region = "field".into();
    let mut old = Evacuation {
        land: Journey {
            region_id: room.region.clone(),
            ..default()
        },
        base: Region::default(),
        sight: Vision::default(),
    };
    old.base.rooms.insert([0; 3], room.clone());
    old.land.region.rooms.insert([0; 3], room);
    old.land.schedule.touch([0; 3]);
    old
}

#[test]
fn a_delayed_alarm_belongs_to_the_campaign_after_evacuation() {
    let mut clinic = Journey {
        evacuation: Some(Box::new(evacuated_field())),
        ..default()
    };
    clinic.reach_home();
    clinic.step_evacuation(1, |field, _| {
        field.campaign.triggers.insert("first_sighting".into());
    });
    assert!(clinic.campaign.triggers.contains("first_sighting"));
    let visits = clinic.saved_visits(|_| true).unwrap();
    assert!(visits["field"].triggers.is_empty());
    clinic.step_evacuation(0, |_, _| {});
    assert!(clinic.campaign.triggers.contains("rbl_visited"));
    assert!(clinic.campaign.triggers.contains("first_sighting"));
}

#[test]
fn evacuation_falls_back_only_to_the_same_land_and_keeps_running_during_save() {
    let mut old = evacuated_field();
    let fallback = old.snapshot().unwrap();
    old.land.region.rooms.clear();
    let mut clinic = Journey {
        evacuation: Some(Box::new(old)),
        ..default()
    };
    assert!(clinic.saved_visits(|_| false).unwrap().is_empty());
    assert!(clinic.saved_visits(|_| true).is_err());
    clinic
        .campaign
        .visited
        .insert(fallback.region.clone(), fallback);
    assert!(clinic.saved_visits(|_| true).unwrap().contains_key("field"));
    assert!(clinic.evacuation.is_some());
    clinic.step_evacuation(0, |_, _| {});
    assert!(clinic.evacuation.is_none());
    assert!(clinic.campaign.visited.contains_key("field"));
}

#[test]
#[ignore = "uses staged weapon profiles"]
fn evacuated_gun_hits_its_own_switch_even_at_the_clinic_coordinates() {
    let region: Region = crate::content::test_game().decode("region").unwrap();
    let mut gun = region.encounters["damshot"].clone();
    gun.center = [1.5, 2.];
    gun.enabled = true;
    let actor = gun.actor.as_mut().unwrap();
    actor.facing = 1;
    actor.equipped = Some(
        actor
            .gear
            .iter()
            .find(|g| g.item.id == "assr")
            .unwrap()
            .item
            .clone(),
    );
    assert!(devices::trigger_payload(&mut gun));
    let mut switch = region.encounters["mine"].clone();
    switch.kind = Kind::Button;
    switch.enabled = true;
    switch.hp = 0.;
    switch.center = [5.5, 2.];
    switch.size = [1., 2.];
    switch.impact = Some(crate::room::ImpactSwitch { damage_type: None });
    let mut room = crate::creature::tests::arena();
    room.objects = vec![gun, switch];
    let mut land = Journey::default();
    land.region.rooms.insert(land.scene.at, room);
    land.wake_room(land.scene.at);
    let clinic = Journey {
        evacuation: Some(Box::new(Evacuation {
            land,
            base: default(),
            sight: default(),
        })),
        ..default()
    };
    let (mut app, avatar, hp) = offscreen::gunfire_world(clinic);
    let world = app.world_mut();
    for _ in 0..crate::SIMULATION_HZ {
        world.run_schedule(FixedPostUpdate);
    }
    let old = &world
        .resource::<Journey>()
        .evacuation
        .as_ref()
        .unwrap()
        .land;
    assert!(
        old.rooms[&old.scene.at]
            .motion
            .pending
            .iter()
            .any(|e| matches!(e, Trigger::Use(1, _)))
    );
    assert_eq!(world.get::<Vitals>(avatar).unwrap().health, hp);
    assert!(world.resource::<Messages<SpatialCue>>().is_empty());
    assert!(
        world
            .resource::<Messages<crate::pulse::PulseFx>>()
            .is_empty()
    );
}

#[test]
#[ignore = "uses staged hazard and character data"]
fn the_clinic_cannot_see_or_hear_a_fuse_at_the_same_coordinates() {
    use bevy::ecs::system::RunSystemOnce;
    let (mut world, _, entity, _) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    room.region = "random_plant".into();
    let mut mine = crate::content::test_game()
        .decode::<Region>("region")
        .unwrap()
        .encounters
        .into_values()
        .find(|o| o.kind == Kind::Mine)
        .unwrap();
    mine.code = "test_mine".into();
    mine.center = [3.5, 1.5];
    mine.enabled = true;
    mine.hp = 1.;
    mine.hazard.as_mut().unwrap().delay = 1.;
    mine.arm_countdown();
    room.objects = vec![mine];
    let mut base = Region::default();
    base.rooms.insert([0; 3], room.clone());
    init_transfer(&mut world);
    world
        .entity_mut(entity)
        .insert((Position(vec2(3.5, 1.5)), hazards::Clock::default()));
    let mut field = Journey {
        respawn_pending: true,
        ..default()
    };
    let mut clinic = Journey::default();
    world
        .run_system_once(
            move |mut residents: Residents, mut drops: loot::FloorItems, mut commands: Commands| {
                clinic.evacuate(
                    &mut field,
                    &room,
                    &mut residents,
                    &mut drops,
                    std::mem::take(&mut base),
                    default(),
                );
                commands.insert_resource(std::mem::take(&mut clinic));
                commands.entity(entity).despawn();
            },
        )
        .unwrap();
    let mut sim = offscreen::test_schedule(&mut world);
    let hp = world.resource::<Room>().objects[0].hp;
    for _ in 0..4 {
        sim.run(&mut world);
    }
    let old = world.resource::<Journey>().evacuation.as_ref().unwrap();
    assert!(!old.land.region.rooms[&[0; 3]].objects[0].broken);
    old.snapshot().unwrap();
    sim.run(&mut world);
    let history = world.resource::<Journey>();
    if let Some(old) = history.evacuation.as_ref() {
        assert!(old.land.region.rooms[&[0; 3]].objects[0].broken);
    }
    assert!(
        history
            .saved_visits(|_| true)
            .unwrap()
            .contains_key("random_plant")
    );
    assert_eq!(world.resource::<Room>().objects[0].hp, hp);
    assert!(world.resource::<Messages<Cue>>().is_empty());
    assert!(world.resource::<Messages<SpatialCue>>().is_empty());
    assert!(world.resource::<Messages<CameraImpulse>>().is_empty());
}
