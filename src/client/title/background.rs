//! The stage runs at its original reference time independently of game time.
use super::*;
use bevy::{
    asset::{AssetPath, embedded_asset, embedded_path},
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};

pub(super) fn install(app: &mut App) {
    embedded_asset!(app, "wind.wgsl");
    app.add_plugins(UiMaterialPlugin::<Wind>::default());
}

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub(super) struct Wind {
    #[texture(0)]
    #[sampler(1)]
    image: Handle<Image>,
    #[uniform(2)]
    waves: [Vec4; 10],
    #[uniform(2)]
    shift: Vec4,
}
impl UiMaterial for Wind {
    fn fragment_shader() -> ShaderRef {
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("wind.wgsl")).with_source("embedded"),
        )
    }
}

#[derive(Component)]
pub(super) struct Back;
#[derive(Component)]
pub(super) struct Layer(&'static str);
pub(super) struct Animation {
    elapsed: f32,
    frame: u32,
    blink: u32,
    eye: u8,
    storm: i16,
    flash: (u8, Vec2, f32),
    waves: [Vec4; 10],
    rings: [Vec<Handle<Image>>; 3],
    eyes: [Handle<Image>; 5],
    bolts: [Handle<Image>; 4],
}

const RINGS: [&str; 3] = ["horn_ring", "pistol_ring", "pistol_ring2"];

fn wave_step(i: usize) -> Vec4 {
    let speed = 1. + i as f32 * 0.5;
    vec4(-speed, speed * 0.3, 0., 0.)
}

impl Animation {
    fn new(art: &Artwork) -> Self {
        Self {
            elapsed: 0.,
            frame: 0,
            blink: 60,
            eye: 0,
            storm: 120,
            flash: (0, Vec2::ZERO, 0.),
            waves: std::array::from_fn(|_| {
                vec4(
                    fastrand::f32() * 400. - 200.,
                    fastrand::f32() * 500. - 250.,
                    2. + fastrand::f32(),
                    1.,
                )
            }),
            rings: RINGS.map(|name| {
                (1..=12)
                    .map(|i| art.load(format!("title/{name}{i}")))
                    .collect()
            }),
            eyes: std::array::from_fn(|i| art.load(format!("title/eye{}", i + 1))),
            bolts: std::array::from_fn(|i| art.load(format!("title/storm{}", i + 1))),
        }
    }
    fn advance(&mut self, dt: f32) -> bool {
        self.elapsed += dt.min(0.25) * crate::room::REFERENCE_HZ;
        if self.elapsed < 1. {
            return false;
        }
        while self.elapsed >= 1. {
            self.elapsed -= 1.;
            self.frame = self.frame.wrapping_add(1);
            self.blink -= 1;
            if self.blink == 0 {
                self.eye = 1;
                self.blink = fastrand::u32(60..170)
            } else if self.eye != 0 {
                self.eye = (self.eye + 1) % 5
            }
            for (i, w) in self.waves.iter_mut().enumerate() {
                *w += wave_step(i);
                if w.x < -400. {
                    w.x = 200.;
                    w.z = 2. + fastrand::f32();
                    w.w = 0.5 + 0.5 * fastrand::f32();
                }
                if w.y > 250. {
                    w.y = -250.;
                }
            }
            self.storm -= 1;
            if self.storm == 0 {
                self.flash = (
                    fastrand::u8(..4),
                    vec2(fastrand::f32() * 1800., fastrand::f32() * 350.),
                    1.,
                );
            } else if self.storm < 0 {
                self.flash.2 =
                    (0.7 + fastrand::f32() * 0.5 + f32::from(self.storm) / 12.).clamp(0., 1.);
                if self.storm < -30 || self.storm < -6 && fastrand::f32() < 0.1 {
                    self.storm = fastrand::i16(100..300);
                    self.flash.2 = 0.;
                }
            }
        }
        true
    }
}

type Piece = (
    &'static Layer,
    &'static mut Node,
    &'static mut UiTransform,
    Option<&'static mut ImageNode>,
    Option<&'static MaterialNode<Wind>>,
);

pub(super) fn draw(
    mut commands: Commands,
    (title, time): (Option<Res<Title>>, Res<Time<Real>>),
    window: Single<Ref<Window>, With<PrimaryWindow>>,
    (art, layout): (Res<Artwork>, Res<TitleData>),
    (mut materials, mut anim): (ResMut<Assets<Wind>>, Local<Option<Animation>>),
    roots: Query<Entity, With<Back>>,
    mut layers: Query<Piece>,
) {
    let Some(t) = title else {
        for e in &roots {
            commands.entity(e).despawn();
        }
        *anim = None;
        return;
    };
    let stage = Stage::fit(window.size()).ui(&window);
    let a = anim.get_or_insert_with(|| Animation::new(&art));
    if roots.is_empty() {
        commands
            .spawn((
                Back,
                GlobalZIndex(97),
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100.),
                    height: percent(100.),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(Color::BLACK),
            ))
            .with_children(|p| {
                for key in [
                    "sky",
                    "storm1",
                    "city",
                    "eye1",
                    "displ1",
                    "mane",
                    "horn",
                    "horn_ring",
                    "displ2",
                    "ear",
                    "pistol",
                    "pistol_ring",
                    "pistol_ring2",
                    "logo",
                    "link",
                ] {
                    let mut child =
                        p.spawn((Layer(key), stage.node(stage.area(key, layout.layout[key]))));
                    if key.starts_with("displ") {
                        let shift = if key == "displ1" {
                            vec4(10., 15., 0., 0.)
                        } else {
                            vec4(0., 5., 0., 0.)
                        };
                        child.insert(MaterialNode(materials.add(Wind {
                            image: art.load(format!("title/{key}")),
                            waves: a.waves,
                            shift,
                        })));
                    } else {
                        let image = RINGS.iter().position(|s| *s == key).map_or_else(
                            || art.load(format!("title/{key}")),
                            |r| a.rings[r][0].clone(),
                        );
                        let mut node = draw::image(image);
                        if key == "storm1" {
                            node.color = Color::NONE;
                        }
                        child.insert(node);
                    }
                }
            });
        return;
    }
    let playing = matches!(t.page, Page::Home | Page::About) && window.focused;
    if !playing && !window.is_changed() {
        return;
    }
    let tick = playing && a.advance(time.delta_secs());
    let frame = a.frame as f32;
    // Sample motion between the authored ticks. Blinks, lightning and wave
    // resets still advance on the original timeline.
    let phase = (frame + a.elapsed) / 100.;
    let drift = vec2(phase.sin() * 2., (1. - phase.cos()) * 8.) * stage.scale;
    let waves = std::array::from_fn(|i| a.waves[i] + wave_step(i) * a.elapsed);
    for (layer, mut node, mut transform, image, material) in &mut layers {
        let key = layer.0;
        if key.starts_with("pistol") {
            transform.set_if_neq(UiTransform::from_translation(Val2::px(drift.x, drift.y)));
        }
        if let Some(material) = material
            && playing
            && let Some(mut w) = materials.get_mut(&material.0)
        {
            w.waves = waves;
        }
        if !tick && !window.is_changed() {
            continue;
        }
        let mut rect = stage.area(key, layout.layout[key]);
        if let Some(mut img) = image {
            let texture = if key == "eye1" {
                Some(&a.eyes[usize::from(a.eye)])
            } else if key == "storm1" {
                let (index, at, alpha) = a.flash;
                rect = Rect::from_corners(
                    rect.min * (1. - at.y / 800.) + at,
                    rect.max * (1. - at.y / 800.) + at,
                );
                if img.color.alpha() != alpha {
                    img.color = Color::WHITE.with_alpha(alpha);
                }
                Some(&a.bolts[usize::from(index)])
            } else if let Some(i) = RINGS.iter().position(|r| *r == key) {
                let angle = if i == 1 { frame } else { frame * 0.67 };
                Some(&a.rings[i][(angle / 30.).round() as usize % 12])
            } else {
                None
            };
            if let Some(texture) = texture
                && img.image != *texture
            {
                img.image = texture.clone();
            }
        }
        node.set_if_neq(stage.node(rect));
    }
}
