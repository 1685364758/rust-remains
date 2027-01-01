use bevy::{
    input::{
        ButtonState::{self, Pressed, Released},
        InputPlugin,
        keyboard::{Key, KeyboardFocusLost, KeyboardInput, NativeKey},
        mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel},
        touch::TouchPhase,
    },
    prelude::*,
    time::TimeUpdateStrategy,
    window::{WindowEvent, WindowFocused},
};
use rust_remains::{
    SIMULATION_HZ,
    input::{Action, ApplyControls, Bindings, Controls, ControlsPlugin, Edge, InputButton},
};

#[derive(Resource, Default)]
struct Steps(Vec<Vec<Edge>>);

fn game() -> App {
    let mut app = App::new();
    app.world_mut().spawn(Controls::default());
    app.add_plugins((MinimalPlugins, InputPlugin, ControlsPlugin))
        .insert_resource(Time::<Fixed>::from_hz(f64::from(SIMULATION_HZ)))
        .init_resource::<Steps>()
        .add_systems(
            FixedUpdate,
            (|controls: rust_remains::LocalActor<&Controls>, mut steps: ResMut<Steps>| {
                steps.0.push(controls.edges().to_vec());
            })
            .after(ApplyControls),
        );
    app.finish();
    app.cleanup();
    step(&mut app, 0);
    app
}

pub(super) fn key(key_code: KeyCode, state: ButtonState) -> WindowEvent {
    WindowEvent::KeyboardInput(KeyboardInput {
        key_code,
        logical_key: Key::Unidentified(NativeKey::Unidentified),
        state,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    })
}

fn mouse(button: MouseButton, state: ButtonState) -> WindowEvent {
    WindowEvent::MouseButtonInput(MouseButtonInput {
        button,
        state,
        window: Entity::PLACEHOLDER,
    })
}

fn focus(focused: bool) -> WindowEvent {
    WindowEvent::WindowFocused(WindowFocused {
        window: Entity::PLACEHOLDER,
        focused,
    })
}

fn send(app: &mut App, events: impl IntoIterator<Item = WindowEvent>) {
    for event in events {
        app.world_mut().write_message(event);
    }
}

fn step(app: &mut App, count: u32) -> &Controls {
    let delta = app.world().resource::<Time<Fixed>>().timestep() * count;
    app.insert_resource(TimeUpdateStrategy::ManualDuration(delta));
    app.update();
    app.world()
        .try_query::<&Controls>()
        .unwrap()
        .single(app.world())
        .unwrap()
}

#[test]
fn wheel_keeps_its_modifier_and_selection_click_is_consumed_until_release() {
    let mut app = game();
    send(
        &mut app,
        [
            key(KeyCode::ShiftLeft, Pressed),
            WindowEvent::MouseWheel(MouseWheel {
                unit: MouseScrollUnit::Line,
                x: 0.,
                y: -1.,
                window: Entity::PLACEHOLDER,
                phase: TouchPhase::Moved,
            }),
            key(KeyCode::ShiftLeft, Released),
            mouse(MouseButton::Left, Pressed),
            key(KeyCode::KeyH, Pressed),
        ],
    );
    let c = step(&mut app, 1);
    assert!(c.pressed_with(Action::SelectNext, Action::Run) && !c.held(Action::SelectNext));
    assert!(c.pressed(Action::QuickHeal));
    app.world_mut()
        .query::<&mut Controls>()
        .single_mut(app.world_mut())
        .unwrap()
        .consume(&[Action::Attack]);
    let c = step(&mut app, 3);
    assert!(!c.held(Action::Attack) && c.held(Action::QuickHeal));
    send(
        &mut app,
        [
            mouse(MouseButton::Left, Released),
            mouse(MouseButton::Left, Pressed),
        ],
    );
    let c = step(&mut app, 1);
    assert!(c.pressed(Action::Attack) && !c.released(Action::Attack));
}

#[test]
fn consumed_modifier_stays_hidden_only_until_its_release_in_a_batch() {
    let mut app = game();
    send(
        &mut app,
        [
            key(KeyCode::ShiftLeft, Pressed),
            key(KeyCode::Space, Pressed),
        ],
    );
    step(&mut app, 1);
    {
        let mut controls = app
            .world_mut()
            .query::<&mut Controls>()
            .single_mut(app.world_mut())
            .unwrap();
        controls.consume(&[Action::Run]);
        assert!(controls.pressed(Action::Jump));
        assert!(!controls.pressed_with(Action::Jump, Action::Run));
    }

    send(
        &mut app,
        [
            key(KeyCode::KeyA, Pressed),
            key(KeyCode::ShiftLeft, Released),
            key(KeyCode::ShiftRight, Pressed),
            key(KeyCode::KeyD, Pressed),
        ],
    );
    let c = step(&mut app, 1);
    assert!(!c.pressed_with(Action::Left, Action::Run));
    assert!(c.pressed_with(Action::Right, Action::Run));
    assert!(c.pressed(Action::Run) && c.held(Action::Run) && !c.released(Action::Run));
}

#[test]
fn repeats_cannot_swallow_new_keys_or_change_simultaneous_directions() {
    for order in [
        [KeyCode::KeyW, KeyCode::KeyD],
        [KeyCode::KeyD, KeyCode::KeyW],
    ] {
        let mut app = game();
        let mut repeat = key(order[0], Pressed);
        if let WindowEvent::KeyboardInput(k) = &mut repeat {
            k.repeat = true;
        }
        send(
            &mut app,
            [
                key(order[0], Pressed),
                repeat,
                key(order[0], Pressed),
                key(order[1], Pressed),
            ],
        );
        let c = step(&mut app, 1);
        assert!(c.held(Action::Right) && c.held(Action::Up));
        assert_eq!(c.edges().len(), 2);
        send(
            &mut app,
            [
                key(KeyCode::KeyD, Released),
                key(KeyCode::KeyS, Pressed),
                key(KeyCode::Space, Pressed),
            ],
        );
        let c = step(&mut app, 1);
        assert!(c.released(Action::Right) && c.held(Action::Up));
        assert!(c.held(Action::Crouch) && c.pressed_with(Action::Jump, Action::Down));
    }
}

#[test]
fn rapid_press_and_release_survive_render_only_frames_and_apply_once() {
    let mut app = game();
    send(
        &mut app,
        [
            key(KeyCode::ShiftLeft, Pressed),
            key(KeyCode::KeyF, Pressed),
            key(KeyCode::Equal, Pressed),
        ],
    );
    step(&mut app, 0);
    send(
        &mut app,
        [
            key(KeyCode::ShiftLeft, Released),
            key(KeyCode::KeyF, Released),
            key(KeyCode::Equal, Released),
        ],
    );
    step(&mut app, 0);
    assert!(app.world().resource::<Steps>().0.is_empty());
    let c = step(&mut app, 1);
    assert!(c.pressed_with(Action::Punch, Action::Run));
    assert!(c.pressed(Action::Punch) && c.released(Action::Punch) && !c.held(Action::Punch));
    assert!(c.shortcut_pressed(24) && !c.shortcut_pressed(12) && !c.shortcut_held(24));

    send(
        &mut app,
        [
            key(KeyCode::KeyF, Pressed),
            key(KeyCode::ShiftLeft, Pressed),
        ],
    );
    let c = step(&mut app, 4);
    assert!(c.held(Action::Punch) && c.held(Action::Run));
    let steps = &app.world().resource::<Steps>().0;
    assert_eq!(steps.len(), 5);
    assert_eq!(steps[1].len(), 2);
    assert_eq!(steps[1][0].action, Action::Punch);
    assert!(!steps[1][0].held(Action::Run));
    assert!(steps[2..].iter().all(Vec::is_empty));
}

#[test]
fn mouse_and_keyboard_share_order_and_releasing_one_binding_keeps_the_other() {
    let mut app = game();
    send(
        &mut app,
        [
            mouse(MouseButton::Right, Pressed),
            key(KeyCode::KeyE, Pressed),
            key(KeyCode::KeyQ, Pressed),
            mouse(MouseButton::Right, Released),
            mouse(MouseButton::Left, Pressed),
        ],
    );
    let c = step(&mut app, 1);
    let order: Vec<_> = c.edges().iter().map(|e| e.action).collect();
    assert_eq!(
        order,
        [Action::Telekinesis, Action::Interact, Action::Attack]
    );
    assert!(c.held(Action::Telekinesis) && !c.released(Action::Telekinesis));
    send(&mut app, [key(KeyCode::KeyQ, Released)]);
    let c = step(&mut app, 1);
    assert!(c.released(Action::Telekinesis) && c.held(Action::Interact) && c.held(Action::Attack));
}

#[test]
fn focus_loss_and_pause_discard_pending_edges_and_held_buttons() {
    let mut app = game();
    send(
        &mut app,
        [
            key(KeyCode::ShiftRight, Pressed),
            mouse(MouseButton::Left, Pressed),
        ],
    );
    step(&mut app, 1);
    send(&mut app, [key(KeyCode::KeyF, Pressed)]);
    step(&mut app, 0);
    send(&mut app, [focus(false), key(KeyCode::Space, Pressed)]);
    let c = step(&mut app, 1);
    assert!(!c.held(Action::Run) && !c.held(Action::Attack) && c.edges().is_empty());
    send(&mut app, [focus(true), key(KeyCode::KeyA, Pressed)]);
    assert!(step(&mut app, 1).pressed(Action::Left));
    send(
        &mut app,
        [WindowEvent::KeyboardFocusLost(KeyboardFocusLost)],
    );
    assert!(!step(&mut app, 1).held(Action::Left));
    send(&mut app, [key(KeyCode::KeyA, Pressed)]);
    step(&mut app, 0);
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    send(
        &mut app,
        [key(KeyCode::KeyE, Pressed), key(KeyCode::KeyE, Released)],
    );
    step(&mut app, 2);
    app.world_mut().resource_mut::<Time<Virtual>>().unpause();
    let c = step(&mut app, 1);
    assert!(c.edges().is_empty() && !c.held(Action::Left));
}

#[test]
fn double_tap_starts_at_release_and_obeys_the_source_time_window() {
    for (ticks, expected) in [(21, true), (22, false)] {
        let mut app = game();
        send(&mut app, [key(KeyCode::KeyD, Pressed)]);
        step(&mut app, 32);
        send(&mut app, [key(KeyCode::KeyD, Released)]);
        step(&mut app, 1);
        step(&mut app, ticks - 1);
        send(&mut app, [key(KeyCode::KeyD, Pressed)]);
        let c = step(&mut app, 1);
        assert_eq!(c.double_tapped(Action::Right), expected);
        assert!(!step(&mut app, 1).double_tapped(Action::Right));
    }
}

#[test]
fn remapping_during_a_hold_cannot_leave_a_stuck_action() {
    let mut app = game();
    send(&mut app, [key(KeyCode::KeyA, Pressed)]);
    assert!(step(&mut app, 1).held(Action::Left));
    app.world_mut()
        .resource_mut::<Bindings>()
        .0
        .insert(InputButton::Key(KeyCode::KeyA), Action::Dash);
    send(
        &mut app,
        [key(KeyCode::KeyA, Released), key(KeyCode::KeyA, Pressed)],
    );
    let c = step(&mut app, 1);
    assert!(c.released(Action::Left) && !c.held(Action::Left) && c.pressed(Action::Dash));
}
