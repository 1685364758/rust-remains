use super::*;

const STEP: f32 = REFERENCE_HZ / crate::SIMULATION_HZ as f32;

#[test]
#[ignore = "requires compiled weapon specs"]
fn explosives_scale_once_and_only_placed_mines_use_sapper() {
    let (catalog, pip) = crate::content::inventory_tables();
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
    assert_eq!(enemy.path.left, f32::from(fire.ticks - 3));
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
    use std::collections::BTreeSet;
    let (catalog, pip) = crate::content::inventory_tables();
    let room = |name| {
        &crate::content::LIBRARIES["random_plant"]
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
    while held.left > 0. {
        let cursor = if held.pos.x < 29. {
            vec2(goal.x, 10.6)
        } else {
            goal
        };
        held.step(low, Some((cursor, default())), STEP).unwrap();
    }
    assert!(reached(low, held.pos).contains(&button), "{:?}", held.pos);

    // The same deterministic arc that the planner shows must reach the
    // far channels. The first one uses levitation around its baffle.
    let gallery = room("buttons3");
    let mut hits = BTreeSet::new();
    // The grate is above the window. Launch from the shelf opposite
    // it, not from the room floor below the opening.
    let start = vec2(18.5, 13.025 + 0.7 * gallery.player.height);
    // One reachable aim point per open channel, from the same shelf.
    for aim in [
        vec2(36.5, 1.),
        vec2(44.5, 17.5),
        vec2(45.5, 8.5),
        vec2(38., 22.5),
        vec2(23.5, 20.),
        vec2(33., 15.5),
    ] {
        let mut path = arc.launch(start, aim, 0.);
        while path.left > 0. {
            path.step(gallery, None, STEP).unwrap();
        }
        hits.extend(reached(gallery, path.pos));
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
        let end = near.left - 28.;
        while near.left > end {
            near.step(gallery, Some((corner, default())), STEP).unwrap();
        }
    }
    while near.left > 0. {
        near.step(gallery, None, STEP).unwrap();
    }
    hits.extend(reached(gallery, near.pos));
    for goal in &gallery.trial.as_ref().unwrap().goals {
        assert!(
            hits.contains(goal),
            "unreachable switch at {:?}",
            gallery.objects[*goal].center
        );
    }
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
        left: 12.,
        motion: TossMotion::Free,
        shell: None,
    };
    let mut free = shot;
    assert_eq!(free.step(&room, None, 1.), Some(0.));
    assert_eq!(free.step(&room, None, 1.), Some(0.));
    assert_eq!(free.step(&room, None, 1.), None);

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
            assert!(grenade.step(&sandbox, None, 1.).is_some());
        }
        assert!(grenade.body.velocity.x > 0. && grenade.pos.x >= 0.);
        assert_eq!(grenade.left, 9.);
    }

    room.tiles[16].solid = true;
    let mut bounced = shot;
    assert!(bounced.step(&room, None, STEP).unwrap() > 0.);
    assert_eq!(bounced.left, shot.left - STEP);
    assert!(bounced.body.velocity.x > 0.);

    let mut high = shot;
    high.pos = vec2(4., 4.99);
    high.body.velocity = Vec2::Y * (0.1 * REFERENCE_HZ);
    let mut sky = high;
    assert!(high.step(&room, None, STEP).is_some() && high.pos.y > 5.);
    room.open_sky = true;
    assert_eq!(sky.step(&room, None, STEP), None);
    let mut crossing = shot;
    assert_eq!(crossing.step(&room, None, STEP), Some(0.));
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
                left: 12.,
                motion,
                shell: motion.placed().then(|| shell("x37")),
            };
            for _ in 0..2 {
                assert_eq!(shot.step(&room, Some((cursor, default())), 1.), Some(0.));
            }
            let half = shot.size() * 0.5 - Vec2::splat(1e-6);
            assert!(
                shot.pos.cmpge(half).all() && shot.pos.cmple(limit - half).all(),
                "{motion:?} {dir:?} at {:?}, allowed {half:?}..{:?}",
                shot.pos,
                limit - half,
            );
            assert_eq!(shot.left, 10.);
            if !motion.placed() && dir == Vec2::NEG_X {
                shot.body.launch(dir * REFERENCE_HZ, 1);
                assert_eq!(shot.step(&room, None, 1.), None);
            }
        }
    }
}

#[test]
fn placed_preview_starts_at_rest_and_a_thrown_mine_falls_through_beams() {
    let start = vec2(2., 2.);
    let launch = |motion| {
        ArcSpec {
            speed: 1.,
            skill: 1.,
            ticks: 120,
            motion,
            shell: motion.placed().then(|| shell("mine")),
        }
        .launch(start, vec2(4., 2.), 0.)
    };
    for motion in [TossMotion::Proximity, TossMotion::Remote] {
        let path = launch(motion);
        assert_eq!(path.pos, start);
        assert_eq!(path.body.velocity, Vec2::ZERO);
    }
    assert_ne!(launch(TossMotion::Free).body.velocity, Vec2::ZERO);
    let mut room = crate::creature::tests::arena();
    room.tiles[8 + 2].shelf = true;
    let mut mine = launch(TossMotion::Proximity);
    mine.pos = vec2(2.5, 3.);
    for _ in 0..2 * crate::SIMULATION_HZ {
        mine.step(&room, None, STEP).unwrap();
    }
    assert!(mine.body.grounded);
    assert!((mine.pos.y - mine.size().y * 0.5 - 2.).abs() < 1e-6);
    mine.body.thrown = 30.;
    // The throw ignores only the beam. The floor remains solid.
    for _ in 0..2 * crate::SIMULATION_HZ {
        mine.step(&room, None, STEP).unwrap();
    }
    assert!(mine.body.grounded && mine.body.thrown == 0.);
    assert!((mine.pos.y - mine.size().y * 0.5 - 1.).abs() < 1e-6);
}

fn test_toss(id: &str, motion: TossMotion) -> Toss {
    use crate::catalog::Role;
    let catalog = Catalog::fixture(&[(id, Role::Equipment)]);
    Toss {
        id: TossId::new(),
        gear: catalog.find(GoodKind::Weapon, id, 0).unwrap(),
        path: Path {
            pos: vec2(2., 3.),
            body: default(),
            left: 4.,
            motion,
            shell: motion.placed().then(|| shell(id)),
        },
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
        reload: 0.,
        waiting: motion.placed().then(proximity::Sensor::placed),
        disarm_failures: default(),
    }
}

#[test]
#[ignore = "requires compiled weapon specs"]
fn flight_moves_each_physics_step_but_expires_on_the_authored_arc() {
    let (_, pip) = crate::content::inventory_tables();
    let spec = &pip.toss["grenade"];
    let room = crate::creature::tests::arena();
    let mut grenade = test_toss("grenade", TossMotion::Free);
    let start = grenade.center();
    grenade.launch(Vec2::X * 6., 0);
    let mut step = move || {
        let before = grenade.center();
        let hit = grenade.step_offscreen(
            None,
            &room,
            spec,
            STEP,
            None,
            |_, _| false,
            |_| false,
            &mut |_, _| {},
        );
        assert!(grenade.center().x > before.x);
        assert_eq!(grenade.pose().0, grenade.center());
        hit
    };
    for _ in 0..(4. / STEP).floor() as usize {
        assert!(step().is_none());
    }
    let end = step().unwrap().center;
    // PhisBullet applies gravity before each move, dropping 1 + 2 + 3 + 4 px.
    let expected = start + vec2(6. * 4. / REFERENCE_HZ, -10. / TILE);
    assert!(end.distance(expected) < 1e-5);
}

fn charge_scene(room: Room) -> App {
    let mut app = crate::physics::test_app();
    spawn_static_terrain(&mut app.world_mut().commands(), &room);
    app.world_mut().flush();
    app.insert_resource(room)
        .add_message::<SpatialCue>()
        .add_systems(FixedUpdate, rigid::prepare)
        .add_systems(FixedPostUpdate, rigid::finish.after(PhysicsSystems::Last));
    app.finish();
    app.cleanup();
    app
}

#[test]
fn remote_charge_rolls_down_both_stair_directions() {
    for dx in [1_i32, -1] {
        let mut room = crate::creature::tests::arena();
        for n in 0..2 {
            room.tiles[((1 + n) * 8 + 3 + n * dx) as usize].slope = dx as i8;
        }
        let mut app = charge_scene(room);
        let mut charge = test_toss("x37", TossMotion::Remote);
        let x = 3.5 + dx as f32 * 0.6;
        charge.path.pos = vec2(x, 3.3);
        let id = app.world_mut().spawn(charge).id();
        for _ in 0..crate::SIMULATION_HZ / 2 {
            app.update();
        }
        let charge = app.world().get::<Toss>(id).unwrap();
        assert!(
            (x - charge.center().x) * dx as f32 > 0.25,
            "{dx} {:?}",
            charge.center()
        );
    }
}

#[test]
fn remote_charge_settles_on_its_hull_and_can_be_pushed_by_a_crate() {
    let mut app = charge_scene(crate::creature::tests::arena());
    let mut charge = test_toss("x37", TossMotion::Remote);
    charge.angle = 0.48;
    charge.angular_speed = -0.3;
    charge.path.pos = vec2(3., 2.);
    let id = app.world_mut().spawn(charge).id();
    let mut mine = test_toss("mine", TossMotion::Proximity);
    mine.path.body.grounded = true;
    let mine_at = mine.center();
    let passive = app.world_mut().spawn(mine).id();
    for _ in 0..2 * crate::SIMULATION_HZ {
        app.update();
    }
    let charge = app.world().get::<Toss>(id).unwrap();
    assert_eq!(app.world().get::<Toss>(passive).unwrap().center(), mine_at);
    assert!((charge.foot().y - 1.).abs() < 0.02);
    assert!(charge.angle.abs() < 0.03, "tilt {}", charge.angle);
    let x = charge.center().x;
    app.world_mut().spawn((
        Layer::movable(Collider::rectangle(1., 1.)),
        Position::from_xy(x - 1., 1.5),
        LinearVelocity(Vec2::X * 5.),
    ));
    for _ in 0..crate::SIMULATION_HZ / 4 {
        app.update();
    }
    let pushed = app.world().get::<Toss>(id).unwrap();
    assert!(pushed.center().x > x + 0.25);
    assert!(pushed.foot().y > 0.97);

    // A telekinetic throw can roll along a wall, but cannot leave sideways.
    let mut thrown = test_toss("x37", TossMotion::Remote);
    thrown.path.pos = vec2(0.6, 2.);
    thrown.launch(Vec2::NEG_X * (4. * REFERENCE_HZ), 45);
    let thrown = app.world_mut().spawn(thrown).id();
    app.update();
    let thrown = app.world().get::<Toss>(thrown).unwrap();
    assert!(thrown.bounds().min.x >= -1e-5 && thrown.path.body.velocity.x >= 0.);
    assert!(thrown.outward().is_none() && thrown.waiting.is_some());
}

#[test]
fn toss_pointer_follows_flight_and_rotated_shells() {
    let grenade = test_toss("grenade", TossMotion::Free);
    let visible = grenade.center();
    assert!(grenade.label_anchor().distance(visible) < 1e-6);
    assert!(grenade.contains_pointer(visible + vec2(-14., 14.) / TILE));
    assert!(grenade.contains_pointer(visible + vec2(14., 0.) / TILE));
    assert!(!grenade.contains_pointer(visible + vec2(16., 0.) / TILE));

    let mut charge = test_toss("x37", TossMotion::Remote);
    charge.angle = std::f32::consts::FRAC_PI_2;
    let bottom = charge.center() - Vec2::Y * (shell("x37").size.x * 0.5);
    assert!(charge.label_anchor().distance(bottom) < 1e-6);
    let hit = |x, y| charge.contains_pointer(charge.center() + vec2(x, y) / TILE);
    assert!(hit(0., -13.));
    assert!(!hit(13., 0.));
    assert!(!hit(-9., -11.)); // Above the sloping shoulder of the rotated shell.
}

#[test]
#[ignore = "requires compiled weapon specs"]
fn returning_mine_waits_for_both_wake_and_reload_before_sensing() {
    let spec = &crate::content::PIP.toss["mine"];
    for (reload, delay) in [(65.625, 65.625), (37.5, 50.)] {
        let mut mine = test_toss("mine", TossMotion::Proximity);
        mine.reload = reload;
        let (mut mine, hp) = mine.for_return(Health(1.)).unwrap();
        for _ in 0..(delay / STEP) as usize {
            mine.tick_charge(spec, STEP, false, |_| true, |_, _, _| {});
        }
        assert!(mine.mechanism(Some(&hp)).is_some());
        mine.tick_charge(spec, STEP, false, |_| true, |_, _, _| {});
        assert!(mine.mechanism(Some(&hp)).is_none());
    }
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
    pending.path.left = 0.;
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
    mine.path.left = 2.;
    let (active, _) = mine.for_return(hp).unwrap();
    assert!(active.waiting.is_none() && active.path.left == 2.);

    let mut room = crate::creature::tests::arena();
    room.tiles[8 + 2].slope = 1;
    let mut tilted = restored.clone();
    tilted.path.pos = vec2(2.5, 3.);
    tilted.path.body = default();
    for _ in 0..crate::SIMULATION_HZ {
        tilted.move_charge(&room, None, 1. / crate::SIMULATION_HZ as f32, None);
    }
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
        (stuck.center(), stuck.pose().0, stuck.path.left),
        (entry, entry, 2.)
    );
    assert!(stuck.attached.is_none() && stuck.mechanism(Some(&hp)).is_none());
    let (moving, remaining) = stuck.for_return(hp).unwrap();
    assert_eq!((moving.path.left, remaining.0), (2., hp.0));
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
    *crate::local_mut::<vision::Vision>(&mut world) = sight;
    world.init_resource::<crate::room::picking::Silhouettes>();
    world.init_resource::<Messages<burst::Burst>>();
    *crate::local_mut::<Controls>(&mut world) = Controls::holding(&[Action::Interact]);
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_secs_f32(1. / REFERENCE_HZ));
    let start = vec2(2.5, 1.01);
    *crate::local_mut::<Pointer>(&mut world) = Pointer(Some(start));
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
    let focus = crate::local::<Focus>(&world);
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
    crate::local_mut::<Focus>(&mut world)
        .working
        .as_mut()
        .unwrap()
        .remaining = 0.;
    tick.run(&mut world);
    assert!(world.get::<Toss>(first).is_none());
    assert_eq!(world.query::<&Drop>().single(&world).unwrap().id, "exc4");
    assert!(world.resource::<Messages<burst::Burst>>().is_empty());

    *crate::local_mut::<Controls>(&mut world) = Controls::default();
    let second = world.spawn(charge).id();
    world
        .query::<&mut Inventory>()
        .single_mut(&mut world)
        .unwrap()
        .set_rat(true);
    tick.run(&mut world);
    let focus = crate::local::<Focus>(&world);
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
    let (catalog, pip) = crate::content::inventory_tables();
    let room = crate::creature::tests::arena();
    let start = vec2(2.5, 1. + shell("x37").size.y * 0.5);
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
    let mut mine = make(remote);
    mine.trigger();
    let mut mine = mine.for_departure().unwrap();
    let left = mine.path.left;
    assert!(advance(&mut mine, hp, &room, 75. - STEP / 2., &clear).is_none());
    assert_eq!(mine.path.left, left);
    assert!(advance(&mut mine, hp, &room, STEP, &clear).is_none());
    assert_eq!(mine.path.left, left - STEP / 2.);
    let blast = advance(&mut mine, hp, &room, left - STEP / 2., &clear).unwrap();
    assert!(advance(&mut mine, hp, &room, 1., &clear).is_none());
    assert!(mine.spent());
    assert_eq!(blast.center, proximity::blast_center(mine.foot()));

    let mut shaft = room.clone();
    shaft.tiles[..8].fill(default());
    let frag = &pip.toss["grenade"];
    let mut last_tick = make(frag);
    last_tick.path.left = 1.;
    last_tick.launch(-Vec2::Y * 2. * REFERENCE_HZ, 1);
    let burst = advance(&mut last_tick, None, &shaft, 1., &clear).unwrap();
    assert_eq!(burst.center.y, 0.);
    assert!(last_tick.spent() && last_tick.outward().is_none());
    let mut grenade = make(frag);
    grenade.launch(-Vec2::X * 4. * REFERENCE_HZ, 1);
    let mut grenade = grenade.for_departure().unwrap();
    assert!(advance(&mut grenade, None, &room, 1., &clear).is_none());
    assert_eq!(grenade.outward(), Some(IVec2::NEG_X));
    let mut sent = grenade;
    let center = vec2(room.columns as f32 - 0.5, start.y);
    let left = sent.path.left;
    sent.enter_room(center);
    // Crossing preserves the fuse. Only Grenadier should detonate on the
    // opponent at the end of the first step in the adjacent room.
    let mut contact = sent.clone();
    contact.sense_contact = true;
    let opponent = |point: Vec2, side| point.x < center.x && side == proximity::PLAYER;
    advance(&mut sent, None, &room, STEP, &opponent);
    assert_eq!(sent.path.left, left - STEP);
    assert!(sent.center().x < center.x);
    let burst = advance(&mut contact, None, &room, STEP, &opponent).unwrap();
    assert_eq!(burst.center, sent.center());

    assert_eq!(warnings, 1);
}
