//! Simulation-time status changes. The UI reads the same timers and toxin
//! level as treatment and the clinic, even while the Pip-Buck is paused.
use super::{ActiveEffect, PipData, Protection, Vitals};
use crate::{
    creature::ProjectileEffect,
    pip_data::{Affliction, EffectPulse, TimedEffect},
    room::REFERENCE_HZ,
};

#[derive(Clone, Copy)]
pub(super) struct Immersion {
    pub swimming: bool,
    pub damage: Option<(u8, f32)>,
}

pub(super) struct RecoveryTick {
    pub recovered: f32,
    pub bleeding: f32,
    pub water: Option<(u8, f32)>,
    pub poison: f32,
    pub intoxication: f32,
    pub pink: f32,
    pub sacrifice: f32,
    pub fetter: bool,
    pub acid: f32,
    /// One flame per source frame, with damage only on full seconds.
    pub fire: Option<f32>,
    pub blind: bool,
    pub drip: bool,
}

#[test]
fn wading_uses_the_wound_clock_without_retriggering_at_the_waterline() {
    let data = PipData::default();
    let mut stats = Vitals::new(data.physiology);
    let water = Some((19, 10.));
    let step = |v: &mut Vitals, wet: bool| {
        v.tick_effects(
            0.25,
            &data,
            wet.then_some(Immersion {
                swimming: false,
                damage: water,
            }),
            |_, _| unreachable!(),
        )
    };
    assert_eq!(step(&mut stats, true).water, water);
    stats.bleeding = 4.;
    assert_eq!(step(&mut stats, false).bleeding, 0.);
    assert_eq!(step(&mut stats, true).water, None);
    assert_eq!(step(&mut stats, true).water, None);
    let next = step(&mut stats, true);
    assert_eq!((next.water, next.bleeding), (water, 2.));
}

#[test]
#[ignore = "requires the compiled drink and effect definitions"]
fn intoxication_and_venom_deliver_separate_hits() {
    let (_, data) = crate::content::test_game().test_inventory();
    let mut stats = Vitals::new(data.physiology);
    stats.poison = 16.;
    stats.add_effect(&data, "drunk", 801.);
    let mut second = || stats.tick_effects(1., &data, None, |_, _| unreachable!());
    let first = second();
    assert_eq!((first.intoxication, first.poison), (3., 4.));
    let next = second();
    assert_eq!(next.intoxication, 0.);
    assert!(next.poison > 0.);
}

#[test]
fn bleeding_and_poison_share_a_clock_even_after_treatment() {
    let data = PipData::default();
    let mut stats = Vitals::new(data.physiology);
    stats.bleeding = 4.;
    let tick = stats.tick_effects(0.25, &data, None, |_, _| unreachable!());
    assert_eq!((tick.bleeding, tick.poison), (2., 0.));
    stats.bleeding = 0.;
    stats.tick_effects(0.25, &data, None, |_, _| unreachable!());
    stats.poison = 9.;
    stats.bleeding = 4.;
    let tick = stats.tick_effects(0.5, &data, None, |_, _| unreachable!());
    assert_eq!((tick.bleeding, tick.poison), (0., 0.));
    let tick = stats.tick_effects(0.25, &data, None, |_, _| unreachable!());
    assert_eq!((tick.bleeding, tick.poison), (2., 3.));
    assert_eq!((stats.bleeding, stats.poison), (3.8, 8.8));
}

#[test]
#[ignore = "requires compiled psychic effect definitions"]
fn refreshing_vote_rearms_the_trigger_without_stacking() {
    let pip: PipData = crate::content::test_game().decode("pip").unwrap();
    let mut stats = Vitals::new(pip.physiology);
    let duration = pip.timed_effects["vote"].seconds;
    assert!(stats.add_effect(&pip, "vote", duration));
    assert!(stats.auto_attack);
    stats.auto_attack = false;
    stats.add_effect(&pip, "chemburn", 1.);
    stats.tick_effects(1., &pip, None, |_, _| {});
    assert!(stats.forced_attack() && !stats.auto_attack);
    assert!(!stats.add_effect(&pip, "vote", duration));
    assert!(stats.auto_attack);
    stats.tick_effects(duration, &pip, None, |_, _| {});
    assert!(!stats.forced_attack() && !stats.auto_attack);
}

#[test]
#[ignore = "requires compiled curse definitions"]
fn ritual_curses_refresh_without_stacking_or_repeating_the_final_blow() {
    let pip: PipData = crate::content::test_game().decode("pip").unwrap();
    let mut stats = Vitals::new(pip.physiology);
    let apply =
        |v: &mut Vitals, name: &str| v.add_effect(&pip, name, pip.timed_effects[name].seconds);
    for name in ["relat", "stupor", "fetter", "antil", "weak", "sacrifice"] {
        assert!(apply(&mut stats, name));
    }
    assert_eq!(stats.bonuses.value("relat", 0.), 0.2);
    assert_eq!(stats.bonuses.value("healMult", 1.), 0.);
    assert_eq!(stats.bonuses.value("precMultCont", 1.), 0.5);
    let movement = stats.exertion(false);
    assert_eq!(movement.torso.stamina_recovery, 0.);
    assert_eq!(movement.fetter_radius, 130. / crate::room::TILE);
    let tick = |v: &mut Vitals, dt| v.tick_effects(dt, &pip, None, |_, _| {});
    assert!(tick(&mut stats, 1. / 128.).fetter);
    assert_eq!(tick(&mut stats, 9.8).sacrifice, 0.);
    assert!(!apply(&mut stats, "sacrifice"));
    assert_eq!(tick(&mut stats, 9.8).sacrifice, 0.);
    assert_eq!(tick(&mut stats, 0.04).sacrifice, stats.max_health * 0.5);
    assert_eq!(tick(&mut stats, 1.).sacrifice, 0.);
    assert_eq!(stats.exertion(false).fetter_radius, 0.);
    assert!(stats.effects.is_empty());
}

#[test]
#[ignore = "requires compiled slime and effect definitions"]
fn slime_statuses_refresh_independently_and_preserve_camouflage() {
    let game = crate::content::test_game();
    let pip: PipData = game.decode("pip").unwrap();
    let enemies: crate::creature::CreatureData = game.decode("creatures").unwrap();
    let mut stats = Vitals::new(pip.physiology);
    let touch = |target: &mut Vitals, name: &str, scale: f32| {
        let slime = &enemies.entries[name].stats;
        target.slime_contact(&pip, slime.contact, slime.damage * scale)
    };
    assert_eq!(touch(&mut stats, "pinkslime", 1.), None);
    assert!(stats.effects.is_empty());
    assert_eq!(touch(&mut stats, "slime", 2.), Some("eff_start/chemburn"));
    let tick = |target: &mut Vitals, dt| target.tick_effects(dt, &pip, None, |_, _| unreachable!());
    assert!(!stats.exertion(false).panic);
    assert_eq!(tick(&mut stats, 0.).acid, 0.);
    assert_eq!(tick(&mut stats, 0.5).acid, 2.4);
    assert_eq!(touch(&mut stats, "slime", 1.), None);
    assert_eq!(stats.effects.len(), 1);
    assert_eq!(stats.effects[0].seconds, 15.);

    stats.add_effect(&pip, "stealth", 60.);
    stats.add_effect(&pip, "burning", 7.);
    assert_eq!(touch(&mut stats, "cryoslime", 1.), None);
    assert!(!stats.effects.iter().any(|e| e.id == "burning"));
    assert_eq!(stats.exertion(false).ground_drag, 0.75);
    for kind in [0, 2, 4] {
        assert_eq!(stats.bonuses.vulnerability(kind), 1.3);
    }
    assert_eq!(stats.bonuses.vulnerability(3), 0.75);
    assert_eq!(stats.bonuses.value("stealthMult", 1.), 0.2);
    let mut expired = Vec::new();
    for index in 0..15 * 128 {
        let pulse = stats.tick_effects(1. / 128., &pip, None, |id, _| expired.push(id.to_owned()));
        assert_eq!(pulse.acid, if index % 128 == 0 { 2.4 } else { 0. });
    }
    assert_eq!(expired, ["chemburn", "freezing"]);
    assert_eq!(stats.exertion(false).ground_drag, 1.);
    assert_eq!(stats.bonuses.vulnerability(0), 1.);
    assert_eq!(stats.bonuses.vulnerability(3), 1.);
    assert_eq!(stats.bonuses.value("stealthMult", 1.), 0.2);
}

#[test]
#[ignore = "requires compiled ranged variants and effects"]
fn enemy_burn_uses_the_equipped_variant_until_cold_cancels_it() {
    let pip: PipData = crate::content::test_game().decode("pip").unwrap();
    let mut stats = Vitals::new(pip.physiology);
    let apply = |target: &mut Vitals, id: &str, variant: usize| {
        let spec = &pip.ranged[id][variant];
        target.ranged_effect(
            &pip,
            &Protection::default(),
            spec.status.unwrap(),
            spec.power,
        )
    };
    assert_eq!(apply(&mut stats, "lasp", 0), None);
    assert!(stats.effects.is_empty());
    assert_eq!(stats.hurt.status, None);
    let tick = |v: &mut Vitals| v.tick_effects(1. / 128., &pip, None, |_, _| unreachable!());
    assert_eq!(apply(&mut stats, "zebr", 1), Some("eff_start/burning"));
    assert_eq!(stats.hurt.status.take(), Some("eff/burning"));
    assert_eq!(tick(&mut stats).fire, Some(24.));
    assert_eq!(tick(&mut stats).fire, None);
    assert_eq!(apply(&mut stats, "zebr", 0), None);
    assert_eq!(stats.hurt.status.take(), Some("eff/burning"));
    assert_eq!(stats.effects[0].seconds, 7.);
    assert_eq!(tick(&mut stats).fire, Some(24.));
    assert_eq!(apply(&mut stats, "cryo", 0), None);
    assert_eq!(stats.hurt.status.take(), Some("eff/freezing"));
    assert_eq!(tick(&mut stats).fire, None);
    assert_eq!(stats.exertion(false).ground_drag, 0.75);
}

#[test]
#[ignore = "requires the compiled 1.04 armor and weapon effects"]
fn protective_gear_blocks_weapon_ignition_but_not_incendiary_ammunition() {
    use crate::catalog::Kind;
    let (catalog, pip) = crate::content::test_game().test_inventory();
    let armor = |name: &str| Protection {
        outfit: Some((
            &pip.armor[name][2],
            catalog.find(Kind::Armor, name, 0).unwrap(),
            1,
        )),
        ..Protection::default()
    };
    let mut stats = Vitals::new(pip.physiology);
    stats.progress.perks.insert("antifire".into(), 1);
    stats.add_effect(&pip, "freezing", 15.);
    stats.add_effect(&pip, "namok", 15.);
    assert_eq!(stats.bonuses.vulnerability(3), 0.25);
    let gear = armor("encl");
    assert!(!armor("antihim").accepts_effect(&stats, 10));
    assert!(
        gear.after_hit(&Default::default())
            .accepts_effect(&stats, 3)
    );
    let gear = armor("encl");
    assert_eq!(
        stats.ranged_effect(&pip, &gear, Affliction::Burning, 10.),
        None
    );
    assert_eq!(stats.hurt.status, None);
    assert!(!stats.exertion(false).panic);
    assert!(stats.incendiary_round(&pip, 10.));
    assert_eq!(stats.hurt.status, Some("eff/burning"));
    assert!(stats.exertion(false).panic);
    assert!(!stats.effects.iter().any(|effect| effect.id == "freezing"));
}

#[test]
#[ignore = "requires the compiled 1.04 burning effect"]
fn burning_checks_swimming_on_damage_frames_and_expires_with_a_flame() {
    let pip: PipData = crate::content::test_game().decode("pip").unwrap();
    let mut stats = Vitals::new(pip.physiology);
    assert!(stats.add_effect(&pip, "burning", pip.timed_effects["burning"].seconds));
    assert!(stats.exertion(false).panic);
    let mut ended = Vec::new();
    let mut flames = 0;
    for i in 0..=128 {
        let water = Immersion {
            swimming: i > 0,
            damage: None,
        };
        let tick = stats.tick_effects(1. / 128., &pip, Some(water), |id, meal| {
            assert!(!meal);
            ended.push((i, id.to_owned()));
        });
        if let Some(damage) = tick.fire {
            flames += 1;
            assert_eq!(damage, if i == 0 { 2. } else { 0. });
        }
        if i == 128 {
            assert_eq!(tick.fire, Some(0.));
        }
    }
    assert_eq!(flames, 31);
    assert_eq!(ended, [(128, "burning".to_owned())]);
    assert!(!stats.exertion(false).panic);
    assert!(stats.effects.is_empty());

    stats.add_effect(&pip, "namok", pip.timed_effects["namok"].seconds);
    assert_eq!(stats.bonuses.vulnerability(3), 0.75);
    assert_eq!(stats.bonuses.vulnerability(11), 1.25);
    assert_eq!(stats.bonuses.vulnerability(9), 1.5);
    let tick = stats.tick_effects(1. / 128., &pip, None, |_, _| unreachable!());
    assert!(tick.drip);
    stats.add_effect(&pip, "burning", 7.);
    stats.add_effect(&pip, "medx", 180.);
    assert!(!stats.exertion(false).panic);
    assert_eq!(
        stats
            .tick_effects(1. / 128., &pip, None, |_, _| unreachable!())
            .fire,
        Some(2.)
    );
    stats.add_effect(&pip, "horror", 15.);
    assert!(stats.exertion(false).panic);
}

#[test]
fn chemical_pulse_skips_flat_protection_but_keeps_resistance() {
    use super::Delivery;
    use crate::{
        inventory::Inventory,
        progression::{Contribution, Operation, Step},
    };
    let data = PipData::default();
    let mut stats = Vitals::new(data.physiology);
    for (target, value) in [("skin", 10.), ("res/10", 0.5)] {
        stats.bonuses.add_effect(Contribution {
            #[cfg(feature = "client")]
            source: "protection",
            target,
            step: Step(Operation::Set, value),
        });
    }
    let gear = Protection::default();
    let mut bag = Inventory::default();
    let actor = crate::motor::Player::new(bevy::prelude::Vec2::ZERO);
    let mut hit = |how| {
        gear.apply(
            (&actor, &mut stats),
            4.,
            10,
            how,
            &mut bag,
            |_| unreachable!(),
        )
        .wound
        .amount()
    };
    assert_eq!(
        hit(Delivery::Direct {
            multiplier: 1.,
            penetration: 0.,
            critical: None,
        }),
        0.
    );
    assert_eq!(
        hit(Delivery::Direct {
            multiplier: 1.,
            penetration: 9.,
            critical: None,
        }),
        1.
    );
    assert_eq!(
        hit(Delivery::Direct {
            multiplier: 1.,
            penetration: 12.,
            critical: None,
        }),
        2.
    );
    assert_eq!(
        hit(Delivery::Direct {
            multiplier: 1.,
            penetration: 9.,
            critical: Some(2.5),
        }),
        2.5
    );
    assert_eq!(hit(Delivery::Periodic), 2.);
}

#[test]
#[ignore = "requires the compiled creature and effect definitions"]
fn scorpion_stings_stack_wounds_but_refresh_one_pink_cloud() {
    use crate::{
        catalog::{Catalog, Kind},
        inventory::Inventory,
        progression::{Contribution, Operation, Step},
    };
    let game = crate::content::test_game();
    let pip: PipData = game.decode("pip").unwrap();
    let units: crate::creature::CreatureData = game.decode("creatures").unwrap();
    let gear = Protection::default();
    let [poison, cut, pink] = ["scorp1", "scorp2", "scorp3"].map(|key| {
        let weapon = &units.entries[key].projectiles[0];
        assert!(weapon.punch);
        assert_eq!(weapon.effect_chance, 1.);
        (weapon.effect.unwrap(), weapon.effect_power)
    });
    let mut stats = Vitals::new(pip.physiology);
    for (sting, key) in [(poison, "info/poison"), (cut, "info/cut")] {
        assert_eq!(
            stats.projectile_effect(&pip, &gear, sting.0, sting.1),
            Some(key)
        );
        assert_eq!(stats.projectile_effect(&pip, &gear, sting.0, sting.1), None);
    }
    assert_eq!((stats.poison, stats.bleeding), (4., 6.));
    assert_eq!(stats.hurt.status, None);
    assert_eq!(
        stats.projectile_effect(&pip, &gear, pink.0, pink.1),
        Some("eff_start/pinkcloud")
    );
    assert_eq!(stats.hurt.status.take(), Some("eff/pinkcloud"));
    assert_eq!(
        stats
            .tick_effects(1., &pip, None, |_, _| unreachable!())
            .pink,
        20.
    );
    assert_eq!(
        stats.projectile_effect(&pip, &gear, pink.0, pink.1 * 0.5),
        None
    );
    assert!(matches!(
        stats.effects[0].pulse,
        Some(EffectPulse::PinkCloud(20.))
    ));
    assert_eq!(stats.hurt.status.take(), Some("eff/pinkcloud"));
    assert_eq!(stats.effects.len(), 1);
    assert_eq!(stats.effects[0].seconds, 15.);

    let catalog = Catalog::decode(&game.read("inventory").unwrap()).unwrap();
    let mut bag = Inventory::default();
    for key in ["antidote", "potion_pink"] {
        let item = catalog.find(Kind::Item, key, 0).unwrap();
        bag.take(&catalog, item, Default::default()).unwrap();
        stats.consume(&mut bag, &catalog, &pip, item, true).unwrap();
    }
    assert_eq!(stats.poison, 0.);
    assert_eq!(stats.bonuses.vulnerability(19), 0.5);
    assert_eq!(stats.effects[0].id, "pinkcloud");
    assert_eq!(stats.effects[0].seconds, 15.);

    let mut immune = Vitals::new(pip.physiology);
    for (target, sting) in [("res/12", poison), ("res/13", cut), ("res/19", pink)] {
        immune.bonuses.add_effect(Contribution {
            #[cfg(feature = "client")]
            source: "resistance",
            target,
            step: Step(Operation::Set, 0.1),
        });
        assert_eq!(
            immune.projectile_effect(&pip, &gear, sting.0, sting.1),
            None
        );
    }
    assert_eq!((immune.poison, immune.bleeding), (0., 0.));
    assert!(immune.effects.is_empty());
}

#[test]
#[ignore = "requires the compiled 1.04 item and effect definitions"]
fn memory_diving_poison_and_hydra_follow_their_own_use_rules() {
    use crate::{catalog::Kind, inventory::Inventory, play::treatment::Refusal};
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut bag = Inventory::default();
    let [orb, dive, stim, antidote, hydra] =
        ["sphera", "potion_swim", "potion_stim", "antidote", "hydra"].map(|name| {
            let id = catalog.find(Kind::Item, name, 0).unwrap();
            bag.take(&catalog, id, Default::default()).unwrap();
            id
        });
    let mut stats = Vitals::new(data.physiology);
    let mut apply = |v: &mut Vitals, id, combat| v.consume(&mut bag, &catalog, &data, id, combat);
    assert_eq!(apply(&mut stats, orb, true).unwrap_err(), Refusal::Combat);
    apply(&mut stats, orb, false).unwrap();
    assert_eq!(stats.progress.skill_points, 1);
    stats.breath = 0.;
    apply(&mut stats, dive, true).unwrap();
    stats.sustain(30., true, false);
    assert_eq!(stats.breath, 1000.);
    let movement = stats.exertion(false);
    assert_eq!((movement.swim_speed, movement.swim_gravity), (2., 0.));
    stats.tick_effects(300., &data, None, |id, _| assert_eq!(id, "potion_swim"));
    stats.sustain(30., true, false);
    assert_eq!(stats.breath, 970.);

    assert_eq!(
        apply(&mut stats, antidote, true).unwrap_err(),
        Refusal::NotNeeded
    );
    stats.health = 1.;
    apply(&mut stats, stim, true).unwrap();
    assert_eq!((stats.health, stats.poison), (stats.max_health, 10.));
    assert!(
        stats
            .tick_effects(1., &data, None, |_, _| unreachable!())
            .poison
            > 0.
    );
    apply(&mut stats, antidote, true).unwrap();
    assert_eq!((stats.poison, stats.parameter("res/12")), (0., 0.5));
    stats.tick_effects(60., &data, None, |id, _| assert_eq!(id, "antidote"));
    assert_eq!(stats.parameter("res/12"), 1.);

    let base = stats.heal_mult;
    stats.health = 50.;
    stats.bleeding = 15.;
    stats.organs = [170.; 3];
    stats.blood = 170.;
    apply(&mut stats, hydra, true).unwrap();
    let first = stats.tick_effects(1., &data, None, |_, _| unreachable!());
    assert_eq!((first.recovered, stats.blood), (20., 190.));
    assert_eq!((first.bleeding, stats.bleeding), (5_f32.sqrt(), 4.8));
    assert_eq!(stats.organs, [190.; 3]);
    stats.tick_effects(14., &data, None, |id, _| assert_eq!(id, "hydra"));
    assert_eq!(stats.heal_mult, base * 0.5);
    stats.tick_effects(120., &data, None, |id, _| assert_eq!(id, "post_hydra"));
    assert_eq!(stats.heal_mult, base);
    assert!(stats.effects.is_empty());
    for id in [orb, dive, stim, antidote, hydra] {
        assert_eq!(bag.quantity(id), 0);
    }
}

#[test]
#[ignore = "requires the compiled 1.04 item and player definitions"]
fn cleansing_announces_only_removed_effects_and_skips_their_aftereffects() {
    use crate::{catalog::Kind, inventory::Inventory, play::treatment};
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut stats = Vitals::new(data.physiology);
    for id in ["sacrifice", "curse", "potion_fly", "hydra", "f_speed"] {
        stats.add_effect(&data, id, data.timed_effects[id].seconds);
    }
    stats.set_effect(&data, "fetter", 10., None, true);
    let cleanse = |stats: &mut Vitals, name| {
        let id = catalog.find(Kind::Item, name, 0).unwrap();
        let mut bag = Inventory::default();
        bag.add_stack(id, 1);
        let recovery = stats.consume(&mut bag, &catalog, &data, id, true).unwrap();
        let treatment::Kind::Cleanse(ended) = recovery.kind else {
            panic!("expected a cleanse")
        };
        ended
    };
    assert_eq!(cleanse(&mut stats, "potion_purif"), ["sacrifice", "curse"]);
    assert!(stats.heal_mult > 0.);
    assert_eq!(cleanse(&mut stats, "detoxin"), ["potion_fly", "hydra"]);
    assert_eq!(stats.effects.len(), 1);
    assert_eq!(stats.effects[0].id, "f_speed");
}

#[test]
#[ignore = "requires the compiled 1.04 item and player definitions"]
fn shared_withdrawal_survives_expiry_until_detox() {
    use crate::{catalog::Kind, inventory::Inventory};
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut bag = Inventory::default();
    let mut stats = Vitals::new(data.physiology);
    stats.progress.perks.insert("fightstim".into(), 1);
    stats.progress.perks.insert("longtime".into(), 1);
    stats.recalculate(&data);
    stats.addictions.insert("post_mint".into(), 249);
    for drug in ["mint", "pmint"] {
        let id = catalog.find(Kind::Item, drug, 0).unwrap();
        bag.take(&catalog, id, Default::default()).unwrap();
        stats.consume(&mut bag, &catalog, &data, id, false).unwrap();
    }
    assert_eq!(stats.effects.len(), 1);
    assert_eq!(stats.effects[0].id, "pmint");
    assert_eq!(stats.effects[0].rank, 2);
    assert_eq!(stats.parameter("hacker"), 5.);
    assert_eq!(stats.effects[0].seconds, 360.);
    stats.tick_effects(360., &data, None, |id, _| assert_eq!(id, "pmint"));
    stats.tick_effects(121., &data, None, |_, _| unreachable!());
    assert_eq!(stats.effects[0].id, "post_mint");
    assert_eq!(stats.effects[0].rank, 2);
    let id = catalog.find(Kind::Item, "detoxin", 0).unwrap();
    bag.take(&catalog, id, Default::default()).unwrap();
    stats.consume(&mut bag, &catalog, &data, id, false).unwrap();
    assert!(stats.addictions["post_mint"] < 250);
    assert_eq!(stats.effects[0].rank, 1);
}

pub(crate) fn addiction_rank(points: u16) -> u8 {
    match points {
        0..100 => 0,
        100..250 => 1,
        250..500 => 2,
        _ => 3,
    }
}

impl Vitals {
    pub(crate) fn increase_addiction(
        &mut self,
        after: &str,
        (low, high): (u16, u16),
    ) -> Option<&'static str> {
        // Pers.setGlobalDif scales the rounded dose. Invent stores an int.
        let scale = match self.difficulty {
            0 | 1 => 1.,
            2 => 1.3,
            3 => 2.,
            _ => 2.5,
        };
        let roll = (low as f32 + fastrand::f32() * (high - low) as f32).round();
        let gain = (roll * self.parameter("himBadMult") * scale) as u16;
        let points = self.addictions.entry(after.to_owned()).or_default();
        let old = addiction_rank(*points);
        *points = points.saturating_add(gain).min(750);
        match addiction_rank(*points) {
            rank if rank <= old => None,
            1 => Some("info/addiction1"),
            2 => Some("info/addiction2"),
            _ => Some("info/addiction3"),
        }
    }

    /// UnitPlayer.setAddictions restores withdrawals after loading or detox.
    /// A live dose suppresses its own withdrawal until the dose wears off.
    pub(crate) fn restore_addictions(&mut self, data: &PipData) {
        for (id, &points) in &self.addictions {
            let rank = addiction_rank(points);
            if rank == 0
                || !data
                    .timed_effects
                    .get(id)
                    .is_some_and(|spec| spec.detoxifiable && spec.ranks == 3)
                || self.effects.iter().any(|active| {
                    active.id == *id || data.timed_effects[&active.id].after.as_ref() == Some(id)
                })
            {
                continue;
            }
            self.effects.push(ActiveEffect {
                id: id.clone(),
                seconds: 0.,
                rank,
                pulse: None,
                silent: false,
            });
        }
        self.recalculate(data);
    }

    pub(crate) fn rat_remaining(&self) -> Option<f32> {
        self.effects
            .iter()
            .find(|active| active.id == "potion_rat")
            .map(|active| active.seconds)
    }

    pub(crate) fn rat_form(&self) -> bool {
        self.rat_remaining().is_some()
    }

    /// Effect.unsetEff keeps the same effect slot when there is no room
    /// to stand. An early failed request must not shorten the original dose.
    pub(crate) fn defer_rat_end(&mut self) {
        if let Some(active) = self
            .effects
            .iter_mut()
            .find(|active| active.id == "potion_rat")
            && active.seconds < 20. / crate::room::REFERENCE_HZ
        {
            active.seconds = 29. / crate::room::REFERENCE_HZ;
        }
    }

    /// UnitPlayer.damage checks the projectile's extra effect before the
    /// crystal or armor can absorb it. Necrotic damage alone does not apply it.
    pub(crate) fn psychic_hit(&mut self, pip: &PipData, focus: &mut crate::play::Focus) {
        let effect = if fastrand::f32() < 0.33 {
            "horror"
        } else if fastrand::bool() {
            "vote"
        } else {
            "disorient"
        };
        if let Some(rule) = pip.timed_effects.get(effect)
            && self.add_effect(pip, effect, rule.seconds)
        {
            focus.notify(format!("eff_start/{effect}"));
        }
    }

    /// Unit.damage rolls these after a hit. Psychic effects instead run
    /// before absorption in UnitPlayer.damage.
    pub(crate) fn projectile_effect(
        &mut self,
        pip: &PipData,
        gear: &Protection,
        effect: ProjectileEffect,
        power: f32,
    ) -> Option<&'static str> {
        self.ranged_effect(pip, gear, effect.affliction()?, power)
    }

    pub(crate) fn ranged_effect(
        &mut self,
        pip: &PipData,
        gear: &Protection,
        effect: Affliction,
        power: f32,
    ) -> Option<&'static str> {
        let (id, kind, label, message) = match effect {
            Affliction::Cut => {
                if !gear.accepts_effect(self, 13) {
                    return None;
                }
                let fresh = self.bleeding <= 0.;
                self.bleeding += power;
                return fresh.then_some("info/cut");
            }
            Affliction::PinkCloud => (
                "pinkcloud",
                19,
                "eff/pinkcloud",
                Some("eff_start/pinkcloud"),
            ),
            Affliction::Poison => {
                if !gear.accepts_effect(self, 12) {
                    return None;
                }
                let fresh = self.poison <= 0.;
                self.poison += power;
                return fresh.then_some("info/poison");
            }
            // UnitPlayer sets doop. Weapon blindness is explicitly
            // excluded by Unit.damage even on an unshielded laser hit.
            Affliction::Blindness => return None,
            Affliction::Chemburn => ("chemburn", 10, "eff/chemburn", Some("eff_start/chemburn")),
            Affliction::Burning => ("burning", 3, "eff/burning", Some("eff_start/burning")),
            Affliction::Freezing => ("freezing", 11, "eff/freezing", None),
        };
        if !gear.accepts_effect(self, kind) {
            return None;
        }
        // Unit.damage labels a valid proc even when Unit.addEffect only
        // refreshes the old timer and does not repeat the HUD warning.
        self.hurt.status.get_or_insert(label);
        let added = self.apply_effect(pip, id, pip.timed_effects[id].seconds, Some(power));
        message.filter(|_| added)
    }

    /// Unit.damage applies ammoFire independently after the weapon effect.
    pub(in crate::play) fn incendiary_round(&mut self, pip: &PipData, power: f32) -> bool {
        // ammoFire is the last effect of this hit in Unit.damage.
        self.hurt.status = Some("eff/burning");
        self.apply_effect(
            pip,
            "burning",
            pip.timed_effects["burning"].seconds,
            Some(power),
        )
    }

    /// UnitSlime.control applies an effect only on a successful body attack.
    /// The burn uses base damage, before the contact roll and armor. Freezing
    /// has an icon and an expiry notice but no opening line in either locale.
    pub(crate) fn slime_contact(
        &mut self,
        pip: &PipData,
        kind: u8,
        base: f32,
    ) -> Option<&'static str> {
        let (id, dose) = match kind {
            10 => ("chemburn", Some(base / 5.)),
            11 => ("freezing", None),
            _ => return None,
        };
        let fresh = self.apply_effect(pip, id, pip.timed_effects[id].seconds, dose);
        (fresh && kind == 10).then_some("eff_start/chemburn")
    }

    /// Returns true only for a new slot. Refreshing a timer is silent.
    pub(crate) fn add_effect(&mut self, pip: &PipData, id: &str, seconds: f32) -> bool {
        self.apply_effect(pip, id, seconds, None)
    }

    /// Returns whether removal calls for a visible end notice.
    pub(crate) fn remove_effect(&mut self, pip: &PipData, id: &str) -> bool {
        let Some(i) = self.effects.iter().position(|active| active.id == id) else {
            return false;
        };
        let removed = self.effects.remove(i);
        if !pip.timed_effects[id].curves.is_empty() {
            self.recalculate(pip);
        }
        !removed.silent
    }

    /// Invent.usePotion calls unsetEff(false, true, false). The removed
    /// effects still announce their end, but cannot start an aftereffect.
    pub(in crate::play) fn dispel(
        &mut self,
        pip: &PipData,
        applies: impl Fn(&TimedEffect) -> bool,
    ) -> Vec<String> {
        self.effects
            .extract_if(.., |active| applies(&pip.timed_effects[&active.id]))
            .filter(|active| !active.silent)
            .map(|active| active.id)
            .collect()
    }

    pub(in crate::play) fn apply_effect(
        &mut self,
        pip: &PipData,
        id: &str,
        seconds: f32,
        dose: Option<f32>,
    ) -> bool {
        self.set_effect(pip, id, seconds, dose, false)
    }

    /// A physical chain uses the same effect as a ritual curse. Only the
    /// curse announces itself. Rebinding replaces the pin and the timer.
    pub(in crate::play) fn bind_chain(
        &mut self,
        pip: &PipData,
        player: &mut crate::motor::Player,
        anchor: bevy::prelude::Vec2,
    ) {
        self.set_effect(pip, "fetter", 10., None, true);
        player.bind_fetter(anchor);
    }

    pub(crate) fn drug_rank(&self, spec: &TimedEffect) -> Option<u8> {
        spec.after
            .as_ref()
            .map(|_| (self.parameter("himLevel") as u8).clamp(1, spec.ranks))
    }

    fn set_effect(
        &mut self,
        pip: &PipData,
        id: &str,
        seconds: f32,
        dose: Option<f32>,
        silent: bool,
    ) -> bool {
        let spec = &pip.timed_effects[id];
        let drug_rank = self.drug_rank(spec);
        // Effect.setEff only calls Pers.setParameters for stat changes.
        // A damage pulse with no curves must not rearm an idle autoAttack.
        let mut changed = !spec.curves.is_empty();
        if !spec.cancels.is_empty() {
            self.effects.retain(|a| {
                let remove = spec.cancels.contains(&a.id);
                changed |= remove && !pip.timed_effects[&a.id].curves.is_empty();
                !remove
            });
        }
        let slot = self.effects.iter_mut().find(|a| {
            a.id == id
                || spec.after.as_ref() == Some(&a.id)
                || (spec.meal && pip.timed_effects[&a.id].meal)
        });
        let added = slot.is_none();
        let remaining = match &slot {
            Some(old) if spec.stacks => (old.seconds + seconds).min(1000.),
            _ => seconds,
        };
        // Unit.addEffect refreshes the timer while retaining the stronger dose.
        let power = |default: f32| {
            let current = match slot.as_ref().and_then(|a| a.pulse) {
                Some(
                    EffectPulse::ChemicalBurn(value)
                    | EffectPulse::Burning(value)
                    | EffectPulse::PinkCloud(value),
                ) => value,
                _ => 0.,
            };
            dose.filter(|&value| value > 0.)
                .unwrap_or(default)
                .max(current)
        };
        let pulse = match spec.pulse {
            Some(EffectPulse::ChemicalBurn(base)) => Some(EffectPulse::ChemicalBurn(power(base))),
            Some(EffectPulse::Burning(base)) => Some(EffectPulse::Burning(power(base))),
            Some(EffectPulse::PinkCloud(base)) => Some(EffectPulse::PinkCloud(power(base))),
            pulse => pulse,
        };
        let active = ActiveEffect {
            id: id.into(),
            seconds: remaining,
            rank: drug_rank.unwrap_or_else(|| spec.rank(remaining)),
            pulse,
            silent,
        };
        if let Some(existing) = slot {
            changed |= existing.id != id && !pip.timed_effects[&existing.id].curves.is_empty();
            *existing = active;
        } else {
            self.effects.push(active);
        }
        if changed {
            self.recalculate(pip);
        }
        added
    }

    pub(super) fn tick_effects(
        &mut self,
        dt: f32,
        pip: &PipData,
        immersion: Option<Immersion>,
        mut expired: impl FnMut(&str, bool),
    ) -> RecoveryTick {
        let mut changed = false;
        let mut regeneration = 0.;
        let mut intoxication = 0.;
        let mut pink = 0.;
        let mut sacrifice = 0.;
        let mut fetter = false;
        let mut acid = 0.;
        let mut fire = None;
        let mut blind = false;
        let mut drip = false;
        self.effects.retain_mut(|active| {
            let spec = &pip.timed_effects[&active.id];
            if spec.persistent() || active.seconds == 0. {
                return true;
            }
            let before = active.seconds;
            active.seconds -= dt;
            // Effect.step pulses at full seconds before decrement, so the
            // first dose of regeneration acts on the next simulation tick.
            let pulses = before.floor() - active.seconds.max(0.).floor();
            match active.pulse {
                Some(EffectPulse::Regeneration(value)) => regeneration += value * pulses,
                Some(EffectPulse::PinkCloud(value)) => pink += value * pulses,
                Some(EffectPulse::ChemicalBurn(value)) => acid += value * pulses,
                Some(EffectPulse::Burning(value)) => {
                    // Effect.step runs secEffect before stepEffect. Swimming
                    // on a damage pulse leaves one last flame and expires
                    // normally. The flame clock restarts with each ignition.
                    if pulses > 0. && immersion.is_some_and(|water| water.swimming) {
                        active.seconds = 0.;
                        fire = Some(0.);
                    } else if (before * REFERENCE_HZ).floor()
                        > (active.seconds.max(0.) * REFERENCE_HZ).floor()
                    {
                        fire = Some(value * pulses);
                    }
                }
                None if active.id == "namok" => {
                    drip = pulses > 0. && !immersion.is_some_and(|water| water.swimming);
                }
                None if active.id == "blindness" => blind = pulses > 0.,
                None if active.id == "fetter" => fetter = pulses > 0.,
                None if active.id == "sacrifice" => {
                    // Effect.stepEffect hits once, on the fifth-to-last source tick.
                    let at = 5. / REFERENCE_HZ;
                    if before >= at && active.seconds < at {
                        sacrifice = self.max_health * 0.5;
                    }
                }
                Some(EffectPulse::Intoxication(value)) if active.rank == 4 => {
                    intoxication += value * pulses
                }
                _ => {}
            }
            if active.seconds <= 0. {
                changed |= !spec.curves.is_empty();
                if !active.silent {
                    expired(&active.id, spec.meal);
                }
                let Some(after) = &spec.after else {
                    return false;
                };
                // Effect.unsetEff replaces the existing slot. A subsequent
                // dose likewise replaces its own after-effect in place.
                active.id.clone_from(after);
                let next = &pip.timed_effects[after];
                changed |= !next.curves.is_empty();
                let rank = addiction_rank(self.addictions.get(after).copied().unwrap_or(0));
                active.seconds = if rank > 0 { 0. } else { next.seconds };
                active.rank = rank.max(1);
                active.pulse = next.pulse;
                return true;
            }
            if !spec.thresholds.is_empty() {
                let rank = spec.rank(active.seconds);
                changed |= active.rank != rank && !spec.curves.is_empty();
                active.rank = rank;
            }
            true
        });
        let recovered = self.regenerate(regeneration);
        if changed {
            self.recalculate(pip);
        }
        let mut bleeding = 0.;
        // Unit.step pulses bleeding, poison and harmful water on the same
        // one-second timer. Briefly surfacing cannot retrigger a pulse.
        // Intoxication uses the drink's own timer.
        let mut water = None;
        let mut poison = 0.;
        let contact = immersion.and_then(|water| water.damage);
        if self.wound_cooldown <= 0.
            && (self.bleeding > 0. || self.poison > 0. || contact.is_some())
        {
            water = contact;
            self.wound_cooldown = 1.;
            let decay = if self.difficulty >= 3 { 0.1 } else { 0.2 };
            bleeding = self.bleeding.sqrt();
            poison = self.poison.sqrt();
            self.bleeding = (self.bleeding - decay).max(0.);
            self.poison = (self.poison - decay).max(0.);
        }
        self.wound_cooldown = (self.wound_cooldown - dt).max(0.);
        RecoveryTick {
            water,
            recovered,
            bleeding,
            poison,
            intoxication,
            pink,
            sacrifice,
            fetter,
            acid,
            fire,
            blind,
            drip,
        }
    }

    fn regenerate(&mut self, amount: f32) -> f32 {
        if amount <= 0. || self.health <= 0. {
            return 0.;
        }
        let restored = self.recover_health(amount);
        self.bleeding = (self.bleeding - amount * 0.5).max(0.);
        for part in &mut self.organs {
            *part = (*part + amount).min(self.organ_hp);
        }
        self.blood = (self.blood + amount).min(self.organ_hp);
        self.update_trauma();
        restored
    }
}
