//! World.showScene covers the room but stays behind script fades and dialogue.
//! The stage can change resolution while a frame script is stopped.
use super::{Canvas, MINT, StoryState, UiFont, YELLOW};
use crate::{
    story::{cinema::Playback, data::Scene},
    vector::{Artwork, scene::PoseSample},
};
use bevy::prelude::*;

pub(super) const LAYER: i32 = 200;

struct Surface {
    root: Entity,
    stage: Entity,
    scale: f32,
    size: UVec2,
    target: Handle<Image>,
    scene: Scene,
    track: Vec<u32>,
    hold: Option<(u16, Vec<u32>)>,
    pose: Option<PoseSample>,
    page: Option<(usize, bool)>,
    text: Option<Entity>,
}

impl Surface {
    fn sample(&mut self, art: &Artwork, playback: &Playback, phase: f32) -> PoseSample {
        let clip = playback.clip;
        let i = usize::from(clip.frame - 1);
        if clip.frame < clip.stop {
            return art.cycle_sample(self.track[i], self.track[i + 1], phase);
        }

        // At stop() only the nested flight clip advances. Its frame zero is
        // the stop pose, so the first interval belongs to the loop as well.
        if self
            .hold
            .as_ref()
            .is_none_or(|(frame, _)| *frame != clip.frame)
        {
            self.hold = Some((
                clip.frame,
                art.track(&format!("hold/{}{:03}/", clip.scene.track(), clip.frame)),
            ));
        }
        if let Some((_, frames)) = &self.hold
            && !frames.is_empty()
        {
            let tick = playback.held_ticks % frames.len();
            return art.cycle_sample(frames[tick], frames[(tick + 1) % frames.len()], phase);
        }
        self.track[i].into()
    }
}

#[derive(Default)]
pub(super) struct Screen(Option<Surface>);

fn open(commands: &mut Commands, art: &Artwork, scene: Scene, size: UVec2, scale: f32) -> Surface {
    let target = art.animation_canvas(size);
    let root = commands
        .spawn((
            GlobalZIndex(LAYER),
            BackgroundColor(Color::BLACK),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.),
                height: percent(100.),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .id();
    // World.showScene hides the room but leaves the sky behind the fall.
    if matches!(scene, Scene::Thunder1 | Scene::Thunder2 | Scene::Thunder3) {
        commands.spawn((
            ChildOf(root),
            Node {
                position_type: PositionType::Absolute,
                width: px(1280. * scale),
                height: px(720. * scale),
                ..default()
            },
            ImageNode::new(art.load("skies/fonFinalb")),
        ));
    }
    let stage = commands
        .spawn((
            ChildOf(root),
            Node {
                width: px(1280. * scale),
                height: px(720. * scale),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            ImageNode::new(target.clone()),
        ))
        .id();
    Surface {
        root,
        stage,
        scale,
        size,
        target,
        scene,
        track: art.track(scene.track()),
        hold: None,
        pose: None,
        page: None,
        text: None,
    }
}

pub(super) fn display(
    mut commands: Commands,
    state: Res<StoryState>,
    fixed: Res<Time<Fixed>>,
    canvas: Canvas,
    mut screen: Local<Screen>,
) {
    let Some(playback) = &state.cinema else {
        if let Some(old) = screen.0.take() {
            commands.entity(old.root).despawn();
        }
        return;
    };
    let clip = playback.clip;
    let art = &canvas.art;
    let window = &canvas.window;
    let fit = (window.width() / 1280.).min(window.height() / 720.);
    if fit <= 0. {
        return;
    }
    let size = (vec2(1280., 720.) * (fit * window.scale_factor()).min(3.))
        .ceil()
        .as_uvec2()
        .max(UVec2::ONE);
    // Lay out glyphs at display resolution instead of enlarging a finished atlas.
    let ui = crate::hud::scale_factor(window.size());
    let scale = fit / ui;
    if screen
        .0
        .as_ref()
        .is_some_and(|s| s.size != size || s.scale != scale || s.scene != clip.scene)
        && let Some(old) = screen.0.take()
    {
        commands.entity(old.root).despawn();
    }
    let surface = screen
        .0
        .get_or_insert_with(|| open(&mut commands, art, clip.scene, size, scale));
    let phase = crate::motion::control_phase(state.phase, fixed.overstep_fraction());
    let pose = surface.sample(art, playback, phase);
    if surface.pose != Some(pose) {
        art.draw_story_frame(
            &surface.target,
            pose,
            size,
            vec2(1920., 1000.),
            canvas.player.appearance,
        );
        surface.pose = Some(pose);
    }
    if !matches!(clip.scene, Scene::Endgame | Scene::GameOver)
        || surface.page == Some((playback.page, playback.reading))
    {
        return;
    }
    surface.page = Some((playback.page, playback.reading));
    if let Some(old) = surface.text.take() {
        commands.entity(old).despawn();
    }
    let text = &canvas.data.texts.lines[playback.ending][playback.page];
    let spans = canvas.data.spans(
        text.reading(canvas.options.filter_language),
        &canvas.keys,
        MINT,
        YELLOW,
        false,
        &canvas.player.name,
    );
    // The failure scene uses its own centered red text field (symbol 954).
    let failed = clip.scene == Scene::GameOver;
    let density = window.scale_factor() * ui;
    let scaled = |n| UiFont::snap(n * scale, density);
    let mut body = commands.spawn((
        ChildOf(surface.stage),
        Node {
            position_type: PositionType::Absolute,
            left: if failed {
                px(scaled(174.73))
            } else {
                Val::Auto
            },
            top: if failed { px(scaled(48.93)) } else { Val::Auto },
            width: px(scaled(if failed { 918.9 } else { 1060. })),
            height: px(scaled(if failed { 627.23 } else { 610. })),
            ..default()
        },
    ));
    surface.text = Some(body.id());
    body.with_children(|children| {
        children.spawn((
            super::dialog::text_block(),
            Text::new(spans.map(|(text, _)| text).collect::<String>()),
            canvas.font.text(scaled(if failed { 12. } else { 22. })),
            UiFont::DENSE,
            TextLayout::new(
                if failed {
                    Justify::Center
                } else {
                    Justify::Left
                },
                LineBreak::WordOrCharacter,
            ),
            TextColor(if failed {
                Color::srgb(1., 0., 0.)
            } else {
                MINT
            }),
            crate::client::InkOutline,
        ));
        if playback.reading {
            children.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    right: px(0.),
                    bottom: px(0.),
                    width: px(scaled(32.)),
                    height: px(scaled(32.)),
                    ..default()
                },
                canvas.picture("mouse0"),
            ));
        }
    });
}
