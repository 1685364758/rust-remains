//! Local factory input. A window owns one seat even if its camera follows another.
use super::{
    GuestView, LocalMotion, ViewParts,
    scene::{Campaign, Seat},
};
use crate::{
    input::{Action, InputButton, ViewButtons, cursor_event, event_window, lost_focus},
    motor::Player,
    play::{
        Loadout, PlayerId,
        coop::{self, Client, GUEST},
        save::Atlas,
    },
};
use bevy::{
    prelude::*,
    window::{Monitor, PrimaryMonitor, PrimaryWindow, WindowEvent},
};

pub fn enter_factory(app: &mut App) -> Result<(), String> {
    let library = app
        .world()
        .resource::<Atlas>()
        .library("random_plant")
        .ok_or("Factory map is missing")?;
    let (journey, room) = coop::factory(library, 17)?;
    app.insert_resource(journey)
        .insert_resource(room)
        .insert_resource(Loadout::SkipTraining);
    Ok(())
}

/// Desktop test harness only. Each real client needs just its primary view.
pub fn guest_window(
    mut commands: Commands,
    mut primary: Single<&mut Window, With<PrimaryWindow>>,
    monitor: Option<Single<&Monitor, With<PrimaryMonitor>>>,
) {
    // WindowPosition and WindowResolution both use physical pixels.
    let screen = monitor.map_or(ivec2(1664, 900), |m| {
        ivec2(m.physical_width as i32, m.physical_height as i32)
    });
    let unit = ((screen.x - 64) / 32)
        .min((screen.y - 144) / 9)
        .clamp(1, 80);
    let size = ivec2(16, 9) * unit;
    let start = (screen - size * ivec2(2, 1)) / 2 - ivec2(16, 0);
    primary
        .resolution
        .set_physical_resolution(size.x as u32, size.y as u32);
    primary.position.set(start);
    commands.spawn((
        GuestView(GUEST),
        Window {
            resolution: primary.resolution.clone(),
            position: WindowPosition::At(start + ivec2(size.x + 32, 0)),
            visible: primary.visible,
            ..default()
        },
    ));
}

// The focused window accepts normal controls. Extra keys operate the other
// seat so both characters can move and fire on a single keyboard.
fn other_key(key: KeyCode) -> Option<InputButton> {
    use KeyCode::*;
    Some(InputButton::Key(match key {
        ArrowLeft => KeyA,
        ArrowRight => KeyD,
        ArrowUp => KeyW,
        ArrowDown => KeyS,
        Numpad0 => Space,
        Numpad1 => KeyF,
        Numpad2 => KeyE,
        Numpad3 => return Some(InputButton::Mouse(MouseButton::Left)),
        Numpad4 => KeyR,
        Numpad5 => Digit3,
        _ => return None,
    }))
}

#[derive(Component, Default)]
pub(super) struct Controls {
    pub(super) console: super::console::Console,
    pub(super) events: Vec<WindowEvent>,
    pub(super) zoom: Option<crate::options::Zoom>,
    pub(super) displayed: Option<(PlayerId, crate::play::RoomVisit)>,
}

fn with_client<T>(
    world: &mut World,
    seat: PlayerId,
    run: impl FnOnce(&mut Client) -> T,
) -> Option<T> {
    coop::with_player(world, seat, |room, actor| {
        run(&mut room.get_mut::<Client>(actor).unwrap())
    })
}

pub(super) fn capture(
    mut events: MessageReader<WindowEvent>,
    mut campaign: NonSendMut<Campaign>,
    mut windows: Query<(
        Entity,
        &Seat,
        &mut Window,
        &ViewParts,
        &mut ViewButtons,
        &mut Controls,
    )>,
    keys: Res<ButtonInput<KeyCode>>,
    bindings: Res<crate::input::Bindings>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    mut exit: MessageWriter<AppExit>,
) {
    let world = campaign.sim.world_mut();
    let mut seats = smallvec::SmallVec::<[(PlayerId, bool); 2]>::new();
    for (_, seat, _, _, mut view, mut controls) in &mut windows {
        seats.push((seat.0, controls.console.open));
        controls.events.clear();
        view.zooms = 0;
    }
    // Only the two-window harness routes extra keys to a different operator.
    // A spectator must not drive the player they are watching.
    let other = |world: &World, seat: PlayerId, seats: &[(PlayerId, bool)]| {
        if seats.len() != 2 || world.resource::<coop::Session>().observing(seat) != seat {
            return None;
        }
        seats
            .iter()
            .find_map(|&(id, busy)| (id != seat && !busy).then_some(id))
    };
    let project = |parts: &ViewParts, point: Option<Vec2>| {
        let point = point?;
        let (view, transform) = parts.iter().find_map(|part| cameras.get(part).ok())?;
        view.viewport_to_world_2d(transform, point).ok()
    };
    for event in events.read() {
        if matches!(event, WindowEvent::WindowCloseRequested(_)) {
            exit.write(AppExit::Success);
            continue;
        }
        // Either window can drive both seats. Switching between them does
        // not necessarily emit a whole-application KeyboardFocusLost event.
        if lost_focus(event) {
            for (id, seat, window, _, mut view, mut controls) in &mut windows {
                if event_window(event).is_none_or(|source| source == id) {
                    controls.events.push(event.clone());
                }
                with_client(world, seat.0, Client::release_buttons);
                view.release();
                if !window.focused {
                    view.cursor = None;
                }
            }
            continue;
        }
        let Some(window) = event_window(event) else {
            continue;
        };
        let Ok((_, seat, mut source, parts, mut view, mut controls)) = windows.get_mut(window)
        else {
            continue;
        };
        controls.events.push(event.clone());
        if let Some((_, point)) = cursor_event(event) {
            view.cursor = point;
            continue;
        }
        if matches!(event, WindowEvent::WindowFocused(_)) {
            // Alt-Tab can return the stationary cursor without a move event.
            view.cursor = source.cursor_position();
            continue;
        }
        if controls.console.capture(seat.0, event) {
            controls.events.pop();
            if let Some((_, busy)) = seats.iter_mut().find(|(id, _)| *id == seat.0) {
                *busy = controls.console.open;
            }
            with_client(world, seat.0, Client::release_buttons);
            view.release();
            continue;
        }
        if source.focused
            && let WindowEvent::KeyboardInput(key) = event
            && key.state.is_pressed()
            && !key.repeat
            && matches!(key.key_code, KeyCode::ArrowLeft | KeyCode::ArrowRight)
            && coop::cycle_observer(world, seat.0, key.key_code == KeyCode::ArrowRight)
        {
            controls.events.pop();
            continue;
        }
        let Some((button, state)) = InputButton::event(event) else {
            continue;
        };
        if !source.focused {
            continue;
        }
        // Resolve each edge against the sending window's cursor at that instant.
        let point = project(parts, view.cursor);
        if let InputButton::Key(key) = button
            && !bindings.0.contains_key(&button)
            && let Some(mapped) = other_key(key)
            && let Some(target) = other(world, seat.0, &seats)
        {
            with_client(world, target, |client| client.button(mapped, state, point));
            continue;
        }
        with_client(world, seat.0, |client| {
            if super::display_shortcut(event, &source, &bindings) {
                super::toggle_window(&mut source);
                controls.events.pop();
                return;
            }
            if client.inspecting()
                || button == InputButton::Key(KeyCode::Escape)
                || matches!(
                    bindings.0.get(&button),
                    Some(
                        Action::Pip
                            | Action::Inventory
                            | Action::Status
                            | Action::Skills
                            | Action::Medical
                            | Action::Map
                            | Action::Quest
                    )
                )
            {
                return;
            }
            view.button(button, state, &bindings);
            client.bound_button(button, state, point, &bindings);
        });
    }
    // A held keypad attack borrows the sending camera's world point only.
    // Never give the other window its pixel coordinates or its UI events.
    let shared = if [KeyCode::Numpad2, KeyCode::Numpad3]
        .into_iter()
        .any(|key| keys.pressed(key) && !bindings.0.contains_key(&InputButton::Key(key)))
    {
        windows
            .iter()
            .find(|(_, _, window, _, _, c)| window.focused && !c.console.open)
            .and_then(|(_, seat, _, parts, view, _)| {
                Some((other(world, seat.0, &seats)?, project(parts, view.cursor)))
            })
    } else {
        None
    };
    let separate_hover = bindings.separate_hover();
    for (_, seat, _, parts, mut view, _) in &mut windows {
        let point = match shared {
            Some((id, point)) if id == seat.0 => point,
            _ => project(parts, view.cursor),
        };
        let inspecting = with_client(world, seat.0, |client| {
            client.separate_hover = separate_hover;
            client.cursor = point;
            client.inspecting()
        });
        if inspecting.unwrap_or(true) {
            view.release();
        }
    }
}

// Both clients are on this machine, so both locally predicted poses can
// share the world layer. Never write a predicted pose into the simulation.
pub(super) fn predict_view(mut actors: Query<(&Client, &mut LocalMotion)>) {
    for (client, mut motion) in &mut actors {
        let player = client.player();
        *motion = LocalMotion {
            previous: player.previous,
            feet: player.feet,
        };
    }
}

// Body, horn, weapon, trail and shield sprites have absolute transforms
// authored in Update. Move them together before their glows are sampled.
pub(super) fn position_parts(
    time: Res<Time<Fixed>>,
    players: Query<(&Player, &LocalMotion, &ViewParts)>,
    mut parts: Query<(&mut Transform, &Visibility), With<Sprite>>,
) {
    let t = time.overstep_fraction();
    for (sim, local, sprites) in &players {
        let delta = (local.previous - sim.previous).lerp(local.feet - sim.feet, t);
        if delta != Vec2::ZERO {
            for &sprite in &sprites.0 {
                // Hidden parts skip their absolute pose update in Update.
                if let Ok((mut pose, visibility)) = parts.get_mut(sprite)
                    && *visibility != Visibility::Hidden
                {
                    pose.translation += delta.extend(0.);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{Catalog, Kind, Role},
        input::Controls as Applied,
        play::{Journey, RoomVisit, Vitals},
    };
    use bevy::{
        input::{
            ButtonState::{self, Pressed, Released},
            keyboard::{Key, KeyboardInput, NativeKey},
        },
        window::WindowFocused,
    };

    const HOST: PlayerId = PlayerId::HOST;

    fn pair() -> (App, [Entity; 2]) {
        // Use the actual local command stream, without a level or a GPU.
        let mut sim = App::new();
        let mut data = crate::pip_data::PipData::default();
        data.entries.entry(Kind::Item).or_default();
        sim.add_plugins(coop::local_players(2))
            .insert_resource(data)
            .insert_resource(Catalog::fixture(&[
                ("pip", Role::Outfit),
                ("potion_rat", Role::Stack),
            ]))
            .insert_resource(crate::room::Room::test_grid(12, 8))
            .init_resource::<Time<Fixed>>()
            .init_resource::<crate::creature::CreatureData>()
            .init_resource::<crate::play::CastOrigins>()
            .init_resource::<crate::story::StoryState>()
            .init_resource::<Loadout>()
            .init_resource::<Journey>()
            .init_resource::<RoomVisit>();
        let world = sim.world_mut();
        world.spawn((
            Player::new(vec2(5., 3.)),
            crate::inventory::Inventory::default(),
            Vitals::new(default()),
        ));
        world.run_schedule(Startup);
        world.run_schedule(PostStartup);
        let mut shell = App::new();
        shell
            .add_message::<WindowEvent>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<crate::input::Bindings>()
            .add_systems(PreUpdate, capture);
        let world = shell.world_mut();
        world.insert_non_send(Campaign::new(sim));
        let windows = [GUEST, HOST].map(|seat| {
            let id = world
                .spawn((
                    Window {
                        focused: seat == GUEST,
                        ..default()
                    },
                    Seat(seat),
                    ViewButtons::default(),
                    Controls::default(),
                ))
                .id();
            world.spawn(crate::client::ViewOf(id));
            id
        });
        (shell, windows)
    }

    fn key(window: Entity, key_code: KeyCode, state: ButtonState) -> WindowEvent {
        WindowEvent::KeyboardInput(KeyboardInput {
            key_code,
            logical_key: Key::Unidentified(NativeKey::Unidentified),
            state,
            text: None,
            repeat: false,
            window,
        })
    }

    fn frame(shell: &mut World, steps: usize) -> Vec<(PlayerId, Action, ButtonState)> {
        shell.run_schedule(PreUpdate);
        let mut game = shell.non_send_mut::<Campaign>();
        let sim = game.sim.world_mut();
        let mut edges = Vec::new();
        for _ in 0..steps {
            sim.run_schedule(FixedFirst);
            sim.run_schedule(FixedUpdate);
            for (&id, input) in sim.query::<(&PlayerId, &Applied)>().iter(sim) {
                edges.extend(input.edges().iter().map(|e| (id, e.action, e.state)));
            }
        }
        edges
    }

    #[test]
    fn a_tap_between_steps_reaches_only_the_sending_seat_once() {
        let (mut app, [guest, host]) = pair();
        let shell = app.world_mut();
        shell
            .resource_mut::<crate::input::Bindings>()
            .0
            .insert(InputButton::Key(KeyCode::ArrowRight), Action::Punch);
        shell.write_message(key(guest, KeyCode::ArrowRight, Pressed));
        assert!(frame(shell, 0).is_empty());
        assert_eq!(shell.get::<Controls>(guest).unwrap().events.len(), 1);
        assert!(shell.get::<Controls>(host).unwrap().events.is_empty());
        shell.write_message(key(guest, KeyCode::ArrowRight, Released));
        let edges: Vec<_> = [1, 4, 8, 0]
            .into_iter()
            .flat_map(|n| frame(shell, n))
            .collect();
        assert_eq!(
            edges,
            [
                (GUEST, Action::Punch, Pressed),
                (GUEST, Action::Punch, Released)
            ]
        );
        assert!(shell.get::<Controls>(guest).unwrap().events.is_empty());
    }

    #[test]
    fn changing_focus_releases_both_seats_and_a_spectator_cannot_drive_either() {
        let (mut app, [guest, host]) = pair();
        let shell = app.world_mut();
        shell.write_message(key(guest, KeyCode::KeyA, Pressed));
        shell.write_message(key(guest, KeyCode::ArrowRight, Pressed));
        let edges = frame(shell, 4);
        assert!(edges.contains(&(GUEST, Action::Left, Pressed)));
        assert!(edges.contains(&(HOST, Action::Right, Pressed)));
        shell.get_mut::<Window>(guest).unwrap().focused = false;
        shell.get_mut::<Window>(host).unwrap().focused = true;
        shell.write_message(WindowEvent::WindowFocused(WindowFocused {
            window: guest,
            focused: false,
        }));
        frame(shell, 4);
        {
            let mut game = shell.non_send_mut::<Campaign>();
            let sim = game.sim.world_mut();
            for input in sim.query::<&Applied>().iter(sim) {
                assert!(!input.held(Action::Left) && !input.held(Action::Right));
            }
            coop::watch_finale(sim, GUEST);
        }
        shell.get_mut::<Window>(guest).unwrap().focused = true;
        shell.get_mut::<Window>(host).unwrap().focused = false;
        shell.write_message(key(guest, KeyCode::KeyF, Pressed));
        shell.write_message(key(guest, KeyCode::Numpad1, Pressed));
        assert!(frame(shell, 4).is_empty());
    }
}
