//! Binary story data. Script references stay independent of the selected language.
use crate::room::Effect;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Serialize, Deserialize)]
pub struct Programs {
    pub initial_notes: Vec<String>,
    pub scripts: BTreeMap<String, Vec<Step>>,
    pub speakers: BTreeMap<String, Speaker>,
    pub voices: BTreeMap<String, Voice>,
    pub support: BTreeMap<String, Vec<Support>>,
    pub layout: BTreeMap<String, [f32; 4]>,
}

/// The language pack owns the lines. Room placements only select their
/// bank and how often they speak without a scripted interaction.
#[derive(Clone, Serialize, Deserialize)]
pub struct Voice {
    pub bank: String,
    pub mode: VoiceMode,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceMode {
    Resident,
    Quiet,
    Bystander,
    Neighbor,
}

#[derive(Serialize, Deserialize)]
pub struct Speaker {
    pub fixed_facing: bool,
    pub behind_units: bool,
    pub topic_action: String,
    pub idle_action: Option<String>,
    pub fallback: Option<String>,
    pub conversations: Vec<Conversation>,
}

#[derive(Serialize, Deserialize)]
pub struct Conversation {
    pub script: String,
    pub important: bool,
    pub level: u32,
    pub barter: u8,
    pub armor: String,
    pub requires: Vec<String>,
    pub excludes: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Support {
    pub action: String,
    pub tier: usize,
    pub symbol: String,
    pub has_model: bool,
    pub scale: f32,
}

pub fn is_image(key: &str) -> bool {
    !matches!(key, "speech" | "description" | "imp_mouse" | "info_mouse")
}

#[derive(Serialize, Deserialize)]
pub struct Step {
    pub frames: u16,
    pub action: Action,
}

#[derive(Serialize, Deserialize)]
pub enum Action {
    Black(f32),
    Fade(f32),
    /// Each RGB row contains three multipliers and a normalized offset.
    SceneColor(Option<[[f32; 4]; 3]>),
    Hud(bool),
    Control(bool),
    Animation(Motion, bool),
    Message(String, bool),
    Line(String, usize),
    Dialog(String),
    LandLevel(String, u32),
    GoodMusic(String),
    Scene(Option<SceneClip>),
    Endgame,
    ReadEnding,
    Wait,
    Command(StoryCommand),
}

/// The packer emits the same command consumed by the simulation.
#[derive(bevy::prelude::Message, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StoryCommand {
    PowerOn,
    PowerOff,
    Quake(u8),
    Pull(String),
    Alicorn(bool),
    Armor(String),
    SetActive(String, bool),
    Unlock(String),
    SetOpen(String, bool),
    MoveToEnd(String),
    Quest(String),
    Music(String, Option<std::num::NonZeroU16>),
    Perk(String),
    Stage(String, u8),
    ShowStage(String, u8),
    Trigger(String, String),
    Take(String, i32),
    Reward(String, i32),
    Xp(u32),
    Refill,
    UpLand,
    Pip(u8, u8),
    Note(String),
    Passed,
    OpenLand(String),
    GoToLand {
        id: String,
        quick: bool,
        encounter: Option<String>,
        passed: bool,
    },
    Sign(String, bool),
    Actor(String, ActorAction),
    Group(String, GroupAction),
    TimedEffect(String, u16),
    RemoveEffect(String),
    GoTo([i32; 2]),
    Turn(i8),
    Apply(Effect),
    Tame(String),
}

impl Step {
    pub(crate) fn destination(&self) -> Option<&str> {
        match &self.action {
            Action::Command(StoryCommand::GoToLand { id, .. }) => Some(id),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scene {
    Thunder1,
    Thunder2,
    Thunder3,
    Endgame,
    GameOver,
}

impl Scene {
    #[cfg(feature = "client")]
    pub(crate) fn track(self) -> &'static str {
        match self {
            Self::Thunder1 => "scene/thunder1/",
            Self::Thunder2 => "scene/thunder2/",
            Self::Thunder3 => "scene/thunder3/",
            Self::Endgame => "scene/endgame/",
            Self::GameOver => "scene/gameover/",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneClip {
    pub scene: Scene,
    pub frame: u16,
    pub stop: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupAction {
    Activate,
    Close,
    Open,
    Red,
    Green,
    Swap,
    Platform(crate::room::Motion),
    ToggleArea,
    Unlock,
    Hack,
}

impl GroupAction {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "activate" => Self::Activate,
            "open" => Self::Open,
            "close" => Self::Close,
            "swap" => Self::Swap,
            "move" => Self::Platform(crate::room::Motion::Start),
            "pop" => Self::Platform(crate::room::Motion::Toggle),
            "onoff" => Self::ToggleArea,
            "unlock" => Self::Unlock,
            "hack" => Self::Hack,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActorAction {
    Fly([i32; 2]),
    Show,
    Ai(String),
    SetProgress(u16),
    Say(String),
    Turn(i8),
    Material(bool),
    Remove,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Motion {
    Die,
    Res,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Texts {
    pub lines: BTreeMap<String, Vec<Line>>,
    pub mouse: BTreeMap<String, String>,
    pub notes: BTreeMap<String, (u8, String)>,
}

#[derive(Serialize, Deserialize)]
pub struct Line {
    pub portrait: String,
    pub append: bool,
    pub info: bool,
    pub parts: Box<[Part]>,
    pub unfiltered: Option<Box<[Part]>>,
}

impl Line {
    pub fn reading(&self, filter: bool) -> &[Part] {
        if !filter && let Some(parts) = &self.unfiltered {
            return parts;
        }
        &self.parts
    }
}

#[derive(Serialize, Deserialize)]
pub enum Part {
    Text(String),
    Highlight(String),
    Binding(String),
    Name,
}
