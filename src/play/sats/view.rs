//! GUI.setSats, GUI.setOd and the SatsCel markers. Addresses and fonts come
//! from the compiled game data, dimensions from the current camera and GUI.
use super::*;
use crate::{
    client::UiFont,
    input::Bindings,
    pip_data::Align,
    room::{HudArt, Language},
    story::Content,
};
use bevy::{
    asset::RenderAssetUsages,
    image::{ImageSampler, ToExtents},
    render::render_resource::{TextureDimension, TextureFormat},
    ui::{UiSystems, widget::NodeImageMode},
};

mod stroke;
use stroke::{Stroke, StrokeView};

/// Center and native-to-screen scale of the SWF radius shape, in physical pixels.
#[derive(Component, Default, PartialEq)]
pub(crate) struct BlastPreview(pub(crate) Option<Vec3>);

pub(crate) struct SatsView;
impl Plugin for SatsView {
    fn build(&self, app: &mut App) {
        app.register_required_components::<Camera2d, BlastPreview>()
            .add_systems(PostStartup, setup)
            .add_systems(Update, localize_meter.run_if(resource_changed::<Language>))
            .add_systems(Update, gauge)
            .add_systems(
                PostUpdate,
                paint_meter
                    .in_set(UiSystems::PostLayout)
                    .after(crate::hud::project_sightline),
            )
            .add_systems(
                PostUpdate,
                (
                    overlay,
                    reveal_analysis.after(overlay),
                    fade_help
                        .after(overlay)
                        .after(crate::hud::project_sightline),
                    trace.after(overlay),
                )
                    .in_set(crate::client::Projected),
            );
    }
}

#[derive(Component)]
struct Panel;

#[derive(Component)]
struct TargetInfo(Entity);

#[derive(Component)]
struct Help(Rect);

#[derive(Component)]
struct HelpInk;

fn fade_help(
    sight: Single<&crate::hud::Sightline, crate::client::MainCamera>,
    mut panels: Query<(&Help, &mut ImageNode)>,
    mut ink: Query<&mut TextColor, With<HelpInk>>,
) {
    let Ok((panel, mut background)) = panels.single_mut() else {
        return;
    };
    let alpha = sight.opacity(panel.0, background.color.alpha());
    if alpha == background.color.alpha() {
        return;
    }
    background.color.set_alpha(alpha);
    for mut color in &mut ink {
        color.0.set_alpha(alpha);
    }
}

// Planning freezes simulation. Keep the snapshot and only swap visibility
// as the cursor moves, without rebuilding the panel or its text.
fn reveal_analysis(
    sats: crate::LocalActor<&Sats>,
    mut targets: Query<(&TargetInfo, &mut Visibility)>,
) {
    let hovered = sats.screen.hovered().map(|target| target.entity);
    for (target, mut shown) in &mut targets {
        shown.set_if_neq(if hovered == Some(target.0) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

impl input::Analysis {
    fn describe(&self, lang: &Language, max_hp: f32) -> String {
        use std::fmt::Write;
        let label = |key: &str| lang.0[&format!("pip/{key}")].0.as_str();
        let mut out = format!(
            "{}: {}\n{}: {}/{}",
            label("level"),
            self.level.floor() + 1.,
            label("hp"),
            self.hp.ceil(),
            max_hp.ceil()
        );
        if self.skin > 0. {
            write!(out, "\n{}: {}", label("skin"), self.skin.ceil()).unwrap();
        }
        for (key, value) in [("armor", self.armor), ("marmor", self.magic)] {
            if self.chance > 0. && value > 0. {
                write!(
                    out,
                    "\n{}: {} ({}%)",
                    label(key),
                    (value + self.skin).ceil(),
                    (100. * self.chance).round()
                )
                .unwrap();
            }
        }
        out
    }
}

// Like the auto-sized Sats.mOver field, anchor the measured block itself.
// A fixed-width no-wrap field can place short lines far to one side.
fn analysis_anchor(head: Vec2) -> (Node, UiTransform) {
    (
        Node {
            position_type: PositionType::Absolute,
            left: px(head.x),
            top: px(head.y - 20.),
            ..default()
        },
        UiTransform::from_translation(Val2::percent(-50., -100.)),
    )
}

#[derive(Component)]
struct Bar;

// Keep separators on the physical pixel grid. Only the colors change as AP recovers.
#[derive(PartialEq, Eq, Clone, Copy)]
struct Strip {
    size: UVec2,
    cells: u32,
    available: u32,
    total: u32,
}

impl Strip {
    fn new(size: UVec2, available: f32, total: f32, cap: f32) -> Self {
        let cells = (size.x / 2).clamp(1, 40);
        let count = |v: f32| ((v / cap.max(1.)).clamp(0., 1.) * cells as f32).round() as u32;
        Self {
            size,
            cells,
            available: count(available),
            total: count(total),
        }
    }

    fn image(self) -> Image {
        let UVec2 { x: w, y: h } = self.size;
        let mut pixels = vec![0; (w * h * 4) as usize];
        let gap = (w / (3 * self.cells)).max(1);
        let edge = |i| (i * w + self.cells / 2) / self.cells;
        for i in 0..self.cells {
            let left = w - edge(i + 1) + gap.min(w - 1);
            let right = w - edge(i);
            let (rgb, alpha) = if i < self.available {
                ([0., 255., 162.], 255)
            } else if i < self.total {
                ([255., 197., 2.], 255)
            } else {
                let fade = (self.cells - i) as f32 / (self.cells - self.total) as f32;
                ([4., 87., 59.], (70. + 120. * fade) as u8)
            };
            for y in 0..h {
                let light = 1. - 0.42 * y as f32 / h as f32;
                let [r, g, b] = rgb.map(|v| (v * light) as u8);
                for x in left..right {
                    let offset = ((y * w + x) * 4) as usize;
                    pixels[offset..offset + 4].copy_from_slice(&[r, g, b, alpha]);
                }
            }
        }
        let mut image = Image::new(
            self.size.to_extents(),
            TextureDimension::D2,
            pixels,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        image.sampler = ImageSampler::nearest();
        image
    }
}

#[test]
fn action_points_keep_pixel_gaps_when_spent_or_reserved() {
    for w in [60, 91, 120, 121, 151, 180] {
        let size = uvec2(w, 18);
        let strip = Strip::new(size, 60., 75., 150.);
        let full = Strip::new(size, 75., 75., 75.);
        let row =
            |strip: Strip| strip.image().data.unwrap().as_chunks::<4>().0[..w as usize].to_vec();
        let a = row(strip);
        let b = row(full);
        assert!(a.iter().zip(&b).all(|(x, y)| (x[3] == 0) == (y[3] == 0)));
        assert_eq!(
            a.split(|p| p[3] == 0).filter(|run| !run.is_empty()).count(),
            strip.cells as usize
        );
        if w == 120 {
            assert_eq!((strip.available, strip.total), (16, 20));
            assert_eq!(a[119], [0, 255, 162, 255]);
            assert_eq!(a[71], [255, 197, 2, 255]);
            assert!(a[1][3] < a[59][3] && a[59][3] < 255);
        }
    }
}

#[derive(Component)]
struct Meter;

#[derive(bevy::ecs::system::SystemParam)]
struct Layout<'w> {
    hud: Res<'w, HudArt>,
    data: Res<'w, PipData>,
    language: Res<'w, Language>,
    font: Res<'w, UiFont>,
    assets: Res<'w, crate::vector::Artwork>,
}

fn rect(p: Vec2, s: Vec2) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: px(p.x),
        top: px(p.y),
        width: px(s.x),
        height: px(s.y),
        ..default()
    }
}

impl Layout<'_> {
    fn image(&self, key: &str) -> ImageNode {
        ImageNode {
            image_mode: NodeImageMode::Stretch,
            ..ImageNode::new(self.assets.load(format!("sats/{key}")))
        }
    }
    fn graphic(&self, key: &str, point: Vec2, scale: Vec2) -> (Node, ImageNode) {
        let [x, y, w, h] = self.hud.0[key];
        (
            rect(point + vec2(x, y) * scale, vec2(w, h) * scale),
            self.image(key),
        )
    }
    // Flash hairlines retain one screen pixel when scaled. The right and
    // bottom strokes lie exactly on the SWF bounds, outside the raster.
    // Reuse the authored top and left strips for both pairs of edges.
    fn brackets(&self, root: &mut ChildSpawnerCommands, point: Vec2, size: Vec2, pixel: f32) {
        let [_, _, w, h] = self.hud.0["satsUnCel"];
        let image = self.image("satsUnCel");
        let corner = point - size * 0.5;
        for (source, span) in [
            (vec2(w, 1.), vec2(size.x, pixel)),
            (vec2(1., h), vec2(pixel, size.y)),
        ] {
            for pos in [corner, corner + size - span] {
                root.spawn((
                    rect(pos, span),
                    ImageNode {
                        rect: Some(Rect::from_corners(Vec2::ZERO, source)),
                        ..image.clone()
                    },
                ));
            }
        }
    }
    fn label(&self, key: &str, pos: Vec2, value: String) -> impl Bundle {
        let field = &self.data.fields[key];
        let [x, y, w, h] = field.rect;
        let [r, g, b] = field.rgb;
        let mut node = rect(pos + vec2(x, y), vec2(w, h));
        node.height = Val::Auto;
        let align = match field.align {
            Align::Center => Justify::Center,
            Align::Left => Justify::Left,
            Align::Right => Justify::Right,
        };
        (
            node,
            Text::new(value),
            self.font.text(field.size),
            TextColor(Color::srgb_u8(r, g, b)),
            TextLayout::justify(align),
            crate::client::InkOutline,
        )
    }
}

#[derive(Component)]
struct MeterLabel;

fn localize_meter(language: Res<Language>, mut label: Single<&mut Text, With<MeterLabel>>) {
    label.0.clone_from(&language.0["pip/ap"].0);
}

fn setup(mut commands: Commands, layout: Layout, mut images: ResMut<Assets<Image>>) {
    commands
        .spawn((
            Meter,
            crate::hud::favorites::BottomReadout,
            GlobalZIndex(3),
            Node {
                position_type: PositionType::Absolute,
                right: px(10),
                bottom: px(10),
                align_items: AlignItems::Center,
                column_gap: px(4.),
                ..default()
            },
            Visibility::Hidden,
        ))
        .with_children(|parent| {
            let label = layout.language.0["pip/ap"].0.clone();
            let mut caption = parent.spawn(layout.label("satsOdText", Vec2::ZERO, label));
            caption.insert((
                MeterLabel,
                Node {
                    flex_shrink: 0.,
                    ..default()
                },
                TextLayout::justify(Justify::Right).with_no_wrap(),
            ));
            parent.spawn((
                Bar,
                Node {
                    width: px(120.),
                    height: px(18.),
                    flex_shrink: 0.,
                    ..default()
                },
                ImageNode {
                    image_mode: NodeImageMode::Stretch,
                    ..ImageNode::new(images.add(Image::default()))
                },
            ));
        });
}

fn gauge(
    actor: crate::LocalActor<(&Sats, &crate::play::Vitals, Has<crate::input::Streamed>)>,
    room: Res<Room>,
    display: crate::hud::PipDisplay,
    mut meter: Single<&mut Visibility, With<Meter>>,
) {
    let (sats, stats, streamed) = *actor;
    let visible =
        !streamed && sats.gear.is_some() && display.visible(stats) && permitted(&room, stats);
    meter.set_if_neq(if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    });
}

fn meter_bounds(node: &ComputedNode, transform: &UiGlobalTransform) -> Rect {
    // Layout uses physical pixels; Sightline uses window pixels before DPI and UiScale.
    let scale = node.inverse_scale_factor();
    Rect::from_center_size(transform.translation * scale, node.size() * scale)
}

#[test]
fn meter_sightline_uses_the_laid_out_label_and_strip_bounds() {
    let node = ComputedNode {
        size: vec2(320., 36.),
        inverse_scale_factor: 0.5,
        ..default()
    };
    let transform = UiGlobalTransform::from_xy(1740., 1042.);
    assert_eq!(
        meter_bounds(&node, &transform),
        Rect::new(790., 512., 950., 530.)
    );
}

fn paint_meter(
    sats: crate::LocalActor<&Sats>,
    stats: crate::LocalActor<&crate::play::Vitals>,
    sight: Single<&crate::hud::Sightline, crate::client::MainCamera>,
    meter: Single<(&Visibility, &ComputedNode, &UiGlobalTransform), With<Meter>>,
    mut bar: Single<(&ComputedNode, &mut ImageNode), With<Bar>>,
    mut label: Single<&mut TextColor, With<MeterLabel>>,
    mut images: ResMut<Assets<Image>>,
    mut last: Local<Option<Strip>>,
) {
    let (visibility, root, transform) = *meter;
    let (node, image) = &mut *bar;
    let size = node.size().round().as_uvec2();
    if *visibility == Visibility::Hidden || size.min_element() == 0 {
        return;
    }
    let alpha = sight.opacity(meter_bounds(root, transform), image.color.alpha());
    if alpha != image.color.alpha() {
        image.color.set_alpha(alpha);
        label.0.set_alpha(alpha);
    }
    let strip = Strip::new(
        size,
        sats.available(),
        sats.points(),
        stats.bonuses.value("maxOd", SATS_MAX_OD),
    );
    if *last != Some(strip) {
        *images.get_mut(&image.image).unwrap() = strip.image();
        *last = Some(strip);
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct Canvas<'w, 's> {
    ui: Res<'w, UiScale>,
    camera: Single<'w, 's, (&'static Camera, &'static GlobalTransform), crate::client::MainCamera>,
}

impl Canvas<'_, '_> {
    fn point(&self, point: Vec2) -> Option<Vec2> {
        let (camera, transform) = *self.camera;
        camera
            .world_to_viewport(transform, point.extend(0.))
            .ok()
            .map(|p| p / self.ui.0)
    }
    fn tile_size(&self) -> Option<f32> {
        Some(self.point(Vec2::X)?.x - self.point(Vec2::ZERO)?.x)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct Labels<'w> {
    keys: Res<'w, Bindings>,
    story: Res<'w, Content>,
    room: Res<'w, Room>,
}

fn help_top(art: &HudArt, boss: Visibility) -> Option<f32> {
    (boss == Visibility::Hidden).then(|| {
        let bottom = crate::hud::gauge_bounds(art, "xp").max.y;
        art.0["satsTop"][1].max(bottom + 1.)
    })
}

#[test]
fn sats_help_clears_xp_and_disappears_with_boss_bar() {
    let art = HudArt(
        [
            ("xp".into(), [3.8, 1., 460., 4.0001]),
            ("satsTop".into(), [274., 4.5, 361., 74.]),
        ]
        .into(),
    );
    assert_eq!(help_top(&art, Visibility::Hidden), Some(6.));
    assert_eq!(help_top(&art, Visibility::Inherited), None);
    assert_eq!(help_top(&art, Visibility::Visible), None);
}

fn overlay(
    mut commands: Commands,
    sats: crate::LocalActor<&Sats>,
    labels: Labels,
    layout: Layout,
    canvas: Canvas,
    boss: Single<
        &Visibility,
        (
            With<crate::hud::BossFrame>,
            Without<crate::client::GuestView>,
        ),
    >,
    mut last: Local<Option<(u64, Vec2, f32, Option<f32>)>>,
    panels: Query<Entity, With<Panel>>,
) {
    let state = sats
        .planning()
        .then(|| {
            Some((
                sats.revision,
                canvas.point(Vec2::ZERO)?,
                canvas.tile_size()?,
                help_top(&layout.hud, **boss),
            ))
        })
        .flatten();
    if *last == state && !labels.keys.is_changed() {
        return;
    }
    *last = state;
    for panel in &panels {
        commands.entity(panel).despawn();
    }
    let Some((_, _, tile, help_y)) = state else {
        return;
    };
    let screen = &sats.screen;
    let scale = tile / TILE;
    commands
        .spawn((
            Panel,
            GlobalZIndex(2),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                ..default()
            },
        ))
        .with_children(|root| {
            if let Some(top) = help_y {
                let field = &layout.data.fields["satsTopText"];
                let [r, g, b] = field.rgb;
                let caption = labels.story.formatted(
                    &layout.language,
                    "gui/infosats",
                    &labels.keys,
                    (Color::srgb_u8(r, g, b), crate::pip::YELLOW),
                    true,
                );
                let [x, y, w, h] = layout.hud.0["satsTop"];
                let shift = Vec2::Y * (top - y);
                let help = Rect::from_corners(vec2(x, y) + shift, vec2(x + w, y + h) + shift);
                root.spawn((Help(help), layout.graphic("satsTop", shift, Vec2::ONE)));
                let font = layout.font.text(field.size);
                let mut tip =
                    root.spawn((HelpInk, layout.label("satsTopText", shift, String::new())));
                for (text, color) in caption {
                    tip.with_child((HelpInk, TextSpan::new(text), font.clone(), TextColor(color)));
                }
            }
            for unit in &screen.candidates {
                let object = &labels.room.objects[unit.index];
                let mut name = layout
                    .language
                    .0
                    .get(&object.target_name_key())
                    .map(|(text, _)| text.clone())
                    .unwrap_or_default();
                if let Some(chance) = unit.chance {
                    if !name.is_empty() {
                        name.push('\n');
                    }
                    name.push_str(&format!("{}%", (100. * chance).round()));
                }
                if let Some(foot) = canvas.point(unit.center - Vec2::Y * unit.size.y * 0.5) {
                    root.spawn(layout.label("satsUnit", foot, name));
                    if let Some(analysis) = &unit.analysis
                        && let Some(head) =
                            canvas.point(vec2(unit.bounds.center().x, unit.bounds.max.y))
                    {
                        let text = analysis.describe(&layout.language, object.full_health());
                        root.spawn((
                            layout.label("satsInfo", Vec2::ZERO, text),
                            TargetInfo(unit.entity),
                            Visibility::Hidden,
                        ))
                        .insert((
                            analysis_anchor(head),
                            TextLayout::justify(Justify::Center).with_no_wrap(),
                            UiFont::DENSE,
                        ));
                    }
                }
            }
            for (i, order) in sats.orders.iter().enumerate() {
                let Some(point) = canvas.point(order.point) else {
                    continue;
                };
                if let Some(target) = order.target
                    && let Some(unit) = screen.candidates.iter().find(|u| u.entity == target)
                {
                    let count = sats
                        .orders
                        .iter()
                        .take(i + 1)
                        .filter(|o| o.target == Some(target))
                        .count();
                    let size = unit.size * TILE + Vec2::splat(10. * count as f32);
                    layout.brackets(root, point, size * scale, canvas.ui.0.recip());
                } else {
                    root.spawn(layout.graphic("satsCel", point, Vec2::splat(scale)));
                }
            }
        });
}

const STEP: f32 = REFERENCE_HZ / crate::SIMULATION_HZ as f32;

// Trace the nominal shot without rolling spread or muzzle-speed variation.
fn projectile_path(room: &Room, screen: &input::Screen, to: Vec2, points: &mut Vec<Vec2>) {
    use ranged::trajectory::{ballistic_step, sample_arc};
    let mut from = screen.origin;
    let dir = (to - from).normalize_or_zero();
    let mut velocity = dir * screen.speed;
    let accel = dir * screen.acceleration - Vec2::Y * screen.gravity;
    for _ in 0..(100. / STEP).ceil() as usize {
        let end = from + ballistic_step(&mut velocity, accel, STEP);
        let steps = swing::samples(from, end);
        for i in 1..=steps {
            let p = sample_arc(from, end, accel, STEP, i as f32 / steps as f32);
            if !room.contains_point(p) || room.ray_blocker(p).is_some() {
                points.push(p);
                return;
            }
        }
        if screen.gravity != 0. {
            points.push(end);
        }
        from = end;
    }
    if screen.gravity == 0. {
        points.push(from);
    }
}

#[derive(Default)]
struct TracePool {
    points: Vec<Vec2>,
    stroke: Stroke,
}

fn trace(
    sats: crate::LocalActor<&Sats>,
    room: Res<Room>,
    canvas: Canvas,
    mut pool: Local<TracePool>,
    mut view: StrokeView,
    mut blast: Single<&mut BlastPreview, crate::client::MainCamera>,
) {
    let pool = &mut *pool;
    let screen = &sats.screen;
    let mut center = None;
    let tile = canvas.tile_size();
    if let (Some(cursor), Some(tile)) = (
        screen.cursor.filter(|_| sats.planning() && !screen.melee),
        tile,
    ) {
        pool.points.clear();
        pool.points.push(screen.origin);
        let mut escaped = false;
        if let Some(arc) = screen.arc {
            let mut path = arc.launch(screen.origin, cursor, 0.);
            while path.left > 0. {
                let before = path.pos;
                if path.step(&room, None, STEP).is_none() {
                    pool.points.push(path.pos);
                    escaped = true;
                    break;
                }
                if before == path.pos && path.resting() {
                    break;
                }
                pool.points.push(path.pos);
            }
        } else {
            projectile_path(&room, screen, cursor, &mut pool.points);
        }
        if screen.radius > 0. && !escaped {
            center = pool.points.last().and_then(|&p| canvas.point(p));
        }
        view.draw(&mut pool.stroke, &canvas, &pool.points, 5. * tile / TILE);
    } else {
        view.hide();
        if sats.planning() && screen.melee && screen.radius > 0. {
            center = canvas.point(screen.origin);
        }
    }
    let (camera, _) = *canvas.camera;
    let pixels = canvas.ui.0 * camera.target_scaling_factor().unwrap_or(1.);
    let shape = center.zip(tile).map_or(Vec3::ZERO, |(p, tile)| {
        (p * pixels).extend(tile * pixels * screen.radius / 100.)
    });
    blast.set_if_neq(BlastPreview(sats.planning().then_some(shape)));
}
