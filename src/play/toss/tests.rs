use super::*;

#[test]
#[ignore = "requires compiled weapon specs"]
fn explosives_scale_once_and_only_placed_mines_use_sapper() {
    let (catalog, pip) = crate::content::test_game().test_inventory();
    let mut modifier = WeaponStats::support(2.);
    modifier.skill = 1.5;
    modifier.confidence = 0.75;
    let fire = &pip.toss["molotov"];
    assert_eq!(
        fire.player_damage(&modifier, 3.),
        fire.damage * 1.25 * 2. * 0.75
    );
    let mine = &pip.toss["mine"];
    assert_eq!(mine.player_damage(&modifier, 3.), mine.damage * 1.25 * 3.);
    let gear = catalog.find(GoodKind::Weapon, &fire.id, 0).unwrap();
    let novice = Vitals::new(pip.physiology);
    let bonus = WeaponStats::new(&novice, pip.entry(catalog.get(gear)), Some(fire));
    assert_eq!(bonus.confidence, 0.75);
    #[cfg(feature = "client")]
    assert_eq!(bonus.sats_proficiency, 0.8);
    let enemy = Toss::enemy(gear, fire, Vec2::ZERO, Vec2::ONE, modifier.skill, 10., 1);
    assert_eq!(enemy.effects.critical.multiplier, 1.);
    assert!((enemy.effects.critical.chance - (0.1 * fire.crit + 0.1)).abs() < 1e-6);
    assert_eq!(enemy.damage, fire.damage * 1.25);
    assert_eq!(enemy.path.left, fire.ticks - 3);
    assert!(matches!(
        enemy.effects.affliction,
        Some(crate::play::Infliction {
            kind: crate::pip_data::Affliction::Burning,
            chance: 1.,
            power: 10.
        })
    ));

    use crate::progression::{Contribution, Operation, Step};
    let mut player = novice;
    player.bonuses.add_effect(Contribution {
        #[cfg(feature = "client")]
        source: "test",
        target: "modTarget",
        step: Step(Operation::Add, 10.),
    });
    let throw = |spec: &TossSpec| {
        let gear = catalog.find(GoodKind::Weapon, &spec.id, 0).unwrap();
        let stats = WeaponStats::new(&player, pip.entry(catalog.get(gear)), Some(spec));
        Toss::new(gear, spec, &player, &stats, Vec2::ZERO, Vec2::ONE, false)
            .burst(spec)
            .hit_effects()
    };
    assert_eq!(throw(&pip.toss["grenade"]).penetration, 1000.);
    let placed = throw(mine);
    assert!(placed.credits_player() && placed.weapon.is_none());
    assert_eq!(placed.penetration, 0.);
}

// Test geometry against the original, compiled tile cuts and barriers. No
// character input, timing script, or game loop participates in these checks.
#[test]
#[ignore = "requires compiled trial maps"]
fn trial_toss_paths_reach_the_switches_through_the_authored_openings() {
    use crate::room::expedition::Library;
    use std::collections::{BTreeMap, BTreeSet};
    let game = crate::content::test_game();
    let books: BTreeMap<String, Library> = game.decode("libraries").unwrap();
    let (catalog, pip) = game.test_inventory();
    let room = |name| {
        &books["random_plant"]
            .templates
            .iter()
            .find(|t| t.name == name)
            .unwrap()
            .room
    };
    let mut player = Vitals::new(pip.physiology);
    player.progress.skills.insert("explosives".into(), 9);
    player.bonuses = player.progress.bonuses(&pip.progression);
    let spec = &pip.toss["dinamit"];
    let gear = catalog.find(GoodKind::Weapon, &spec.id, 0).unwrap();
    let def = catalog.get(gear);
    let entry = pip.entry(def);
    let bonus = WeaponStats::new(&player, entry, Some(spec));
    assert!(pip.sats_for(def).is_some_and(|s| s.hide_chance && !s.melee));
    let arc = ArcSpec::new(spec, &bonus);
    let reached = |room: &Room, p: Vec2| -> BTreeSet<usize> {
        room.trial
            .as_ref()
            .unwrap()
            .goals
            .iter()
            .copied()
            .filter(|&i| {
                let obj = &room.objects[i];
                obj.impact
                    .is_some_and(|switch| switch.accepts(obj, spec.kind))
                    && burst::Wave::default()
                        .contact(
                            traps::explosion(
                                p,
                                spec.radius / TILE,
                                spec.damage,
                                spec.force,
                                Periodic::Discharge,
                            ),
                            room,
                            obj.center.into(),
                            obj.size.into(),
                            true,
                        )
                        .scale
                        > 0.
            })
            .collect()
    };

    // A narrow cut above the sealed window accepts a levitated item.
    let low = room("buttons1");
    let mut held = arc.launch(vec2(25., 10.6), vec2(25., 10.6), 0.);
    let button = *low
        .trial
        .as_ref()
        .unwrap()
        .goals
        .iter()
        .min_by(|&&a, &&b| low.objects[a].center[1].total_cmp(&low.objects[b].center[1]))
        .unwrap();
    let goal = Vec2::from(low.objects[button].center);
    while held.left > 0 {
        let cursor = if held.pos.x < 29. {
            vec2(goal.x, 10.6)
        } else {
            goal
        };
        held.step(low, Some((cursor, default()))).unwrap();
    }
    assert!(reached(low, held.pos).contains(&button), "{:?}", held.pos);

    // The same deterministic arc that the planner shows must reach the
    // far channels. The first one uses levitation around its baffle.
    let gallery = room("buttons3");
    let mut hits = BTreeSet::new();
    // The grate is above the window. Launch from the shelf opposite
    // it, not from the room floor below the opening.
    let start = vec2(18.5, 13.025 + 0.7 * gallery.player.height);
    for x in 40..=94 {
        'shot: for y in 2..=46 {
            let mut path = arc.launch(start, vec2(x as f32, y as f32) * 0.5, 0.);
            while path.left > 0 {
                if path.step(gallery, None).is_none() {
                    continue 'shot;
                }
            }
            hits.extend(reached(gallery, path.pos));
        }
    }
    // Isolate the two bends at the foot of the first shaft. No free
    // ballistic arc reaches around them, but a lifted object should fit.
    let mut near = arc.launch(vec2(20.5, 7.5), vec2(20.5, 7.5), 0.);
    for corner in [
        vec2(22.5, 7.5),
        vec2(22.5, 5.5),
        vec2(20.5, 5.5),
        vec2(20.5, 2.5),
    ] {
        for _ in 0..28 {
            near.step(gallery, Some((corner, default()))).unwrap();
        }
    }
    while near.left > 0 {
        near.step(gallery, None).unwrap();
    }
    hits.extend(reached(gallery, near.pos));
    let missed: Vec<_> = gallery
        .trial
        .as_ref()
        .unwrap()
        .goals
        .iter()
        .filter(|i| !hits.contains(i))
        .map(|i| gallery.objects[*i].center)
        .collect();
    assert!(
        missed.is_empty(),
        "unreachable switches {missed:?}, nearest landing {:?}",
        near.pos
    );
}

#[test]
fn grenades_escape_open_edges_but_bounce_on_actual_walls() {
    let mut room = crate::creature::tests::arena();
    let shot = Path {
        pos: vec2(1.1, 2.5),
        body: Motion {
            velocity: vec2(-0.5, 0.) * REFERENCE_HZ,
            ..default()
        },
        left: 12,
        motion: TossMotion::Free,
        shell: None,
    };
    let mut free = shot;
    assert_eq!(free.step(&room, None), Some(0.));
    assert_eq!(free.step(&room, None), Some(0.));
    assert_eq!(free.step(&room, None), None);

    for (name, train, base) in [
        ("rbl/room_-1_0", false, false),
        ("rbl/room_1_0", true, false),
        ("rbl/room_0_0", false, true),
    ] {
        let mut sandbox = room.clone();
        sandbox.region = "rbl".into();
        sandbox.name = name.into();
        sandbox.train = train;
        sandbox.base = base;
        assert_eq!(sandbox.practice(), !base);
        let mut grenade = shot;
        for _ in 0..3 {
            assert!(grenade.step(&sandbox, None).is_some());
        }
        assert!(grenade.body.velocity.x > 0. && grenade.pos.x >= 0.);
        assert_eq!(grenade.left, 9);
    }

    room.tiles[16].solid = true;
    let mut bounced = shot;
    assert!(bounced.step(&room, None).unwrap() > 0.);
    assert!(bounced.body.velocity.x > 0.);

    let mut high = shot;
    high.pos = vec2(4., 4.99);
    high.body.velocity = Vec2::Y * (0.1 * REFERENCE_HZ);
    let mut sky = high;
    assert!(high.step(&room, None).is_some() && high.pos.y > 5.);
    room.open_sky = true;
    assert_eq!(sky.step(&room, None), None);
    let mut crossing = shot;
    assert_eq!(crossing.step(&room, None), Some(0.));
}

#[test]
fn held_explosives_stop_at_open_edges_without_losing_their_fuse() {
    let mut room = crate::creature::tests::arena();
    room.tiles.fill(default());
    let limit = vec2(room.columns as f32, room.rows as f32);
    for motion in [TossMotion::Free, TossMotion::Sticky, TossMotion::Remote] {
        for dir in [Vec2::NEG_X, Vec2::X, Vec2::NEG_Y, Vec2::Y] {
            let cursor = limit * 0.5 + dir * limit;
            let mut shot = Path {
                pos: limit * 0.5 + dir * (limit * 0.5 - Vec2::splat(0.5)),
                body: Motion {
                    velocity: dir * REFERENCE_HZ,
                    ..default()
                },
                left: 12,
                motion,
                shell: motion.placed().then(|| shell("x37")),
            };
            for _ in 0..2 {
                assert_eq!(shot.step(&room, Some((cursor, default()))), Some(0.));
            }
            let half = shot.size() * 0.5 - Vec2::splat(1e-6);
            assert!(
                shot.pos.cmpge(half).all() && shot.pos.cmple(limit - half).all(),
                "{motion:?} {dir:?} at {:?}, allowed {half:?}..{:?}",
                shot.pos,
                limit - half,
            );
            assert_eq!(shot.left, 10);
            if !motion.placed() && dir == Vec2::NEG_X {
                shot.body.launch(dir * REFERENCE_HZ, 1);
                assert_eq!(shot.step(&room, None), None);
            }
        }
    }
}

#[test]
fn placed_motion_waits_for_activation_instead_of_running_the_flight_clock() {
    let start = vec2(2., 2.);
    let launch = |motion| {
        ArcSpec {
            speed: 1.,
            skill: 1.,
            ticks: 10,
            motion,
            shell: motion.placed().then(|| shell("mine")),
        }
        .launch(start, vec2(4., 2.), 0.)
    };
    for motion in [TossMotion::Proximity, TossMotion::Remote] {
        let path = launch(motion);
        assert_eq!(path.pos, start);
        assert_eq!(path.body.velocity, Vec2::ZERO);
        assert_eq!(path.left, 10);
    }
    assert_ne!(launch(TossMotion::Free).body.velocity, Vec2::ZERO);
    let mut room = crate::creature::tests::arena();
    room.tiles[8 + 2].shelf = true;
    let mut mine = launch(TossMotion::Proximity);
    mine.pos = vec2(2.5, 3.);
    for _ in 0..60 {
        mine.travel(&room, None).unwrap();
    }
    assert!(mine.body.grounded);
    assert!((mine.pos.y - mine.size().y * 0.5 - 2.).abs() < 1e-6);
    mine.body.thrown = 30;
    // The timer removes only the beam. The floor remains solid, and
    // moving an armed mine does not start the explosion countdown.
    for _ in 0..60 {
        mine.travel(&room, None).unwrap();
    }
    assert!(mine.body.grounded && mine.body.thrown == 0);
    assert!((mine.pos.y - mine.size().y * 0.5 - 1.).abs() < 1e-6);
    assert_eq!(mine.left, 10);
}

fn test_toss(id: &str, motion: TossMotion) -> Toss {
    use crate::catalog::{Definition, Detail, Role};
    let catalog = Catalog::build(vec![Definition {
        name: id.into(),
        variant: 0,
        role: Role::Equipment,
        alicorn_only: false,
        detail: Detail::Hidden,
    }])
    .unwrap();
    Toss {
        id: TossId::new(),
        gear: catalog.find(GoodKind::Weapon, id, 0).unwrap(),
        path: Path {
            pos: vec2(2., 3.),
            body: default(),
            left: 4,
            motion,
            shell: motion.placed().then(|| shell(id)),
        },
        previous: Vec2::ZERO,
        elapsed: 0.,
        angle: 0.,
        angular_speed: 0.,
        base_offset: 0.,
        damage: 170.,
        radius: 180. / TILE,
        effects: HitEffects::plain(),
        sense_contact: false,
        sapper: true,
        attached: None,
        exit: None,
        crossed: false,
        reload: 0,
        waiting: motion.placed().then(proximity::Sensor::placed),
        disarm_failures: default(),
    }
}

#[test]
fn toss_pointer_follows_interpolated_flight_and_rotated_shells() {
    let mut grenade = test_toss("grenade", TossMotion::Free);
    grenade.previous = grenade.center() - Vec2::X * (20. / TILE);
    grenade.elapsed = 0.5;
    let visible = grenade.previous + Vec2::X * (10. / TILE);
    assert!(grenade.label_anchor().distance(visible) < 1e-6);
    assert!(grenade.contains_pointer(visible + vec2(-14., 14.) / TILE));
    assert!(grenade.contains_pointer(visible + vec2(14., 0.) / TILE));
    assert!(!grenade.contains_pointer(visible + vec2(16., 0.) / TILE));

    let mut charge = test_toss("x37", TossMotion::Remote);
    charge.previous = charge.center();
    charge.angle = std::f32::consts::FRAC_PI_2;
    let bottom = charge.center() - Vec2::Y * (shell("x37").size.x * 0.5);
    assert!(charge.label_anchor().distance(bottom) < 1e-6);
    let hit = |x, y| charge.contains_pointer(charge.center() + vec2(x, y) / TILE);
    assert!(hit(0., -13.));
    assert!(!hit(13., 0.));
    assert!(!hit(-9., -11.)); // Above the sloping shoulder of the rotated shell.
}

#[test]
fn only_live_placed_mines_keep_their_fuse_and_health_on_return() {
    let mut mine = test_toss("mine", TossMotion::Proximity);
    mine.path.body.grounded = true;
    mine.disarm_failures.record();
    assert!(mine.for_return(Health(0.)).is_none());
    let hp = Health(0.);
    let mut pending = mine.for_departure().unwrap();
    assert!(!hp.alive() && pending.mechanism(Some(&hp)).is_none());
    pending.path.left = 0;
    assert!(pending.for_departure().is_none());
    let (restored, hp) = mine.for_return(Health(3.)).unwrap();
    assert_eq!((restored.center(), hp.0), (mine.center(), 3.));
    #[cfg(feature = "client")]
    assert!((restored.pose().0.y - 4.625 / TILE - restored.foot().y).abs() < 1e-6);
    let trap = restored.mechanism(Some(&hp)).unwrap();
    assert_eq!(trap.failures, mine.disarm_failures);
    let mut casing = hp;
    for kind in [4, 6, 7] {
        assert!(!restored.hit_charge(&mut casing, kind, || unreachable!()));
    }
    assert!(restored.hit_charge(&mut casing, 8, || 2.));
    assert_eq!(casing.0, 1.);
    assert!(restored.hit_charge(&mut casing, 8, || 2.));
    assert!(!restored.hit_charge(&mut casing, 8, || unreachable!()));
    mine.trigger();
    mine.path.left = 2;
    let (active, _) = mine.for_return(hp).unwrap();
    assert!(active.waiting.is_none() && active.path.left == 2);

    let mut room = crate::creature::tests::arena();
    room.tiles[8 + 2].slope = 1;
    let mut tilted = restored.clone();
    tilted.path.pos = vec2(2.5, 3.);
    tilted.path.body = default();
    for _ in 0..crate::SIMULATION_HZ {
        tilted.move_charge(&room, None, 1. / crate::SIMULATION_HZ as f32, None);
    }
    tilted.previous = tilted.path.pos;
    assert!(tilted.path.resting() && tilted.waiting.is_some());
    let (pivot, pitch) = tilted.pose();
    assert!((pitch - std::f32::consts::FRAC_PI_4).abs() < 1e-5);
    let outline = shell("mine");
    for vertex in outline.vertices().take(2) {
        let point = pivot + Rot2::radians(pitch) * (vertex - outline.origin);
        assert!((point.y - (point.x - 1.)).abs() < 1e-5);
    }
    mine.path.motion = TossMotion::Sticky;
    mine.path.shell = None;
    mine.attached = Some(7);
    let (mut stuck, hp) = mine.for_return(hp).unwrap();
    assert_eq!(stuck.attached, Some(7));
    assert!(stuck.selectable() && stuck.mechanism(Some(&hp)).is_some());
    let entry = vec2(1., 3.);
    stuck.exit = Some(Exit {
        outward: IVec2::X,
        velocity: Vec2::X,
    });
    stuck.enter_room(entry);
    assert_eq!(
        (stuck.center(), stuck.previous, stuck.path.left),
        (entry, entry, 2)
    );
    assert!(stuck.attached.is_none() && stuck.mechanism(Some(&hp)).is_none());
    let (moving, remaining) = stuck.for_return(hp).unwrap();
    assert_eq!((moving.path.left, remaining.0), (2, hp.0));
    assert_eq!(moving.path.body.velocity, Vec2::X);
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires the compiled throw and inventory tables"]
fn grounded_c4_can_be_selected_disarmed_recovered_or_shot() {
    let (mut world, mut hit, old_target, _) = strike::mortal_target();
    world.despawn(old_target);
    let mut room = crate::creature::tests::arena();
    room.sight.clear = true;
    let player = Player::new(vec2(1.5, 1.));
    let mut sight = vision::Vision::default();
    sight.enter(&room, [0; 3], &player);
    *world.query::<&mut Player>().single_mut(&mut world).unwrap() = player;
    world.insert_resource(room);
    world.insert_resource(sight);
    world.init_resource::<crate::room::picking::Silhouettes>();
    world.init_resource::<sats::Sats>();
    world.init_resource::<Messages<burst::Burst>>();
    world.init_resource::<Messages<crate::hud::Remark>>();
    world.insert_resource(Controls::holding(&[Action::Interact]));
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_secs_f32(1. / REFERENCE_HZ));
    let start = vec2(2.5, 1.01);
    world.insert_resource(Pointer(Some(start)));
    let gear = world
        .resource::<Catalog>()
        .find(GoodKind::Weapon, "exc4", 0)
        .unwrap();
    let spec = &world.resource::<crate::pip_data::PipData>().toss["exc4"];
    let path = ArcSpec::new(spec, &WeaponStats::support(1.)).launch(start, start, 0.);
    let charge = Toss::launched(gear, spec, path, spec.damage, HitEffects::plain());
    assert!(charge.mechanism(None).is_none());
    let mut tick = Schedule::default();
    tick.add_systems((advance, interaction::interact).chain());
    let first = world.spawn(charge.clone()).id();
    tick.run(&mut world);
    let focus = world.resource::<Focus>();
    assert_eq!(focus.selected, Some(first));
    assert!(focus.can_use && focus.working.unwrap().duration > 0.);
    // Resolve just the last step of a guaranteed successful attempt.
    for _ in 0..20 {
        world
            .get_mut::<Toss>(first)
            .unwrap()
            .disarm_failures
            .record();
    }
    world
        .resource_mut::<Focus>()
        .working
        .as_mut()
        .unwrap()
        .remaining = 0.;
    tick.run(&mut world);
    assert!(world.get::<Toss>(first).is_none());
    assert_eq!(world.query::<&Drop>().single(&world).unwrap().id, "exc4");
    assert!(world.resource::<Messages<burst::Burst>>().is_empty());

    world.insert_resource(Controls::default());
    let second = world.spawn(charge).id();
    world
        .query::<&mut Inventory>()
        .single_mut(&mut world)
        .unwrap()
        .set_rat(true);
    tick.run(&mut world);
    let focus = world.resource::<Focus>();
    assert_eq!(focus.selected, Some(second));
    assert!(!focus.can_use);
    let hp = world.get::<Health>(second).unwrap().0;
    assert_eq!(hp, 10.);
    strike::support_hit(&mut world.commands(), second, start, hp, 2);
    world.flush();
    hit.run(&mut world);
    tick.run(&mut world);
    assert!(world.get::<Toss>(second).is_none());
    assert_eq!(world.resource::<Messages<burst::Burst>>().len(), 1);
}

#[test]
#[ignore = "requires compiled weapon specs"]
fn departed_grenade_expires_at_the_edge_and_remote_fuse_waits_for_reload() {
    let (catalog, pip) = crate::content::test_game().test_inventory();
    let room = crate::creature::tests::arena();
    // Rest the X-37 on the floor. Its antenna makes it taller than half
    // a tile, so the old fixed center put its base inside the ground.
    let start = vec2(2.5, 1. + shell("x37").size.y * 0.5);
    assert!(can_place(&room, start, &pip.toss["x37"]));
    let make = |spec: &TossSpec| {
        let gear = catalog.find(GoodKind::Weapon, &spec.id, 0).unwrap();
        let path = ArcSpec::new(spec, &WeaponStats::support(1.)).launch(start, start, 0.);
        Toss::launched(gear, spec, path, spec.damage, HitEffects::plain())
    };
    let hp = Some(Health(1.));
    let remote = &pip.toss["x37"];
    let clear = |_: Vec2, _: i32| false;
    let mut warnings = 0;
    let mut advance =
        |item: &mut Toss, health, room: &Room, frames, target: &dyn Fn(Vec2, i32) -> bool| {
            let spec = &pip.toss[catalog.get(item.gear).name.as_ref()];
            item.step_offscreen(
                health,
                room,
                spec,
                frames,
                None,
                target,
                |_| false,
                &mut |key, _| {
                    if key == remote.warning {
                        warnings += 1;
                    }
                },
            )
        };
    // A gunshot after the last fuse tick must bypass the normal reload
    // delay, even if the player was evacuated in the same frame.
    let dead = Some(Health(0.));
    let mut destroyed = make(remote).for_departure().unwrap();
    let detonation = advance(&mut destroyed, dead, &room, 0., &clear).unwrap();
    assert_eq!(detonation.center, proximity::blast_center(destroyed.foot()));
    assert!(destroyed.for_departure().is_none());
    assert!(advance(&mut destroyed, dead, &room, 1., &clear).is_none());

    // A stack can land on this X-37 before its first 30 Hz fuse tick.
    let mut falling = make(remote);
    falling.path.pos.y += 1. / TILE;
    falling.launch(Vec2::NEG_Y * 10., 0);
    falling.angular_speed = 2.;
    let mut falling = falling.for_departure().unwrap();
    let dt = 1. / crate::SIMULATION_HZ as f32;
    advance(&mut falling, hp, &room, dt * REFERENCE_HZ, &clear);
    assert!(falling.path.resting());
    let (center, rotation) = falling.shell_pose(shell("x37"));
    assert!(center.distance(start) < 1e-6);
    assert!((rotation.as_radians() - 2. * dt).abs() < 1e-6);

    let mut mine = make(remote);
    mine.trigger();
    let mut mine = mine.for_departure().unwrap();
    let left = mine.path.left;
    assert!(advance(&mut mine, hp, &room, 75., &clear).is_none());
    assert_eq!(mine.path.left, left);
    let blast = advance(&mut mine, hp, &room, f32::from(left), &clear).unwrap();
    assert!(advance(&mut mine, hp, &room, 1., &clear).is_none());
    assert!(mine.spent());
    assert_eq!(blast.center, proximity::blast_center(mine.foot()));

    let mut shaft = room.clone();
    shaft.tiles[..8].fill(default());
    for id in ["x37", "mine"] {
        let spec = &pip.toss[id];
        let mut charge = make(spec);
        charge.trigger();
        charge.reload = 0;
        charge.launch(-Vec2::Y * 2. * REFERENCE_HZ, 1);
        let left = charge.path.left;
        advance(&mut charge, hp, &shaft, 1., &clear);
        assert_eq!(charge.outward(), Some(IVec2::NEG_Y));
        let mut lost = charge.clone();
        lost.blocked_exit(true);
        assert!(lost.spent());
        let velocity = charge.path.body.velocity;
        assert!(velocity.y < 0.);
        charge.enter_room(vec2(2.5, 4.));
        assert_eq!(charge.path.body.velocity, velocity);
        assert_eq!(charge.path.left, left - 1);
        assert!(charge.waiting.is_none() && charge.effects.credits_player());
    }

    let frag = &pip.toss["grenade"];
    let mut last_tick = make(frag);
    last_tick.path.left = 1;
    last_tick.launch(-Vec2::Y * 2. * REFERENCE_HZ, 1);
    let burst = advance(&mut last_tick, None, &shaft, 1., &clear).unwrap();
    assert_eq!(burst.center.y, 0.);
    assert!(last_tick.spent() && last_tick.outward().is_none());
    let mut grenade = make(frag);
    grenade.launch(-Vec2::X * 4. * REFERENCE_HZ, 1);
    let mut grenade = grenade.for_departure().unwrap();
    assert!(!grenade.crossed && grenade.for_return(Health(1.)).is_none());
    assert!(advance(&mut grenade, None, &room, 1., &clear).is_none());
    assert_eq!(grenade.outward(), Some(IVec2::NEG_X));
    let mut sent = grenade.clone();
    grenade.blocked_exit(false);
    assert!(grenade.spent());
    let mut journey = Journey::default();
    let to = [-1, 0, 0];
    journey.region.rooms.insert(to, room.clone());
    let hull = sent.passage_bounds();
    let boundary = journey.passage(&room, hull.center(), hull.size(), sent.outward().unwrap());
    let Some(Boundary::Passage(dest, center)) = boundary else {
        panic!("the low arc clears the floor")
    };
    assert_eq!(dest, to);
    let left = sent.path.left;
    sent.enter_room(center);
    assert!(sent.crossed && sent.outward().is_none());
    assert_eq!(sent.previous, center);
    // Crossing preserves the fuse. Only Grenadier should detonate on the
    // opponent at the end of the first step in the adjacent room.
    let mut contact = sent.clone();
    contact.sense_contact = true;
    let opponent = |point: Vec2, side| point.x < center.x && side == proximity::PLAYER;
    advance(&mut sent, None, &room, 1., &opponent);
    assert_eq!(sent.path.left, left - 1);
    assert!(sent.center().x < center.x);
    let burst = advance(&mut contact, None, &room, 1., &opponent).unwrap();
    assert_eq!(burst.center, sent.center());

    let mut remote_mine = make(remote);
    remote_mine.launch(Vec2::NEG_X * (4. * REFERENCE_HZ), 45);
    advance(&mut remote_mine, hp, &room, 1., &clear);
    assert!(
        remote_mine.outward().is_none() && !remote_mine.spent() && remote_mine.waiting.is_some()
    );
    assert!(remote_mine.foot().x > 0.);
    assert_eq!(remote_mine.path.body.velocity.x, 0.);
    assert_eq!(warnings, 1);
}
