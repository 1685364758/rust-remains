//! Story armor is a character state. Changing rooms and restoring a save
//! must not replay the grant, the full heal or the transformation burst.
use super::*;
use crate::pip_data::PipData;

const WEAPONS: [&str; 5] = ["a_melee", "a_fire", "a_energ", "a_expl", "a_magic"];

fn change_form(
    active: bool,
    stats: &mut Vitals,
    bag: &mut Inventory,
    catalog: &Catalog,
    data: &PipData,
) {
    stats.alicorn = active;
    bag.set_alicorn(catalog, active);
    if active {
        for name in WEAPONS {
            let id = catalog
                .find(GoodKind::Weapon, name, 0)
                .expect("story weapon");
            let _ = bag.take(
                catalog,
                id,
                SelectionRules {
                    action_blocked: true,
                },
            );
        }
        stats.effects.clear();
        stats.pets.dismiss();
        stats.addictions.clear();
        stats.radiation = 0.;
        stats.bleeding = 0.;
        stats.poison = 0.;
        stats.healing = 0.;
        stats.organs = [stats.organ_hp; 3];
        stats.blood = stats.organ_hp;
        stats.magic_health = stats.max_magic_health;
        stats.mana = Vitals::MAX_MANA;
        stats.health = stats.max_health;
    }
    // Transforming clears timed effects, not the independent spell clocks.
    stats.update_trauma();
    stats.recalculate(data);
}

pub(super) fn transform(
    mut events: MessageReader<StoryCommand>,
    mut commands: Commands,
    catalog: Res<Catalog>,
    data: Res<PipData>,
    player: Single<(&mut Vitals, &mut Inventory, &Position), With<Player>>,
    companions: Query<Entity, With<summon::pet::Pet>>,
) {
    let (mut stats, mut bag, pos) = player.into_inner();
    for action in events.read() {
        match action {
            StoryCommand::Alicorn(active) if stats.alicorn != *active => {
                change_form(*active, &mut stats, &mut bag, &catalog, &data);
                if *active {
                    for pet in &companions {
                        commands.entity(pet).despawn();
                    }
                    commands.write_message(PlayerEmission::Alicorn(pos.0));
                    commands.write_message(SpatialCue(Cue("al_armor".into(), 1.), pos.0));
                }
            }
            StoryCommand::Armor(name) => {
                if let Some(id) = catalog.find(GoodKind::Armor, name, 0)
                    && bag.worn() != Some(id)
                {
                    let _ = bag.take(
                        &catalog,
                        id,
                        SelectionRules {
                            action_blocked: true,
                        },
                    );
                    if bag.worn() != Some(id) {
                        bag.toggle_armor(&catalog, id);
                    }
                }
            }
            _ => {}
        }
    }
}

// Land.artStep counts reference frames across rooms on the same map.
pub(super) fn artillery(
    room: Res<Room>,
    journey: Res<Journey>,
    time: Res<Time<Fixed>>,
    mut remaining: Local<Option<f32>>,
    mut sounds: MessageWriter<Cue>,
    mut camera: MessageWriter<CameraImpulse>,
) {
    let Some(flag) = room.artillery.as_ref() else {
        if remaining.is_some() {
            *remaining = None;
        }
        return;
    };
    if journey.triggers.contains(flag) {
        return;
    }
    let clock = remaining.get_or_insert(200.);
    *clock -= time.delta_secs() * REFERENCE_HZ;
    if *clock <= 0. {
        *clock += fastrand::u16(20..1020) as f32;
        let sample = if fastrand::bool() {
            "artfire1"
        } else {
            "artfire2"
        };
        sounds.write(Cue(sample.into(), 1.));
        camera.write(CameraImpulse(vec2(10., 3.)));
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled game content"]
fn story_armor_grants_only_its_own_weapons_and_releases_them_on_exit() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut stats = Vitals::new(data.physiology);
    stats.recalculate(&data);
    let before = stats.max_health;
    stats.radiation = 10.;
    stats.health = 1.;
    stats.spells.shield = 500.;
    stats.addictions.insert("post_mint".into(), 250);
    let mut bag = Inventory::default();
    change_form(true, &mut stats, &mut bag, &catalog, &data);
    let full = stats.magic_health;
    stats.strain(20., 1., true);
    assert_eq!(stats.magic_health, full);
    assert!(stats.exertion(false).can_fly);
    assert!(stats.addictions.is_empty());
    assert_eq!(stats.exertion(false).knocked, 0.1);
    assert_eq!(
        (stats.max_health, stats.health, stats.radiation),
        (before * 5., before * 5., 0.)
    );
    let mut player = Player::new(Vec2::ZERO);
    let mut focus = Focus::default();
    let mut hit = |stats: &mut Vitals, raw| {
        health::Protection::equipped(&bag, &catalog, &data).hit_with_impact(
            &mut player,
            stats,
            raw,
            0,
            &mut bag,
            &mut focus,
        )
    };
    // The alicorn effect adds 30 to the player's base 100 shield armor.
    let skin = stats.bonuses.value("skin", 0.);
    assert_eq!(hit(&mut stats, skin + 125.), 0.);
    assert!(hit(&mut stats, skin + 200.) > 0.);
    assert_eq!(stats.organs, [stats.organ_hp; 3]);
    assert_eq!(stats.blood, stats.organ_hp);
    let shield = stats.spells.shield;
    assert!(shield > 0. && shield < 500.);
    let mut restored = bag.snapshot(&catalog).restore(&catalog, &data).unwrap();
    restored.set_alicorn(&catalog, true);
    let weapons = WEAPONS.map(|key| catalog.find(GoodKind::Weapon, key, 0).unwrap());
    for id in weapons {
        assert_eq!(restored.owned_variant(id), Some(id));
        assert!(restored.available_in_form(catalog.get(id)));
    }
    change_form(false, &mut stats, &mut restored, &catalog, &data);
    assert_eq!(stats.max_health, before);
    assert_eq!(stats.spells.shield, shield);
    assert!(
        weapons
            .into_iter()
            .all(|id| !restored.available_in_form(catalog.get(id)))
    );
}
