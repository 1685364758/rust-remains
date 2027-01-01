use super::*;

#[test]
fn short_updraft_catches_a_diagonal_landing_before_the_body_clears_it() {
    let sample = |p: Vec2| {
        if (10.0..12.0).contains(&p.x) && (9.0..10.0).contains(&p.y) {
            -10.
        } else {
            1.
        }
    };
    let width = 50. / TILE;
    let mut p = vec2(11.9, 10.);
    let mut player = Player::new(Vec2::ZERO);
    player.velocity = vec2(7., -20.) * SOURCE_SPEED;
    let dt = 1. / 128.;
    for _ in 0..24 {
        let field = Player::gravity_field(p, width, sample);
        player.apply_gravity(field, GRAVITY, 20. * SOURCE_SPEED, dt);
        p += player.velocity * dt;
        assert!(p.y >= 9.);
    }
    assert!(p.y > 10. && player.velocity.y > 0.);
    assert_eq!(
        Player::gravity_field(vec2(12. + width * 0.5, 9.5), width, sample),
        1.
    );
}

fn platform_room() -> Room {
    let mut room = Room::test_grid(6, 6);
    room.player.speed = 7. * SOURCE_SPEED;
    room
}

fn floor_room() -> Room {
    let mut room = platform_room();
    for tile in &mut room.tiles[..6] {
        tile.solid = true;
    }
    room
}

#[test]
fn burden_caps_both_run_inputs_before_weapon_drag_and_crouch() {
    use Action::*;
    let mut room = floor_room();
    room.player.acceleration = 2. * SOURCE_SPEED * REFERENCE_HZ;
    let dt = 1. / REFERENCE_HZ;
    for forced in [false, true] {
        let mut player = Player::new(vec2(2., 1.));
        player.support = Some(Support::Ground);
        player.exertion.battle = true;
        player.exertion.burden = 1;
        player.exertion.panic = forced;
        player.exertion.walk_mult = 0.75;
        player.exertion.weapon_speed = 0.8;
        let input = Controls::holding(if forced { &[] } else { &[Right, Run] });
        for _ in 0..10 {
            player.advance(&room, &input, dt, |_| {});
        }
        // 5.25 walk, 10.5 run capped to 7, then the weapon takes 20%.
        assert!((player.velocity.x / SOURCE_SPEED - 5.6).abs() < 1e-5);
        assert_eq!(player.pose.clip, Clip::Trot);
        assert!(player.stamina < 1000.);

        player.exertion.burden = 2;
        for _ in 0..3 {
            player.advance(&room, &input, dt, |_| {});
        }
        assert_eq!(player.velocity.x, 3.5 * SOURCE_SPEED);
        assert_eq!(player.pose.clip, Clip::Walk);
        player.exertion.panic = false;
        let crawl = Controls::holding(&[Right, Down]);
        for _ in 0..4 {
            player.advance(&room, &crawl, dt, |_| {});
        }
        assert_eq!(player.velocity.x, 1.75 * SOURCE_SPEED);
    }
}

#[test]
fn crawl_reaches_over_a_gap_without_stopping_the_player() {
    for facing in [-1, 1] {
        let mut p = Player::new(vec2(2., 1.));
        p.crouched = true;
        p.walking = true;
        p.facing = facing;
        p.support = Some(Support::Ground);
        p.velocity.x = f32::from(facing) * 3. * SOURCE_SPEED;
        let speed = p.velocity.x;
        let span = if facing == 1 {
            vec2(0., 2.)
        } else {
            vec2(2., 4.)
        };
        for (x, expected) in [
            (0., Clip::Crawl),
            (0.01, Clip::Balance),
            (0.3, Clip::Balance),
            (-0.1, Clip::Crawl),
        ] {
            p.feet.x = 2. + x * f32::from(facing);
            p.pose.balance = Pose::balance_frame(p.feet.x, 1., span, facing, true);
            p.animate(1. / 128., false, false, true, true, &mut |_| {});
            assert_eq!(p.pose.clip, expected);
            assert_eq!(p.velocity.x, speed);
        }
    }
}

#[test]
fn crawling_across_a_sill_keeps_support_only_over_a_real_floor() {
    for floor in [true, false] {
        let mut room = platform_room();
        for tile in &mut room.tiles[12..18] {
            tile.solid = floor;
            tile.mat = 1;
        }
        let mut p = Player::new(vec2(5., 3.));
        p.support = Some(Support::Ground);
        p.support_mat = 2;
        p.metal_touch = Some(Vec2::X);
        p.slope = 1;
        p.crouched = true;
        p.outward.x = SOURCE_SPEED;
        p.enter_room(&room, vec2(1., 3. + 1. / TILE), Some(0));
        assert_eq!(p.feet, p.previous);
        assert_eq!(p.support_mat, u8::from(floor));
        assert_eq!(p.metal_touch, None);
        assert_eq!(p.slope, 0);
        p.advance(
            &room,
            &Controls::holding(&[Action::Right]),
            1. / 128.,
            |_| {},
        );
        assert_eq!(p.crouched, floor);
        assert_eq!(p.support.is_some(), floor);
    }
}

#[test]
fn crouched_down_jump_uses_the_floor_and_standing_clearance() {
    let input = Controls::pressing(&[KeyCode::KeyS, KeyCode::Space]);
    let dt = 1. / REFERENCE_HZ;
    for panic in [false, true] {
        for (support, low) in [
            (Support::Ground, false),
            (Support::Ground, true),
            (Support::Shelf, false),
        ] {
            let mut room = platform_room();
            for tile in &mut room.tiles[12..18] {
                tile.solid = support == Support::Ground;
                tile.shelf = support == Support::Shelf;
            }
            for tile in &mut room.tiles[24..30] {
                tile.solid = low;
            }
            let mut p = Player::new(vec2(3., 3.));
            p.support = Some(support);
            p.crouched = true;
            p.exertion.panic = panic;
            p.exertion.battle = true;
            p.advance(&room, &input, dt, |_| {});
            assert!(p.grounded_jump_pressed);
            assert_eq!(p.stamina, 902.); // One jump attempt and one frame of recovery.
            if support == Support::Shelf {
                assert!(p.feet.y < 3. && p.support.is_none());
                p.advance(&room, &Controls::holding(&[Action::Down]), dt, |_| {});
                assert!(!p.crouched);
            } else if low {
                assert!(p.crouched && p.feet.y == 3.);
            } else {
                assert!(!p.crouched && p.feet.y > 3.);
            }
        }
    }
}

#[test]
fn forced_run_keeps_steering_and_drop_through_until_the_effect_ends() {
    use Action::*;
    let mut room = platform_room();
    room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
    for tile in &mut room.tiles[12..18] {
        tile.shelf = true;
    }
    let mut player = Player::new(vec2(3., 3.));
    player.support = Some(Support::Shelf);
    player.exertion.panic = true;
    let step = |p: &mut Player, keys: &[Action]| {
        p.advance(&room, &Controls::holding(keys), 1. / 128., |_| {});
    };
    step(&mut player, &[]);
    assert!(player.velocity.x > 0. && player.walking);
    assert_eq!(player.pose.eye, 2);
    for _ in 0..3 {
        step(&mut player, &[Left]);
    }
    assert_eq!(player.facing, -1);
    assert!(player.velocity.x < 0.);
    step(&mut player, &[Right, Left]);
    let speed = player.velocity.x;
    for _ in 0..23 {
        step(&mut player, &[Down]);
    }
    assert!(player.velocity.x < speed && !player.crouched);
    step(&mut player, &[Down, Jump]);
    assert!(player.feet.y < 3. && player.support.is_none());
    player.exertion.disoriented = true;
    step(&mut player, &[Left]);
    assert_eq!(player.facing, 1);
    player.exertion.panic = false;
    let speed = player.velocity.x;
    step(&mut player, &[]);
    assert!(player.velocity.x.abs() < speed.abs() && !player.walking);
    assert_eq!(player.pose.eye, 1);
}

#[test]
fn forced_run_consumes_crouch_and_shares_shift_startup_across_lift() {
    use Action::*;
    let mut room = floor_room();
    let mut player = Player::new(vec2(3., 1.));
    player.support = Some(Support::Ground);
    player.exertion.panic = true;
    let dt = 1. / 128.;
    let down = Controls::holding(&[Down]);
    for _ in 0..30 {
        player.advance(&room, &down, dt, |_| {});
    }
    player.exertion.panic = false;
    for _ in 0..10 {
        player.advance(&room, &down, dt, |_| {});
    }
    assert!(!player.crouched);
    player.advance(&room, &Controls::default(), dt, |_| {});
    for _ in 0..5 {
        player.advance(&room, &down, dt, |_| {});
    }
    assert!(player.crouched);

    room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
    let mut player = Player::new(vec2(3., 3.));
    player.exertion.panic = true;
    player.exertion.lifted = true;
    let shift = Controls::holding(&[Run]);
    for _ in 0..4 {
        player.advance(&room, &shift, 1. / REFERENCE_HZ, |_| {});
        assert_eq!(player.velocity.x, 0.);
    }
    player.exertion.lifted = false;
    player.advance(&room, &shift, 1. / REFERENCE_HZ, |_| {});
    assert!(player.velocity.x > 0.);
}

#[test]
fn forced_run_does_not_supply_a_jump_direction() {
    use KeyCode::{KeyA, Space};
    let mut room = platform_room();
    room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
    let jump = |support, ladder, keys: &[KeyCode]| {
        let mut p = Player::new(vec2(3., 3.));
        p.exertion.panic = true;
        p.support = support;
        p.ladder = ladder;
        p.air_jump = 10.;
        p.advance(&room, &Controls::pressing(keys), 1. / REFERENCE_HZ, |_| {});
        p.velocity
    };
    let ground = jump(Some(Support::Ground), 0, &[Space]);
    assert!(ground.y > 0.);
    assert!((ground.x - SOURCE_SPEED).abs() < 1e-5);
    assert!(jump(None, 1, &[Space]).y <= 0.);
    assert!(jump(None, 1, &[KeyA, Space]).y > 0.);
    let air = jump(None, 0, &[Space]);
    assert!(air.y > 0. && air.x > 0. && air.x < SOURCE_SPEED);
    assert!(jump(None, 0, &[KeyA, Space]).x <= -5. * SOURCE_SPEED);
}

#[test]
fn forced_run_wades_without_swimming_at_fixed_tick_rates() {
    let mut room = floor_room();
    room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
    for tile in &mut room.tiles[6..12] {
        tile.water = true;
    }
    for hz in [30, 128] {
        let mut p = Player::new(vec2(2., 1.));
        let input = Controls::default();
        let dt = 1. / hz as f32;
        p.advance(&room, &input, dt, |_| {});
        assert!(p.immersed && !p.swimming);
        p.exertion.panic = true;
        p.velocity.x = 10. * SOURCE_SPEED;
        for _ in 0..hz {
            p.advance(&room, &input, dt, |_| {});
        }
        assert!((p.velocity.x - 2. * SOURCE_SPEED).abs() < 1e-5);
        // Stupor and shallow water stack before the 1 px/frame thrust.
        p.exertion.ground_drag = 0.25;
        for _ in 0..hz {
            p.advance(&room, &input, dt, |_| {});
        }
        assert!((p.velocity.x - SOURCE_SPEED / (1. - 0.5 * 0.25)).abs() < 1e-5);
    }
}

#[test]
fn swimming_passes_through_shelves_without_standing_on_the_pool_floor() {
    let mut room = floor_room();
    for tile in &mut room.tiles[6..12] {
        tile.shelf = true;
    }
    for tile in &mut room.tiles[6..] {
        tile.water = true;
    }
    let mut p = Player::new(vec2(3., 2.25));
    p.crouched = true;
    p.exertion.panic = true;
    for _ in 0..128 {
        p.advance(&room, &Controls::default(), 1. / 128., |e| {
            assert!(!matches!(e, MotionEvent::Land { .. }));
        });
    }
    assert!(p.swimming && !p.crouched);
    assert_eq!((p.feet.y, p.support, p.velocity.y), (1., None, 0.));
}

#[test]
fn fetter_pulls_before_jump_and_steering_but_after_drag() {
    let mut room = platform_room();
    room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
    let radius = 130. / TILE;
    for rate in [REFERENCE_HZ, crate::SIMULATION_HZ as f32] {
        let dt = 1. / rate;
        let mut p = Player::new(vec2(1., 1.));
        p.exertion.fetter_radius = radius;
        p.support = Some(Support::Ground);
        p.bind_fetter(p.feet + Vec2::X * radius);
        // The chain alone takes us to the walk cap. D must not add
        // another push, and the jump sets dy despite the low anchor.
        p.velocity.x = room.player.speed - 6.5 * SOURCE_SPEED * REFERENCE_HZ * dt;
        p.advance(
            &room,
            &Controls::pressing(&[KeyCode::KeyD, KeyCode::Space]),
            dt,
            |_| {},
        );
        assert!((p.velocity.x - room.player.speed).abs() < 1e-5);
        assert_eq!(p.velocity.y, p.jump_speed());

        // A vertical chain stretched by 130 pixels pulls at 6.5
        // pixels per reference frame in both water and levitation.
        let drag = 0.8_f32.powf(dt * REFERENCE_HZ);
        let expected = (4. * drag - 6.5 * (1. - drag) / (1. - 0.8)) * SOURCE_SPEED;
        for swimming in [true, false] {
            for tile in &mut room.tiles {
                tile.water = swimming;
            }
            let mut p = Player::new(vec2(3., 3.));
            p.exertion.fetter_radius = radius;
            p.exertion.swim_gravity = 0.;
            p.exertion.lifted = !swimming;
            p.bind_fetter(vec2(3., 0.5));
            p.velocity.y = 4. * SOURCE_SPEED;
            p.advance(&room, &Controls::default(), dt, |_| {});
            assert!((p.velocity.y - expected).abs() < 1e-5);
        }
    }
}

fn cover_room() -> Room {
    let mut room = floor_room();
    for tile in &mut room.tiles[6..12] {
        tile.cover = true;
    }
    room
}

#[test]
fn armor_shortcut_requires_settled_cover() {
    use KeyCode::{KeyA, KeyN, KeyW};
    let room = cover_room();
    let mut player = Player::new(vec2(3., 1.));
    let dt = 1. / REFERENCE_HZ;
    player.advance(&room, &Controls::default(), dt, |_| {});
    player.try_cover(&room, &Surfaces::default());
    player.advance(&room, &Controls::pressing(&[KeyN]), dt, |_| {});
    assert!(!player.armor_requested);
    for _ in 0..30 {
        player.advance(&room, &Controls::default(), dt, |_| {});
    }
    assert!(player.in_cover());
    for (keys, toggle) in [
        (&[KeyA, KeyN][..], false),
        (&[KeyN][..], true),
        (&[KeyW, KeyN][..], false),
    ] {
        player.advance(&room, &Controls::pressing(keys), dt, |_| {});
        assert_eq!(player.armor_requested, toggle);
    }
}

#[test]
fn forced_run_releases_ladder_and_respects_cover_turns() {
    use Action::*;
    let mut room = cover_room();
    room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
    for tile in &mut room.tiles[6..12] {
        tile.ladder = 1;
    }
    let mut player = Player::new(vec2(3., 1.));
    let dt = 1. / 128.;
    let climb = Controls::holding(&[Up]);
    player.advance(&room, &climb, dt, |_| {});
    assert_ne!(player.ladder, 0);
    player.exertion.panic = true;
    let y = player.feet.y;
    player.advance(&room, &climb, dt, |_| {});
    assert_eq!(player.ladder, 0);
    assert_eq!((player.feet.y, player.velocity.y), (y, 0.));
    player.exertion.panic = false;
    player.advance(&room, &climb, dt, |_| {});
    assert_ne!(player.ladder, 0);

    let mut player = Player::new(vec2(3., 1.));
    let idle = Controls::default();
    player.advance(&room, &idle, dt, |_| {});
    player.exertion.fetter_radius = 130. / TILE;
    player.bind_fetter(player.feet);
    player.try_cover(&room, &Surfaces::default());
    assert!(player.in_cover());
    player.exertion.panic = true;
    let turn = Controls::holding(&[Left]);
    for _ in 0..100 {
        player.advance(&room, &turn, dt, |_| {});
    }
    player.bind_fetter(player.feet);
    assert!(player.in_cover());
    assert_eq!(player.facing, -1);
    assert_eq!(player.feet.x, 3.);
    player.advance(&room, &idle, dt, |_| {});
    assert!(player.velocity.x < 0.);
}

#[test]
fn ladder_keeps_sideways_momentum_until_release_and_only_stops_at_the_last_rung() {
    use Action::*;
    let mut room = platform_room();
    room.player.acceleration = 3.5 * SOURCE_SPEED * REFERENCE_HZ;
    for row in [1, 2] {
        let tile = &mut room.tiles[6 * row + 3];
        tile.ladder = 1;
        tile.shelf = true;
    }
    let dt = 1. / REFERENCE_HZ;
    let up = Controls::holding(&[Up]);
    let mut p = Player::new(vec2(3.3, 1.9));
    p.advance(&room, &up, dt, |_| {});
    assert!(p.feet.y > 2. && p.ladder != 0);
    let anchor = p.feet.x;
    for rate in [REFERENCE_HZ, crate::SIMULATION_HZ as f32] {
        let mut jump = Player::new(p.feet);
        jump.ladder = p.ladder;
        jump.advance(
            &room,
            &Controls::pressing(&[KeyCode::KeyA, KeyCode::Space]),
            1. / rate,
            |_| {},
        );
        assert!((jump.velocity.x + 4.9 * SOURCE_SPEED).abs() < 1e-5);
        assert!(jump.velocity.y > 0.);
    }
    let lead = Controls::holding(&[Left, Up, Jump]);
    p.advance(&room, &lead, dt, |_| {});
    assert_eq!(p.feet.x, anchor);
    assert!((p.velocity.x + 4.9 * SOURCE_SPEED).abs() < 1e-5);
    p.advance(&room, &Controls::holding(&[Left, Jump]), dt, |_| {});
    assert_eq!(p.ladder, 0);
    assert!(p.velocity.x < 0. && p.velocity.y > 0. && p.feet.x < anchor);

    let mut p = Player::new(vec2(3.3, 2.9));
    p.advance(&room, &up, dt, |_| {});
    assert_eq!(p.support, Some(Support::Shelf));
    p.advance(&room, &up, dt, |_| {});
    assert!(p.raised());

    let mut p = Player::new(vec2(3.3, 2.1));
    p.advance(&room, &up, dt, |_| {});
    p.crystal = true;
    let y = p.feet.y;
    p.advance(&room, &up, dt, |_| {});
    assert_eq!((p.ladder, p.feet.y), (1, y));
    p.advance(&room, &Controls::holding(&[Down]), dt, |_| {});
    assert!(p.ladder != 0 && p.feet.y < y);
    p.exertion.can_fly = true;
    p.crystal = false;
    p.advance(&room, &Controls::pressing(&[KeyCode::Space]), dt, |_| {});
    assert!(p.flying() && p.ladder == 0);
}

#[cfg(feature = "physics")]
#[test]
fn recoil_interrupts_a_hover_hold_and_prevents_a_shelf_jump_without_erasing_launch() {
    let dt = 1. / REFERENCE_HZ;
    let mut room = platform_room();
    for tile in &mut room.tiles[6..12] {
        tile.shelf = true;
    }
    let jump = Controls::pressing(&[KeyCode::Space]);
    let mut actor = Player::new(vec2(3., 2.));
    actor.can_hover = true;
    actor.advance(&room, &jump, dt, |_| {});
    assert!(actor.hovering().is_some());
    assert!(actor.impact(0.4, 0));
    let mut held = Controls::holding(&[Action::Jump]);
    actor.release_interrupted_hover(&mut held);
    assert!(actor.hovering().is_none() && !held.held(Action::Jump));
    actor.support = Some(Support::Shelf);
    actor.velocity.y = 3. * SOURCE_SPEED;
    actor.advance(&room, &jump, dt, |_| {});
    assert!(actor.velocity.y > 0. && actor.velocity.y < 3. * SOURCE_SPEED);
    assert_eq!(actor.jump_time, 0.);

    for tile in &mut room.tiles {
        tile.water = true;
    }
    actor.exertion.battle = true;
    actor.advance(&room, &jump, dt, |_| {});
    actor.advance(&room, &Controls::holding(&[Action::Jump]), dt, |_| {});
    assert_eq!(actor.stamina, 904.);
}

#[test]
fn strong_quake_drops_ladders_and_passes_beams_until_it_subsides() {
    let mut room = floor_room();
    for tile in &mut room.tiles[6..12] {
        tile.ladder = 1;
        tile.shelf = true;
    }
    let mut actor = Player::new(vec2(3., 1.));
    let climb = Controls::holding(&[Action::Up]);
    let dt = 1. / 128.;
    let quake = Surfaces {
        strong_quake: true,
        ..default()
    };
    actor.advance(&room, &climb, dt, |_| {});
    assert_ne!(actor.ladder, 0);
    actor.step(&room, &climb, dt, &quake, false, |_| {});
    assert_eq!(actor.ladder, 0);
    actor.advance(&room, &climb, dt, |_| {});
    assert_ne!(actor.ladder, 0);

    let mut actor = Player::new(vec2(3., 2.1));
    actor.velocity.y = -16. * SOURCE_SPEED;
    for _ in 0..4 {
        actor.step(
            &room,
            &Controls::default(),
            1. / REFERENCE_HZ,
            &quake,
            false,
            |_| {},
        );
    }
    assert_eq!((actor.feet.y, actor.support), (1., Some(Support::Ground)));
}

#[test]
fn hostile_lift_suspends_gravity_and_resists_only_on_a_hover_command() {
    let room = platform_room();
    let mut player = Player::new(vec2(3., 2.));
    player.exertion.lifted = true;
    player.can_hover = true;
    player.velocity.y = SOURCE_SPEED;
    let dt = 1. / 128.;
    for _ in 0..32 {
        player.advance(&room, &Controls::default(), dt, |_| {});
    }
    assert!((player.velocity.y - SOURCE_SPEED * 0.8_f32.powf(7.5)).abs() < 1e-5);
    assert!(!player.resisting_lift());
    // The double jump has exhausted its impulse; the held key now
    // requests self-levitation on the next control tick.
    player.aerial = Aerial::Boost;
    let held = Controls::holding(&[Action::Jump]);
    player.advance(&room, &held, dt, |_| {});
    assert!(player.resisting_lift());
    assert_eq!(player.hovering(), None);
    player.exertion.lifted = false;
    player.advance(&room, &held, dt, |_| {});
    assert_eq!(player.hovering(), Some(false));
    assert!(!player.resisting_lift());
}

#[test]
fn crystal_limits_hover_steering_without_braking_an_external_throw() {
    let mut room = platform_room();
    room.player.acceleration = 4. * SOURCE_SPEED * REFERENCE_HZ;
    let input = Controls::holding(&[Action::Right, Action::Jump]);
    let cap = room.player.speed * 0.5;
    for hz in [30, 128] {
        let dt = 1. / hz as f32;
        let mut player = Player::new(vec2(1., 2.));
        player.can_hover = true;
        player.aerial = Aerial::Boost;
        player.crystal = true;
        player.velocity.x = 10. * SOURCE_SPEED;
        player.advance(&room, &input, dt, |_| {});
        let inherited = 10. * SOURCE_SPEED * 0.8_f32.powf(dt * REFERENCE_HZ);
        assert!((player.velocity.x - inherited).abs() < 1e-5);
        for _ in 0..hz / 3 {
            player.advance(&room, &input, dt, |_| {});
        }
        assert_eq!(player.velocity.x, cap);
        player.crystal = false;
        player.advance(&room, &input, dt, |_| {});
        assert!(player.velocity.x > cap);
    }
}

#[test]
fn grabbed_flyer_keeps_wing_controls_under_levitation_drag() {
    use Action::{Down, Run, Up};
    let mut room = platform_room();
    room.player.acceleration = 4. * SOURCE_SPEED * REFERENCE_HZ;
    for ratio in [0.25, 0.5] {
        let mut player = Player::new(vec2(3., 2.));
        player.exertion.can_fly = true;
        player.exertion.lifted = true;
        player.exertion.lift_ratio = ratio;
        player.toggle_wings();
        let dt = 1. / REFERENCE_HZ;
        let thrust = 4. * SOURCE_SPEED * ratio;
        player.advance(&room, &Controls::holding(&[Up, Run]), dt, |_| {});
        assert!((player.velocity.y - thrust).abs() < 1e-5);
        assert!(player.boosting_flight() && !player.resisting_lift());
        player.advance(&room, &Controls::holding(&[Down]), dt, |_| {});
        assert!((player.velocity.y - (0.8 * thrust - thrust)).abs() < 1e-5);
        assert!(player.flying() && !player.boosting_flight());
    }
}

#[cfg(feature = "physics")]
#[test]
fn kinetic_dash_caps_the_impulse_and_keeps_close_aim() {
    let inherited = vec2(1., -2.);
    for (aim, speed) in [(2., 2.), (200., 20.)] {
        let mut player = Player::new(Vec2::ZERO);
        player.velocity = inherited;
        player.kinetic_dash(Vec2::X * (aim / TILE), 20.);
        let expected = inherited + Vec2::X * (speed * SOURCE_SPEED);
        assert!(player.velocity.abs_diff_eq(expected, 1e-5));
        assert_eq!(player.magic_glow, 1.);
        assert_eq!(player.dash_blur(), 0.);
    }
}

#[cfg(feature = "physics")]
#[test]
fn kinetic_dash_steers_through_the_upper_beam_and_lands_on_the_lower_one() {
    let mut room = platform_room();
    room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
    for row in [0, 2] {
        for tile in &mut room.tiles[row * 6..row * 6 + 6] {
            tile.shelf = true;
        }
    }
    let input = Controls::holding(&[Action::Left]);
    for hz in [30, 128] {
        let mut player = Player::new(vec2(3., 4.1));
        player.kinetic_dash(Vec2::NEG_Y, 20.);
        let dt = 1. / hz as f32;
        while player.kinetic_frames > 3. {
            player.advance(&room, &input, dt, |_| {});
            assert_eq!(player.support, None);
        }
        assert_eq!(player.facing, -1);
        assert!(player.velocity.x < 0. && player.feet.y < 3.);
        assert!((player.velocity.y + 20. * SOURCE_SPEED).abs() < 1e-5);
        while player.evading() {
            player.advance(&room, &input, dt, |_| {});
        }
        assert_eq!((player.feet.y, player.support), (1., Some(Support::Shelf)));
    }
}

#[test]
fn flight_and_throws_pass_beams_but_preserve_solid_ground() {
    let mut room = platform_room();
    room.player.acceleration = 2. * SOURCE_SPEED * REFERENCE_HZ;
    for tile in &mut room.tiles[..6] {
        tile.solid = true;
        tile.mat = 1;
    }
    for tile in &mut room.tiles[6..12] {
        tile.shelf = true;
    }
    let dt = 1. / REFERENCE_HZ;
    for (flying, thrown) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut actor = Player::new(vec2(2., 2.1));
        actor.exertion.thrown = thrown;
        actor.velocity.y = -16. * SOURCE_SPEED;
        if flying {
            actor.exertion.can_fly = true;
            actor.aerial = Aerial::Flight {
                phase: 0.,
                boosting: false,
            };
            actor.velocity.x = 20. * SOURCE_SPEED;
        }
        actor.advance(&room, &Controls::default(), dt, |_| {});
        if !flying && !thrown {
            assert_eq!(actor.support, Some(Support::Shelf));
            continue;
        }
        assert!(actor.feet.y < 2. && actor.support.is_none());
        if flying {
            let speed = if thrown { 20. } else { 18. };
            assert!((actor.velocity.x - speed * SOURCE_SPEED).abs() < 1e-5);
        }
        for _ in 0..4 {
            actor.advance(&room, &Controls::default(), dt, |event| {
                if flying {
                    assert!(!matches!(event, MotionEvent::Land { .. }));
                }
            });
        }
        assert_eq!((actor.feet.y, actor.velocity.y), (1., 0.));
        if flying {
            assert!(actor.thrown_impact.is_none());
            assert!(actor.flying() && actor.support.is_none());
            assert_eq!(actor.metal_touch, Some(vec2(0., -20.)));
            actor.advance(&room, &Controls::holding(&[Action::Up]), dt, |_| {});
            assert!(actor.feet.y > 1. && actor.flying());
        } else {
            assert_eq!(actor.support, Some(Support::Ground));
        }
    }
}

#[test]
fn thrown_impact_uses_incoming_speed_on_tiles_but_not_box_tops() {
    let room = floor_room();
    let mut surfaces = Surfaces::default();
    surfaces.shelves.push(Shelf {
        id: Entity::PLACEHOLDER,
        top: vec2(3., 2.),
        previous_top: None,
        width: 2.,
        mat: 0,
    });
    let dt = 1. / 128.;
    for (start, thrown, hits) in [
        (2.05, true, false),
        (1.05, false, false),
        (1.05, true, true),
    ] {
        let mut actor = Player::new(vec2(3., start));
        actor.exertion.thrown = thrown;
        actor.velocity.y = -16. * SOURCE_SPEED;
        actor.step(&room, &Controls::default(), dt, &surfaces, false, |_| {});
        assert_eq!(actor.velocity.y, 0.);
        assert_eq!(actor.thrown_impact.is_some(), hits);
        if let Some((at, scale)) = actor.thrown_impact {
            assert_eq!(at, vec2(3., 1.));
            let speed = 16. * SOURCE_SPEED + GRAVITY * dt;
            assert!((scale - speed / (12. * SOURCE_SPEED)).abs() < 1e-5);
        }
    }
}

#[test]
fn a_side_hit_spends_the_throw_before_the_beam_below_is_tested() {
    let mut room = platform_room();
    room.tiles[3].shelf = true;
    room.tiles[3].mat = 2;
    room.tiles[6 + 4].solid = true;
    room.tiles[6 + 4].mat = 1;
    let mut p = Player::new(vec2(4. - room.player.width * 0.5 - 0.05, 1.05));
    p.exertion.thrown = true;
    p.velocity = vec2(16., -16.) * SOURCE_SPEED;
    p.advance(&room, &Controls::default(), 1. / 128., |_| {});
    assert_eq!(p.thrown_impact.unwrap().0.x, 4.);
    assert_eq!(p.feet.y, 1.);
    assert_eq!(p.support, Some(Support::Shelf));
    assert_eq!(p.support_mat, 2);
    assert_eq!(p.velocity, Vec2::ZERO);
}

#[test]
fn dropping_one_level_keeps_the_seat_of_the_same_body() {
    let room = platform_room();
    let id = Entity::PLACEHOLDER;
    let shelves = [2.5, 2.].map(|y| Shelf {
        id,
        top: vec2(2.5, y),
        previous_top: None,
        width: 2.,
        mat: 1,
    });
    let mut player = Player::new(shelves[0].top);
    player.support = Some(Support::Shelf);
    player.riding = Some((id, shelves[0].top));
    let surfaces = Surfaces {
        shelves: shelves.into(),
        ..default()
    };
    for _ in 0..48 {
        player.step(
            &room,
            &Controls::holding(&[Action::Down, Action::Jump]),
            1. / 128.,
            &surfaces,
            false,
            |_| {},
        );
    }
    assert_eq!(player.riding, Some((id, vec2(2.5, 2.))));
    assert_eq!(player.feet.y, 2.);
}
#[test]
fn only_a_void_delays_exit_until_halfway_down() {
    let room = platform_room();
    for cliff_below in [false, true] {
        let mut player = Player::new(vec2(2.5, 0.05));
        player.velocity.y = -6.;
        let surfaces = Surfaces {
            cliff_below,
            ..default()
        };
        for _ in 0..64 {
            player.step(
                &room,
                &Controls::holding(&[]),
                1. / 128.,
                &surfaces,
                false,
                |_| {},
            );
            if player.outward.y < 0. {
                break;
            }
        }
        assert!(player.outward.y < 0.);
        assert_eq!(
            player.feet.y,
            if cliff_below {
                -player.height(&room) * 0.5
            } else {
                0.
            }
        );
    }
}

#[test]
fn sky_jump_returns_through_the_top_but_cannot_bypass_a_roof() {
    let mut room = platform_room();
    let top = room.rows as f32;
    let mut player = Player::new(vec2(2.5, top + 1.));
    player.velocity.y = -1.;
    player.probe_vertical_edge(&room, 1. / 128.);
    assert_eq!(player.outward, Vec2::ZERO);
    let size = Vec2::ONE;
    let sweep = |r: &Room, y, dy, sky| {
        r.sweep_vertical(vec2(2.5, y), size, dy, Platforms::All, sky)
            .y
    };
    assert_eq!(sweep(&room, top - 1., 2., true), top + 1.);
    assert_eq!(sweep(&room, top + 1., -2., true), top - 1.);
    assert_eq!(sweep(&room, top - 1., 2., false), top - 1.);
    room.tiles[((room.rows - 1) * room.columns + 2) as usize].solid = true;
    assert_eq!(sweep(&room, top - 2., 2., true), top - 2.);
    assert_eq!(sweep(&room, top + 1., -2., true), top);
}

#[test]
fn low_ceiling_preserves_jump_thrust_until_the_wings_take_over() {
    let mut room = platform_room();
    room.tiles[3 * 6 + 2].solid = true;
    let mut actor = Player::new(vec2(3., 1.));
    actor.support = Some(Support::Ground);
    actor.velocity.x = room.player.speed;
    actor.exertion.can_fly = true;
    let dt = 1. / 128.;
    let press = Controls::pressing(&[KeyCode::KeyD, KeyCode::Space]);
    let hold = Controls::holding(&[Action::Right, Action::Jump]);
    actor.advance(&room, &press, dt, |_| {});
    for _ in 1..8 {
        actor.advance(&room, &hold, dt, |_| {});
    }
    let lip = 3. - room.player.height;
    assert_eq!((actor.feet.y, actor.velocity.y), (lip, 0.));
    for _ in 8..(JUMP_HOLD / dt).ceil() as u32 {
        actor.advance(&room, &hold, dt, |_| {});
    }
    assert!(actor.feet.y > lip && !actor.flying());
    actor.advance(&room, &hold, dt, |_| {});
    assert!(actor.flying());
}

#[test]
fn winged_flight_coasts_without_hover_and_stops_when_the_effect_expires() {
    let room = platform_room();
    let mut player = Player::new(vec2(3., 3.));
    player.exertion.can_fly = true;
    assert_eq!(player.wing_frame(), 1.);
    player.aerial = Aerial::Flight {
        phase: 0.,
        boosting: true,
    };
    assert_eq!(player.wing_frame(), 2.);
    player.velocity.x = SOURCE_SPEED;
    let dt = 1. / REFERENCE_HZ;
    let controls = Controls::default();
    player.advance(&room, &controls, dt, |_| {});
    assert!(player.flying() && !player.boosting_flight());
    assert_eq!(player.wing_frame(), 3.);
    assert_eq!(player.hovering(), None);
    assert!((player.velocity.x - 0.9 * SOURCE_SPEED).abs() < 1e-5);
    assert!(player.velocity.y.abs() < GRAVITY * dt);
    player.exertion.can_fly = false;
    player.advance(&room, &controls, dt, |_| {});
    assert!(!player.flying());
    assert_eq!(player.wing_frame(), 0.);
    assert!(player.velocity.y <= -GRAVITY * dt);

    let mut player = Player::new(vec2(3., 3.));
    player.exertion.can_fly = true;
    player.exertion.battle = true;
    player.exertion.torso.stamina_recovery = 0.;
    player.jumping = true;
    player.advance(&room, &Controls::holding(&[Action::Jump]), dt, |_| {});
    assert!(player.flying());
    assert_eq!(player.stamina, 1000.);
    for (flying, stamina) in [(false, 900.), (true, 800.)] {
        player.advance(&room, &controls, dt, |_| {});
        player.advance(&room, &Controls::pressing(&[KeyCode::Space]), dt, |_| {});
        assert_eq!(player.flying(), flying);
        assert_eq!(player.stamina, stamina);
    }
}

#[test]
fn crawling_steps_over_a_low_sill_only_with_clearance() {
    use Action::*;
    // A cut floor leads into a one-tile passage.
    for (cut, keys, sealed, enters) in [
        (1, &[Right][..], false, true),
        (2, &[Right, Down], false, true),
        (3, &[Right, Down], false, false),
        (1, &[Right], true, false),
        (0, &[Right, Up], false, true),
        (2, &[Right, Up], false, true),
        (3, &[Right, Up], false, true),
        (1, &[Right, Up], true, false),
    ] {
        let mut room = platform_room();
        for x in 0..6 {
            room.tiles[2 * 6 + x].solid = true;
            room.tiles[2 * 6 + x].cut = if x < 3 { cut } else { 0 };
            room.tiles[4 * 6 + x].solid = x >= 3;
        }
        room.tiles[3 * 6 + 3].solid = sealed;
        let start = vec2(3. - room.player.width * 0.5, 3. - f32::from(cut) * 0.25);
        let mut player = Player::new(start);
        player.support = Some(Support::Ground);
        player.crouched = true;
        player.velocity.x = room.player.speed * 0.5;
        player.advance(&room, &Controls::holding(keys), 1. / 128., |_| {});
        if enters {
            assert!(player.feet.x > start.x && player.crouched);
            assert_eq!(player.feet.y, 3.);
        } else {
            assert_eq!(player.feet, start);
        }
    }
}

#[test]
fn crawl_from_crate_to_beam_accepts_a_quarter_tile_lip() {
    let mut room = platform_room();
    room.player.acceleration = 3.5 * SOURCE_SPEED * REFERENCE_HZ;
    for x in 3..6 {
        room.tiles[2 * 6 + x].shelf = true;
        room.tiles[4 * 6 + x].solid = true;
    }
    let top = vec2(2., 2.75);
    let shelf = Shelf {
        id: Entity::PLACEHOLDER,
        top,
        previous_top: None,
        width: 1.5,
        mat: 1,
    };
    let mut player = Player::new(vec2(3. - room.player.width * 0.5, top.y));
    player.crouched = true;
    player.support = Some(Support::Shelf);
    player.riding = Some((shelf.id, top));
    let surfaces = Surfaces {
        shelves: vec![shelf],
        ..default()
    };
    let crawl = Controls::holding(&[Action::Right, Action::Down]);
    for _ in 0..128 {
        player.step(&room, &crawl, 1. / 128., &surfaces, false, |_| {});
    }
    assert!(player.feet.x > 3.5 && player.crouched, "{:?}", player.feet);
    assert_eq!(player.feet.y, 3.);
    assert_eq!(player.support, Some(Support::Shelf));
    assert!(player.riding.is_none());
}

#[test]
fn coasting_crouched_rider_can_cross_a_flush_seam_but_not_a_step() {
    let mut room = platform_room();
    room.tiles[2 * 6 + 3].solid = true;
    room.tiles[4 * 6 + 3].solid = true;
    let edge = 3. - room.player.width * 0.5;
    let margin = 1. / TILE;
    for gap in [margin / 2., 0.25] {
        let top = vec2(edge, 3. - gap);
        let shelf = Shelf {
            id: Entity::PLACEHOLDER,
            top,
            previous_top: None,
            width: 32. / TILE,
            mat: 1,
        };
        let mut player = Player::new(top);
        player.crouched = true;
        player.support = Some(Support::Shelf);
        player.riding = Some((shelf.id, top));
        player.velocity.x = room.player.speed * 0.5;
        let surfaces = Surfaces {
            shelves: vec![shelf],
            contact_tolerance: margin,
            ..default()
        };
        player.step(
            &room,
            &Controls::default(),
            1. / 128.,
            &surfaces,
            false,
            |_| {},
        );
        if gap < margin {
            assert!(player.feet.x > edge && player.crouched);
            assert_eq!(player.feet.y, 3.);
            assert_eq!(player.support, Some(Support::Ground));
            assert!(player.riding.is_none());
        } else {
            assert_eq!(player.feet, top);
            assert!(player.riding.is_some());
        }
    }
}

#[test]
fn hoof_attacks_need_dry_support_and_crouching_limits_the_stroke() {
    let forward = Controls::pressing(&[KeyCode::KeyF]);
    let back = Controls::pressing(&[KeyCode::ShiftLeft, KeyCode::KeyF]);
    for (grounded, swimming, crouched) in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let mut player = Player::new(vec2(3., 3.));
        player.support = grounded.then_some(Support::Ground);
        player.swimming = swimming;
        player.crouched = crouched;
        player.start_strike(&back, false);
        assert!(player.strike.is_none() && !player.punch_pending);
        player.start_strike(&forward, false);
        assert_eq!(
            player.strike.map(|hit| hit.stroke),
            crouched.then_some(HoofStroke::Crouched)
        );
        assert!(!player.punch_pending);
    }
}

#[test]
fn a_displaced_or_lifted_crate_releases_the_rider_before_a_kick() {
    let room = platform_room();
    let start = vec2(3., 3.);
    let input = Controls::pressing(&[KeyCode::ShiftLeft, KeyCode::KeyF]);
    for dt in [1. / REFERENCE_HZ, 1. / 128.] {
        for (velocity, carried) in [
            (Some(vec2(10., -10.)), true),
            (Some(vec2(11., 0.)), false),
            (Some(vec2(0., -11.)), false),
            (None, false),
        ] {
            let id = Entity::PLACEHOLDER;
            let mut player = Player::new(start);
            player.riding = Some((id, start));
            player.support = Some(Support::Shelf);
            let mut surfaces = Surfaces::default();
            let top = start + velocity.unwrap_or_default() * SOURCE_SPEED * dt;
            if velocity.is_some() {
                surfaces.shelves.push(Shelf {
                    id,
                    top,
                    previous_top: None,
                    width: 2.,
                    mat: 1,
                });
            }
            player.begin_step(&room, &input, dt, &surfaces, false);
            assert_eq!(player.feet, if carried { top } else { start });
            assert_eq!(player.support.is_some(), carried);
            assert_eq!(player.strike.is_some(), carried);
        }
    }
}

#[test]
fn rising_platform_catches_feet_and_releases_under_a_ceiling() {
    let room = platform_room();
    let mut player = Player::new(vec2(3., 4.));
    let mut surfaces = Surfaces::default();
    surfaces.shelves.push(Shelf {
        id: Entity::PLACEHOLDER,
        top: player.feet - Vec2::Y / TILE,
        previous_top: None,
        width: 3.,
        mat: 1,
    });
    for y in [4.025, 4.05, 4.025, 4.125, 4.25, 4.275] {
        let shelf = &mut surfaces.shelves[0];
        shelf.previous_top = Some(shelf.top.y);
        shelf.top.y = y;
        player.step(
            &room,
            &Controls::default(),
            1. / 128.,
            &surfaces,
            false,
            |_| {},
        );
        assert!(room.clear_for(player.feet, player.standing_size(&room)));
        if y <= 4.25 {
            assert_eq!(player.feet.y, y);
            assert!(player.riding.is_some());
        }
    }
    assert!(player.riding.is_none());
    assert!(player.feet.y < 4.25);
}

#[test]
fn forced_stomp_needs_a_fresh_air_press_and_includes_the_landing_step() {
    let room = floor_room();
    let dt = 1. / 128.;
    let press = Controls::pressing(&[KeyCode::KeyF]);
    let idle = Controls::default();
    for armed in [false, true] {
        let mut actor = Player::new(vec2(3., 3.));
        actor.velocity.y = -8. * SOURCE_SPEED;
        actor.advance(&room, if armed { &press } else { &idle }, dt, |_| {});
        assert_eq!(actor.force_stomp, armed);
        for _ in 0..128 {
            actor.advance(&room, &idle, dt, |_| {});
            assert_eq!(actor.force_stomp, armed);
            assert!(actor.strike.is_none());
            if actor.support.is_some() {
                break;
            }
        }
        assert_eq!(actor.support, Some(Support::Ground));
        assert!(actor.landing_speed > 5. * SOURCE_SPEED);
        actor.advance(&room, &Controls::holding(&[Action::Punch]), dt, |_| {});
        assert!(!actor.force_stomp && actor.strike.is_none());
        actor.advance(&room, &press, dt, |_| {});
        assert!(!actor.force_stomp && actor.strike.is_some());
    }
}

#[test]
fn kick_samples_the_turn_at_contact_even_when_jump_takes_the_pose() {
    let room = floor_room();
    let mut player = Player::new(vec2(3., 1.));
    player.support = Some(Support::Ground);
    let dt = 1. / 128.;
    let kick = Controls::pressing(&[KeyCode::ShiftLeft, KeyCode::KeyF]);
    let idle = Controls::default();
    let mut hits = Vec::new();
    let mut collect = |event| {
        if let MotionEvent::Strike(hit) = event {
            hits.push((hit.rear(), hit.facing));
        }
    };
    player.advance(&room, &kick, dt, &mut collect);
    while player.strike.unwrap().elapsed + dt < KICK_HIT {
        player.advance(&room, &idle, dt, &mut collect);
    }
    assert_eq!(player.pose.clip, Clip::Kick);
    let turn = Controls::pressing(&[KeyCode::KeyA, KeyCode::Space]);
    player.advance(&room, &turn, dt, collect);
    assert_eq!(hits, [(true, -1)]);
    assert_eq!(player.pose.clip, Clip::Jump);
    assert!(player.strike.is_some());
}

#[cfg(feature = "client")]
#[test]
fn display_looks_back_across_strides_but_not_timeline_jumps() {
    let mut pose = Player::new(Vec2::ZERO).pose;
    let down = Vec2::NEG_Y;
    // The simulation just wrapped; the displayed feet are still one step behind.
    for (clip, length, end, start) in [
        (Clip::Run, 8, 7, 0),
        (Clip::Walk, 25, 24, 1),
        (Clip::Climb, 13, 1, 12),
    ] {
        pose.clip = clip;
        pose.elapsed = length as f32 / REFERENCE_HZ;
        pose.climb_frame = 12;
        let (from, to, t) = pose.display_frames(down, -1, length, 0.);
        assert_eq!((from, to), (end, start));
        assert_eq!(t, 1. - REFERENCE_HZ / crate::SIMULATION_HZ as f32);
        assert_eq!(pose.frame(down, -1, length), start);
    }
    pose.clip = Clip::Fall;
    pose.sample(
        Clip::Levitate,
        0.,
        1. / crate::SIMULATION_HZ as f32,
        true,
        false,
        &mut fastrand::Rng::with_seed(1),
    );
    let (from, _, t) = pose.display_frames(Vec2::ZERO, 1, 75, 0.);
    assert_eq!((from, t), (50, 0.));
    for clip in [
        Clip::Punch,
        Clip::CrouchPunch,
        Clip::Kick,
        Clip::Roll,
        Clip::CoverEdge,
    ] {
        pose.clip = clip;
        for phase in [0.25, 0.5, 0.75] {
            pose.elapsed = (4. + phase) / REFERENCE_HZ;
            let (a, b, f) = pose.display_frames(Vec2::ZERO, 1, 13, 1.);
            assert_eq!((a, b), (4, 5));
            assert!((f - phase).abs() < 1e-5);
        }
    }
}

#[test]
fn ground_cadence_survives_incline_and_gait_changes_between_beats() {
    let dt = 1. / 128.;
    let mut player = Player::new(Vec2::ZERO);
    player.support = Some(Support::Ground);
    player.animate(dt, false, false, true, false, &mut |_| {});
    player.velocity.x = 3. * SOURCE_SPEED;
    player.animate(dt, false, false, true, false, &mut |_| {
        panic!("uncommanded step")
    });
    assert_eq!(player.pose.clip, Clip::Idle);
    player.walking = true;
    let mut phases = Vec::new();
    for tick in 0..32 {
        player.slope = match tick {
            20..=23 => 1,
            29.. => -1,
            _ => 0,
        };
        let run = (24..29).contains(&tick);
        player.animate(dt, run, false, true, false, &mut |event| {
            if let MotionEvent::Step { clip, phase, .. } = event {
                phases.push((tick, clip, phase));
            }
        });
        if tick == 20 {
            assert_eq!((player.pose.clip, player.pose.elapsed), (Clip::TrotUp, 0.));
        }
    }
    assert_eq!(phases.len(), 8);
    assert_eq!(
        &phases[5..],
        &[(22, Clip::Trot, 5), (26, Clip::Run, 6), (30, Clip::Trot, 7)]
    );
}

#[test]
fn head_tracks_aim_and_settles_in_cover() {
    let mut p = Player::new(Vec2::ZERO);
    p.look_at(Some(-Vec2::Y * 30.), 1. / REFERENCE_HZ);
    assert_eq!(p.pose.pitch(), -28);
    p.look_at(None, 0.25);
    assert_eq!(p.pose.pitch(), -35);
    p.look_at(Some(Vec2::Y * 30.), 0.5);
    assert_eq!(p.pose.pitch(), 55);
    // An unchanged target keeps the slower easing used by UnitPlayer.animate.
    p.look_at(Some(Vec2::ZERO), 1. / REFERENCE_HZ);
    assert_eq!(p.pose.pitch(), 37);
    p.look_at(Some(Vec2::Y * 0.25), 1. / REFERENCE_HZ);
    assert_eq!(p.pose.pitch(), 31);
    p.pose.gaze.update(0., true, 0.5, &mut p.idle_rng);
    assert_eq!(p.pose.pitch(), 25);
}
