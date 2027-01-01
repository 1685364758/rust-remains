//! Local factory session. Both simulated clients share one world.
//! A second view is optional and never changes which player the first follows.
use super::{GuestView, LocalMotion, PlayerView, ViewOf, ViewParts};
use crate::{
    catalog::Catalog,
    input::{Action, InputButton, ViewButtons, cursor_event, lost_focus},
    inventory::Inventory,
    motor::Player,
    play::{
        Loadout,
        coop::{self, Client, GUEST},
        save::Atlas,
    },
    room::Language,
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

pub fn enable_coop(app: &mut App) -> Result<(), String> {
    enter_factory(app)?;
    app.add_plugins(coop::local_players(2))
        .register_required_components::<Player, LocalMotion>()
        .add_systems(PreUpdate, capture.after(bevy::input::InputSystems))
        .add_systems(
            RunFixedMainLoop,
            predict_view.in_set(RunFixedMainLoopSystems::AfterFixedMainLoop),
        )
        .add_systems(Update, (captions, bags))
        .add_systems(
            PostUpdate,
            position_parts.before(super::glow::FollowSprites),
        );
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

fn capture(
    mut events: MessageReader<WindowEvent>,
    host: crate::LocalActor<&mut Client>,
    guest: Single<&mut Client, With<crate::RemotePlayer>>,
    mut windows: Query<(&mut Window, Has<GuestView>, &ViewParts, &mut ViewButtons)>,
    keys: Res<ButtonInput<KeyCode>>,
    mut bags: Query<(&ViewOf, &ComputedNode, &mut ScrollPosition), With<Bag>>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    mut exit: MessageWriter<AppExit>,
) {
    // Only this two-window harness maps the keypad to the other player.
    let mut clients = [host.into_inner(), guest.into_inner()];
    for (.., mut view) in &mut windows {
        view.zooms = 0;
    }
    let project = |parts: &ViewParts, point: Option<Vec2>| {
        let point = point?;
        let (view, transform) = parts.iter().find_map(|part| cameras.get(part).ok())?;
        view.viewport_to_world_2d(transform, point).ok()
    };
    for event in events.read() {
        if let Some((window, point)) = cursor_event(event) {
            if let Ok((.., mut view)) = windows.get_mut(window) {
                view.cursor = point;
            }
            continue;
        }
        if let WindowEvent::WindowFocused(focus) = event
            && focus.focused
            && let Ok((window, .., mut view)) = windows.get_mut(focus.window)
        {
            // Alt-Tab can return the stationary cursor without a move event.
            view.cursor = window.cursor_position();
            continue;
        }
        if matches!(event, WindowEvent::WindowCloseRequested(_)) {
            exit.write(AppExit::Success);
            continue;
        }
        // Either window can drive both seats. Switching between them does
        // not necessarily emit a whole-application KeyboardFocusLost event.
        if lost_focus(event) {
            for client in &mut clients {
                client.release_buttons();
            }
            for (window, .., mut view) in &mut windows {
                view.release();
                if !window.focused {
                    view.cursor = None;
                }
            }
            continue;
        }
        let Some((window, mut button, state)) = InputButton::window_event(event) else {
            continue;
        };
        let Ok((mut source, second, parts, mut view)) = windows.get_mut(window) else {
            continue;
        };
        if !source.focused {
            continue;
        }
        let mut seat = usize::from(second);
        if !clients[seat].inspecting()
            && super::display_shortcut(event, &source, &clients[seat].bindings)
        {
            super::toggle_window(&mut source);
            continue;
        }
        // A keypad press uses the point under the mouse in the sending
        // window, even when the other window has no pointer.
        let point = project(parts, view.cursor);
        if let InputButton::Key(key) = button {
            if key == KeyCode::Escape && state.is_pressed() {
                if clients[seat].inspecting() {
                    clients[seat].menu(false);
                } else {
                    exit.write(AppExit::Success);
                }
                continue;
            }
            if let Some(other) = other_key(key) {
                seat = 1 - seat;
                button = other;
            }
        }
        let client = &mut *clients[seat];
        if state.is_pressed()
            && matches!(
                client.bindings.0.get(&button),
                Some(Action::Pip | Action::Inventory)
            )
        {
            client.menu(!client.inspecting());
            view.release();
            continue;
        }
        if client.inspecting() {
            if let WindowEvent::MouseWheel(wheel) = event
                && let Some((_, node, mut scroll)) = bags
                    .iter_mut()
                    .find(|(camera, ..)| parts.iter().any(|part| part == camera.0))
            {
                let limit =
                    (node.content_size().y - node.size().y).max(0.) * node.inverse_scale_factor();
                let distance = match wheel.unit {
                    bevy::input::mouse::MouseScrollUnit::Line => wheel.y * 48.,
                    bevy::input::mouse::MouseScrollUnit::Pixel => wheel.y,
                };
                scroll.y = (scroll.y - distance).clamp(0., limit);
            }
            continue;
        }
        view.button(button, state, &client.bindings);
        client.button(button, state, point);
    }
    // Reproject held aim even if only the camera moved. Borrow the world
    // point, never the other window's pixels or its next button event.
    for (_, second, parts, view) in &windows {
        clients[usize::from(second)].cursor = project(parts, view.cursor);
    }
    if keys.any_pressed([KeyCode::Numpad2, KeyCode::Numpad3])
        && let Some((_, second, ..)) = windows.iter().find(|(window, ..)| window.focused)
    {
        clients[usize::from(!second)].cursor = clients[usize::from(second)].cursor;
    }
}

// Both clients are on this machine, so both locally predicted poses can
// share the world layer. Never write a predicted pose into the simulation.
fn predict_view(mut actors: Query<(&Client, &mut LocalMotion)>) {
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
fn position_parts(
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

fn captions(clients: Query<&Client>, mut windows: Query<(&mut Window, Option<&GuestView>)>) {
    for (mut window, guest) in &mut windows {
        let Some(client) = clients.iter().find(|c| c.seat() == GuestView::seat(guest)) else {
            continue;
        };
        let view = client.state();
        let actor = client.avatar();
        let title = match (view.ended, actor.health <= 0., guest.is_some()) {
            (true, ..) => "Rust Remains • Game over",
            (_, true, false) => "Rust Remains • P1 • Down",
            (_, true, true) => "Rust Remains • P2 • Down",
            (_, _, false) => "Rust Remains • P1",
            (_, _, true) => "Rust Remains • P2",
        };
        if window.title != title {
            window.title = title.to_owned();
        }
    }
}

/// A live, read-only inventory for each seat.
/// Campaign menus can pause time and commit trades, so stay outside this session.
#[derive(Component)]
struct Bag;

fn bags(
    mut commands: Commands,
    views: Query<(Entity, &PlayerView)>,
    panels: Query<(Entity, &ViewOf, &Children), With<Bag>>,
    mut labels: Query<&mut Text>,
    players: Query<(&Client, Ref<Inventory>)>,
    font: Res<super::UiFont>,
    catalog: Res<Catalog>,
    language: Res<Language>,
) {
    use std::fmt::Write;
    for (camera, view) in &views {
        let Ok((client, bag)) = players.get(view.owner) else {
            continue;
        };
        let panel = panels.iter().find(|(_, view, _)| view.0 == camera);
        if !client.inspecting() {
            if let Some((entity, ..)) = panel {
                commands.entity(entity).despawn();
            }
            continue;
        }
        if panel.is_some() && !bag.is_changed() {
            continue;
        }
        let mut text = String::new();
        for (id, count) in bag.contents() {
            if let Some(n) = bag.shortcut(id) {
                write!(text, "[{n}] ").unwrap();
            }
            text.push_str(&crate::hud::item_name(&language, catalog.get(id)));
            if count > 1 {
                write!(text, " ({count})").unwrap();
            }
            text.push('\n');
        }
        if let Some((_, _, children)) = panel {
            let mut label = labels.get_mut(children[0]).unwrap();
            if label.0 != text {
                label.0 = text;
            }
            continue;
        }
        commands.spawn((
            Bag,
            ViewOf(camera),
            UiTargetCamera(camera),
            GlobalZIndex(120),
            Node {
                position_type: PositionType::Absolute,
                left: percent(4),
                top: percent(10),
                max_height: percent(85),
                max_width: percent(55),
                padding: UiRect::all(px(16)),
                overflow: Overflow::scroll_y(),
                ..default()
            },
            BackgroundColor(Color::srgba(0., 0.05, 0.025, 0.94)),
            children![(
                Node {
                    flex_shrink: 0.,
                    ..default()
                },
                Text::new(text),
                TextColor(Color::srgb_u8(0, 255, 153)),
                font.text(16.),
            )],
        ));
    }
}
