//! Drive the actual fixed-step controller through native window messages.
//! No position changes, synthetic holds or repeated per-tick key presses.
use bevy::{
    input::{
        ButtonState::{self, Pressed, Released},
        InputPlugin,
    },
    prelude::*,
    time::TimeUpdateStrategy,
};
use rust_remains::{
    SIMULATION_HZ,
    input::{Action, ApplyControls, Bindings, Controls, ControlsPlugin, InputButton},
    motor::{MotionEvent, Player},
    room::{BodySpec, Clip, REFERENCE_HZ, Room, TILE, Tile},
    terrain::Support,
};
use std::time::Duration;

#[derive(Resource, Default)]
struct Trace {
    ticks: Vec<(Vec2, Vec2, Clip, Option<Support>)>,
    events: Vec<(usize, MotionEvent)>,
}

fn advance(
    time: Res<Time<Fixed>>,
    room: Res<Room>,
    controls: Res<Controls>,
    mut player: Single<&mut Player>,
    mut trace: ResMut<Trace>,
) {
    let tick = trace.ticks.len() + 1;
    player.advance(&room, &controls, time.delta_secs(), |event| {
        trace.events.push((tick, event))
    });
    trace.ticks.push((
        player.feet,
        player.velocity,
        player.pose.clip,
        player.support,
    ));
}

struct Session {
    app: App,
    actor: Entity,
}

impl Session {
    fn new(room: Room, spawn: Vec2) -> Self {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, InputPlugin, ControlsPlugin))
            .insert_resource(room)
            .insert_resource(Time::<Fixed>::from_hz(f64::from(SIMULATION_HZ)))
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO))
            .init_resource::<Trace>()
            .add_systems(FixedUpdate, advance.after(ApplyControls));
        let actor = app.world_mut().spawn(Player::new(spawn)).id();
        app.finish();
        app.cleanup();
        app.update();
        let mut session = Self { app, actor };
        session.until(|p| p.support.is_some());
        session
    }

    fn player(&self) -> &Player {
        self.app.world().get::<Player>(self.actor).unwrap()
    }

    fn trace(&self) -> &Trace {
        self.app.world().resource::<Trace>()
    }

    fn key(&mut self, key_code: KeyCode, state: ButtonState) {
        self.app
            .world_mut()
            .write_message(super::input::key(key_code, state));
    }

    fn render(&mut self, delta: Duration) {
        self.app
            .insert_resource(TimeUpdateStrategy::ManualDuration(delta));
        self.app.update();
    }

    fn ticks(&mut self, count: u32) {
        let step = self.app.world().resource::<Time<Fixed>>().timestep();
        for _ in 0..count {
            self.render(step);
        }
    }

    fn until(&mut self, reached: impl Fn(&Player) -> bool) {
        for _ in 0..SIMULATION_HZ * 3 {
            self.ticks(1);
            if reached(self.player()) {
                return;
            }
        }
        panic!(
            "condition not reached in three seconds: {:?}",
            self.player()
        );
    }
}

/// A flat floor with enough space for an unobstructed jump. Same player
/// dimensions and velocity settings as the first playable training room.
fn floor(shelf: bool) -> Session {
    let mut tiles = vec![Tile::default(); 32 * 12];
    for tile in &mut tiles[..32] {
        tile.solid = true;
    }
    for tile in &mut tiles[32 * 3..32 * 4] {
        tile.shelf = shelf;
    }
    let room = Room {
        trial: None,
        template: None,
        mirrored: false,
        apertures: Vec::new(),
        power_sources: Vec::new(),
        last_spawn: 0,
        flow: None,
        standing_size: None,
        open_sky: false,
        tremor: 0,
        artillery: None,
        train: false,
        base: false,
        levit_off: false,
        port_off: false,
        des_off: false,
        pet_off: false,
        sight: Default::default(),
        radiation: Default::default(),
        region: String::new(),
        source_region: None,
        name: String::new(),
        columns: 32,
        rows: 12,
        player: BodySpec {
            width: 50. / TILE,
            height: 70. / TILE,
            speed: 7. * REFERENCE_HZ / TILE,
            acceleration: 3.5 * REFERENCE_HZ.powi(2) / TILE,
            terminal_speed: 20. * REFERENCE_HZ / TILE,
        },
        tiles,
        objects: Vec::new(),
    };
    Session::new(room, vec2(8., 1.))
}

#[test]
fn up_climbs_a_block_and_crawls_through_a_raised_gap_in_both_directions() {
    let mut game = floor(false);
    {
        // The two obstacles in the climbing lesson. The second has only
        // one tile of clearance between its top and the ceiling.
        let mut room = game.app.world_mut().resource_mut::<Room>();
        let width = room.columns as usize;
        for x in (10..13).chain(17..20) {
            room.tiles[width + x].solid = true;
        }
        for x in 17..20 {
            room.tiles[3 * width + x].solid = true;
        }
    }
    game.key(KeyCode::KeyD, Pressed);
    game.until(|p| p.feet.x == 10. - 25. / TILE);
    game.ticks(8);
    assert_eq!(game.player().feet, vec2(10. - 25. / TILE, 1.));
    game.key(KeyCode::KeyW, Pressed);
    game.until(|p| p.feet.x >= 11.);
    assert_eq!(game.player().feet.y, 2.);
    assert!(!game.player().crouched);
    game.until(|p| p.feet.x >= 18.);
    assert_eq!(game.player().feet.y, 2.);
    assert_eq!(game.player().pose.clip, Clip::Crawl);
    game.until(|p| p.feet.x >= 22. && p.support.is_some());
    assert_eq!(game.player().feet.y, 1.);
    assert!(!game.player().crouched);
    game.key(KeyCode::KeyD, Released);
    game.key(KeyCode::KeyA, Pressed);
    game.until(|p| p.feet.x <= 19.);
    assert_eq!(game.player().feet.y, 2.);
    assert_eq!(game.player().pose.clip, Clip::Crawl);
}

#[test]
fn crawl_entry_from_an_uneven_support_requires_the_head_to_reach_the_opening() {
    for (key, approach, gap) in [(KeyCode::KeyA, 6, 5), (KeyCode::KeyD, 9, 10)] {
        for cut in [2, 3] {
            let mut game = floor(false);
            {
                let mut room = game.app.world_mut().resource_mut::<Room>();
                let width = room.columns as usize;
                // A 20 or 10 pixel support puts the lip 60 or 70 pixels
                // above the feet. The player is 70 pixels tall.
                room.tiles[width + approach].solid = true;
                room.tiles[width + approach].cut = cut;
                for row in [1, 2, 4] {
                    room.tiles[row * width + gap].solid = true;
                }
            }
            game.key(key, Pressed);
            let edge = (gap as f32 + 0.5) + (approach as f32 - gap as f32) * (0.5 + 25. / TILE);
            game.until(|p| p.feet.x == edge);
            game.key(KeyCode::KeyW, Pressed);
            game.ticks(16);
            if cut == 2 {
                assert_eq!(game.player().feet.y, 3.);
                // At the lip the ledge animation can override the crawl clip.
                assert!(game.player().crouched);
            } else {
                assert_eq!(game.player().feet, vec2(edge, 1.25));
                assert!(!game.player().crouched);
            }
        }
    }
}

#[test]
fn releasing_jump_early_shortens_the_arc_and_holding_does_not_autojump() {
    // Pers.defaultParams overrides the generic Unit impulse at level one.
    let speed = 12. * REFERENCE_HZ / TILE;
    let gravity = REFERENCE_HZ.powi(2) / TILE;
    for full in [false, true] {
        let mut game = floor(false);
        game.key(KeyCode::Space, Pressed);
        if !full {
            game.key(KeyCode::Space, Released);
        }
        game.ticks(1);
        assert!(game.player().support.is_none());
        assert_eq!(game.player().pose.clip, Clip::Jump);
        game.until(|p| p.support == Some(Support::Ground));
        let peak = game
            .trace()
            .ticks
            .iter()
            .map(|(pos, ..)| pos.y - 1.)
            .fold(0., f32::max);
        // At neutral speed the reference holds vertical speed for eight frames,
        // then the same gravity acts on either jump. Allow one fixed-step error.
        let expected =
            speed.powi(2) / (2. * gravity) + if full { speed * 8. / REFERENCE_HZ } else { 0. };
        assert!(
            (peak - expected).abs() < speed / SIMULATION_HZ as f32,
            "peak {peak}, expected {expected}"
        );
        game.ticks(SIMULATION_HZ);
        assert_eq!(game.player().feet, vec2(8., 1.));
        assert_eq!(
            game.trace()
                .events
                .iter()
                .filter(|(_, e)| matches!(e, MotionEvent::Land { .. }))
                .count(),
            1
        );
    }
}

#[test]
fn one_way_shelf_catches_the_fall_and_permits_both_drop_commands() {
    for double_tap in [false, true] {
        let mut game = floor(true);
        game.key(KeyCode::Space, Pressed);
        game.until(|p| p.feet.y > 4.);
        game.key(KeyCode::Space, Released);
        game.until(|p| p.support == Some(Support::Shelf));
        assert_eq!(game.player().feet.y, 4.);
        game.key(KeyCode::KeyS, Pressed);
        if double_tap {
            game.ticks(2);
            assert_eq!(game.player().support, Some(Support::Shelf));
            game.key(KeyCode::KeyS, Released);
            game.ticks(1);
            game.key(KeyCode::KeyS, Pressed);
        } else {
            game.key(KeyCode::Space, Pressed);
        }
        game.ticks(1);
        assert!(game.player().feet.y < 4.);
        assert!(game.player().support.is_none());
        game.key(KeyCode::KeyS, Released);
        if !double_tap {
            game.key(KeyCode::Space, Released);
        }
        game.until(|p| p.support == Some(Support::Ground));
        assert_eq!(game.player().feet.y, 1.);
    }
}

#[test]
fn shortcuts_require_real_overlap_even_when_released_before_the_next_tick() {
    use KeyCode::*;
    let mut game = floor(true);
    game.key(Space, Pressed);
    game.until(|p| p.feet.y > 4.);
    game.key(Space, Released);
    game.until(|p| p.support == Some(Support::Shelf));

    // Releasing S before Space should produce a normal short jump.
    for key in [KeyS, Space] {
        game.key(key, Pressed);
        game.key(key, Released);
    }
    game.ticks(1);
    assert!(game.player().velocity.y > 0.);
    game.until(|p| p.support == Some(Support::Shelf));

    // Shift was still down at the second tap, but not at the fixed step.
    game.key(ShiftLeft, Pressed);
    for _ in 0..2 {
        game.key(KeyA, Pressed);
        game.key(KeyA, Released);
    }
    game.key(ShiftLeft, Released);
    game.ticks(1);
    let player = game.player();
    assert_eq!(player.velocity.x, -27. * (REFERENCE_HZ / TILE));
    assert_eq!(player.velocity.y, 1.25 * (REFERENCE_HZ / TILE));
    assert_eq!(player.dash_blur(), 6.);
}

#[test]
fn dash_accepts_shift_after_the_second_press_only_while_it_is_down() {
    use KeyCode::*;
    for overlap in [false, true] {
        let mut game = floor(false);
        game.key(KeyD, Pressed);
        game.key(KeyD, Released);
        game.ticks(1);
        game.key(KeyD, Pressed);
        if !overlap {
            game.key(KeyD, Released);
        }
        game.key(ShiftLeft, Pressed);
        if overlap {
            game.key(KeyD, Released);
        }
        game.key(ShiftLeft, Released);
        game.ticks(1);
        assert_eq!(game.player().evading(), overlap);
    }
}

#[test]
fn dedicated_dash_evades_for_ten_reference_frames_once_per_press() {
    let mut game = floor(false);
    game.app
        .world_mut()
        .resource_mut::<Bindings>()
        .0
        .insert(InputButton::Key(KeyCode::KeyX), Action::Dash);
    game.key(KeyCode::KeyX, Pressed);
    game.ticks(1);
    assert!(game.player().evading());
    let window = (10 * SIMULATION_HZ).div_ceil(REFERENCE_HZ as u32);
    game.ticks(window - 1);
    assert!(game.player().evading());
    game.ticks(1);
    assert!(!game.player().evading());

    // Keep the key down past the one-second cooldown, then press again.
    game.ticks(SIMULATION_HZ - window + 1);
    assert_eq!(game.player().support, Some(Support::Ground));
    assert!(!game.player().evading());
    game.key(KeyCode::KeyX, Released);
    game.key(KeyCode::KeyX, Pressed);
    game.ticks(1);
    assert!(game.player().evading());
}

#[test]
fn strike_fires_once_at_contact_and_keeps_the_chord_until_recovery() {
    for rear in [false, true] {
        let mut game = floor(false);
        let start = game.trace().ticks.len();
        if rear {
            game.key(KeyCode::ShiftLeft, Pressed);
        }
        game.key(KeyCode::KeyF, Pressed);
        if rear {
            game.key(KeyCode::ShiftLeft, Released);
        }
        let contact = (8 * SIMULATION_HZ).div_ceil(REFERENCE_HZ as u32);
        let finish = (13 * SIMULATION_HZ).div_ceil(REFERENCE_HZ as u32);
        game.ticks(contact - 1);
        assert_eq!(
            game.player().pose.clip,
            if rear { Clip::Kick } else { Clip::Punch }
        );
        assert!(game.trace().events.is_empty());
        game.ticks(1);
        let [(tick, MotionEvent::Strike(strike))] = game.trace().events.as_slice() else {
            panic!("expected exactly one contact: {:?}", game.trace().events)
        };
        assert_eq!(*tick, start + contact as usize);
        assert_eq!(strike.rear(), rear);
        assert_eq!(strike.facing, 1);
        game.ticks(finish - contact - 1);
        assert!(game.player().strike.is_some());
        game.ticks(1);
        assert!(game.player().strike.is_none());
        game.ticks(finish);
        assert_eq!(game.trace().events.len(), 1);
    }
}

#[test]
fn held_strike_waits_for_direction_release_and_cancels_if_key_is_released() {
    for cancel in [false, true] {
        let mut game = floor(false);
        game.key(KeyCode::KeyD, Pressed);
        game.ticks(12);
        game.key(KeyCode::KeyF, Pressed);
        game.ticks(2);
        assert!(game.player().strike.is_none());
        // Opposite inputs cancel velocity intent, but both keys still block F.
        game.key(KeyCode::KeyA, Pressed);
        game.ticks(1);
        assert!(game.player().strike.is_none());
        if cancel {
            game.key(KeyCode::KeyF, Released);
        }
        game.key(KeyCode::KeyD, Released);
        game.key(KeyCode::KeyA, Released);
        game.ticks(1);
        assert_eq!(game.player().strike.is_some(), !cancel);
        game.ticks(SIMULATION_HZ);
        let strikes = game
            .trace()
            .events
            .iter()
            .filter(|(_, event)| matches!(event, MotionEvent::Strike(_)))
            .count();
        assert_eq!(strikes, usize::from(!cancel));
    }
}

#[test]
fn fixed_motion_is_identical_under_different_render_schedules() {
    let mut baseline = None;
    for fps in [30, 60, 144, 240] {
        let mut game = floor(false);
        game.key(KeyCode::KeyD, Pressed);
        game.key(KeyCode::Space, Pressed);
        let mut previous = Duration::ZERO;
        for frame in 1..=fps {
            let now = Duration::from_secs(frame as u64) / fps;
            game.render(now - previous);
            if frame == fps / 2 {
                game.key(KeyCode::Space, Released);
                game.key(KeyCode::KeyD, Released);
            }
            previous = now;
        }
        assert!(game.player().feet.x > 8.);
        let trace = &game.trace().ticks;
        assert_eq!(trace.len(), SIMULATION_HZ as usize + 1);
        if let Some(expected) = &baseline {
            assert_eq!(expected, trace, "{fps} fps");
        } else {
            baseline = Some(trace.clone());
        }
    }
}

fn training_room() -> Room {
    let game =
        rust_remains::content::Pack::game(concat!(env!("CARGO_MANIFEST_DIR"), "/.build/play"))
            .unwrap();
    game.decode::<rust_remains::room::Region>("region")
        .unwrap()
        .rooms
        .remove(&[4, 1, 0])
        .unwrap()
}

#[test]
#[ignore = "requires the 1.04 training scene in gameplay.rrpack"]
fn training_spawn_to_ladder_then_descend_stop_reverse_and_top_out() {
    let room = training_room();
    let spawn = room.spawn_point().unwrap();
    let cap = spawn.y.floor();
    let x = (spawn.x.floor() as i32..room.columns)
        .find(|&x| {
            let tile = room.tile(x, cap as i32 - 1);
            tile.shelf && tile.ladder > 0
        })
        .expect("right-facing ladder to the right of spawn");
    let anchor = x as f32 + 1. - room.player.width * 0.5;
    let mut game = Session::new(room, spawn);
    assert_eq!(game.player().support, Some(Support::Shelf));
    game.key(KeyCode::KeyD, Pressed);
    game.until(|p| p.feet.x >= x as f32);
    game.key(KeyCode::KeyS, Pressed);
    game.ticks(1);
    assert_eq!(game.player().ladder, 1);
    assert_eq!(game.player().feet.x, anchor);
    assert!(game.player().feet.y < cap);
    game.until(|p| p.support == Some(Support::Ground));
    let bottom = game.player().feet.y;
    assert!(bottom < cap - 1.);
    // D has stayed physically down since leaving spawn.
    game.key(KeyCode::KeyS, Released);
    game.key(KeyCode::KeyW, Pressed);
    game.ticks(24);
    let p = game.player();
    assert_eq!((p.ladder, p.facing, p.pose.clip), (1, 1, Clip::Climb));
    assert!(p.feet.y > bottom);
    assert_eq!(p.feet.x, anchor);
    game.key(KeyCode::KeyW, Released);
    game.key(KeyCode::KeyD, Released);
    let held = game.player().feet;
    game.ticks(16);
    let p = game.player();
    assert_eq!(p.feet, held);
    assert_eq!(p.pose.frame(p.velocity, p.facing, 13), 0);
    game.key(KeyCode::KeyS, Pressed);
    game.ticks(1);
    let p = game.player();
    assert!(p.feet.y < held.y);
    assert_eq!(p.pose.frame(p.velocity, p.facing, 13), 12);
    game.key(KeyCode::KeyS, Released);
    game.key(KeyCode::KeyW, Pressed);
    game.key(KeyCode::KeyD, Pressed);
    game.until(|p| p.support == Some(Support::Shelf));
    assert_eq!(game.player().feet, vec2(anchor, cap));
    assert_eq!(game.player().ladder, 0);
}

#[test]
#[ignore = "requires the 1.04 training scene in gameplay.rrpack"]
fn training_drop_from_spawn_and_run_jump_to_the_left_facing_ladder() {
    let room = training_room();
    let spawn = room.spawn_point().unwrap();
    let mut game = Session::new(room, spawn);
    game.key(KeyCode::KeyS, Pressed);
    game.key(KeyCode::Space, Pressed);
    game.ticks(1);
    assert!(game.player().support.is_none());
    game.key(KeyCode::Space, Released);
    game.key(KeyCode::KeyS, Released);
    game.until(|p| p.support == Some(Support::Ground));
    let floor = game.player().feet.y;
    let room = game.app.world().resource::<Room>();
    let row = floor.floor() as i32;
    let lip = (1..spawn.x as i32)
        .rev()
        .find(|&x| room.tile(x, row - 1).solid && !room.tile(x - 1, row - 1).solid)
        .expect("west edge of the starting ledge");
    let ladder = (0..lip)
        .rev()
        .find(|&x| room.tile(x, row).ladder < 0)
        .expect("left-facing ladder across the gap");
    let half = room.player.width * 0.5;
    game.key(KeyCode::ShiftLeft, Pressed);
    game.key(KeyCode::KeyA, Pressed);
    // The training prompt calls for take-off right at the edge.
    game.until(|p| p.feet.x <= lip as f32);
    assert_eq!(game.player().pose.clip, Clip::Run);
    game.key(KeyCode::Space, Pressed);
    game.ticks(1);
    assert_eq!(game.player().pose.clip, Clip::Jump);
    game.until(|p| p.support == Some(Support::Ground));
    assert_eq!(game.player().feet.y, floor, "fell into the gap");
    game.key(KeyCode::Space, Released);
    game.key(KeyCode::ShiftLeft, Released);
    game.until(|p| p.feet.x.floor() as i32 == ladder);
    game.key(KeyCode::KeyW, Pressed);
    game.ticks(1);
    assert_eq!((game.player().ladder, game.player().facing), (-1, -1));
    game.until(|p| p.support == Some(Support::Shelf));
    assert_eq!(game.player().feet.x, ladder as f32 + half);
    assert!(game.player().feet.y > floor);
}
