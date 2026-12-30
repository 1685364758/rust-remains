//! Camera projection uses logical pixels. Native size is defined in physical pixels.
//! The room's Y axis points up in Bevy and the pointer's Y axis points down.
use super::*;
use crate::{input::Pending, options::Zoom, play::sats::Planner};
use bevy::{
    camera::{CameraUpdateSystems, visibility::VisibilitySystems},
    transform::TransformSystems,
    ui::UiSystems,
};

pub(super) struct CameraPlugin;

/// Project annotations with the same camera as the current rendered world.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Projected;

impl Plugin for CameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, |mut commands: Commands| {
            commands.spawn((Camera2d, Tracking::default()));
            for edge in [Border::Left, Border::Right, Border::Floor, Border::Ceiling] {
                commands.spawn((
                    edge,
                    Sprite::from_color(Color::BLACK, Vec2::ONE),
                    Visibility::Hidden,
                ));
            }
            commands.spawn((Sky::default(), Sprite::default(), Visibility::Hidden));
        })
        .add_systems(
            FixedFirst,
            track_aim.run_if(resource_exists::<crate::play::RoomVisit>),
        )
        .add_systems(
            RunFixedMainLoop,
            change_zoom.in_set(RunFixedMainLoopSystems::BeforeFixedMainLoop),
        )
        .add_systems(FixedLast, shake.after(crate::play::RoomTransition))
        .add_systems(
            Update,
            (
                follow,
                sky.after(follow),
                room_borders.after(follow),
                super::animate.after(follow),
            ),
        )
        .add_systems(
            PostUpdate,
            retarget
                .after(CameraUpdateSystems)
                .after(TransformSystems::Propagate)
                .before(Projected),
        )
        // The caption and work meter change together. Propagating visibility
        // before projection leaves the old children's state for one frame.
        .configure_sets(
            PostUpdate,
            Projected
                .before(UiSystems::Prepare)
                .before(VisibilitySystems::VisibilityPropagate),
        );
    }
}

// Mask the world once, including sprites crossing an exit and the player
// falling below a cliff. The HUD stays in the separate UI pass.
#[derive(Component)]
enum Border {
    Left,
    Right,
    Floor,
    Ceiling,
}

fn room_borders(
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Projection, &Transform), With<Tracking>>,
    room: Res<Room>,
    mut bars: Query<(&Border, &mut Transform, &mut Visibility), Without<Tracking>>,
) {
    let (projection, camera) = camera.into_inner();
    let Projection::Orthographic(view) = projection else {
        return;
    };
    let view = Rect::from_center_size(camera.translation.truncate(), window.size() * view.scale);
    for (edge, mut pose, mut visibility) in &mut bars {
        let mut bar = view;
        match edge {
            Border::Left => bar.max.x = 0.,
            Border::Right => bar.min.x = room.columns as f32,
            Border::Floor => bar.max.y = 0.,
            Border::Ceiling => bar.min.y = room.rows as f32,
        }
        if bar.size().min_element() <= 0. {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        }
        pose.set_if_neq(
            Transform::from_translation(bar.center().extend(100.))
                .with_scale(bar.size().extend(1.)),
        );
        visibility.set_if_neq(Visibility::Inherited);
    }
}

#[derive(Component, Default)]
pub(super) struct Sky(pub(super) String);

fn sky(
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Projection, &Transform), With<Tracking>>,
    layer: Single<(&mut Sky, &mut Sprite, &mut Transform, &mut Visibility), Without<Tracking>>,
    journey: Res<Journey>,
    room: Res<Room>,
    server: Res<crate::vector::Artwork>,
    images: Res<Assets<Image>>,
) {
    let (mut sky, mut sprite, mut pose, mut visibility) = layer.into_inner();
    let Some(backdrop) = journey.region.skies.get(&journey.at) else {
        if !sky.0.is_empty() {
            sky.0.clear();
            sprite.image = default();
            *visibility = Visibility::Hidden;
        }
        return;
    };
    // Two adjacent rooms can share an image but have different filters.
    let [r, g, b] = backdrop.tint;
    let tint = Color::srgb(r, g, b);
    if sprite.color != tint {
        sprite.color = tint;
    }
    let name = &backdrop.image;
    if sky.0 != *name {
        sky.0.clone_from(name);
        sprite.image = server.load(format!("skies/{name}"));
        *visibility = Visibility::Hidden;
    }
    let (projection, camera) = camera.into_inner();
    let (Projection::Orthographic(projection), Some(image)) =
        (projection, images.get(&sprite.image))
    else {
        return;
    };
    let screen = window.size();
    if screen.min_element() <= 0. {
        return;
    }
    let room = vec2(room.columns as f32, room.rows as f32);
    let view = screen * projection.scale;
    // Tracking centers the room on every axis where it fits. Clip the sky
    // to this same intersection so the black bars never contain clouds.
    let visible = view.min(room);
    let rect = if view.cmpge(room).all() {
        // Grafon.setFonSize stretches the complete image onto the native room.
        None
    } else {
        // Otherwise the sky covers the window from its top left, independent
        // of scrolling. The room mask trims both sides of each letterboxed axis.
        let scale = (view / image.size_f32()).max_element();
        Some(Rect::from_center_size(view * 0.5 / scale, visible / scale))
    };
    if sprite.rect != rect || sprite.custom_size != Some(visible) {
        sprite.rect = rect;
        sprite.custom_size = Some(visible);
    }
    pose.set_if_neq(Transform::from_translation(
        camera.translation.truncate().extend(-1.),
    ));
    visibility.set_if_neq(Visibility::Inherited);
}

// The planning cursor can stay still while the view underneath it moves.
// Clicks are already resolved in First using the view the player clicked on.
fn retarget(input: Res<Pending>, mut planner: Planner) {
    if planner.active() {
        planner.cursor(input.cursor);
    }
}

impl Zoom {
    fn tile(self, window: &Window, room: Vec2, flight: bool) -> f32 {
        let axes = window.size() / room;
        // The flight arena temporarily overrides the view, never the preference.
        match if flight { Self::Fit } else { self } {
            Self::Native => TILE / window.scale_factor(),
            Self::Fill => axes.max_element(),
            Self::Fit => axes.min_element(),
            Self::Magnified => axes.min_element() * 1.5,
        }
    }
}

#[derive(Component, Default, Clone, Copy)]
struct Tracking {
    look: f32,
    last_y: Option<f32>,
    last_tile: f32,
    lag: f32,
    shake: Vec2,
    shake_frames: f32,
}

// World.quake adds a screen-pixel impulse, then Camera.calc changes each
// axis independently once per source frame. Pause keeps the current sample.
fn shake(
    mut camera: Single<&mut Tracking>,
    visit: Res<crate::play::RoomVisit>,
    room: Res<Room>,
    options: Res<crate::options::GameOptions>,
    time: Res<Time<Fixed>>,
    (mut impulses, mut effects, mut pulses): (
        MessageReader<crate::play::CameraImpulse>,
        MessageReader<crate::play::TrapEffect>,
        MessageReader<crate::pulse::PulseFx>,
    ),
) {
    // Retire only the old room's shake, then apply the current step's impulses.
    if visit.is_changed() {
        camera.last_y = None;
    }
    if visit.is_changed() || !options.camera_shake {
        camera.shake = Vec2::ZERO;
        camera.shake_frames = 0.;
    }
    if !options.camera_shake {
        effects.clear();
        pulses.clear();
        impulses.clear();
        return;
    }
    let mut frames = time.delta_secs() * REFERENCE_HZ;
    let traps = effects
        .read()
        .filter(|fx| fx.shake > 0.)
        .map(|fx| vec2(fastrand::f32() * 8. - 4., 0.8) * fx.shake);
    let quakes = pulses.read().filter_map(|pulse| {
        matches!(pulse, crate::pulse::PulseFx::Quake(_)).then_some(vec2(12., 3.))
    });
    for impulse in traps.chain(quakes).chain(impulses.read().map(|q| q.0)) {
        camera.shake = (camera.shake + impulse).clamp(Vec2::splat(-20.), Vec2::splat(20.));
        camera.shake_frames = 0.;
        // Present the full impulse once before the first 30 Hz decay.
        frames = 0.;
    }
    if room.tremor > 0 {
        // Location.trus injects (n / 2, n) once per reference frame,
        // independently of display FPS and the one-shot explosion impulses.
        let ticks = (camera.shake_frames + frames).floor();
        let impulse = vec2(0.5, 1.) * f32::from(room.tremor) * ticks;
        camera.shake = (camera.shake + impulse).min(Vec2::splat(20.));
    }
    if room.tremor == 0 && camera.shake == Vec2::ZERO {
        return;
    }
    camera.shake_frames += frames;
    while camera.shake_frames >= 1. {
        camera.shake_frames -= 1.;
        for axis in 0..2 {
            let offset = &mut camera.shake[axis];
            if *offset != 0. && fastrand::f32() > 0.2 {
                *offset *= -(0.5 + fastrand::f32() * 0.3);
            }
            if offset.abs() < 1. {
                *offset = 0.;
            }
        }
    }
}

impl Tracking {
    fn follow_height(&mut self, y: f32, frames: f32) -> f32 {
        // Follow a quarter of the upward gap per source frame, with bounded lag.
        const RETAIN: f32 = 0.75;
        const RANGE: f32 = 50.;
        let last = self.last_y.replace(y);
        let delta = y - last.unwrap_or(y);
        if last.is_none() || delta.abs() >= RANGE * frames.max(1.) {
            self.lag = 0.;
        } else if frames > 0. {
            let step = delta / frames;
            if self.lag > 0. || step > 5. {
                let steady = 3. * step;
                self.lag =
                    (steady + (self.lag - steady) * RETAIN.powf(frames)).clamp(0., RANGE * RETAIN);
            }
        }
        y - self.lag
    }

    fn center(
        &mut self,
        feet: Vec2,
        input: Option<&Pending>,
        screen: Vec2,
        room: Vec2,
        tile: f32,
        frames: f32,
    ) -> Vec2 {
        if self.last_tile != tile {
            self.last_y = None;
            self.last_tile = tile;
        }
        let half = screen * 0.5;
        let mut target = feet * tile;
        if input.is_none() {
            self.look = 0.;
        } else if input.is_some_and(Pending::looking) {
            self.look = (self.look + 0.05 * frames).min(1.);
        } else {
            self.look = (self.look - 0.2 * frames).max(0.);
        }
        if let Some(point) = input.and_then(|pending| pending.cursor) {
            target += (point - half) * vec2(1., -1.) * self.look;
        }
        // Leave a hundred screen pixels below the midpoint for the feet.
        // Manual look and story focus are not player motion.
        if self.look > 0. || input.is_none() {
            self.last_y = None;
            self.lag = 0.;
        } else {
            target.y = self.follow_height(target.y, frames);
        }
        target.y += 100.;
        let center = room * tile * 0.5;
        let travel = (center - half).max(Vec2::ZERO);
        (target.clamp(center - travel, center + travel) + self.shake * vec2(-1., 1.)) / tile
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct ViewTarget<'w, 's> {
    window: Single<'w, 's, &'static Window, With<PrimaryWindow>>,
    player: Single<'w, 's, &'static Player>,
    input: Res<'w, Pending>,
    room: Res<'w, Room>,
    story: Res<'w, StoryState>,
    props: Query<
        'w,
        's,
        (
            &'static Prop,
            &'static Position,
            Has<crate::story::Revealed>,
            Option<&'static PreviousPose>,
            Option<&'static crate::creature::Brain>,
        ),
    >,
}

impl ViewTarget<'_, '_> {
    fn subject(&self, fraction: f32) -> Option<Vec2> {
        let target = self.story.camera_target()?;
        self.props
            .iter()
            .find_map(|(prop, pos, revealed, prev, brain)| {
                let obj = self.room.objects.get(prop.0)?;
                ((obj.enabled || revealed) && obj.is_script_target(target))
                    .then(|| PreviousPose::center(prev, brain, pos.0, fraction))
            })
    }

    fn project(
        &self,
        camera: &mut Tracking,
        zoom: Zoom,
        fraction: f32,
        seconds: f32,
    ) -> (Vec2, f32) {
        let extent = vec2(self.room.columns as f32, self.room.rows as f32);
        let tile = zoom.tile(&self.window, extent, self.room.open_sky);
        let subject = self.subject(fraction);
        let feet = subject.unwrap_or_else(|| self.player.previous.lerp(self.player.feet, fraction));
        let center = camera.center(
            feet,
            subject.is_none().then_some(&*self.input),
            self.window.size(),
            extent,
            tile,
            seconds * REFERENCE_HZ,
        );
        (center, tile)
    }
}

fn change_zoom(
    target: ViewTarget,
    mut options: ResMut<crate::options::GameOptions>,
    mut focus: ResMut<Focus>,
) {
    if target.input.zooms() == 0 || target.room.open_sky || target.subject(1.).is_some() {
        return;
    }
    for _ in 0..target.input.zooms() {
        options.zoom = options.zoom.step(crate::options::Step::Next);
        focus.notify(format!("info/{}", options.zoom.key()));
    }
}

// A single mouse sample can span several physics steps on a scrolling map.
// Keep held aim relative to the view at the start of each step.
// Presses retain the displayed world point captured in input::collect.
fn track_aim(
    mut camera: Single<&mut Tracking>,
    options: Res<crate::options::GameOptions>,
    target: ViewTarget,
    visit: Res<crate::play::RoomVisit>,
    fixed: Res<Time<Fixed>>,
    mut pointer: ResMut<crate::play::Pointer>,
) {
    let screen = target.window.size();
    if visit.is_changed() {
        camera.last_y = None;
    }
    if screen.min_element() <= 0. {
        return;
    }
    let (center, tile) = target.project(&mut camera, options.zoom, 1., fixed.delta_secs());
    pointer.0 = target
        .input
        .cursor
        .map(|cursor| center + (cursor - screen * 0.5) * vec2(1., -1.) / tile);
}

fn follow(
    options: Res<crate::options::GameOptions>,
    camera: Single<(&mut Tracking, &mut Projection, &mut Transform)>,
    target: ViewTarget,
    menu: Res<crate::pip::Menu>,
    (fixed, time, sats): (
        Res<Time<Fixed>>,
        Res<Time<Real>>,
        Res<crate::play::sats::Sats>,
    ),
) {
    if target.window.size().min_element() <= 0. {
        return;
    }
    let (mut tracking, mut projection, mut transform) = camera.into_inner();
    // Only S.A.T.S. lets the player pan while simulation is stopped.
    let mut sample = *tracking;
    let (view, seconds) = if sats.planning() && !menu.open && !menu.unfocused {
        (&mut *tracking, time.delta_secs())
    } else {
        (&mut sample, fixed.overstep().as_secs_f32())
    };
    let (center, tile) = target.project(view, options.zoom, fixed.overstep_fraction(), seconds);
    let scale = tile.recip();
    if let Projection::Orthographic(current) = &*projection
        && current.scale != scale
    {
        *projection = Projection::Orthographic(OrthographicProjection {
            scale,
            ..OrthographicProjection::default_2d()
        });
    }
    if transform.translation.truncate() != center {
        transform.translation = center.extend(transform.translation.z);
    }
}

#[test]
fn entering_a_scrolled_room_reprojects_the_pointer_before_the_next_shot() {
    use crate::{options::GameOptions, play::Pointer};
    let mut world = World::new();
    let mut schedule = Schedule::default();
    schedule.add_systems(track_aim);
    world.spawn((
        Window {
            resolution: (1920, 1080).into(),
            ..default()
        },
        PrimaryWindow,
    ));
    world.spawn(Tracking::default());
    let actor = world.spawn(Player::new(vec2(1., 4.))).id();
    world.insert_resource(Room::test_grid(48, 25));
    world.insert_resource(crate::play::RoomVisit);
    world.init_resource::<StoryState>();
    let mut clock = Time::<Fixed>::from_hz(f64::from(crate::SIMULATION_HZ));
    clock.advance_by(clock.timestep());
    world.insert_resource(clock);
    world.init_resource::<Pending>();
    world.resource_mut::<Pending>().cursor = Some(vec2(60., 540.));
    world.insert_resource(Pointer(Some(vec2(17., 4.))));
    world.init_resource::<GameOptions>();
    for (mode, x) in [(Zoom::Magnified, 1.), (Zoom::Fit, 1.5)] {
        world.resource_mut::<GameOptions>().zoom = mode;
        schedule.run(&mut world);
        assert!((world.resource::<Pointer>().0.unwrap().x - x).abs() < 0.001);
    }
    // Same cursor sample, multiple simulation steps in a scrolling view.
    world.resource_mut::<GameOptions>().zoom = Zoom::Magnified;
    world.resource_mut::<Pending>().cursor = Some(vec2(1020., 540.));
    for x in [20., 20.05, 20.1, 20.15] {
        world.get_mut::<Player>(actor).unwrap().feet.x = x;
        schedule.run(&mut world);
        assert!((world.resource::<Pointer>().0.unwrap().x - x - 1.).abs() < 0.001);
    }
}

#[test]
fn jump_tracking_does_not_release_a_full_frame_of_lag() {
    for fps in [30., 60., 120., 144., 165., 240.] {
        let mut camera = Tracking::default();
        let dt = REFERENCE_HZ / fps;
        let mut prev = camera.follow_height(400., dt);
        let mut peak = 0.;
        for frame in 1..=(fps as usize) {
            let t = frame as f32 * dt;
            let y = 400. + (20. * t - t * t).max(0.);
            let next = camera.follow_height(y, dt);
            let speed = (next - prev) / dt;
            assert!(speed.abs() <= 20.01, "{fps} Hz frame {frame}: {speed}");
            if t <= 10. {
                assert!(next >= prev);
            }
            peak = f32::max(peak, next);
            prev = next;
        }
        assert!(peak > 475. && peak <= 500.);
        assert_eq!(prev, 400.);
        assert_eq!(camera.follow_height(800., dt), 800.);
    }
}

#[test]
fn zoom_keeps_native_pixels_and_distinct_framing_at_every_dpi() {
    use bevy::window::WindowResolution;
    let room = vec2(48., 25.);
    let mut window = Window::default();
    for (width, height, fill, fit) in [
        (1920, 1080, vec2(25. * 16. / 9., 25.), vec2(48., 27.)),
        (2400, 948, vec2(48., 18.96), vec2(2400. / (948. / 25.), 25.)),
    ] {
        for dpi in [1., 1.25, 2.] {
            window.resolution =
                WindowResolution::new(width, height).with_scale_factor_override(dpi);
            for (mode, expected) in [
                (Zoom::Native, window.physical_size().as_vec2() / TILE),
                (Zoom::Fill, fill),
                (Zoom::Fit, fit),
                (Zoom::Magnified, fit / 1.5),
            ] {
                let view = window.size() / mode.tile(&window, room, false);
                assert!(
                    view.distance(expected) < 0.001,
                    "{mode:?}, {width}x{height} at {dpi}: {view}"
                );
            }
        }
    }
}

#[test]
fn flight_arena_stays_visible_across_load_zoom_and_resize() {
    let field = vec2(144., 75.);
    let mut window = Window::default();
    for (w, h) in [(1280, 720), (2560, 1080), (1280, 1024), (3840, 2160)] {
        window.resolution =
            bevy::window::WindowResolution::new(w, h).with_scale_factor_override(1.5);
        for zoom in [Zoom::Native, Zoom::Fill, Zoom::Fit, Zoom::Magnified] {
            let tile = zoom.tile(&window, field, true);
            let extra = window.size() / tile - field;
            assert!(extra.min_element().abs() < 0.001);
            let mut camera = Tracking::default();
            for feet in [Vec2::ZERO, field] {
                let center = camera.center(feet, None, window.size(), field, tile, 1.);
                assert!(center.distance(field / 2.) < 0.001);
            }
        }
    }
}
