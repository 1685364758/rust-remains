//! The window owns the GPU and clocks. Occupied rooms own gameplay and draw
//! systems; only visible rooms run their draw schedules. Entities never leave
//! their World. Window-side objects contain just the data Bevy extracts.
use super::*;
use crate::{
    input::{Bindings, ViewButtons},
    options::GameOptions,
    play::{RoomVisit, coop},
};
use bevy::{
    camera::{RenderTarget, RenderTargetInfo},
    ecs::{schedule::Schedules, world::WorldId},
    time::TimeUpdateStrategy,
    window::WindowRef,
};
use std::{mem, time::Duration};
mod start;
pub use start::Start;
mod effects;
mod sprites;
mod ui;

pub(super) struct Campaign {
    pub(super) sim: App,
    windows: Vec<WindowView>,
    scenes: Vec<Scene>,
}

#[derive(Component)]
pub(super) struct Seat(pub(super) PlayerId);

#[derive(Clone, Copy)]
struct WindowView {
    seat: PlayerId,
    target: PlayerId,
    window: Entity,
    camera: Entity,
}

/// Factory test harness. A single seat can be used without a second window.
pub fn coop_at(
    root: &Path,
    lang: &str,
    visible: bool,
    seat: Option<u8>,
) -> Result<App, Box<dyn Error>> {
    campaign_at(root, lang, visible, seat, Start::Factory)
}

pub fn campaign_at(
    root: &Path,
    lang: &str,
    visible: bool,
    seat: Option<u8>,
    start: Start<'_>,
) -> Result<App, Box<dyn Error>> {
    if seat.is_some_and(|id| id > 1) {
        return Err("expected seat 0 or 1".into());
    }
    let primary = PlayerId(seat.unwrap_or(0).into());
    let mut sim = App::new();
    let mut shell = super::build(root, lang, visible, None, Some(&mut sim))?;

    start.install(&mut sim)?;
    sim.insert_resource(TimeUpdateStrategy::ManualDuration(
        Duration::from_secs(1) / crate::SIMULATION_HZ,
    ));
    crate::pip::shortcut::install(&mut sim);
    sim.insert_resource(
        shell
            .world_mut()
            .remove_resource::<crate::play::CastOrigins>()
            .unwrap(),
    );
    install_room(
        &mut sim,
        shell.world().resource::<BodyMaterials>().clone(),
        coop::Listening(primary),
    );
    sim.finish();
    sim.cleanup();
    sim.update();
    start.connect(sim.world_mut())?;

    console::install_view(&mut shell);
    crate::pip::install_layout(&mut shell);
    crate::pip::material(&mut shell);
    crate::sound::install_client(&mut shell);
    shell
        .init_resource::<crate::input::UiCapture>()
        .init_resource::<Bindings>()
        .init_resource::<GameOptions>()
        .insert_resource(Time::<Fixed>::from_hz(crate::SIMULATION_HZ.into()))
        .add_systems(PostStartup, move |world: &mut World| {
            connect(world, primary)
        })
        .add_systems(PreUpdate, duo::capture.after(bevy::input::InputSystems))
        .add_systems(FixedUpdate, step)
        .add_systems(
            RunFixedMainLoop,
            display.in_set(RunFixedMainLoopSystems::AfterFixedMainLoop),
        )
        .add_systems(PreUpdate, crate::hud::scale);
    if seat.is_none() {
        shell.add_systems(Startup, duo::guest_window);
    }
    shell.world_mut().insert_non_send(Campaign::new(sim));
    Ok(shell)
}

pub fn split_party(shell: &mut App) -> Result<usize, String> {
    coop::position_party(shell.world_mut().non_send_mut::<Campaign>().sim.world_mut())
}

pub(super) fn probe(app: &mut App) -> bool {
    if !app.world().contains_non_send::<Campaign>() {
        return false;
    }
    app.add_systems(
        Last,
        |game: NonSend<Campaign>, mut exit: MessageWriter<AppExit>| {
            let tick = coop::tick(game.sim.world());
            if tick >= u64::from(crate::SIMULATION_HZ / 2)
                && !game.scenes.is_empty()
                && game.scenes.iter().all(|s| s.ready)
            {
                eprintln!(
                    "Co-op ready with {} views in {} rooms after {tick} fixed steps",
                    game.windows.len(),
                    game.scenes.len()
                );
                exit.write(AppExit::Success);
            }
        },
    );
    true
}

fn connect(shell: &mut World, primary: PlayerId) {
    let mut windows = shell
        .query_filtered::<(Entity, Option<&GuestView>), With<Window>>()
        .iter(shell)
        .map(|(id, v)| (id, v.copied()))
        .collect::<Vec<_>>();
    windows.sort_by_key(|(_, v)| v.is_some());
    for (window, guest) in windows {
        let seat = guest.map_or(primary, |v| v.0);
        shell.entity_mut(window).insert((
            Seat(seat),
            ViewButtons::default(),
            duo::Controls::default(),
        ));
        let mut camera = shell.spawn((
            Camera2d,
            crate::hud::info::History::default(),
            ViewOf(window),
            RenderTarget::Window(WindowRef::Entity(window)),
        ));
        if let Some(view) = guest {
            camera.insert(view);
        } else {
            camera.insert(IsDefaultUiCamera);
        }
        let camera = camera.id();
        shell.non_send_mut::<Campaign>().windows.push(WindowView {
            seat,
            target: seat,
            window,
            camera,
        });
    }
}

// Secondary rooms can become the authority at the next door. Install the
// same systems on creation, without initializing graphics in a headless game.
pub(crate) fn inherit(main: &World, app: &mut App) {
    if let Some(materials) = main.get_resource::<BodyMaterials>() {
        crate::story::install_mouse(app);
        install_room(app, materials.clone(), *main.resource::<coop::Listening>());
    }
}

#[derive(Resource)]
struct Drawing {
    schedules: Schedules,
    started: bool,
    language: Option<bevy::ecs::change_detection::Tick>,
    keys: Option<bevy::ecs::change_detection::Tick>,
}

fn install_room(app: &mut App, materials: BodyMaterials, listener: coop::Listening) {
    app.insert_resource(listener);
    crate::play::debug::install(app);
    prop_motion::install(app);
    crate::sound::install_room(app);
    app.insert_resource(materials)
        .add_observer(retire_avatar)
        .add_observer(restore_avatar)
        .register_required_components::<Player, LocalMotion>()
        .init_resource::<effects::Effects>()
        .init_resource::<Language>()
        .init_resource::<UiScale>();
    let mut simulation = mem::take(&mut *app.world_mut().resource_mut::<Schedules>());
    // Creature, spell and debris drawing are registered by gameplay plugins.
    if let Some(update) = simulation.remove(Update) {
        app.world_mut().resource_mut::<Schedules>().insert(update);
    }
    use bevy::transform::{
        TransformSystems,
        systems::{mark_dirty_trees, propagate_parent_transforms, sync_simple_transforms},
    };
    app.add_systems(
        PostUpdate,
        (
            mark_dirty_trees,
            propagate_parent_transforms,
            sync_simple_transforms,
        )
            .chain()
            .in_set(TransformSystems::Propagate),
    );
    app.register_required_components::<Mesh2d, Visibility>();
    camera::install(app);
    crate::pip::install_session(app);
    install_view(app);
    app.add_plugins(crate::story::StoryView)
        .add_systems(
            RunFixedMainLoop,
            duo::predict_view.before(RunFixedMainLoopSystems::AfterFixedMainLoop),
        )
        .add_systems(PostUpdate, duo::position_parts.before(glow::FollowSprites))
        .add_systems(
            PostUpdate,
            project
                .before(Projected)
                .in_set(bevy::camera::CameraUpdateSystems),
        );
    for (_, s) in app.world_mut().resource_mut::<Schedules>().iter_mut() {
        crate::serial_executor(s);
    }
    let schedules = mem::replace(
        &mut *app.world_mut().resource_mut::<Schedules>(),
        simulation,
    );
    app.insert_resource(Drawing {
        schedules,
        started: false,
        language: None,
        keys: None,
    });
}

fn project(
    windows: Query<&Window>,
    mut cameras: Query<(
        &ViewOf,
        &mut Camera,
        &mut Projection,
        &Transform,
        &mut GlobalTransform,
    )>,
) {
    for (view, mut camera, mut projection, transform, mut global) in &mut cameras {
        let w = windows.get(view.0).unwrap();
        projection.update(w.width(), w.height());
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: w.physical_size(),
            scale_factor: w.scale_factor(),
        });
        camera.computed.clip_from_view = projection.get_clip_from_view();
        *global = (*transform).into();
    }
}

fn step(shell: &mut World) {
    let mut game = shell.remove_non_send::<Campaign>().unwrap();
    let sim = game.sim.world_mut();
    let listener = sim
        .resource::<coop::Session>()
        .observing(game.windows[0].seat);
    sim.resource_mut::<coop::Listening>().0 = listener;
    coop::advance(&mut game.sim);
    game.visit(shell, false);
    shell.insert_non_send(game);
}

fn display(shell: &mut World) {
    let mut game = shell.remove_non_send::<Campaign>().unwrap();
    game.visit(shell, true);
    shell.insert_non_send(game);
}

type Location = (WorldId, RoomVisit);
fn location(room: &World) -> Location {
    (room.id(), *room.resource::<RoomVisit>())
}

impl Campaign {
    pub(super) fn new(sim: App) -> Self {
        Self {
            sim,
            windows: Vec::new(),
            scenes: Vec::new(),
        }
    }
    fn visit(&mut self, shell: &mut World, display: bool) {
        let sim = self.sim.world_mut();
        // A spectator's chosen actor can be in a different room or camp.
        // Resolve the seat against the campaign before entering any room.
        let session = sim.resource::<coop::Session>();
        for view in &mut self.windows {
            view.target = session.observing(view.seat);
        }
        let mut remaining = self.windows.as_slice();
        while let Some((first, rest)) = remaining.split_first() {
            let mut count = 1;
            coop::observe(sim, first.seat, |room| {
                // Both local views can share this room's draw and effects.
                if rest
                    .first()
                    .is_some_and(|v| coop::view_visit(room, v.target).is_some())
                {
                    count += 1;
                }
                let views = &remaining[..count];
                let primary = first.window == self.windows[0].window;
                let listener = first.target;
                if display {
                    let here = location(room);
                    let scene = if let Some(scene) =
                        self.scenes.iter_mut().find(|s| s.location.0 == here.0)
                    {
                        if scene.location != here {
                            scene.clear(shell, Some(room));
                            *scene = Scene::new(here);
                        }
                        scene
                    } else {
                        self.scenes.push(Scene::new(here));
                        self.scenes.last_mut().unwrap()
                    };
                    scene.draw(shell, room, views);
                    if primary {
                        crate::sound::listen(shell, room, listener);
                    }
                } else {
                    if primary {
                        crate::sound::collect(shell, room, listener);
                    }
                    room.resource_scope(|room, mut effects: Mut<effects::Effects>| {
                        effects.collect(room)
                    });
                    draw_room(shell, room, |_, room| {
                        room.run_schedule(FixedFirst);
                        room.run_schedule(FixedUpdate);
                        room.run_schedule(FixedPostUpdate);
                        room.run_schedule(FixedLast);
                    });
                }
            });
            remaining = &remaining[count..];
        }
        if display {
            self.scenes.retain_mut(|scene| {
                if mem::take(&mut scene.visible) {
                    return true;
                }
                scene.clear(
                    shell,
                    coop::find_room(sim, |world| world.id() == scene.location.0),
                );
                false
            });
        }
    }
}

// One device and one set of caches. The renderers borrow these resources
// sequentially, never the authority's game state or another room's entities.
fn lend(from: &mut World, to: &mut World) {
    macro_rules! resources {
        ($($ty:ty),* $(,)?) => {$(
            to.insert_resource(from.remove_resource::<$ty>().unwrap());
        )*};
    }
    resources!(
        AssetServer,
        Artwork,
        Motion,
        crate::content::Media,
        UiFont,
        crate::room::HudArt,
        crate::room::HazardArt,
        ScreenBlend,
        FlashSprites,
        Assets<Image>,
        Assets<RoomImages>,
        Assets<Mesh>,
        Assets<ColorMaterial>,
        Assets<Screen>,
        Assets<screen::FlashBlend>,
        Assets<FlashFill>,
        Assets<glow::Aura>,
        Assets<glow::Dash>,
        Assets<target::Target>,
        Assets<crate::play::vision::Shade>,
        Assets<crate::pip::Silhouette>
    );
}

fn draw_room(shell: &mut World, room: &mut World, draw: impl FnOnce(&mut World, &mut World)) {
    room.get_resource_or_init::<GameOptions>()
        .set_if_neq(*shell.resource::<GameOptions>());
    let scale = shell.resource::<UiScale>().0;
    if room.resource::<UiScale>().0 != scale {
        room.resource_mut::<UiScale>().0 = scale;
    }
    room.insert_resource(*shell.resource::<crate::sound::Mix>());
    // The language table is large. A loan must not invalidate layout in
    // every window every frame. Propagate only actual language edits.
    let revision = shell.get_resource_ref::<Language>().unwrap().last_changed();
    let swap_text = |shell: &mut World, room: &mut World| {
        mem::swap(
            shell.resource_mut::<Language>().bypass_change_detection(),
            room.resource_mut::<Language>().bypass_change_detection(),
        );
    };
    swap_text(shell, room);
    lend(shell, room);
    room.resource_scope(|room, mut drawing: Mut<Drawing>| {
        mem::swap(
            &mut *room.resource_mut::<Schedules>(),
            &mut drawing.schedules,
        );
        if drawing.language.replace(revision) != Some(revision) {
            room.resource_mut::<Language>().set_changed();
        }
        // Local windows share one keyboard. Refresh a room only on entry or rebind.
        let keys = shell.get_resource_ref::<Bindings>().unwrap();
        if drawing.keys.replace(keys.last_changed()) != Some(keys.last_changed()) {
            room.insert_resource((*keys).clone());
        }
        let before = room.get_resource_ref::<Bindings>().unwrap().last_changed();
        if !drawing.started {
            room.run_schedule(Startup);
            room.run_schedule(PostStartup);
            drawing.started = true;
        }
        draw(shell, room);
        let keys = room.get_resource_ref::<Bindings>().unwrap();
        if keys.last_changed() != before {
            shell.resource_mut::<Bindings>().set_if_neq((*keys).clone());
        }
        mem::swap(
            &mut *room.resource_mut::<Schedules>(),
            &mut drawing.schedules,
        );
    });
    lend(room, shell);
    swap_text(shell, room);
}

struct CameraPair {
    view: WindowView,
    window: Entity,
    camera: Entity,
    pip: crate::pip::PipBuck,
    visit: (PlayerId, RoomVisit),
}

struct Scene {
    location: Location,
    views: Vec<CameraPair>,
    sprites: sprites::Sprites,
    ui: ui::Interface,
    visible: bool,
    ready: bool,
}

impl Scene {
    fn new(location: Location) -> Self {
        Self {
            location,
            views: Vec::new(),
            sprites: default(),
            ui: default(),
            visible: false,
            ready: false,
        }
    }

    fn clear(&mut self, shell: &mut World, room: Option<&mut World>) {
        if let Some(room) = room {
            for pair in self.views.drain(..) {
                room.despawn(pair.window);
            }
            if self.location == location(room) {
                room.insert_resource(camera::Quake::default());
                let expired = room
                    .query_filtered::<Entity, With<ViewEffect>>()
                    .iter(room)
                    .collect::<Vec<_>>();
                for id in expired {
                    room.despawn(id);
                }
            }
        }
        self.ui.clear(shell);
        self.sprites.clear(shell);
    }

    fn draw(&mut self, shell: &mut World, room: &mut World, views: &[WindowView]) {
        self.visible = true;
        self.views.retain(|pair| {
            let keep = views.iter().any(|v| {
                v.window == pair.view.window && coop::view_visit(room, v.target) == Some(pair.visit)
            });
            if !keep {
                room.despawn(pair.window);
            }
            keep
        });
        let layer = if shell.get::<PrimaryWindow>(views[0].window).is_some() {
            3
        } else {
            6
        };
        for &view in views {
            let guest = (view.seat != PlayerId::HOST).then_some(GuestView(view.seat));
            let source = shell.get::<Window>(view.window).unwrap().clone();
            let pair = if let Some(pair) = self.views.iter().find(|p| p.view.window == view.window)
            {
                pair
            } else {
                let mut window = room.spawn_empty();
                if let Some(g) = guest {
                    window.insert(g);
                } else {
                    window.insert(PrimaryWindow);
                }
                let window = window.id();
                let camera = camera::spawn_camera(&mut room.commands(), window, guest);
                room.flush();
                let visit = coop::view_visit(room, view.target).unwrap();
                let mut controls = shell.get_mut::<duo::Controls>(view.window).unwrap();
                // Events were addressed to the last displayed visit, before
                // the fixed steps that may have moved or retired the actor.
                if controls.displayed.replace(visit) != Some(visit) {
                    controls.events.clear();
                }
                let mut tracking = room.get_mut::<camera::Tracking>(camera).unwrap();
                tracking.zoom = controls.zoom;
                tracking.target = view.target;
                self.views.push(CameraPair {
                    view,
                    window,
                    camera,
                    pip: crate::pip::PipBuck::new(view.seat, camera),
                    visit,
                });
                self.views.last().unwrap()
            };
            let buttons = shell.get::<ViewButtons>(view.window).unwrap().clone();
            room.entity_mut(pair.window).insert((source, buttons));
            shell.entity_mut(view.camera).insert(
                bevy::camera::visibility::RenderLayers::layer(layer)
                    .with(layer + 1 + usize::from(guest.is_some())),
            );
        }
        self.ui.feedback(room, shell);
        let clocks = (
            *room.resource::<Time>(),
            *room.resource::<Time<Real>>(),
            *room.resource::<Time<Fixed>>(),
            *room.resource::<Time<Virtual>>(),
        );
        room.insert_resource(*shell.resource::<Time>());
        room.insert_resource(*shell.resource::<Time<Real>>());
        room.insert_resource(*shell.resource::<Time<Fixed>>());
        room.insert_resource(*shell.resource::<Time<Virtual>>());
        // Keep the log in the window even if its last room has been unloaded.
        let swap_logs = |shell: &mut World, room: &mut World, views: &[CameraPair]| {
            for pair in views {
                use crate::hud::info::History;
                mem::swap(
                    &mut *shell.get_mut::<History>(pair.view.camera).unwrap(),
                    &mut *room.get_mut::<History>(pair.camera).unwrap(),
                );
            }
        };
        swap_logs(shell, room, &self.views);
        draw_room(shell, room, |shell, room| {
            room.resource_scope(|room, mut effects: Mut<effects::Effects>| {
                effects.show(room, |room| {
                    room.run_schedule(PreUpdate);
                    room.resource_mut::<crate::pip::Menu>().clear_views();
                    for view in &mut self.views {
                        let audible = shell.get::<PrimaryWindow>(view.view.window).is_some();
                        let mut controls =
                            shell.get_mut::<duo::Controls>(view.view.window).unwrap();
                        controls.console.apply(room, view.view.seat);
                        if view.visit.0 == view.view.seat {
                            let toggle_fullscreen =
                                view.pip
                                    .update(room, view.window, &mut controls.events, audible);
                            if toggle_fullscreen {
                                super::toggle_window(
                                    &mut shell.get_mut::<Window>(view.view.window).unwrap(),
                                );
                            }
                        }
                    }
                    room.run_schedule(RunFixedMainLoop);
                    room.run_schedule(Update);
                    room.run_schedule(PostUpdate);
                    room.run_schedule(Last);
                })
            });
        });
        swap_logs(shell, room, &self.views);
        room.insert_resource(clocks.0);
        room.insert_resource(clocks.1);
        room.insert_resource(clocks.2);
        room.insert_resource(clocks.3);
        shell
            .resource_mut::<GameOptions>()
            .set_if_neq(*room.resource::<GameOptions>());
        shell
            .resource_mut::<crate::sound::Mix>()
            .set_if_neq(*room.resource::<crate::sound::Mix>());
        for pair in &self.views {
            crate::cursor::publish(room, pair.window, shell, pair.view.window);
            shell
                .get_mut::<duo::Controls>(pair.view.window)
                .unwrap()
                .zoom = room.get::<camera::Tracking>(pair.camera).unwrap().zoom;
        }
        self.ready = !room.resource::<RoomArt>().pending;
        let cameras = self
            .views
            .iter()
            .map(|p| (p.camera, p.view.camera))
            .collect::<Vec<_>>();
        for &(local, remote) in &cameras {
            let mut target = shell.entity_mut(remote);
            target.insert((
                *room.get::<Transform>(local).unwrap(),
                room.get::<Projection>(local).unwrap().clone(),
            ));
            if let Some(field) = room.get::<refraction::Field>(local) {
                target.insert(field.clone());
            } else {
                target.remove::<refraction::Field>();
            }
            if let Some(filter) = room.get::<scene_filter::SceneFilter>(local) {
                target.insert(filter.clone());
            } else {
                target.remove::<scene_filter::SceneFilter>();
            }
        }
        self.sprites.publish(room, shell, layer);
        self.ui.publish(room, shell, &cameras);
    }
}

#[test]
fn hiding_a_room_retires_one_shots_but_keeps_its_residents() {
    let mut room = World::new();
    room.init_resource::<RoomVisit>();
    let flash = room.spawn(ViewEffect).id();
    let resident = room.spawn(crate::play::Terrain).id();
    let mut scene = Scene::new(location(&room));
    scene.clear(&mut World::new(), Some(&mut room));
    assert!(room.get_entity(flash).is_err());
    assert!(room.get_entity(resident).is_ok());
}
