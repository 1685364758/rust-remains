use super::*;

#[test]
fn critical_warning_is_a_wound_edge_on_every_difficulty() {
    for difficulty in 0..=4 {
        let mut stats = Vitals::new(Physiology::default());
        stats.difficulty = difficulty;
        stats.health = 21.;
        stats.wound(1., 100, 0.);
        assert!(!stats.hurt.critical);
        stats.wound(1., 100, 0.);
        assert!(std::mem::take(&mut stats.hurt.critical));
        stats.wound(1., 100, 0.);
        assert!(!stats.hurt.critical);
    }
    let mut stats = Vitals::new(Physiology::default());
    stats.exposure = 85.;
    stats.irradiate(1., 1.);
    assert!(stats.health < stats.max_health * Vitals::CRITICAL_FRACTION);
    assert!(!stats.hurt.critical);
    stats = Vitals::new(Physiology::default());
    stats.breath = 0.;
    stats.health = 20.;
    stats.sustain(1., true, false);
    assert!(stats.hurt.critical);
}

#[test]
#[ignore = "requires compiled injury curves"]
fn magic_exhaustion_scales_lift_and_spell_damage_but_not_mana_cost() {
    let data = &crate::content::PIP;
    let mut stats = Vitals::new(data.physiology);
    for capacity in [200., 1000.] {
        stats.max_magic_health = capacity;
        for (left, stage, lift, damage) in [
            (capacity, 0, 1., 1.),
            (capacity / 2., 1, 1., 1.),
            (capacity / 2. - 0.01, 2, 0.9, 0.9),
            (capacity / 4. + 0.01, 2, 0.9, 0.9),
            (capacity / 4., 3, 0.7, 0.6),
            (0., 4, 0.3, 0.),
            (capacity / 2., 1, 1., 1.),
        ] {
            stats.magic_health = left;
            stats.update_trauma();
            assert_eq!(stats.severity[4], stage);
            assert_eq!(stats.lift_limit, BASE_LIFT * lift);
            assert_eq!(stats.parameter("spellsDamMult"), damage);
            assert_eq!(stats.mana_cost(), 1.);
        }
    }
}

#[test]
fn depleted_magic_health_keeps_easy_hover_but_prevents_air_jumps() {
    let mut stats = Vitals::new(Physiology::default());
    assert!(!stats.can_levitate(true));
    for target in ["levitOn", "isDJ"] {
        stats.bonuses.add_effect(Contribution {
            #[cfg(feature = "client")]
            source: "skill",
            target,
            step: Step(Operation::Set, 1.),
        });
    }
    stats.magic_health = 0.;
    stats.difficulty = 1;
    assert!(stats.can_levitate(false));
    assert!(!stats.can_air_jump());
    stats.difficulty = 2;
    assert!(!stats.can_levitate(false));
    assert!(!stats.can_levitate(true));
    assert!(!stats.can_air_jump());
    stats.difficulty = 1;
    stats.mana = 0.;
    assert!(stats.can_levitate(true));
    assert!(!stats.can_levitate(false));
    stats.difficulty = 2;
    stats.magic_health = stats.max_magic_health;
    assert!(stats.can_levitate(true));
    assert!(!stats.can_levitate(false));
}

#[test]
fn weapon_effects_require_penetration_even_when_hp_loss_is_zero() {
    let mut stats = Vitals::new(Physiology::default());
    stats.bonuses.add_effect(Contribution {
        #[cfg(feature = "client")]
        source: "post_chance",
        target: "allVulnerMult",
        step: Step(Operation::Multiply, 0.),
    });
    let mut actor = Player::new(Vec2::ZERO);
    let mut bag = Inventory::default();
    let mut focus = Focus::default();
    let mut hit = |stats: &mut Vitals, control_locked, penetration| {
        let gear = Protection {
            control_locked,
            ..default()
        };
        let shot = DirectHit {
            penetration,
            ..DirectHit::new(20., 3)
        };
        gear.hit(&mut actor, stats, shot, &mut bag, &mut focus)
    };
    stats.spells.shield = 40.;
    stats.spells.crystal = 1.;
    stats.mana = 1.;
    assert_eq!(hit(&mut stats, false, 81.), Wound::Blocked);
    assert_eq!(hit(&mut stats, true, 81.), Wound::Blocked);
    assert_eq!(stats.spells.shield, 40.);
    // The shield spends 20 on each hit and contributes 100 flat armor
    // even on the last one. Only the second shot clears that threshold.
    assert_eq!(hit(&mut stats, false, 80.), Wound::Blocked);
    assert_eq!(stats.spells.shield, 20.);
    assert!(!stats.take_hit_exposure());
    let wound = hit(&mut stats, false, 81.);
    assert!(wound.allows_effects(&stats));
    assert!(stats.take_hit_exposure());
    assert_eq!(
        (wound.amount(), stats.health, stats.spells.shield),
        (0., 100., 0.)
    );
}

#[test]
fn sacrifice_and_reflection_spend_shield_but_bypass_crystal() {
    let mut stats = Vitals::new(Physiology::default());
    stats.spells.shield = 60.;
    stats.spells.crystal = 1.;
    let hp = stats.health;
    assert_eq!(stats.internal_hit(50.).amount, 0.);
    assert_eq!((stats.health, stats.spells.shield), (hp, 10.));
    assert!(!stats.take_hit_exposure());
    assert_eq!(stats.internal_hit(105.).amount, 5.);
    assert!(stats.take_hit_exposure());
    assert_eq!((stats.health, stats.spells.shield), (hp - 5., 0.));
    assert_eq!(stats.internal_hit(4.).amount, 4.);
}

#[test]
fn emp_stacks_pip_outages_without_draining_hp_or_shield() {
    let mut stats = Vitals::new(Physiology::default());
    let gear = Protection::default();
    let mut bag = Inventory::default();
    let mut focus = Focus::default();
    let mut player = Player::new(Vec2::ZERO);
    let mut pulse = |stats: &mut Vitals, raw| {
        assert_eq!(
            gear.hit_with_impact(&mut player, stats, raw, 8, &mut bag, &mut focus),
            0.
        );
    };
    stats.spells.shield = 100.;
    pulse(&mut stats, 30.);
    assert!(!stats.pip_off());
    pulse(&mut stats, 325.);
    assert_eq!(stats.pip_off, 975.);
    assert_eq!((stats.health, stats.spells.shield), (100., 100.));
    stats.spells.crystal = 1.;
    pulse(&mut stats, 30.5);
    assert_eq!(stats.mana, Vitals::MAX_MANA - 30.5);
    assert_eq!(stats.magic_health, MAGIC_HP - 15.25);
    stats.sustain(1066., false, false);
    assert!(stats.pip_off());
    stats.sustain(1., false, false);
    assert!(!stats.pip_off());
    stats.bonuses.add_effect(Contribution {
        #[cfg(feature = "client")]
        source: "alicorn",
        target: "pipEmpVulner",
        step: Step(Operation::Set, 0.),
    });
    pulse(&mut stats, 325.);
    assert!(!stats.pip_off());
}

#[test]
fn spark_checks_airborne_after_recoil_and_discharge_bypasses_the_shield() {
    let mut stats = Vitals::new(Physiology::default());
    let mut actor = Player::new(Vec2::ZERO);
    actor.ladder = 1;
    let gear = Protection::default();
    let mut bag = Inventory::default();
    let mut focus = Focus::default();
    stats.spells.shield = 100.;
    assert_eq!(
        gear.hit_with_impact(&mut actor, &mut stats, 20., 9, &mut bag, &mut focus),
        0.
    );
    assert_eq!(actor.ladder, 0);
    assert_eq!(stats.spells.shield, 90.);
    assert_eq!(
        gear.discharge(&mut actor, &mut stats, 6., &mut bag, &mut focus),
        6.
    );
    actor.immersed = true;
    assert_eq!(
        gear.discharge(&mut actor, &mut stats, 6., &mut bag, &mut focus),
        12.
    );
    assert_eq!(stats.spells.shield, 90.);
    assert!(!stats.take_hit_exposure());
}

#[test]
fn control_off_protects_the_revival_window_but_keeps_pre_hit_effects() {
    let mut story = StoryState::default();
    let mut stats = Vitals::new(Physiology::default());
    let mut player = Player::new(Vec2::ZERO);
    let mut bag = Inventory::default();
    let mut focus = Focus::default();
    let mut impact = |story: &StoryState, id, stats: &mut Vitals, player: &mut Player| {
        let gear = Protection::default().during(story, id);
        gear.knockback(player, Vec2::X * 100.);
        gear.hit_with_impact(player, stats, 25., 0, &mut bag, &mut focus);
        gear.discharge(player, stats, 5., &mut bag, &mut focus);
    };
    let hp = stats.health;
    stats.spells.shield = 75.;
    story.control = false;
    impact(&story, PlayerId::HOST, &mut stats, &mut player);
    assert!(player.staggered());
    assert_eq!(stats.spells.shield, 75.);
    story.control = true;
    story.defeat = 200.;
    impact(&story, PlayerId::HOST, &mut stats, &mut player);
    assert_eq!(
        (stats.health, stats.spells.shield, player.velocity),
        (hp, 75., Vec2::ZERO)
    );
    // A guest is still vulnerable during the host’s defeat sequence.
    impact(&story, PlayerId(1), &mut stats, &mut player);
    assert!(stats.health < hp && stats.spells.shield < 75. && player.velocity.x > 0.);
}

#[test]
fn crystal_blocks_the_last_impact_but_armor_does_not_cancel_recoil() {
    let mut stats = Vitals::new(Physiology::default());
    stats.spells.crystal = 1.;
    stats.mana = 1.;
    let mut actor = Player::new(Vec2::ZERO);
    actor.ladder = 1;
    let mut focus = Focus {
        carried: Some(Entity::PLACEHOLDER),
        carried_mass: 5.,
        ..default()
    };
    let gear = Protection::default();
    let mut bag = Inventory::default();
    let mut strike = |player: &mut Player, v: &mut Vitals, f: &mut Focus| {
        gear.hit_with_impact(player, v, 40., 2, &mut bag, f)
    };
    assert_eq!(strike(&mut actor, &mut stats, &mut focus), 0.);
    assert_eq!(stats.spells.crystal, 0.);
    assert_eq!(actor.ladder, 1);
    assert_eq!(focus.carried, Some(Entity::PLACEHOLDER));
    stats.spells.shield = 100.;
    assert_eq!(strike(&mut actor, &mut stats, &mut focus), 0.);
    assert_eq!(actor.ladder, 0);
    assert_eq!((focus.carried, focus.carried_mass), (None, 0.));

    // A poison tick checks the previous blow but has no recoil of its own.
    for (player, kept) in [(&mut actor, false), (&mut Player::new(Vec2::ZERO), true)] {
        focus.carried = Some(Entity::PLACEHOLDER);
        gear.hit_with_impact(player, &mut stats, 40., 12, &mut bag, &mut focus);
        assert_eq!(focus.carried.is_some(), kept);
    }
}

#[test]
fn blood_shield_pays_only_blood_and_collapse_clears_ailments_before_rescue() {
    let mut stats = Vitals::new(Physiology::default());
    stats.medical = true;
    stats.difficulty = 0;
    stats.apply_injury(60., 13);
    // Easy difficulty scales even the highest roll to 60 * 3 * 0.2.
    assert!((164.0..=ORGAN_HP).contains(&stats.blood));
    assert_eq!((stats.health, stats.organs), (100., [ORGAN_HP; 3]));

    stats.bonuses.add_effect(Contribution {
        #[cfg(feature = "client")]
        source: "potion_chance",
        target: "lastCh",
        step: Step(Operation::Set, 20.),
    });
    stats.bleeding = 3.;
    stats.poison = 2.;
    stats.blood_damage(ORGAN_HP);
    assert_eq!((stats.health, stats.bleeding, stats.poison), (3., 0., 0.));
    assert!(!stats.emergency());
}

#[test]
fn organ_and_blood_collapse_are_distinct_from_the_hp_penalty() {
    let mut stats = Vitals::new(Physiology::default());
    stats.organ_damage(200., false, 0.);
    stats.blood_damage(200.);
    assert_eq!((stats.organs[0], stats.blood), (156., 113.));
    assert!(!stats.emergency());

    stats.medical = true;
    stats.health = 75.;
    stats.poison = 2.;
    stats.bleeding = 3.;
    stats.organ_damage(78., false, 0.);
    assert!(stats.emergency());
    assert_eq!((stats.health, stats.poison, stats.bleeding), (0., 0., 0.));
    assert_eq!(stats.organs, [1., ORGAN_HP, ORGAN_HP]);
    stats.resurrect();
    assert_eq!(stats.health, 75.);
    stats.blood_damage(113.);
    assert!(stats.emergency());
    assert_eq!(stats.blood, 1.);
    stats.resurrect();
    assert!(!stats.emergency());

    let mut stats = Vitals::new(Physiology::default());
    stats.medical = true;
    stats.lose_hp(100.);
    assert_eq!(stats.organs.iter().sum::<f32>(), 570.);
    assert!(!stats.emergency());
    stats.resurrect();
    assert_eq!(stats.health, 50.);
    stats.organs = [20.; 3];
    stats.lose_hp(50.);
    assert!(stats.emergency());
    assert_eq!(stats.organs.iter().sum::<f32>(), 41.);
}

#[test]
fn radiation_reduces_capacity_before_current_health() {
    let mut stats = Vitals::new(Physiology::default());
    stats.health = 90.;
    stats.plan_healing(10.);
    stats.exposure = 6.;
    stats.irradiate(1., 0.5);
    assert_eq!((stats.radiation, stats.health), (3., 90.));
    assert_eq!(stats.healing, 7.);
    stats.bonuses.add_effect(Contribution {
        #[cfg(feature = "client")]
        source: "radchild",
        target: "radChild",
        step: Step(Operation::Set, 0.2),
    });
    stats.irradiate(20., 1.);
    assert_eq!((stats.radiation, stats.health), (80., 20.));
    assert_eq!(stats.healing, 0.);
}

#[test]
#[ignore = "requires the compiled 1.04 player parameters"]
fn hidden_injuries_reduce_capacity_and_recovery_keeps_the_hp_ratio() {
    let data = &crate::content::PIP;
    let mut stats = Vitals::new(data.physiology);
    stats.health = 50.;
    // Even a hidden torso wound crosses both boundaries before the
    // prologue's protection floor. Reapplying the same tier cannot stack.
    stats.organ_damage(50., false, 0.4);
    stats.update_trauma();
    assert_eq!((stats.health, stats.max_health), (45., 90.));
    stats.organ_damage(100., false, 0.4);
    stats.update_trauma();
    stats.update_trauma();
    assert_eq!(stats.organs[1], 86.);
    assert_eq!((stats.health, stats.max_health), (40., 80.));
    stats.organs[1] += 15.;
    stats.update_trauma();
    assert_eq!((stats.health, stats.max_health), (45., 90.));

    // The figurine contributes a flat 25 after the torso penalty.
    stats.carried.extend(
        data.carried
            .iter()
            .enumerate()
            .filter_map(|(i, (key, _))| (key == "stat_aj").then_some(i)),
    );
    stats.recalculate(data);
    assert_eq!((stats.health, stats.max_health), (57.5, 115.));
    stats.organs[1] = stats.organ_hp;
    stats.update_trauma();
    assert_eq!((stats.health, stats.max_health), (62.5, 125.));
}

#[test]
#[ignore = "requires the compiled implant curves"]
fn implant_only_restores_hp_outside_combat_and_below_both_caps() {
    let data = &crate::content::PIP;
    let mut stats = Vitals::new(data.physiology);
    stats.carried.extend(
        data.carried
            .iter()
            .enumerate()
            .filter_map(|(i, (name, _))| (name == "impl_regen").then_some(i)),
    );
    stats.recalculate(data);
    stats.health = 30.;
    stats.passive_regeneration(true);
    assert_eq!(stats.health, 30.);
    for _ in 0..30 {
        stats.passive_regeneration(false);
    }
    assert_eq!(stats.health, 45.);
    stats.radiation = stats.max_health - 45.25;
    stats.passive_regeneration(false);
    assert_eq!(stats.health, 45.25);
    stats.radiation = 0.;
    for _ in 0..30 {
        stats.passive_regeneration(false);
    }
    assert_eq!(stats.health, stats.max_health * 0.5);
}

#[test]
#[ignore = "requires the compiled leg injury and effect curves"]
fn rat_jump_replaces_the_injured_jump_until_the_shape_ends() {
    let data = &crate::content::PIP;
    let mut stats = Vitals::new(data.physiology);
    stats.organs[2] *= 0.25;
    stats.update_trauma();
    assert_eq!(stats.exertion(false).jump, 10.);
    stats.add_effect(data, "stupor", 9.);
    assert_eq!(stats.exertion(false).jump, 7.);
    stats.add_effect(data, "potion_rat", 30.);
    assert_eq!(stats.exertion(false).jump, 11.);
    stats.remove_effect(data, "potion_rat");
    assert_eq!(stats.exertion(false).jump, 7.);
}

#[test]
#[ignore = "requires the compiled skill and meal curves"]
fn injuries_precede_food_and_expiration_preserves_the_injury() {
    let data = &crate::content::PIP;
    let mut stats = Vitals::new(data.physiology);
    stats.organs[0] *= 0.75;
    stats.magic_health = MAGIC_HP / 4.;
    stats.update_trauma();
    assert_eq!(stats.parameter("spellsDamMult"), 0.6);
    stats.add_effect(data, "f_prec", 1.);
    assert_eq!(stats.parameter("allPrecMult"), 1.);
    stats.tick_effects(1., data, None, |_, _| {});
    assert_eq!(stats.parameter("allPrecMult"), 0.9);
    // The same additions and multipliers may each have a different source.
    stats.add_effect(data, "drunk", 60.);
    stats.add_effect(data, "f_melee", 60.);
    assert!((stats.parameter("meleeDamMult") - 1.2).abs() < 1e-6);

    let mut fresh = Vitals::new(data.physiology);
    fresh.add_effect(data, "f_cucsand", 60.);
    // The meal reduces fang damage by 10% before flat protection.
    assert_eq!(fresh.wound(10., 14, 2.), 7.);
    assert_eq!(fresh.wound(10., 0, 2.), 8.);
    assert_eq!(fresh.wound(10., 13, 0.), 10.);
}

#[test]
#[ignore = "requires the compiled 1.04 item and effect definitions"]
fn shadow_form_stows_gear_silences_steps_and_excludes_stealth() {
    let (catalog, data) = crate::content::inventory_tables();
    let id = catalog.find(GoodKind::Item, "potion_shadow", 0).unwrap();
    let mut bag = Inventory::new_game(catalog, true);
    let mut stats = Vitals::new(data.physiology);
    stats.add_effect(data, "stealth", 60.);
    let lift = stats.lift_limit;
    let apply = |v: &mut Vitals, b: &mut Inventory| {
        b.take(catalog, id, Default::default()).unwrap();
        let result = v.consume(b, catalog, data, id, true).unwrap();
        assert!(matches!(
            result.kind,
            crate::play::treatment::Kind::Transform
        ));
        assert_eq!(v.effects.len(), 1);
        assert_eq!(v.effects[0].id, "potion_shadow");
        assert_eq!(v.effects[0].seconds, 60.);
    };
    assert!(bag.selected().is_some());
    apply(&mut stats, &mut bag);
    assert!(stats.shadow_form() && !stats.can_attack());
    assert_eq!(bag.selected(), None);
    assert_eq!(stats.trap_tier(), 0);
    assert_eq!(stats.exertion(false).run_noise, 0.);
    assert!((stats.lift_limit - lift * 0.01).abs() < 1e-6);
    stats.add_effect(data, "stealth", 60.);
    assert!(stats.can_attack() && !stats.shadow_form());
    assert_eq!(stats.trap_tier(), 2);
    apply(&mut stats, &mut bag);
    stats.tick_effects(60., data, None, |id, _| assert_eq!(id, "potion_shadow"));
    assert!(stats.can_attack() && !stats.shadow_form());
    assert_eq!(stats.lift_limit, lift);
    assert_eq!(bag.selected(), None);
}

#[test]
#[ignore = "requires the compiled 1.04 item and effect definitions"]
fn stealth_refreshes_in_combat_without_replacing_the_meal() {
    use crate::play::treatment::Kind::Device;

    let (catalog, data) = crate::content::inventory_tables();
    let id = catalog.find(GoodKind::Item, "stealth", 0).unwrap();
    let mut bag = Inventory::default();
    bag.take(catalog, id, Default::default()).unwrap();
    bag.take(catalog, id, Default::default()).unwrap();
    let mut stats = Vitals::new(data.physiology);
    stats.add_effect(data, "f_prec", 120.);
    let activate = |stats: &mut Vitals, bag: &mut Inventory| {
        stats.consume(bag, catalog, data, id, true).unwrap().kind
    };
    assert!(matches!(
        activate(&mut stats, &mut bag),
        Device { started: true }
    ));
    stats.tick_effects(10., data, None, |_, _| unreachable!());
    assert!(matches!(
        activate(&mut stats, &mut bag),
        Device { started: false }
    ));
    assert_eq!(bag.quantity(id), 0);
    assert_eq!(stats.effects.len(), 2);
    let stealth = stats.effects.iter().find(|e| e.id == "stealth").unwrap();
    assert_eq!(stealth.seconds, 60.);
    assert_eq!(stats.bonuses.value("stealthMult", 1.), 0.2);
    assert_eq!(stats.bonuses.value("showObsInd", 0.), 1.);

    stats.tick_effects(60., data, None, |id, meal| {
        assert_eq!((id, meal), ("stealth", false))
    });
    assert_eq!(stats.bonuses.value("stealthMult", 1.), 1.);
    assert_eq!(stats.bonuses.value("showObsInd", 0.), 0.);
    assert_eq!(stats.effects.len(), 1);
    assert_eq!(stats.effects[0].id, "f_prec");
    assert_eq!(stats.effects[0].seconds, 50.);
}
