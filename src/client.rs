//! Native presentation of a compiled room. No game logic in render frames.
use crate::{
    SimulationPlugin,
    catalog::Catalog,
    content::{Pack, RoomImages},
    inventory::Inventory,
    motor::Player,
    play::{Drop, Focus, Journey, PlayPlugin, Prop},
    room::{Clip, Kind, Language, REFERENCE_HZ, Room, TILE},
    sound::SoundPlugin,
    story::StoryState,
    vector::{
        Artwork,
        actor::{Frames, Motion},
    },
};
use avian2d::prelude::Position;
use bevy::{
    prelude::*,
    window::{MonitorSelection, PrimaryWindow, WindowMode},
};
use std::{error::Error, path::Path};

mod camera;
pub(crate) mod console;
mod diagnostics;
mod glow;
mod hazards;
mod lift;
mod paint;
pub(crate) mod particles;
mod refraction;
mod revisit;
mod scene_filter;
mod screen;
mod signposts;
mod target;
pub(crate) mod title;
mod typography;
pub use crate::profile::Settings;
pub use title::{check_startup, enable_title};
mod water;
pub use crate::hud::{Observation, ThrowArrow, ThrowTrail};
pub(crate) use camera::Projected;
pub(crate) use screen::{FlashFill, FlashSprites, Screen, ScreenBlend, set_blend};
pub(crate) use target::TargetPart;
pub(crate) use typography::{InkOutline, UiFont};

pub(crate) const CARRIED_Z: f32 = 6.;
// World-space guides sit above all props and water, under the sight mask.
const WATER_Z: f32 = 8.;
const PASSAGE_Z: f32 = 8.125;
pub(crate) const SIGHT_Z: f32 = 8.25;
pub(crate) const CLOAK_OPACITY: f32 = 0.18;

// Bevy sorts transparent sprites by their exact world Z. Use consecutive
// positive float values inside one layer, independent of the render batch.
pub(crate) fn ordered_layer(base: f32, index: usize) -> f32 {
    debug_assert!(base > 0.);
    let z = f32::from_bits(base.to_bits() + 1 + index as u32);
    debug_assert!(z < base + 0.1);
    z
}

// Each actor is drawn as a unit. Reserve a slot on either side of each
// part for filters. A turret can have up to five visible parts.
const PART_STRIDE: usize = 3;

pub(crate) fn actor_layer(base: f32, rank: usize, part: usize) -> f32 {
    debug_assert!(part < 5);
    ordered_layer(base, rank * 16 + part * PART_STRIDE + 1)
}

// Child transforms use integer part indices. Map a single local Z unit to
// the same spacing as independently positioned parts on the current plane.
pub(crate) fn part_step(z: f32) -> f32 {
    (z.next_up() - z) * PART_STRIDE as f32
}

// Zero-point launches temporarily cross the normal scenery layers. Keep the
// authored or release rank, so every part returns together when motion ends.
fn foreground_plane(carried: bool, falling: Option<&crate::play::Falling>) -> Option<f32> {
    if carried {
        Some(CARRIED_Z)
    } else {
        falling.is_some_and(|body| body.launched).then_some(5.5)
    }
}

fn prop_layer(layer: u8, rank: usize, occupied: bool) -> f32 {
    match layer {
        0 => actor_layer(1., rank, 1),
        // UnitPlayer.lurk also brings the occupied box to the front of its
        // own layer. Neighboring boxes keep their relative release order.
        1 if occupied => 2.15,
        1 => actor_layer(2., rank, 0),
        2 => actor_layer(3., rank, 0),
        _ => actor_layer(5.25, rank, 0),
    }
}

pub(crate) fn unit_layer(
    rank: usize,
    carried: bool,
    falling: Option<&crate::play::Falling>,
    part: usize,
) -> f32 {
    actor_layer(foreground_plane(carried, falling).unwrap_or(3.), rank, part)
}

/// NPCs keep their equipped weapon immediately above their own body.
/// The offscreen renderer checks both layers against the live sprites.
pub fn npc_layer(behind_units: bool, rank: usize, held: bool) -> f32 {
    actor_layer(
        if behind_units { 2.5 } else { 3.5 },
        rank,
        usize::from(held),
    )
}

#[test]
fn actor_parts_and_filters_do_not_interleave() {
    for base in [1., 2., 2.5, 3., 3.5, 5.25, 5.5, CARRIED_Z] {
        let layers = |rank| {
            (0..5).flat_map(move |part| {
                let z = actor_layer(base, rank, part);
                [z.next_down(), z, z.next_up()]
            })
        };
        assert!(layers(8).chain(layers(9)).is_sorted_by(|a, b| a < b));
        assert!(actor_layer(base, 8, 4).next_up() < actor_layer(base, 9, 0));
        let body = actor_layer(base, 8, 0);
        assert_eq!(body + 4. * part_step(body), actor_layer(base, 8, 4));
    }
}

#[test]
fn launched_parts_stay_above_props_until_the_launch_ends() {
    let mut body = crate::play::Falling::default();
    let original = unit_layer(8, false, Some(&body), 0);
    assert_eq!(original, actor_layer(3., 8, 0));
    body.launched = true;
    let part = |rank, index| unit_layer(rank, false, Some(&body), index);
    assert!(actor_layer(5.25, 100, 0) < part(8, 0));
    assert!(part(8, 4).next_up() < part(9, 0).next_down());
    assert!(part(9, 4) < CARRIED_Z);
    assert_eq!(
        unit_layer(8, true, Some(&body), 0),
        actor_layer(CARRIED_Z, 8, 0)
    );
    body.launched = false;
    assert_eq!(unit_layer(8, false, Some(&body), 0), original);
}

/// VisualPlayer's local display list moves together into and out of cover.
/// In the open, weapon and trail keep their own foreground planes.
#[derive(Clone, Copy)]
pub(crate) struct AvatarLayers(f32);

impl AvatarLayers {
    // Above recessed scenery, below the entire furniture layer. A pile of
    // crates can cover the pose even when only one owns the hide gesture.
    pub(crate) fn new(player: &Player, story: &StoryState) -> Self {
        Self::from_cover(Self::cover(player, story))
    }

    fn cover(player: &Player, story: &StoryState) -> Option<crate::room::CoverKind> {
        player.behind_cover().filter(|_| story.pose().is_none())
    }

    fn from_cover(cover: Option<crate::room::CoverKind>) -> Self {
        use crate::room::CoverKind;
        Self(match cover {
            Some(CoverKind::Recess) => 1.625,
            Some(CoverKind::Edge | CoverKind::Center) => 1.875,
            None => 4.,
        })
    }

    pub(crate) fn inhibitor(self) -> f32 {
        self.0.next_down().next_down()
    }

    fn horn(self) -> f32 {
        ordered_layer(self.0, 1)
    }

    pub(crate) fn shield(self, dark: bool) -> f32 {
        ordered_layer(self.0, if dark { 2 } else { 3 })
    }

    pub(crate) fn fetter(self) -> f32 {
        ordered_layer(self.0, 4)
    }

    pub(crate) fn crystal(self) -> f32 {
        ordered_layer(self.0, 5)
    }

    pub(crate) fn weapon(self, trail: bool) -> f32 {
        if self.0 < 4. {
            // One slot behind the weapon for its levitation glow.
            ordered_layer(self.0, 7 + usize::from(trail))
        } else if trail {
            4.6
        } else {
            4.5
        }
    }
}

#[test]
fn avatar_equipment_stays_together_behind_cover_and_npcs() {
    use crate::room::CoverKind;
    for cover in [
        None,
        Some(CoverKind::Recess),
        Some(CoverKind::Edge),
        Some(CoverKind::Center),
    ] {
        let player = AvatarLayers::from_cover(cover);
        let layers = [
            player.inhibitor(),
            player.0.next_down(),
            player.0,
            player.0.next_up(),
            player.horn(),
            player.shield(true),
            player.shield(false),
            player.fetter(),
            player.crystal(),
            player.weapon(false).next_down(),
            player.weapon(false),
            player.weapon(true),
        ];
        assert!(layers.is_sorted_by(|a, b| a < b));
        if cover.is_some() {
            assert!(prop_layer(0, 512, true) < player.inhibitor());
            assert!(player.weapon(true) < prop_layer(1, 0, false).next_down());
            assert!(player.weapon(true) < prop_layer(1, 512, true));
            assert!(player.weapon(true) < npc_layer(true, 0, false));
        } else {
            assert!(prop_layer(1, 512, false) < player.inhibitor());
        }
    }
    assert!(prop_layer(1, 512, false) < prop_layer(1, 0, true));
    assert!(prop_layer(1, 0, true) < 2.25); // floor loot
}

#[derive(Component)]
enum Avatar {
    Body,
    Horn,
}

#[derive(Resource, Default)]
struct HornLight(f32);

#[derive(Component)]
struct View {
    source: Entity,
    shadow: bool,
}

/// The atlas origin is top-left. The world origin is the authored pivot
/// with positive Y pointing up. A flip moves the offset, never the crop.
pub(crate) struct FramePlacement {
    rect: Rect,
    pub size: Vec2,
    pub offset: Vec2,
}

impl crate::room::Frame {
    pub(crate) fn placement(self, facing: f32) -> FramePlacement {
        let mut frame = self.scaled(Vec2::splat(self.scale / TILE));
        frame.offset.x *= facing;
        frame
    }

    pub(crate) fn scaled(self, scale: Vec2) -> FramePlacement {
        let [x, y, w, h] = self.rect.map(|v| v as f32);
        let [ax, ay] = self.anchor;
        FramePlacement {
            rect: Rect::new(x, y, x + w, y + h),
            size: vec2(w, h) * scale,
            offset: vec2(w * 0.5 - ax, ay - h * 0.5) * scale,
        }
    }
}

impl FramePlacement {
    pub(crate) fn apply(&self, sprite: &mut Sprite) {
        sprite.rect = Some(self.rect);
        sprite.custom_size = Some(self.size);
    }

    pub(crate) fn update(&self, sprite: &mut Mut<Sprite>) {
        if sprite.rect != Some(self.rect) || sprite.custom_size != Some(self.size) {
            self.apply(sprite);
        }
    }
}

#[test]
fn frame_projection_keeps_the_anchor_and_skips_unchanged_sprites() {
    let frame = crate::room::Frame {
        page: 0,
        rect: [4, 8, 24, 36],
        anchor: [10., 12.],
        scale: TILE * 0.5,
    };
    let left = frame.placement(-1.);
    assert_eq!(left.rect, Rect::new(4., 8., 28., 44.));
    assert_eq!(left.size, vec2(12., 18.));
    assert_eq!(left.offset, vec2(-1., -3.));
    let mut world = World::new();
    let id = world.spawn(Sprite::default()).id();
    left.update(&mut world.get_mut::<Sprite>(id).unwrap());
    world.clear_trackers();
    let mut sprite = world.get_mut::<Sprite>(id).unwrap();
    frame.placement(1.).update(&mut sprite);
    assert!(!sprite.is_changed());
    frame.scaled(vec2(0.5, 1.)).update(&mut sprite);
    assert!(sprite.is_changed());
    assert_eq!(sprite.custom_size, Some(vec2(12., 36.)));
}

#[derive(Component)]
struct PropImages {
    shutter: Option<Entity>,
    closed: Handle<Image>,
    open: Option<Handle<Image>>,
    broken: Option<Handle<Image>>,
    active: Option<Handle<Image>>,
    entering: Option<Handle<Image>>,
}

impl PropImages {
    fn pose(&self, obj: &crate::room::Object) -> &Handle<Image> {
        if obj.broken
            && let Some(broken) = &self.broken
        {
            return broken;
        }
        obj.prop_frame(&self.closed, self.open.as_ref(), self.active.as_ref())
    }

    fn entrance_frame(
        &self,
        start: Option<&crate::play::Entering>,
        now: std::time::Duration,
        assets: &Assets<Image>,
    ) -> Option<(&Handle<Image>, Rect)> {
        let start = start?.0;
        let strip = self.entering.as_ref()?;
        let sheet = assets.get(strip)?;
        let size = assets.get(&self.closed)?.size_f32();
        let frame = (now.saturating_sub(start).as_secs_f32() * REFERENCE_HZ).floor();
        let offset = Vec2::X * frame * size.x;
        (offset.x < sheet.width() as f32)
            .then(|| (strip, Rect::from_corners(offset, offset + size)))
    }
}

pub fn application_at(
    root: &Path,
    lang: &str,
    visible: bool,
    start: Option<[i32; 2]>,
) -> Result<App, Box<dyn Error>> {
    let mut app = App::new();
    let game = Pack::game(root)?;
    let language = Pack::language(root, lang)?;
    let region = crate::play::save::install(&mut app, &game)?;
    let creatures: crate::creature::CreatureData = game.decode("creatures")?;
    let pulses: crate::pulse::PulseData = game.decode("pulse")?;
    let room_loader = crate::content::mount(&mut app, root)?;
    let graphics = &app.world().resource::<crate::content::Media>().graphics;
    let library = crate::vector::scene::Library::decode(&graphics.read("vector")?)?;
    let text: Language = language.decode("ui")?;
    let items = Catalog::decode(&game.read("inventory")?)?;
    let pip: crate::pip_data::PipData = game.decode("pip")?;
    app.insert_resource(crate::inventory::quick::QuickItems::resolve(&items, &pip)?);
    for (_, item) in items.entries() {
        if let Some((_, symbol)) = pip.ranged_emitter(item)
            && pulses.emit(symbol).is_none()
        {
            return Err(format!("missing emission point for {} ({symbol})", item.name).into());
        }
    }
    for obj in region.rooms.values().flat_map(|r| &r.objects) {
        for loot in &obj.contents {
            let id = &loot.id;
            items
                .find(loot.kind, id, loot.variant)
                .ok_or_else(|| format!("unknown loot {id}"))?;
        }
    }
    let (journey, room) = Journey::enter(region, start.map(|[x, y]| [x, y, 0]))?;
    let music: String = game.decode("music")?;
    app.add_plugins(
        DefaultPlugins
            .build()
            .disable::<bevy::audio::AudioPlugin>()
            .set(bevy::log::LogPlugin {
                custom_layer: diagnostics::capture,
                ..default()
            })
            .set(AssetPlugin {
                meta_check: bevy::asset::AssetMetaCheck::Never,
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "Remains".into(),
                    visible,
                    resolution: (1280, 720).into(),
                    ..default()
                }),
                ..default()
            }),
    )
    .register_asset_loader(crate::content::BitmapLoader)
    .init_asset::<RoomImages>()
    .register_asset_loader(room_loader)
    .init_resource::<RoomArt>()
    .insert_resource(game.decode::<crate::room::HudArt>("hud")?)
    .insert_resource(game.decode::<crate::room::HazardArt>("hazards")?)
    .insert_resource(game.decode::<crate::room::picking::Silhouettes>("picking")?)
    .insert_resource(pip)
    .insert_resource(room)
    .insert_resource(journey)
    .insert_resource(creatures)
    .insert_resource(pulses)
    .init_resource::<HornLight>()
    .insert_resource(text)
    .insert_resource(items)
    .insert_resource(ClearColor(Color::BLACK))
    .add_plugins((
        SimulationPlugin,
        PlayPlugin,
        screen::ScreenPlugin,
        crate::creature::CreaturePlugin,
        crate::checkpoint::CheckpointPlugin,
        SoundPlugin,
        crate::hud::HudPlugin,
        crate::cursor::CursorPlugin,
        crate::pip::PipPlugin {
            watch_focus: visible,
        },
        crate::held::HeldPlugin,
        crate::equipped::EquippedPlugin,
        crate::pulse::PulsePlugin,
        crate::play::sats::SatsView,
        crate::play::vision::ExplorationView,
        glow::GlowPlugin,
    ))
    .add_plugins((
        target::TargetPlugin,
        camera::CameraPlugin,
        lift::LiftPlugin,
        refraction::RefractionPlugin,
        scene_filter::FilterPlugin,
        paint::PaintPlugin,
        signposts::Signposts,
    ))
    .add_systems(Startup, (setup, hazards::preload))
    .add_systems(
        Last,
        (
            (|art: Res<Artwork>| art.release_unused()).run_if(after_land_change()),
            revisit::remember_attachments.run_if(
                resource_added::<title::Title>
                    .or_eager(resource_exists_and_changed::<crate::play::RoomVisit>),
            ),
        ),
    )
    .add_systems(FixedLast, horn_light)
    .add_systems(PreUpdate, fullscreen.after(bevy::input::InputSystems))
    .add_systems(
        PreUpdate,
        |options: Res<crate::options::GameOptions>, mut lang: ResMut<Language>| {
            if options.is_changed() || lang.is_changed() {
                lang.set_filter(options.filter_language);
            }
        },
    )
    .add_systems(
        RunFixedMainLoop,
        // The initial simulation room is a placeholder until the title
        // commits a new game or save. Don't upload its planes behind the menu.
        backdrop
            .in_set(RunFixedMainLoopSystems::AfterFixedMainLoop)
            .run_if(not(resource_exists::<title::Title>)),
    )
    .add_systems(
        Update,
        (
            (show_props, move_props, hazards::animate).chain(),
            hazards::heal_bonuses.run_if(any_with_component::<crate::play::HealBonus>),
            (
                show_loot,
                animate_loot_shine.run_if(any_with_component::<LootShine>),
            )
                .chain(),
            signs,
        ),
    );
    UiFont::install(&mut app);
    console::install(&mut app);
    crate::vector::install(&mut app, library)?;
    crate::story::load(&mut app, &game, &language)?;
    app.insert_resource(crate::sound::Music(music));
    #[cfg(windows)]
    app.add_systems(PreUpdate, window_icons);
    Ok(app)
}

// Despawning an outgoing sprite drops the material handle in Update. Its
// image stays alive until Bevy retires the material in the next PreUpdate.
fn after_land_change() -> impl SystemCondition<()> {
    condition_changed_to(false, on_message::<crate::play::save::Loaded>)
}

#[test]
fn land_change_trims_once_after_outgoing_sprite_materials_retire() {
    use crate::play::save::Loaded;
    use bevy::sprite_render::SpriteMeshMaterial;

    #[derive(Resource, Default)]
    struct MaterialsAtTrim(Vec<usize>);

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<SpriteMeshMaterial>()
        .add_message::<Loaded>()
        .init_resource::<MaterialsAtTrim>()
        .add_systems(
            Last,
            (|assets: Res<Assets<SpriteMeshMaterial>>, mut log: ResMut<MaterialsAtTrim>| {
                log.0.push(assets.len());
            })
            .run_if(after_land_change()),
        );
    app.update();
    let world = app.world_mut();
    let material = world
        .resource_mut::<Assets<SpriteMeshMaterial>>()
        .add(SpriteMeshMaterial::default());
    world.write_message(Loaded);
    drop(material);
    world.run_schedule(Last);
    app.update();
    app.update();
    assert_eq!(app.world().resource::<MaterialsAtTrim>().0, [0]);
}

#[cfg(windows)]
fn window_icons(
    _: bevy::ecs::system::NonSendMarker,
    mut created: MessageReader<bevy::window::WindowCreated>,
    mut scaled: MessageReader<bevy::window::WindowScaleFactorChanged>,
) {
    use winit::{
        dpi::PhysicalSize,
        platform::windows::{IconExtWindows, WindowExtWindows},
        window::Icon,
    };
    let windows = created
        .read()
        .map(|e| e.window)
        .chain(scaled.read().map(|e| e.window));
    for entity in windows {
        bevy::winit::WINIT_WINDOWS.with_borrow(|all| {
            let Some(window) = all.get_window(entity) else {
                return;
            };
            // Resource 1 is the multi-size ICO already linked by build.rs.
            let load = |size: f64| {
                let px = (size * window.scale_factor()).round() as u32;
                Icon::from_resource(1, Some(PhysicalSize::new(px, px)))
            };
            match (load(16.), load(32.)) {
                (Ok(small), Ok(large)) => {
                    window.set_window_icon(Some(small));
                    window.set_taskbar_icon(Some(large));
                }
                (Err(err), _) | (_, Err(err)) => warn!("Cannot load window icon: {err}"),
            }
        });
    }
}

#[derive(Component)]
enum Backdrop {
    Background,
    Water,
}

/// Active between the last simulation step and all presentation systems.
/// Keeping the roots alive also keeps the generated sub-assets available.
#[derive(Resource, Default)]
pub(crate) struct RoomArt {
    name: String,
    artwork: String,
    pub(crate) active: Handle<RoomImages>,
    recent: revisit::Recent,
    pending: bool,
    water: water::Strips,
}

// Separate material handles keep cached animation poses reusable across
// status changes. Both reference the same textures and fragment pipeline.
#[derive(Resource)]
struct BodyMaterials {
    normal: Handle<glow::Dash>,
    frozen: Handle<glow::Dash>,
}

fn setup(mut commands: Commands, mut materials: ResMut<Assets<glow::Dash>>) {
    for (layer, z) in [(Backdrop::Background, 0.), (Backdrop::Water, WATER_Z)] {
        commands.spawn((
            layer,
            Sprite::default(),
            Visibility::Hidden,
            Transform::from_xyz(0., 0., z),
        ));
    }
    let body = BodyMaterials {
        normal: materials.add(glow::Dash { frost: 0 }),
        frozen: materials.add(glow::Dash { frost: 1 }),
    };
    commands.spawn((
        Sprite::default(),
        Avatar::Body,
        SpriteMaterial(body.normal.clone()),
    ));
    commands.insert_resource(body);
    commands.spawn((Sprite::default(), Avatar::Horn));
}

fn backdrop(
    mut commands: Commands,
    room: Res<Room>,
    journey: Res<Journey>,
    (server, images): (Res<AssetServer>, Res<Assets<RoomImages>>),
    mut loaded: MessageReader<crate::play::save::Loaded>,
    mut art: ResMut<RoomArt>,
    visit: revisit::Visit,
    mut layers: Query<(&Backdrop, &mut Sprite, &mut Transform, &mut Visibility)>,
) {
    let replaced = loaded.read().count() != 0;
    if replaced || art.name != room.name {
        art.water.clear(&mut commands);
        visit.enter(&mut art, &room, &server, replaced);
        art.name.clone_from(&room.name);
        art.pending = true;
        for (_, mut sprite, _, mut visibility) in &mut layers {
            *visibility = Visibility::Hidden;
            sprite.image = Handle::default();
        }
    } else if art.artwork != room.artwork() {
        // Same geometry. Existing sprites retain their image handles while
        // the loader composites the new lighting in the background.
        room.artwork().clone_into(&mut art.artwork);
        art.active = RoomImages::load(&server, &art.artwork);
        art.pending = true;
    }
    if let Some(next) = visit.approaching(&room, &journey)
        && next.artwork() != art.artwork
        && art.recent.get(next.artwork()).is_none()
    {
        art.recent.warm(next.artwork(), &server);
    }
    let flow = room.flow.as_deref().filter(|f| !f.rows.is_empty());
    if !art.pending && (flow.is_none() || art.water.revision == Some(room.sight.revision)) {
        return;
    }
    let Some(ready) = images.get(&art.active) else {
        return;
    };
    let first = std::mem::take(&mut art.pending);
    if first {
        // A different water texture can have the same simulation revision.
        art.water.clear(&mut commands);
    }
    let size = vec2(room.columns as f32, room.rows as f32);
    for (layer, mut sprite, mut transform, mut visibility) in &mut layers {
        let handle = match layer {
            Backdrop::Background if !first => continue,
            Backdrop::Background => Some(&ready.background),
            Backdrop::Water => ready.water.as_ref(),
        };
        let Some(handle) = handle else {
            continue;
        };
        if matches!(layer, Backdrop::Water)
            && let Some(flow) = flow
        {
            *visibility = Visibility::Hidden;
            art.water.update(&mut commands, &room, flow, handle);
            continue;
        }
        *visibility = Visibility::Inherited;
        transform.translation = (size * 0.5).extend(transform.translation.z);
        sprite.custom_size = Some(size);
        sprite.flip_x = room.mirrored;
        sprite.image = handle.clone();
    }
}

pub(crate) fn display_shortcut(
    event: &bevy::window::WindowEvent,
    window: &Window,
    keys: &crate::input::Bindings,
) -> bool {
    use crate::input::{Action, InputButton};
    let Some((button, state)) = InputButton::event(event) else {
        return false;
    };
    state.is_pressed()
        && if matches!(window.mode, WindowMode::Windowed) {
            keys.0.get(&button) == Some(&Action::Fullscreen)
        } else {
            button == InputButton::Key(KeyCode::Escape)
        }
}

fn fullscreen(
    window: Single<&mut Window, With<PrimaryWindow>>,
    keys: Res<ButtonInput<KeyCode>>,
    capture: Res<crate::input::UiCapture>,
) {
    if keys.just_pressed(KeyCode::F11) && !capture.rebinding && !capture.console {
        toggle_fullscreen(window);
    }
}

pub(crate) fn toggle_fullscreen(mut window: Single<&mut Window, With<PrimaryWindow>>) {
    window.mode = match window.mode {
        WindowMode::Windowed => WindowMode::BorderlessFullscreen(MonitorSelection::Current),
        _ => WindowMode::Windowed,
    };
}

// UnitPlayer.actions raises aMC by five percentage points per source frame.
// A throw changes the sprite alpha, but the horn stays lit until detach.
fn horn_light(
    time: Res<Time<Fixed>>,
    focus: Res<Focus>,
    story: Res<StoryState>,
    actor: Single<(Ref<Player>, &crate::play::health::Vitals)>,
    held: Single<&crate::held::Held>,
    mut light: ResMut<HornLight>,
) {
    let (player, stats) = actor.into_inner();
    let equipped = story.control && held.levitating();
    let target = if story.pose().is_some() || stats.rat_form() {
        0.
    } else if stats.spells.glow > 0.
        || stats.spells.crystal > 0.
        || player.hovering().is_some()
        || focus.carried.is_some() && focus.carried_mass >= 1.
    {
        1.
    } else if focus.carried.is_some() || equipped {
        0.5
    } else {
        0.
    };
    light.0 = if player.is_added() {
        target
    } else {
        light
            .0
            .move_towards(target, 0.05 * time.delta_secs() * REFERENCE_HZ)
    };
}

#[derive(bevy::ecs::system::SystemParam)]
struct AvatarArt<'w, 's> {
    materials: Res<'w, BodyMaterials>,
    body: Single<'w, 's, &'static mut SpriteMaterial<glow::Dash>>,
    catalog: Res<'w, Catalog>,
    motion: Res<'w, Motion>,
    light: Res<'w, HornLight>,
    cache: Frames<'w, 's>,
    window: Single<'w, 's, &'static Window, With<PrimaryWindow>>,
    camera: Single<'w, 's, &'static Projection, With<Camera2d>>,
}

fn animate(
    time: Res<Time<Fixed>>,
    state: (Res<StoryState>, Res<Journey>),
    actor: Single<(
        &Player,
        &Inventory,
        Option<&crate::creature::Senses>,
        &crate::play::Vitals,
    )>,
    mut art: AvatarArt,
    title: Option<Res<title::Title>>,
    mut views: Query<(&Avatar, &mut Sprite, &mut Transform, &mut Visibility)>,
) {
    if title.is_some() {
        art.cache.clear();
        return;
    }
    let (player, bag, senses, stats) = actor.into_inner();
    let cloaked = senses.is_some_and(crate::creature::Senses::cloaked);
    let AvatarArt {
        materials,
        mut body,
        catalog,
        motion,
        light,
        mut cache,
        window,
        camera,
    } = art;
    let material = if stats.effects.iter().any(|e| e.id == "freezing") {
        &materials.frozen
    } else {
        &materials.normal
    };
    if body.0 != *material {
        body.0.clone_from(material);
    }
    let rat = stats.rat_form();
    let outfit = if bag.alicorn() {
        Some("ali")
    } else {
        bag.worn().map(|id| catalog.get(id).name.as_ref())
    };
    let wings = if outfit == Some("ali") {
        let speed = player.velocity.x.abs() * TILE / REFERENCE_HZ;
        10 + speed.round().min(40.) as u8
    } else {
        player.wing_frame()
    };
    // Quantize density, never the animation's registration point. The
    // guard for initial camera setup avoids allocating at an invalid scale.
    let density = match camera.into_inner() {
        Projection::Orthographic(p) if p.scale > 0. => (2. * window.scale_factor()
            / (p.scale * TILE))
            .ceil()
            .clamp(1., 8.) as u32,
        _ => 1,
    };
    let feet = player.previous.lerp(player.feet, time.overstep_fraction());
    let left = player.facing < 0;
    let (story, journey) = state;
    let timeline = story.pose();
    let clip = timeline.map_or(player.pose.clip, |t| t.0);
    let eye = if timeline.is_some() {
        1
    } else {
        player.pose.eye()
    };
    let (frames, horns) = motion.tracks(clip, left, eye);
    let outfit = cache.outfit(outfit);
    let index = timeline.map_or_else(
        || {
            player
                .pose
                .frame(player.velocity, player.facing, frames.len())
        },
        |t| t.1,
    );
    let layers = AvatarLayers::new(player, &story);
    let rotation = if !rat && timeline.is_none() && clip == Clip::Punch {
        Quat::from_rotation_z(player.strike.map_or(0., |s| s.pitch()))
    } else if !rat && clip == Clip::Swim {
        Quat::from_rotation_z((player.velocity.y * TILE / REFERENCE_HZ * 1.5).to_radians())
    } else {
        Quat::IDENTITY
    };
    let opacity = story.defeat_opacity();
    let alpha = opacity * if cloaked { CLOAK_OPACITY } else { 1. };
    for (view, mut sprite, mut transform, mut visible) in &mut views {
        let horn = matches!(view, Avatar::Horn);
        if horn {
            if rat || timeline.is_some() || light.0 <= 0. {
                visible.set_if_neq(Visibility::Hidden);
                continue;
            }
            visible.set_if_neq(Visibility::Inherited);
        }
        let frame = if rat {
            cache.frame(motion.rat, density)
        } else {
            cache.styled(
                if horn { horns[index] } else { frames[index] },
                density,
                crate::vector::scene::ActorStyle {
                    appearance: stats.appearance,
                    iris_shift: if horn || timeline.is_some() {
                        [0; 2]
                    } else {
                        player.pose.iris_shift
                    },
                    pitch: if clip == Clip::CrouchPunch {
                        crate::vector::scene::crouch_pitch(index)
                    } else if timeline.is_none() {
                        player.pose.pitch()
                    } else {
                        0
                    },
                    outfit: if horn { 0 } else { outfit },
                    wings: if horn { 0 } else { wings },
                    face: stats.bonuses.value("mordaN", 1.).clamp(1., 3.) as u8,
                    view: default(),
                },
            )
        };
        let offset = frame.offset * vec2(f32::from(player.facing), 1.);
        let center = feet.extend(0.) + rotation * offset.extend(0.);
        sprite.color = match view {
            // UnitPlayer.setFilters stacks the hidden-source black shadow
            // (alpha .5) and stealth opacity (.5) on the body silhouette.
            Avatar::Body if stats.shadow_form() => Color::srgba(0., 0., 0., opacity * 0.25),
            Avatar::Horn => Color::srgba(1., 1., 1., light.0 * alpha),
            _ => journey.tint().with_alpha(alpha),
        };
        if sprite.image != frame.image {
            sprite.image = frame.image.clone();
        }
        if matches!(view, Avatar::Body) {
            let width = if !rat && timeline.is_none() {
                player.dash_blur()
            } else {
                0.
            };
            glow::Dash::size(&mut sprite, frame.size, density, width, cloaked);
        } else {
            sprite.custom_size = Some(frame.size);
        }
        sprite.flip_x = left;
        transform.rotation = rotation;
        transform.translation = center
            + match view {
                Avatar::Body => vec3(0., 0., layers.0),
                Avatar::Horn => vec3(0., 0., layers.horn()),
            };
    }
}

fn show_props(
    mut commands: Commands,
    media: Res<crate::content::Media>,
    server: Res<Artwork>,
    room: Res<Room>,
    hazards: Res<crate::room::HazardArt>,
    (catalog, data): (Res<Catalog>, Res<crate::pip_data::PipData>),
    props: Query<(Entity, &Prop), Added<Prop>>,
) {
    for (source, prop) in &props {
        let obj = &room.objects[prop.0];
        if obj.is_turret()
            || matches!(
                obj.kind,
                Kind::Creature | Kind::Checkpoint | Kind::Npc | Kind::Captive
            )
        {
            continue;
        }
        if matches!(obj.kind, Kind::Spikes | Kind::Snare | Kind::Bonus)
            || obj.device.is_some() && obj.terrain.is_none()
        {
            hazards::spawn(
                &mut commands,
                &server,
                &hazards,
                (&catalog, &data),
                source,
                obj,
            );
            continue;
        }
        // Room::reflect already mirrors placement. Only the training
        // target and its seam follow the actor's facing.
        let mirrored = obj.mirrored_prop();
        for shadow in [true, false] {
            if shadow && obj.shadow_offset == 0. {
                continue;
            }
            let suffix = if shadow { "-shadow" } else { "" };
            let path = |state: &str| format!("room/{}-{state}{suffix}", obj.id);
            // Box.setVisState only switches frames within the object's own clip.
            let active = if obj.alarm_panel() || obj.all_action == "robocell" {
                server.optional(&media, &path("active"))
            } else {
                None
            };
            let mut images = PropImages {
                shutter: None,
                closed: server.load(path("closed")),
                broken: (obj.kind == Kind::Door).then(|| server.load(path("die"))),
                active,
                entering: if obj.all_action == "comein" {
                    server.optional(&media, &path("enter"))
                } else {
                    None
                },
                open: server.optional(&media, &path("open")),
            };
            let mut sprite = Sprite::from_image(images.pose(obj).clone());
            sprite.flip_x = mirrored;
            let view = commands.spawn((View { source, shadow }, sprite)).id();
            if !shadow && obj.kind == Kind::Training && !obj.body {
                // A low welded seam under the hoof span, in double-resolution pixels.
                let foot = obj.body_bounds(avian2d::prelude::Rotation::IDENTITY).min.y * TILE * 2.;
                let x = if mirrored { 15. } else { -15. };
                for (i, (width, height, y, rgb)) in [
                    (90., 6., 1., [37, 34, 32]),
                    (84., 3., 3.5, [102, 98, 91]),
                    (76., 1.5, 5.75, [153, 144, 128]),
                ]
                .into_iter()
                .enumerate()
                {
                    let [r, g, b] = rgb;
                    commands.spawn((
                        ChildOf(view),
                        Sprite::from_color(Color::srgb_u8(r, g, b), vec2(width, height)),
                        Transform::from_xyz(x, foot + y, (i + 1) as f32),
                    ));
                }
            }
            // Keep doorout's frame. Only the metal leaf below the Exit sign is shared.
            images.shutter =
                (!shadow && room.trial.is_some() && obj.kind == Kind::Backtrack).then(|| {
                    commands
                        .spawn((
                            ChildOf(view),
                            Sprite {
                                rect: Some(Rect::new(22., 38., 138., 240.)),
                                ..Sprite::from_image(server.load("room/exit-closed"))
                            },
                            Transform::from_xyz(0., -19., 1.),
                            Visibility::Hidden,
                        ))
                        .id()
                });
            commands.entity(view).insert(images);
        }
    }
}

type PropPose = (
    &'static Prop,
    &'static Position,
    Option<&'static avian2d::prelude::Rotation>,
    Option<&'static crate::play::Entering>,
    Option<&'static crate::play::Depth>,
    Option<&'static crate::play::Falling>,
    Option<&'static crate::play::hazards::Clock>,
);

fn move_props(
    mut commands: Commands,
    props: Query<PropPose>,
    (room, time, assets): (Res<Room>, Res<Time<Fixed>>, Res<Assets<Image>>),
    focus: Res<Focus>,
    journey: Res<Journey>,
    actor: Single<&Player>,
    mut shutters: Query<(&mut Sprite, &mut Visibility), Without<View>>,
    mut views: Query<(
        Entity,
        &View,
        &PropImages,
        &mut Sprite,
        &mut Transform,
        &mut Visibility,
    )>,
) {
    let cover = actor.behind_cover().and_then(|_| actor.cover_prop());
    let tint = journey.tint();
    for (entity, view, images, mut sprite, mut transform, mut visibility) in &mut views {
        let Ok((prop, pos, rotation, entering, depth, falling, clock)) = props.get(view.source)
        else {
            commands.entity(entity).despawn();
            continue;
        };
        let obj = &room.objects[prop.0];
        if let Some(shutter) = images.shutter
            && let Ok((mut panel, mut visible)) = shutters.get_mut(shutter)
        {
            visible.set_if_neq(if obj.enabled {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            });
            if panel.color != tint {
                panel.color = tint;
            }
        }
        if obj.kind == Kind::Mine || obj.device.is_some() || !obj.condition.is_empty() {
            visibility.set_if_neq(if obj.enabled {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
        }
        if matches!(obj.kind, Kind::Fixture | Kind::Mine) && obj.broken {
            commands.entity(entity).despawn();
            continue;
        }
        let carried = focus.carried == Some(view.source);
        let (image, rect) = if obj.kind == Kind::Mine
            && obj.opened
            && let (Some(strip), Some(clock)) = (&images.open, clock)
            && let (Some(sheet), Some(still)) = (assets.get(strip), assets.get(&images.closed))
        {
            let count = (sheet.width() / still.width()).max(1);
            let offset = Vec2::X * ((clock.animation_frame() % count) * still.width()) as f32;
            (
                strip,
                Some(Rect::from_corners(offset, offset + still.size_f32())),
            )
        } else if let Some((strip, frame)) =
            images.entrance_frame(entering, time.elapsed(), &assets)
        {
            (strip, Some(frame))
        } else {
            (images.pose(obj), None)
        };
        if sprite.image != *image {
            sprite.image = image.clone();
        }
        if sprite.rect != rect {
            sprite.rect = rect;
        }
        let color = if carried { Color::WHITE } else { tint };
        if !view.shadow && sprite.color != color {
            sprite.color = color;
        }
        // The sprite and its shadow rotate together. The shadow's downward
        // displacement is in world space and does not rotate with the box.
        let rotation = rotation.copied().map_or(Quat::IDENTITY, Quat::from);
        let mut translation = if view.shadow {
            // Box.addVisual appends every shadow on layer zero immediately
            // before adding its owner to the owner's own layer.
            (pos.0 - Vec2::Y * obj.shadow_offset / TILE).extend(actor_layer(1., prop.0, 0))
        } else {
            let (layer, rank) = prop.draw_order(&room, depth);
            pos.0
                .extend(if let Some(plane) = foreground_plane(carried, falling) {
                    actor_layer(plane, rank, 0)
                } else {
                    prop_layer(layer, rank, cover == Some(view.source))
                })
        };
        if obj.kind == Kind::Mine {
            // vector_art.fixtures centered the canvas on the AS hit box,
            // with the registration point ten source pixels below center.
            let offset = crate::play::toss::shell(&obj.id).origin + Vec2::Y * (10. / TILE);
            translation += rotation * offset.extend(0.);
        }
        transform.set_if_neq(Transform {
            translation,
            rotation,
            scale: Vec2::splat(0.5 / TILE).extend(part_step(translation.z)),
        });
    }
}

#[derive(Default)]
struct FloorViews {
    order: Vec<(u64, Entity, bool)>,
    // Artwork keeps handles for vector canvases. Native bitmap handles
    // otherwise disappear with the last sprite on leaving a room.
    bitmaps: std::collections::HashMap<String, Handle<Image>>,
}

fn show_loot(
    mut commands: Commands,
    (server, data): (Res<Artwork>, Res<crate::pip_data::PipData>),
    flash: Res<FlashSprites>,
    (focus, journey): (Res<Focus>, Res<Journey>),
    drops: Query<(Entity, &Drop, &Position)>,
    added: Query<(), Added<Drop>>,
    mut cache: Local<FloorViews>,
    mut views: Query<(&mut Transform, &mut Sprite), With<Drop>>,
) {
    let FloorViews { order, bitmaps } = &mut *cache;
    if server.is_changed() {
        bitmaps.clear();
    }
    if order.len() != drops.iter().len() || !added.is_empty() || data.is_changed() {
        order.clear();
        order.extend(drops.iter().map(|(entity, drop, _)| {
            // Loot.addVisual keeps artifacts luminous in dark rooms.
            let artifact = data
                .entries
                .get(&drop.kind)
                .and_then(|items| items.get(&drop.id))
                .is_some_and(|item| item.category == "art");
            (drop.stack, entity, artifact)
        }));
        order.sort_unstable_by_key(|&(stack, ..)| stack);
    }
    let tint = journey.tint();
    for (index, &(_, entity, artifact)) in order.iter().enumerate() {
        let (_, drop, position) = drops.get(entity).unwrap();
        let carried = focus.carried == Some(entity);
        let color = if carried || artifact {
            Color::WHITE
        } else {
            tint
        };
        let plane = if carried {
            CARRIED_Z
        } else if drop.foreground {
            5.
        } else {
            // Room-entry loot sits over furniture (2) and under even
            // background actors (2.5), regardless of pickup permission.
            2.25
        };
        let z = actor_layer(plane, index, 0);
        // Avian already has the drawing origin. Reprojecting the complete
        // pickup outline from its saved bottom repeats the physics work.
        let pose = Transform {
            translation: position.0.extend(z),
            rotation: drop.rotation.into(),
            scale: Vec2::ONE.extend(part_step(z)),
        };
        if let Ok((mut transform, mut sprite)) = views.get_mut(entity) {
            if sprite.color != color {
                sprite.color = color;
            }
            transform.set_if_neq(pose);
            continue;
        }
        let path = format!("room/loot/{}", drop.art_name());
        let (image, canvas) = match server.canvas_size(&path) {
            Some(px) => (server.load(path), px * (0.5 / TILE)),
            None => {
                let image = bitmaps
                    .entry(path)
                    .or_insert_with_key(|key| server.load(key));
                (image.clone(), drop.size)
            }
        };
        commands.entity(entity).insert((
            Sprite {
                custom_size: Some(canvas),
                color,
                ..Sprite::from_image(image)
            },
            pose,
        ));
        if let Some(y) = LootShine::pivot(drop.kind, drop.variant, canvas.y) {
            for (pass, material) in flash.hard_light.iter().enumerate() {
                commands.spawn((
                    LootShine,
                    ChildOf(entity),
                    Sprite::default(),
                    SpriteMaterial(material.clone()),
                    Transform::from_xyz(0., y, (pass + 1) as f32),
                    Visibility::Hidden,
                ));
            }
        }
    }
}

#[derive(Component)]
struct LootShine;

impl LootShine {
    fn pivot(kind: crate::catalog::Kind, variant: u8, height: f32) -> Option<f32> {
        // Loot places the bottom of the weapon 10 px below the shine pivot.
        (kind == crate::catalog::Kind::Weapon && variant > 0).then_some(10. / TILE - height / 2.)
    }
}

#[test]
fn loot_shine_follows_variant_weapons_at_the_authored_pivot() {
    use crate::catalog::Kind::*;
    for (kind, variant) in [(Weapon, 0), (Armor, 1), (Item, 1)] {
        assert_eq!(LootShine::pivot(kind, variant, 1.), None);
    }
    for h in [12., 20., 32.] {
        let y = LootShine::pivot(Weapon, 1, h / TILE).unwrap();
        assert!((y * TILE + h / 2. - 10.).abs() < 1e-5);
    }
}

struct ShineCanvas {
    frames: Vec<u32>,
    image: Handle<Image>,
    drawn: Option<u32>,
}

/// Every variant shares the same 30 Hz timeline and one reusable canvas.
fn animate_loot_shine(
    server: Res<Artwork>,
    time: Res<Time>,
    owners: Query<&Sprite, With<Drop>>,
    mut passes: Query<(&ChildOf, &mut Sprite, &mut Visibility), (With<LootShine>, Without<Drop>)>,
    mut animation: Local<Option<ShineCanvas>>,
) {
    const SIZE: UVec2 = UVec2::splat(160);
    let shine = animation.get_or_insert_with(|| ShineCanvas {
        frames: server.track("loot-shine/"),
        image: server.animation_canvas(SIZE),
        drawn: None,
    });
    if shine.frames.is_empty() || !server.canvas_ready(&shine.image) {
        return;
    }
    let tick = (time.elapsed_secs_f64() * f64::from(REFERENCE_HZ)) as usize;
    let node = shine.frames[tick % shine.frames.len()];
    let stage = SIZE.as_vec2() * 0.5;
    if shine.drawn.replace(node) != Some(node) {
        server.draw_frame(&shine.image, node, SIZE, stage);
    }
    for (parent, mut sprite, mut visibility) in &mut passes {
        let Ok(owner) = owners.get(parent.parent()) else {
            continue;
        };
        if sprite.image != shine.image {
            sprite.image.clone_from(&shine.image);
            sprite.custom_size = Some(stage / TILE);
            *visibility = Visibility::Inherited;
        }
        if sprite.color != owner.color {
            sprite.color = owner.color;
        }
    }
}

#[derive(Component)]
#[relationship(relationship_target = Hint)]
struct SignOf(Entity);

#[derive(Component)]
#[relationship_target(relationship = SignOf, linked_spawn)]
struct Hint(Entity);

#[derive(Component)]
struct Sign(f32);

fn signs(
    mut commands: Commands,
    time: Res<Time<Virtual>>,
    server: Res<Artwork>,
    (room, options): (Res<Room>, Res<crate::options::GameOptions>),
    art: Res<crate::room::HudArt>,
    props: Query<(&Prop, &Position)>,
    unmarked: Query<(Entity, &Prop), (With<Position>, Without<Hint>)>,
    mut visible: Query<(
        Entity,
        &SignOf,
        &mut Sign,
        &mut Sprite,
        &mut Transform,
        &mut Visibility,
    )>,
) {
    // Interact only gates the emitted sign. Keep the scripted marker on
    // the object so that enabling hints can reveal it again.
    if !options.training {
        for (view, ..) in &visible {
            commands.entity(view).despawn();
        }
        return;
    }
    for (view, owner, mut sign, mut sprite, mut transform, mut visibility) in &mut visible {
        let Ok((prop, pos)) = props.get(owner.0) else {
            commands.entity(view).despawn();
            continue;
        };
        if !room.objects[prop.0].sign {
            commands.entity(view).despawn();
            continue;
        }
        sign.0 = (sign.0 + time.delta_secs() * REFERENCE_HZ) % 30.;
        let i = sign.0.floor() as u32;
        if i >= 20 {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        }
        visibility.set_if_neq(Visibility::Visible);
        let [x, y, w, h] = art.0["sign"];
        let size = vec2(w, h);
        let corner = vec2((i % 5) as f32, (i / 5) as f32) * size * 2.;
        sprite.rect = Some(Rect::from_corners(corner, corner + size * 2.));
        sprite.custom_size = Some(size / TILE);
        transform.translation = (pos.0 + vec2(x + w * 0.5, -y - h * 0.5) / TILE).extend(8.5);
    }
    for (entity, prop) in &unmarked {
        if room.objects[prop.0].sign {
            commands.spawn((
                SignOf(entity),
                Sign(0.),
                Sprite::from_image(server.load("hud/sign")),
                Visibility::Hidden,
            ));
        }
    }
}
