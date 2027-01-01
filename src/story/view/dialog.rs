//! Artwork may extend beyond the 1200 × 224 dialogue layout.
//! Text, portrait and mouse remain in that same coordinate space.
use super::*;
use bevy::{input::mouse::MouseScrollUnit, window::WindowEvent};

const SCROLL_GAP: f32 = 6.;
const SCROLL_WIDTH: f32 = 3.;

#[derive(Clone, Copy)]
pub(super) struct Dialog {
    pub(super) unit: f32,
    center: f32,
    text: [f32; 4],
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Speech,
    Info,
    Lesson,
}

// Portraits are tight alpha crops. Keep their authored bottom-center anchor
// inside the display, clear of the curved left bezel and the text at x=218.
fn portrait_rect([x, y, w, h]: [f32; 4]) -> [f32; 4] {
    let window = Rect::new(32., 32., 208., 200.);
    let size = vec2(w, h);
    let fitted = size * (window.size() / size).min_element().min(1.);
    let origin = (vec2(x, y) + (size - fitted) * vec2(0.5, 1.))
        .min(window.max - fitted)
        .max(window.min);
    [origin.x, origin.y, fitted.x, fitted.y]
}

impl Dialog {
    pub(super) fn speech(size: Vec2, mouse_x: f32) -> Self {
        // The original mouse clip overlaps the lower right of the field.
        // Leave room for it and the scrollbar even as speech is appended.
        let mut text = [218., 38., 940., 160.];
        text[2] = f32::min(text[2], mouse_x - text[0] - 2. * SCROLL_GAP - SCROLL_WIDTH);
        Self {
            unit: Self::unit(size, vec2(1200., 224.)),
            center: 600.,
            text,
            kind: Kind::Speech,
        }
    }

    pub(super) fn info(size: Vec2) -> Self {
        Self {
            unit: Self::unit(size, vec2(700., 521.)),
            center: 0.,
            // Leave the bottom row available for the trial help button.
            text: [-323.1, 39., 649.2, 445.],
            kind: Kind::Info,
        }
    }

    pub(super) fn lesson(size: Vec2, mut text: [f32; 4]) -> Self {
        // GUI.imp is centered 50 px above the screen midpoint. The original
        // content area spans -250..350 vertically before that offset.
        text[3] = text[3].min(260. - text[1]);
        Self {
            unit: Self::unit(size, vec2(504., 604.)),
            center: 0.,
            text,
            kind: Kind::Lesson,
        }
    }

    fn unit(size: Vec2, extent: Vec2) -> f32 {
        crate::hud::fit_scale(size, extent) / crate::hud::scale_factor(size)
    }

    pub(super) fn rect(self, [x, y, width, height]: [f32; 4]) -> Node {
        Node {
            position_type: PositionType::Absolute,
            left: px((x - self.center) * self.unit),
            top: px(y * self.unit),
            width: px(width * self.unit),
            height: px(height * self.unit),
            ..default()
        }
    }

    pub(super) fn panel(
        self,
        parent: &mut ChildSpawnerCommands,
        canvas: &Canvas,
        portrait: &str,
        waiting: bool,
        draw: impl FnOnce(&mut ChildSpawnerCommands),
    ) {
        parent
            .spawn(Node {
                position_type: PositionType::Absolute,
                left: percent(50.),
                top: if self.kind == Kind::Lesson {
                    percent(50.)
                } else {
                    px(0.)
                },
                ..default()
            })
            .with_children(|dialog| {
                crate::client::show_together(dialog);
                let frame = match self.kind {
                    Kind::Speech => {
                        let key = "dial_shade";
                        dialog.spawn((self.rect(canvas.data.rect(key)), canvas.picture(key)));
                        "dial_frame"
                    }
                    Kind::Info => "info_frame",
                    Kind::Lesson => "imp_frame",
                };
                dialog.spawn((self.rect(canvas.data.rect(frame)), canvas.picture(frame)));
                if !portrait.is_empty() {
                    let key = format!("face_{portrait}");
                    let face = portrait_rect(canvas.data.rect(&key));
                    dialog.spawn((self.rect(face), canvas.picture(&key)));
                }
                draw(dialog);
                if waiting {
                    let key = match self.kind {
                        Kind::Speech => "mouse0",
                        Kind::Info => "info_mouse",
                        Kind::Lesson => "imp_mouse",
                    };
                    dialog.spawn((
                        Continue,
                        self.rect(canvas.data.rect(key)),
                        canvas.picture("mouse0"),
                    ));
                }
            });
    }

    pub(super) fn text(
        self,
        dialog: &mut ChildSpawnerCommands,
        draw: impl FnOnce(&mut ChildSpawnerCommands),
    ) {
        let size = if self.kind == Kind::Lesson { 18. } else { 16. };
        dialog
            .spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    overflow: Overflow {
                        x: OverflowAxis::Clip,
                        y: OverflowAxis::Scroll,
                    },
                    ..self.rect(self.text)
                },
                Body(size * self.unit * UiFont::LINE),
                ScrollPosition::default(),
            ))
            .with_children(draw);
        let [x, y, w, h] = self.text;
        dialog
            .spawn(self.rect([x + w + SCROLL_GAP, y, SCROLL_WIDTH, h]))
            .with_child((
                Thumb,
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100.),
                    ..default()
                },
                Visibility::Hidden,
                BackgroundColor(MINT),
            ));
    }
}

#[test]
fn speech_portraits_fit_the_bezel_without_stretching_or_moving_regular_faces() {
    let regular = [32., 32., 160.5, 168.];
    assert_eq!(portrait_rect(regular), regular);
    // Tall horn and wide glow, respectively, from the original portrait frames.
    for source @ [_, _, width, height] in [[32., -0.5, 160.5, 200.5], [0., 29.5, 220., 170.5]] {
        let [x, y, w, h] = portrait_rect(source);
        assert!(x >= 32. && x + w <= 208. && y >= 32.);
        assert!((y + h - 200.).abs() < 0.001);
        assert!((w / width - h / height).abs() < 1e-6);
    }
}

#[derive(Component)]
pub(super) struct Body(f32);

pub(super) fn text_block() -> Node {
    Node {
        width: percent(100.),
        flex_shrink: 0.,
        ..default()
    }
}

#[derive(Component)]
pub(super) struct Thumb;

/// Long terminal entries can span several panels. Scroll the shaped text,
/// including blank lines and translated key prompts, in logical UI units.
pub(super) fn scroll(
    capture: Res<crate::input::UiCapture>,
    guests: Query<(), With<crate::client::GuestView>>,
    mut events: MessageReader<WindowEvent>,
    mut body: Query<(
        &Body,
        &ComputedNode,
        &InheritedVisibility,
        &mut ScrollPosition,
    )>,
    mut thumb: Query<(&mut Node, &mut Visibility), With<Thumb>>,
) {
    if capture.console {
        events.clear();
        return;
    }
    let (Ok((line, area, shown, mut position)), Ok((mut bar, mut visible))) =
        (body.single_mut(), thumb.single_mut())
    else {
        events.clear();
        return;
    };
    let height = area.size().y;
    let content = area.content_size().y;
    if height <= 0. || content <= height + 1. || !shown.get() {
        visible.set_if_neq(Visibility::Hidden);
        events.clear();
        return;
    }
    let scale = area.inverse_scale_factor();
    let limit = (content - height) * scale;
    let mut offset = position.0.y;
    for (event, id) in events.read_with_id() {
        if let WindowEvent::MouseWheel(wheel) = event
            && !guests.contains(wheel.window)
            && !capture.consumed(id.id)
        {
            let step = match wheel.unit {
                MouseScrollUnit::Line => line.0 * 3.,
                MouseScrollUnit::Pixel => scale,
            };
            offset = (offset - wheel.y * step).clamp(0., limit);
        }
    }
    if position.0.y != offset {
        position.0.y = offset;
    }
    let top = percent(100. * offset / (content * scale));
    let height = percent(100. * height / content);
    if bar.top != top || bar.height != height {
        bar.top = top;
        bar.height = height;
    }
    visible.set_if_neq(Visibility::Inherited);
}
