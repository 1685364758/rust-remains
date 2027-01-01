use super::*;

#[cfg(feature = "client")]
#[test]
fn inventory_shortcuts_and_hud_labels_share_the_same_slots() {
    for slot in 1..=30 {
        let (action, shifted) = Controls::shortcut(slot).unwrap();
        assert_eq!(Controls::slot_for(action, shifted), Some(slot));
    }
    assert_eq!(Controls::slot_for(Action::Throw, true), Some(29));
    assert_eq!(Controls::slot_for(Action::Magic, true), Some(30));
    assert_eq!(Controls::shortcut(31), Some((Action::Defend, false)));
    assert_eq!(Controls::slot_for(Action::Defend, false), None);
    assert_eq!(Controls::shortcut(0), None);
    assert_eq!(Controls::shortcut(32), None);
}

#[test]
fn rapid_repress_uses_the_new_aim_and_keeps_the_modifier_at_that_press() {
    use ButtonState::{Pressed, Released};
    let mut pending = Pending::default();
    let keys = Bindings::default();
    let fire = InputButton::Mouse(MouseButton::Left);
    let run = InputButton::Key(KeyCode::ShiftLeft);
    for (key, state, aim) in [
        (fire, Pressed, Vec2::X),
        (fire, Released, Vec2::X),
        (run, Pressed, Vec2::Y),
        (fire, Pressed, Vec2::Y),
        (run, Released, Vec2::Y),
    ] {
        pending.button(key, state, &keys, Duration::ZERO, Some(aim));
    }
    let controls = Controls {
        edges: pending.edges,
        held: pending.held,
        ..default()
    };
    let press = controls.press_edge(Action::Attack).unwrap();
    assert_eq!(press.cursor, Some(Vec2::Y));
    assert!(press.held(Action::Run) && !controls.held(Action::Run));
    assert!(controls.held(Action::Attack) && controls.released(Action::Attack));
}

#[cfg(feature = "physics")]
#[test]
fn unarmed_taps_share_ground_strikes_and_air_stomps_with_punch() {
    use crate::{
        motor::{HoofStroke, Player},
        room::Room,
        terrain::Support,
    };
    use ButtonState::{Pressed, Released};
    let mut room = Room::test_grid(6, 6);
    room.tiles[..6]
        .iter_mut()
        .for_each(|tile| tile.solid = true);
    let keys = Bindings::default();
    for rear in [false, true] {
        let mut pending = Pending::default();
        let run = InputButton::Key(KeyCode::ShiftLeft);
        let fire = InputButton::Mouse(MouseButton::Left);
        for (key, state) in [
            (run, Pressed),
            (fire, Pressed),
            (fire, Released),
            (run, Released),
        ] {
            if rear || key == fire {
                pending.button(key, state, &keys, Duration::ZERO, None);
            }
        }
        let mut controls = Controls {
            edges: pending.edges,
            held: pending.held,
            ..default()
        };
        controls.unarmed_attack();
        assert!(!controls.attacking());
        let mut ground = Player::new(vec2(3., 1.));
        ground.support = Some(Support::Ground);
        ground.advance(&room, &controls, 1. / 128., |_| {});
        assert_eq!(
            ground.strike.unwrap().stroke,
            if rear {
                HoofStroke::Rear
            } else {
                HoofStroke::Front
            }
        );
        let mut air = Player::new(vec2(3., 3.));
        air.advance(&room, &controls, 1. / 128., |_| {});
        assert!(air.force_stomp && air.strike.is_none());
    }
}

#[cfg(feature = "physics")]
#[test]
fn compulsion_never_synthesizes_a_click_or_blocks_independent_spells() {
    let mut input = Controls::holding(&[
        Action::Throw,
        Action::Reload,
        Action::Defend,
        Action::Punch,
        SPELL_ACTIONS[0],
    ]);
    let attack = Compulsion {
        aim: Vec2::ONE,
        active: true,
    };
    input.compel(attack, false);
    assert!(input.automatic());
    assert!(!input.pressed(Action::Attack) && !input.held(Action::Attack));
    assert!(input.held(Action::Defend) && input.held(SPELL_ACTIONS[0]));
    assert!(!input.held(Action::Reload) && !input.held(Action::Throw));
    assert!(!input.held(Action::Punch));
    input.consume_attack();
    assert!(!input.automatic());
    let next = input.compulsion.unwrap();
    assert!(next.active);
    input.compel(next, false);
    assert!(input.automatic());
    input.suppress_step();
    assert!(!input.automatic());
}

#[cfg(feature = "physics")]
#[test]
fn compulsion_keeps_its_aim_and_trigger_through_pause_and_cover() {
    let mut app = App::new();
    app.init_resource::<Time<Virtual>>()
        .add_plugins(ControlsPlugin);
    let world = app.world_mut();
    world.spawn(Controls::default());
    for active in [false, true] {
        let attack = Compulsion {
            aim: vec2(9., 4.),
            active,
        };
        crate::local_mut::<Controls>(world).compel(attack, false);
        world.resource_mut::<Time<Virtual>>().pause();
        world.run_schedule(PreUpdate);
        world.resource_mut::<Time<Virtual>>().unpause();
        world.run_schedule(FixedUpdate);
        {
            let mut controls = crate::local_mut::<Controls>(world);
            assert_eq!(controls.attacking(), active);
            controls.suppress_step();
            assert!(controls.suppressed() && !controls.attacking());
        }
        world.run_schedule(FixedUpdate);
        let controls = crate::local::<Controls>(world);
        assert!(!controls.suppressed());
        assert_eq!(controls.attacking(), active);
        assert_eq!(controls.compulsion.unwrap().aim, attack.aim);
    }
}

#[cfg(feature = "physics")]
#[test]
fn compulsion_preserves_form_actions_but_blocks_a_normal_kick() {
    let press = || {
        let mut pending = Pending::default();
        pending.button(
            InputButton::Key(KeyCode::KeyF),
            ButtonState::Pressed,
            &Bindings::default(),
            Duration::ZERO,
            None,
        );
        Controls {
            edges: pending.edges,
            held: pending.held,
            ..default()
        }
    };
    let mut shadow = press();
    shadow.suppress_attacks(false);
    assert!(!shadow.pressed(Action::Punch) && !shadow.held(Action::Punch));
    let mut rat = press();
    rat.suppress_attacks(true);
    assert!(rat.pressed(Action::Punch));
    let mut alicorn = press();
    alicorn.compel(
        Compulsion {
            aim: Vec2::ZERO,
            active: true,
        },
        true,
    );
    assert!(alicorn.pressed(Action::Punch));
    for mut form in [rat, alicorn] {
        form.consume(&[Action::Punch]);
        assert!(!form.pressed(Action::Punch) && !form.held(Action::Punch));
    }
}

fn mouse_input(bindings: &[(MouseButton, Action)]) -> App {
    let mut app = App::new();
    app.init_resource::<Time<Virtual>>()
        .add_plugins(ControlsPlugin);
    let world = app.world_mut();
    world.spawn(Controls::default());
    let mut keys = world.resource_mut::<Bindings>();
    for &(key, action) in bindings {
        keys.0.insert(InputButton::Mouse(key), action);
    }
    app
}

fn mouse(button: MouseButton, state: ButtonState) -> WindowEvent {
    WindowEvent::MouseButtonInput(bevy::input::mouse::MouseButtonInput {
        button,
        state,
        window: Entity::PLACEHOLDER,
    })
}

#[cfg(feature = "physics")]
#[test]
fn dash_consumes_the_jump_chord_only_when_the_dodge_starts() {
    use crate::{motor::Player, terrain::Support};
    let room = crate::creature::tests::arena();
    let input = {
        let mut input = Controls::pressing(&[KeyCode::ShiftLeft, KeyCode::KeyD, KeyCode::Space]);
        input
            .edges
            .iter_mut()
            .find(|e| e.action == Action::Right)
            .unwrap()
            .double_tap = true;
        input
    };
    for ready in [false, true] {
        let mut actor = Player::new(vec2(3., 1.));
        actor.support = Some(Support::Ground);
        actor.stamina = if ready { 201. } else { 200. };
        let release = actor.move_body(&room, &input, 1. / 128., &default(), |_| {});
        assert_eq!(release, ready);
        assert_eq!(actor.evading(), ready);
        assert_eq!(actor.grounded_jump_pressed, !ready);
        assert!(actor.velocity.y > 0.);
    }
}

#[cfg(feature = "physics")]
#[test]
fn control_lock_resumes_new_movement_without_replaying_buttons() {
    use crate::story::StoryState;
    use ButtonState::{Pressed, Released};
    use MouseButton::{Back, Forward, Left, Middle};
    let mut app = mouse_input(&[
        (Back, Action::Left),
        (Forward, Action::Right),
        (Middle, Action::Run),
    ]);
    let world = app.world_mut();
    world.init_resource::<StoryState>();
    for key in [Back, Middle, Left] {
        world.write_message(mouse(key, Pressed));
    }
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    assert!(crate::local::<Controls>(world).held(Action::Left));

    // Defeat can start or end between two ticks in the same render frame.
    world.resource_mut::<StoryState>().defeat = 200.;
    world.run_schedule(FixedUpdate);
    for state in [Pressed, Released, Pressed] {
        world.write_message(mouse(Forward, state));
    }
    world.write_message(mouse(Left, Released));
    world.write_message(mouse(Left, Pressed));
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    assert_eq!(crate::local::<Controls>(world).held, 0);
    #[cfg(feature = "client")]
    {
        world.insert_resource(StoryState::loaded(true));
        world.run_schedule(PreUpdate);
        world.run_schedule(FixedUpdate);
        assert_eq!(crate::local::<Controls>(world).held, 0);
    }
    world.insert_resource(StoryState::default());
    world.run_schedule(FixedUpdate);
    let input = crate::local::<Controls>(world);
    assert_eq!(input.held, Action::Right.bit() | Action::Run.bit());
    assert!(input.edges().is_empty());

    world.resource_mut::<StoryState>().control = false;
    world.write_message(mouse(Back, Released));
    world.write_message(mouse(Back, Pressed));
    world.run_schedule(PreUpdate);
    world.resource_mut::<Time<Virtual>>().pause();
    world.run_schedule(PreUpdate);
    world.resource_mut::<StoryState>().control = true;
    world.resource_mut::<Time<Virtual>>().unpause();
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    assert_eq!(crate::local::<Controls>(world).held, 0);
}

#[test]
fn streaming_keeps_held_controls_and_releases_but_never_queues_an_attack() {
    use ButtonState::{Pressed, Released};
    let mut app = mouse_input(&[(MouseButton::Back, Action::Right)]);
    let world = app.world_mut();
    world.write_message(mouse(MouseButton::Back, Pressed));
    world.write_message(mouse(MouseButton::Right, Pressed));
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);

    world.resource_mut::<Time<Virtual>>().pause();
    world.resource_mut::<UiCapture>().streaming = true;
    world.write_message(mouse(MouseButton::Right, Released));
    world.write_message(mouse(MouseButton::Left, Pressed));
    world.run_schedule(PreUpdate);
    world.resource_mut::<UiCapture>().streaming = false;
    world.resource_mut::<Time<Virtual>>().unpause();
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    let controls = crate::local::<Controls>(world);
    assert!(controls.held(Action::Right) && !controls.pressed(Action::Right));
    assert!(controls.released(Action::Telekinesis));
    assert!(!controls.held(Action::Attack) && !controls.pressed(Action::Attack));
}

#[test]
fn selector_click_does_not_fire_on_resume_or_interrupt_an_interaction() {
    use ButtonState::{Pressed, Released};
    let mut app = mouse_input(&[(MouseButton::Back, Action::Interact)]);
    let world = app.world_mut();
    world.write_message(mouse(MouseButton::Back, Pressed));
    world.write_message(mouse(MouseButton::Left, Pressed));
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    assert!(crate::local::<Controls>(world).held(Action::Attack));

    world.resource_mut::<Time<Virtual>>().pause();
    let release = world
        .write_message(mouse(MouseButton::Left, Released))
        .unwrap();
    world.resource_mut::<UiCapture>().selecting = true;
    world.resource_mut::<UiCapture>().selector_through = Some(release.id);
    world.run_schedule(PreUpdate);
    let click = world
        .write_message(mouse(MouseButton::Left, Pressed))
        .unwrap();
    world.resource_mut::<UiCapture>().selecting = false;
    world.resource_mut::<UiCapture>().selector_through = Some(click.id);
    world.resource_mut::<Time<Virtual>>().unpause();
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    let controls = crate::local::<Controls>(world);
    assert!(controls.held(Action::Interact));
    assert!(!controls.held(Action::Attack) && !controls.pressed(Action::Attack));

    world.resource_mut::<UiCapture>().selector_through = None;
    world.write_message(mouse(MouseButton::Left, Released));
    world.write_message(mouse(MouseButton::Left, Pressed));
    world.run_schedule(PreUpdate);
    world.run_schedule(FixedUpdate);
    let controls = crate::local::<Controls>(world);
    assert!(controls.pressed(Action::Attack) && !controls.released(Action::Attack));
}
