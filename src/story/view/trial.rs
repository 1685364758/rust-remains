//! Probation.showHelp reuses GUI.inform. Clicking its button replaces the
//! warning with the solution and consumes the press before dialog advance.
use super::*;
use crate::room::Room;
use bevy::window::{PrimaryWindow, WindowEvent};

#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::story) struct HelpButton<'w, 's> {
    window: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    button: Query<'w, 's, (&'static ComputedNode, &'static UiGlobalTransform), With<Help>>,
    cursor: Local<'s, Option<Vec2>>,
}

#[derive(Component)]
struct Help;

impl HelpButton<'_, '_> {
    pub(in crate::story) fn consume(
        &mut self,
        state: &mut StoryState,
        event: &WindowEvent,
    ) -> bool {
        match event {
            WindowEvent::CursorMoved(p) => *self.cursor = Some(p.position),
            WindowEvent::CursorLeft(_) | WindowEvent::KeyboardFocusLost(_) => *self.cursor = None,
            WindowEvent::MouseButtonInput(b)
                if b.button == MouseButton::Left && b.state.is_pressed() =>
            {
                if let Some(c) = state.caption.as_mut()
                    && matches!(c.wait, Wait::Trial { revealed: false })
                    && let Ok((button, transform)) = self.button.single()
                    && let Ok(window) = self.window.single()
                    && let Some(position) = self.cursor.or_else(|| window.cursor_position())
                    && button.contains_point(*transform, position * window.scale_factor())
                {
                    c.wait = Wait::Trial { revealed: true };
                    c.age = 0;
                    state.click = None;
                    state.revision += 1;
                    return true;
                }
            }
            _ => {}
        }
        false
    }
}

// Probation.showHelp uses independent map name, info and help fields.
// Res.txt returns an empty string for absent descriptions. Restrictions
// still apply when the map only has a name.
fn description(
    data: &Content,
    lang: &Language,
    keys: &Bindings,
    room: &Room,
    id: &str,
    revealed: bool,
) -> (Spans, bool) {
    let spans = |key: &str, color| data.formatted(lang, key, keys, (color, YELLOW), false);
    let mut body = spans(&format!("trial_info/{id}"), MINT);
    if !body.is_empty() {
        body.insert(0, ("\n\n".into(), MINT));
        body.push(("\n".into(), MINT));
    }
    for (show, key) in [
        (room.levit_off, "gui/restr_levit"),
        (room.port_off, "gui/restr_port"),
        (room.des_off, "gui/restr_des"),
    ] {
        if show
            && let Some((text, _)) = lang.0.get(key)
            && !text.is_empty()
        {
            let gap = if body.is_empty() { "\n\n" } else { "\n" };
            body.push((format!("{gap}{text}"), MINT));
        }
    }
    let answer = format!("trial_help/{id}");
    let has_help = lang.0.contains_key(&answer);
    if has_help {
        body.push(("\n\n".into(), MINT));
        body.extend(if revealed {
            spans(&answer, Color::srgb_u8(255, 153, 0))
        } else {
            spans("gui/need_help", MINT)
        });
    }
    (body, has_help && !revealed)
}

#[test]
fn missing_trial_description_keeps_the_room_restrictions() {
    let data = Content {
        programs: default(),
        texts: default(),
    };
    let keys = Bindings::default();
    let mut room = Room::test_grid(1, 1);
    let mut lang = Language::default();
    lang.0
        .insert("gui/restr_port".into(), ("port".into(), String::new()));
    let read = |lang: &Language, room: &Room, revealed| {
        description(&data, lang, &keys, room, "trial", revealed)
    };
    assert!(read(&lang, &room, false).0.is_empty());
    room.port_off = true;
    assert_eq!(read(&lang, &room, false).0, [("\n\nport".to_owned(), MINT)]);

    room.des_off = true;
    for (key, text, action) in [
        ("gui/restr_des", "walls", ""),
        ("gui/need_help", "help?", ""),
        ("trial_info/trial", "hold @1", "keyRun"),
        ("trial_help/trial", "[W]+[A]", ""),
    ] {
        lang.0.insert(key.into(), (text.into(), action.into()));
    }
    for revealed in [false, true] {
        let (body, button) = read(&lang, &room, revealed);
        assert_eq!(button, !revealed);
        let text: String = body.iter().map(|(s, _)| s.as_str()).collect();
        let answer = if revealed { "W+A" } else { "help?" };
        assert_eq!(text, format!("\n\nhold Shift\n\nport\nwalls\n\n{answer}"));
        let yellow: String = body
            .iter()
            .filter(|(_, c)| *c == YELLOW)
            .map(|(s, _)| s.as_str())
            .collect();
        assert_eq!(yellow, if revealed { "ShiftWA" } else { "Shift" });
    }
}

impl Canvas<'_, '_> {
    pub(super) fn trial(
        &self,
        parent: &mut ChildSpawnerCommands,
        lang: &Language,
        id: &str,
        revealed: bool,
        layout: Dialog,
    ) {
        let label = |key: &str| lang.0.get(key).map_or("", |(text, _)| text.as_str());
        let (body, show_help) = description(&self.data, lang, &self.keys, &self.room, id, revealed);
        let font = self.font.text(16. * layout.unit);
        layout.panel(parent, self, "", true, |panel| {
            layout.text(panel, |content| {
                content
                    .spawn((
                        dialog::text_block(),
                        Text::new(label(&format!("trial/{id}"))),
                        TextLayout::linebreak(LineBreak::WordOrCharacter),
                        TextFont {
                            weight: FontWeight::BOLD,
                            ..font.clone()
                        },
                        UiFont::DENSE,
                        TextColor(MINT),
                    ))
                    .with_children(|parts| spawn_spans(parts, &font, body, false));
            });
            if show_help {
                let mut node = layout.rect(self.data.rect("info_help"));
                node.border = UiRect::all(px(1.));
                node.justify_content = JustifyContent::Center;
                node.align_items = AlignItems::Center;
                panel
                    .spawn((
                        Help,
                        node,
                        self.picture("info_help"),
                        BorderColor::all(MINT),
                    ))
                    .with_child((
                        Text::new(label("gui/help")),
                        self.font.text(20. * layout.unit),
                        UiFont::DENSE,
                        TextColor(MINT),
                    ));
            }
        });
    }
}
