//! Apply a difficulty card once, even while the Pip-Buck pauses simulation.
//! Archived regions store fractions and pick up the new scale on restore.
use super::*;
use crate::creature::{CreatureData, HealthScale};

impl SleepingCreature {
    pub(super) fn rescale(&mut self, obj: &Object, scale: HealthScale, data: &CreatureData) {
        self.health.0 = scale.apply(self.health.0);
        if let Some(subject) = &mut self.exposure {
            subject.rescale(scale);
        }
        self.brain.rescale(obj, &data.entries[&obj.id].stats, scale);
    }
}

impl Journey {
    pub(super) fn rescale_rooms(&mut self, campaign: i8, data: &CreatureData) {
        for prototype in self.region.encounters.values_mut() {
            if let Some(actor) = &mut prototype.actor {
                actor.campaign = campaign;
            }
        }
        for (key, room) in &mut self.region.rooms {
            let mut cache = self.rooms.get_mut(key);
            let mut bosses = self.bosses.get_mut(key);
            for (index, obj) in room.objects.iter_mut().enumerate() {
                let Some(scale) = obj.change_difficulty(campaign) else {
                    continue;
                };
                if let Some(rest) = cache.as_deref_mut() {
                    if let Some(unit) = rest.creatures.get_mut(&index) {
                        unit.rescale(obj, scale, data);
                    }
                    if let Some(gun) = rest.turrets.get_mut(&index) {
                        gun.mount.rescale(obj, &room.name, scale);
                    }
                }
                if let Some(unit) = bosses
                    .as_deref_mut()
                    .and_then(|units| units.get_mut(&index))
                {
                    unit.rescale(obj, scale, data);
                }
            }
        }
        self.traffic.rescale(campaign, data);
        if let Some(away) = &mut self.evacuation {
            away.rescale(campaign, data);
        }
    }
}

pub(crate) fn rescale_difficulty(world: &mut World) {
    let difficulty = world
        .query_filtered::<&Vitals, Without<crate::RemotePlayer>>()
        .single(world)
        .unwrap()
        .difficulty;
    // Update each live body before its room definition is rescaled as part
    // of the land. Otherwise change_difficulty sees an already updated actor.
    let apply = |room: &mut World, land: bool| {
        room.run_system_cached_with(rescale_room, (difficulty, land))
            .unwrap();
    };
    #[cfg(feature = "coop")]
    active::for_each_room(world, &mut |room| {
        let land = room.contains_resource::<active::Rooms>();
        apply(room, land);
    });
    apply(world, true);
}

fn rescale_room(
    In((difficulty, land)): In<(u8, bool)>,
    data: Res<CreatureData>,
    #[cfg(feature = "coop")] pip: Res<crate::pip_data::PipData>,
    #[cfg(feature = "coop")] mut guests: Query<&mut Vitals, With<crate::RemotePlayer>>,
    mut journey: ResMut<Journey>,
    mut room: ResMut<Room>,
    mut live: Query<(
        &Prop,
        &mut Health,
        Option<&mut Brain>,
        Option<&mut Turret>,
        Option<&mut health::Susceptible>,
    )>,
) {
    #[cfg(feature = "coop")]
    for mut guest in &mut guests {
        guest.difficulty = difficulty;
        guest.recalculate(&pip);
    }
    let campaign = difficulty as i8 - 2;
    if land {
        journey.rescale_rooms(campaign, &data);
    }
    let scales: Vec<_> = room
        .objects
        .iter_mut()
        .map(|obj| obj.change_difficulty(campaign))
        .collect();
    for (prop, mut hp, brain, gun, exposure) in &mut live {
        let Some(scale) = scales[prop.0] else {
            continue;
        };
        let obj = &room.objects[prop.0];
        hp.0 = scale.apply(hp.0);
        if let Some(mut subject) = exposure {
            subject.rescale(scale);
        }
        if let Some(mut brain) = brain {
            brain.rescale(obj, &data.entries[&obj.id].stats, scale);
        }
        if let Some(mut gun) = gun {
            gun.rescale(obj, &room.name, scale);
        }
    }
}

#[test]
#[ignore = "requires compiled actors and rooms"]
fn difficulty_change_preserves_live_wounds_but_reload_heals() {
    use crate::play::vision::Vision;
    use bevy::ecs::system::RunSystemOnce;
    let pack = crate::content::test_game();
    let base: Region = pack.decode("region").unwrap();
    let data: CreatureData = pack.decode("creatures").unwrap();
    let (mut journey, mut room) = Journey::enter(pack.decode("region").unwrap(), None).unwrap();
    let (&key, index) = journey
        .region
        .rooms
        .iter()
        .find_map(|(k, r)| {
            r.objects
                .iter()
                .position(|o| o.kind == Kind::Creature && o.hp > 0. && o.actor.is_some())
                .map(|i| (k, i))
        })
        .unwrap();
    let other = &journey.region.rooms[&key];
    let mut unit = SleepingCreature::new(other, &other.objects[index], &data, false);
    let original = unit.health.0;
    unit.health.0 *= 0.75;
    // The missing quarter is already accounted for by radiation. Changing
    // difficulty outside the field must not charge the same dose again.
    let mut irradiated = crate::creature::tests::arena();
    irradiated.radiation.air = original * 0.25;
    let mut field = health::ExposureField::default();
    field.refresh(&irradiated, std::iter::empty());
    let sample = |mut subject: health::Susceptible, field: &health::ExposureField, max: f32| {
        for _ in 0..31 {
            subject.expose(
                &irradiated,
                field,
                (Vec2::ONE, Vec2::ONE),
                (max * 0.75, max),
                |_, damage| assert!(damage < 1e-4),
            );
        }
        subject
    };
    unit.exposure = Some(sample(default(), &field, original));
    journey
        .rooms
        .entry(key)
        .or_default()
        .creatures
        .insert(index, unit);
    journey.region.rooms.get_mut(&key).unwrap().objects[index].remember_health(original * 0.75);
    let saved = JourneySave::snapshot_on_entry(&base, &journey, &room, &Vision::default()).unwrap();
    let mut easy: Region = pack.decode("region").unwrap();
    for obj in easy
        .rooms
        .values_mut()
        .flat_map(|r| &mut r.objects)
        .chain(easy.encounters.values_mut())
    {
        if let Some(a) = &mut obj.actor {
            a.campaign = -2;
        }
    }
    let (catalog, pip) = pack.test_inventory();
    let (restored, ..) = saved.restore(easy, &catalog, &pip).unwrap();
    let loaded = &restored.region.rooms[&key].objects[index];
    assert_eq!(loaded.hp, loaded.full_health());
    assert!(loaded.full_health() < original);
    let mut rat = base.encounters["rat"].clone();
    rat.initialize_unit(Some(0.));
    let live = SleepingCreature::new(&room, &rat, &data, false);
    let slot = room.objects.len();
    room.objects.extend([rat.clone(), rat]);
    let mut world = World::new();
    let player = world.spawn(Vitals::new(default())).id();
    let enemy = world.spawn((Prop(slot), live.brain, Health(12.))).id();
    let dead = world.spawn((Prop(slot + 1), Health(0.))).id();
    #[cfg(feature = "coop")]
    let (away, guest, away_enemy) = {
        let away = [90, 0, 0];
        let mut remote = World::new();
        remote.insert_resource(active::Secondary);
        remote.insert_resource(Journey {
            scene: RoomState {
                at: away,
                ..default()
            },
            ..default()
        });
        let guest = remote
            .spawn((crate::RemotePlayer, Vitals::new(pip.physiology)))
            .id();
        let away_enemy = remote.spawn((Prop(slot), Health(12.))).id();
        journey.region.rooms.insert(away, room.clone());
        let mut rooms = active::Rooms::default();
        rooms.live.insert(away, remote);
        world.insert_resource(rooms);
        (away, guest, away_enemy)
    };
    world.insert_resource(pip);
    world.insert_resource(room);
    world.insert_resource(data);
    world.insert_resource(journey);
    for difficulty in [0, 4, 1, 2, 2] {
        world.get_mut::<Vitals>(player).unwrap().difficulty = difficulty;
        world.run_system_once(rescale_difficulty).unwrap();
        let room = world.resource::<Room>();
        let obj = &room.objects[slot];
        assert!((world.get::<Health>(enemy).unwrap().0 / obj.full_health() - 0.8).abs() < 1e-5);
        assert_eq!(world.get::<Health>(dead).unwrap().0, 0.);
        assert_eq!(
            world.get::<Brain>(enemy).unwrap().combat_level(),
            obj.encounter_level()
        );
        #[cfg(feature = "coop")]
        {
            let remote = &world.resource::<active::Rooms>().live[&away];
            assert_eq!(remote.get::<Vitals>(guest).unwrap().difficulty, difficulty);
            assert_eq!(
                remote.get::<Health>(away_enemy).unwrap().0,
                world.get::<Health>(enemy).unwrap().0
            );
        }
        let journey = world.resource::<Journey>();
        let sleeping = &journey.rooms[&key].creatures[&index];
        let obj = &journey.region.rooms[&key].objects[index];
        assert!((sleeping.health.0 / obj.full_health() - 0.75).abs() < 1e-5);
        sample(sleeping.exposure.unwrap(), &default(), obj.full_health());
        assert_eq!(sleeping.brain.combat_level(), obj.encounter_level());
    }
}
