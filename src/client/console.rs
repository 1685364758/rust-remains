//! A developer prompt. The existing menu input pass owns pause and key capture.
mod commands;
use super::UiFont;
use crate::{
    play::debug::{self, ResetRoom},
    room::Language,
};
use bevy::{prelude::*, window::WindowEvent};
use std::collections::VecDeque;

const COMMANDS: &[&str] = &[
    "ap",
    "caps",
    "clear",
    "combat_mana",
    "enemies",
    "help",
    "hp",
    "kill",
    "level",
    "mana",
    "perk",
    "rad",
    "recover",
    "refill",
    "room",
    "rooms",
    "skill",
    "tp",
    "vision",
    "xp",
];
const LINES: usize = 128;
const FONT: f32 = 15.;
const ROW: f32 = 18.;
const INSET: f32 = 10.;

fn panel_height(height: f32) -> f32 {
    let rows = ((height * 0.75 - INSET) / ROW).round().max(1.);
    rows * ROW + INSET
}

#[derive(Resource, Default)]
pub(crate) struct Console {
    pub(crate) open: bool,
    line: String,
    caret: usize,
    blink: f32,
    history: VecDeque<String>,
    recall: Option<usize>,
    draft: String,
    completion: Option<Completion>,
    pending: Vec<String>,
    output: VecDeque<String>,
}

struct Completion {
    choices: Vec<String>,
    index: usize,
}

#[derive(Message)]
pub(crate) struct Notice(pub(crate) &'static str);

#[derive(Component)]
struct Prompt;

#[derive(Component)]
struct PromptText;

pub(super) fn install(app: &mut App) {
    debug::install(app);
    app.add_message::<Notice>()
        .add_systems(Startup, setup)
        .add_systems(PreUpdate, execute)
        .add_systems(Update, display);
}

pub(crate) fn toggle(event: &WindowEvent) -> bool {
    matches!(event, WindowEvent::KeyboardInput(k) if k.key_code == KeyCode::Backquote && k.state.is_pressed() && !k.repeat)
}

impl Console {
    fn advance_caret(&mut self, seconds: f32) -> bool {
        let visible = self.blink < 0.5;
        self.blink = (self.blink + seconds).fract();
        visible != (self.blink < 0.5)
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
        self.completion = None;
        self.recall = None;
        self.line.clear();
        self.caret = 0;
    }

    pub(crate) fn read(&mut self, event: &WindowEvent) {
        let WindowEvent::KeyboardInput(k) = event else {
            return;
        };
        if !k.state.is_pressed() {
            return;
        }
        self.blink = 0.;
        if toggle(event) {
            if self.open {
                self.close();
            } else {
                self.open = true;
            }
            return;
        }
        if !self.open {
            return;
        }
        if k.key_code != KeyCode::Tab {
            self.completion = None;
        }
        match k.key_code {
            KeyCode::Escape => self.close(),
            KeyCode::Tab if !k.repeat => self.complete(),
            KeyCode::ArrowUp | KeyCode::ArrowDown => self.recall(k.key_code == KeyCode::ArrowUp),
            KeyCode::ArrowLeft => self.caret = self.caret.saturating_sub(1),
            KeyCode::ArrowRight => self.caret = (self.caret + 1).min(self.line.len()),
            KeyCode::Home => self.caret = 0,
            KeyCode::End => self.caret = self.line.len(),
            KeyCode::Backspace if self.caret > 0 => {
                self.caret -= 1;
                self.line.remove(self.caret);
            }
            KeyCode::Delete if self.caret < self.line.len() => {
                self.line.remove(self.caret);
            }
            KeyCode::Enter | KeyCode::NumpadEnter if !k.repeat => {
                let cmd = self.line.trim().to_ascii_lowercase();
                if !cmd.is_empty() {
                    if self.history.back() != Some(&cmd) {
                        if self.history.len() == 32 {
                            self.history.pop_front();
                        }
                        self.history.push_back(cmd.clone());
                    }
                    self.pending.push(cmd);
                }
                self.line.clear();
                self.recall = None;
                self.caret = 0;
            }
            _ => {
                // The grammar is ASCII, so the byte cursor is also a character index.
                for c in k.text.as_deref().unwrap_or("").chars() {
                    if self.line.len() < 96
                        && (c.is_ascii_graphic() || c == ' ')
                        && !matches!(c, '`' | '~')
                    {
                        self.line.insert(self.caret, c.to_ascii_lowercase());
                        self.caret += 1;
                    }
                }
            }
        }
    }

    fn recall(&mut self, up: bool) {
        if self.history.is_empty() {
            return;
        }
        let index = self.recall.unwrap_or(self.history.len());
        if self.recall.is_none() {
            self.draft.clone_from(&self.line);
        }
        let index = if up {
            index.saturating_sub(1)
        } else {
            index + 1
        };
        self.recall = (index < self.history.len()).then_some(index);
        self.line
            .clone_from(self.history.get(index).unwrap_or(&self.draft));
        self.caret = self.line.len();
    }

    fn complete(&mut self) {
        if let Some(tab) = &mut self.completion {
            tab.index = (tab.index + 1) % tab.choices.len();
        } else {
            let prefix = self.line.trim_start();
            let (name, partial) = prefix.split_once(' ').unwrap_or(("", prefix));
            let words: &[&str] = match name {
                "" => COMMANDS,
                "room" => &["info", "reset"],
                "hp" | "mana" | "combat_mana" | "ap" | "rad" => &["max"],
                "kill" => &["nearest", "all"],
                "rooms" => &["phoenix"],
                "vision" => &["on", "off"],
                "tp" => &[
                    "cursor",
                    "spawn",
                    "checkpoint",
                    "room ",
                    "debug_quests",
                    "camp",
                ],
                _ => return,
            };
            let choices: Vec<_> = words
                .iter()
                .filter(|s| s.starts_with(partial.trim_start()))
                .map(|s| {
                    if name.is_empty() {
                        format!("{s} ")
                    } else {
                        format!("{name} {s}")
                    }
                })
                .collect();
            if choices.is_empty() {
                return;
            }
            self.completion = Some(Completion { choices, index: 0 });
        }
        let tab = self.completion.as_ref().unwrap();
        self.line.clone_from(&tab.choices[tab.index]);
        self.caret = self.line.len();
        if tab.choices.len() == 1 {
            self.completion = None;
        }
    }

    fn print(&mut self, text: &str) {
        for line in text.lines() {
            if self.output.len() == LINES {
                self.output.pop_front();
            }
            self.output.push_back(
                line.chars()
                    .map(|c| {
                        if c.is_ascii_graphic() || c == ' ' {
                            c
                        } else {
                            '?'
                        }
                    })
                    .collect(),
            );
        }
    }
}

fn execute(
    mut console: ResMut<Console>,
    mut actions: commands::Actions,
    mut reset: MessageWriter<ResetRoom>,
    language: Res<Language>,
) {
    if console.pending.is_empty() {
        return;
    }
    for line in std::mem::take(&mut console.pending) {
        console.print(&format!("> {line}"));
        match line.as_str() {
            "clear" => console.output.clear(),
            "help" => console.print(&language.0["console/help"].0.replace('|', "\n")),
            "room reset" => {
                reset.write(ResetRoom);
            }
            _ => match actions.run(&line) {
                Ok(reply) | Err(reply) => console.print(&reply),
            },
        }
    }
}

fn setup(mut commands: Commands, font: Res<UiFont>) {
    commands.spawn((
        Prompt,
        GlobalZIndex(2000),
        Node {
            position_type: PositionType::Absolute,
            width: percent(100.),
            overflow: Overflow::clip(),
            ..default()
        },
        Visibility::Hidden,
        BackgroundColor(Color::srgba(0.005, 0.038, 0.021, 0.85)),
        children![(
            PromptText,
            Node {
                position_type: PositionType::Absolute,
                left: px(14.),
                right: px(14.),
                bottom: px(INSET),
                ..default()
            },
            Text::default(),
            font.prompt(FONT),
            bevy::text::LineHeight::RelativeToFont(ROW / FONT),
            TextColor(Color::srgb_u8(108, 247, 146)),
        )],
    ));
}

fn display(
    time: Res<Time<Real>>,
    mut console: ResMut<Console>,
    mut notices: MessageReader<Notice>,
    language: Res<Language>,
    window: Single<&Window, With<bevy::window::PrimaryWindow>>,
    scale: Res<UiScale>,
    mut panel: Single<(&mut Node, &mut Visibility), With<Prompt>>,
    mut text: Single<&mut Text, With<PromptText>>,
) {
    for Notice(key) in notices.read() {
        console.print(&language.0[*key].0);
    }
    let (node, visibility) = &mut *panel;
    if console.open {
        let height = px(panel_height(window.height() / scale.0));
        if node.height != height {
            node.height = height;
        }
    }
    let blinked = console.open
        && console
            .bypass_change_detection()
            .advance_caret(time.delta_secs());
    if !console.is_changed() && !blinked {
        return;
    }
    visibility.set_if_neq(if console.open {
        Visibility::Visible
    } else {
        Visibility::Hidden
    });
    if console.open {
        let mut buffer = String::new();
        for line in &console.output {
            buffer.push_str(line);
            buffer.push('\n');
        }
        buffer.push_str("> ");
        buffer.push_str(&console.line[..console.caret]);
        buffer.push(if console.blink < 0.5 { '_' } else { ' ' });
        buffer.push_str(&console.line[console.caret..]);
        if let Some(tab) = &console.completion {
            buffer.push('\n');
            buffer.push_str(&tab.choices.join("  "));
        }
        if text.0 != buffer {
            text.0 = buffer;
        }
    }
}

#[test]
fn caret_blinks_twice_per_second() {
    let mut console = Console::default();
    assert!(!console.advance_caret(0.25));
    assert!(console.advance_caret(0.25));
    assert!(console.blink >= 0.5);
    assert!(console.advance_caret(0.5));
    assert!(console.blink < 0.5);
}

#[test]
fn prompt_height_fits_whole_rows() {
    for height in [600., 720., 768., 900., 1080., 1440., 2160.] {
        let panel = panel_height(height);
        assert_eq!((panel - INSET) % ROW, 0.);
        assert!((panel - height * 0.75).abs() <= ROW / 2.);
    }
}

#[test]
fn completion_cycles_then_recalls_the_unfinished_line() {
    let mut prompt = Console {
        line: "ro".into(),
        ..default()
    };
    prompt.complete();
    assert_eq!(prompt.line, "room ");
    prompt.complete();
    assert_eq!(prompt.line, "rooms ");
    let mut prompt = Console {
        line: "room ".into(),
        ..default()
    };
    prompt.complete();
    assert_eq!(prompt.line, "room info");
    prompt.complete();
    assert_eq!(prompt.line, "room reset");
    prompt.history.push_back("hp max".into());
    prompt.recall(true);
    assert_eq!(prompt.line, "hp max");
    prompt.recall(false);
    assert_eq!(prompt.line, "room reset");
    let mut tp = Console {
        line: "tp ch".into(),
        ..default()
    };
    tp.complete();
    assert_eq!(tp.line, "tp checkpoint");
    let mut kill = Console {
        line: "kill a".into(),
        ..default()
    };
    kill.complete();
    assert_eq!(kill.line, "kill all");
}
