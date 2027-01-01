//! The title owns the window while gameplay time is paused. A load is committed
//! by the save system before this resource (and its input capture) disappears.
use super::{FlashFill, UiFont};
use crate::{
    content::{LANGUAGES, Pack},
    pip::Menu,
    pip_data::TitleData,
    play::save::{NewGame, Opening, SaveTarget, Slot, Start},
    room::{Appearance, Language},
    vector::Artwork,
};
use bevy::{
    prelude::*,
    window::{PrimaryWindow, WindowEvent},
};
use std::{
    io,
    path::{Path, PathBuf},
};

mod background;
mod draw;
mod editor;
pub(crate) use draw::PortraitView;
pub(crate) use editor::{Control, Editor};
mod glow;
mod input;
mod loading;
mod name;

#[derive(Resource)]
pub(crate) struct Files {
    directory: PathBuf,
    pub(crate) language: String,
}

pub fn enable_title(app: &mut App, directory: &Path, lang: &str) -> io::Result<()> {
    let layout: TitleData = Pack::game(directory)?.decode("title")?;
    let title = Title::new(app.world().resource::<Language>());
    app.insert_resource(layout)
        .init_resource::<crate::play::save::LoadScreen>()
        .add_systems(Update, loading::update)
        .insert_resource(Files {
            directory: directory.into(),
            language: lang.into(),
        })
        .insert_resource(title)
        .insert_resource(Opening::title())
        .add_systems(
            First,
            input::read
                .after(crate::pip::PipInput)
                .before(bevy::time::TimeSystems),
        )
        .add_systems(
            Update,
            (background::draw, draw::refresh, draw::story_mouse).chain(),
        )
        .add_systems(
            PostUpdate,
            glow::update
                .after(bevy::ui::UiSystems::PostLayout)
                .before(bevy::asset::AssetEventSystems)
                .run_if(any_with_component::<glow::Glow>),
        );
    background::install(app);
    Ok(())
}

/// Exercise the real title handoff and initial gameplay schedules without
/// injecting input events or running a playthrough.
pub fn check_startup(
    app: &mut App,
    started: web_time::Instant,
    skip_tutorial: bool,
    debug_save: bool,
) {
    let mut frames = 0;
    let mut committed = false;
    let coop = app.is_plugin_added::<crate::play::coop::CoopPlugin>();
    let mut ready = false;
    // Only the command-line probe pays for the image census.
    let mark = move |phase: &str, images: &Assets<Image>| {
        let bytes: usize = images
            .iter()
            .filter_map(|(_, image)| image.data.as_ref())
            .map(Vec::len)
            .sum();
        eprintln!(
            "{phase} at {:?}, CPU image buffers {bytes} bytes",
            started.elapsed()
        );
    };
    app.add_systems(
        Last,
        move |title: Option<ResMut<Title>>,
              mut menu: ResMut<Menu>,
              language: Res<Language>,
              art: Res<super::RoomArt>,
              images: Res<Assets<Image>>,
              room: Res<crate::room::Room>,
              fixed: Res<Time<Fixed>>,
              mut exit: MessageWriter<AppExit>| {
            if !committed && title.is_none() {
                mark("session committed", &images);
                committed = true;
            }
            let room_ready = !art.pending && art.name == room.name;
            if committed && !ready && room_ready {
                mark("room layers ready", &images);
                ready = true;
            }
            if let Some(mut title) = title {
                if frames == 0 {
                    mark("first title update", &images);
                }
                if let Some(id) = title.error {
                    panic!("startup failed: {id}");
                }
                match frames {
                    1 if debug_save => {
                        let path = std::env::current_exe()
                            .unwrap()
                            .with_file_name("debug.rrsav");
                        title.queue(Start::Load(SaveTarget::File(path)));
                    }
                    _ if debug_save => {}
                    1 => {
                        title.choose(Target::New, false, &mut menu, &language);
                    }
                    2 => {
                        title.game.options[0] = skip_tutorial;
                        title.choose(Target::Confirm, false, &mut menu, &language);
                    }
                    3 if title.page == Page::Prologue => {
                        title.choose(Target::Confirm, false, &mut menu, &language);
                    }
                    _ => {}
                }
                frames += 1;
            } else if room_ready && fixed.elapsed_secs() >= 0.5 {
                let expected = if coop {
                    "random_plant"
                } else if skip_tutorial || debug_save {
                    crate::play::Journey::HOME
                } else {
                    "begin"
                };
                assert_eq!(room.region, expected);
                eprintln!(
                    "Session ready in {}/{} after {} fixed steps",
                    room.region,
                    room.name,
                    fixed.elapsed().as_nanos() / fixed.timestep().as_nanos()
                );
                mark("probe complete", &images);
                exit.write(AppExit::Success);
            }
        },
    );
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Page {
    #[default]
    Home,
    Prologue,
    New,
    Appearance,
    Load,
    Hardcore,
    About,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Target {
    #[default]
    Outside,
    Load,
    New,
    Options,
    About,
    Advice,
    Language(&'static str),
    Link(usize),
    Back,
    Confirm,
    File,
    Slot(usize),
    Difficulty(u8),
    Option(usize),
    EditName,
    Appearance,
    Edit(Control),
    Scroll,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stage {
    // Authored UI coordinates -> logical window pixels.
    scale: f32,
    offset: Vec2,
    width: f32,
    height: f32,
}

impl Stage {
    fn fit(size: Vec2) -> Self {
        let scale = crate::hud::fit_scale(size, vec2(1280., 800.)).max(f32::EPSILON);
        let height = (size.y / scale).clamp(800., 1080.);
        let width = (size.x / scale).clamp(1280., 1920.);
        Self {
            scale,
            width,
            height,
            offset: (size - vec2(width, height) * scale) * 0.5,
        }
    }
    // MainMenu.setMenuSize anchors entire clips, including portrait transforms.
    // The mirror inside the Pip-Buck uses an unshifted 1280 x 800 stage.
    fn dialog_offset(self) -> Vec2 {
        vec2((self.width - 1280.) * 0.5, self.height - 800.)
    }
    fn origin(self, key: &str) -> Vec2 {
        let extra = vec2(self.width - 1280., self.height - 800.);
        if key == "lang" {
            extra
        } else if key.starts_with("dial") && !key.starts_with("dialAbout") {
            self.dialog_offset()
        } else if key.starts_with("link") || matches!(key, "adv" | "version") {
            Vec2::Y * extra.y
        } else {
            Vec2::ZERO
        }
    }
    fn point(self, pos: Vec2) -> Vec2 {
        (pos - self.offset) / self.scale
    }
    fn area(self, key: &str, [x, y, w, h]: [f32; 4]) -> Rect {
        let min = vec2(x, y) + self.origin(key);
        Rect::from_corners(min, min + vec2(w, h))
    }
    fn node(self, rect: Rect) -> Node {
        // hud::scale already sets the global UI scale.
        let start = self.offset + self.scale * rect.min;
        let size = self.scale * rect.size();
        Node {
            position_type: PositionType::Absolute,
            left: px(start.x),
            top: px(start.y),
            width: px(size.x),
            height: px(size.y),
            ..default()
        }
    }
    fn ui(self, window: &Window) -> Self {
        let ratio = crate::hud::scale_factor(window.size()).max(f32::EPSILON);
        Self {
            scale: self.scale / ratio,
            offset: self.offset / ratio,
            ..self
        }
    }
}

#[derive(Resource)]
pub(crate) struct Title {
    page: Page,
    game: NewGame,
    editor: Editor,
    name: name::Edit,
    advice: usize,
    tips: Vec<usize>,
    help: Target,
    hover: Target,
    pressed: Option<(Target, MouseButton)>,
    cursor: Option<Vec2>,
    preview: Option<usize>,
    scroll: f32,
    scroll_limit: f32,
    hits: Vec<(Rect, Target)>,
    fills: std::collections::HashMap<(&'static str, bool), Handle<FlashFill>>,
    changed: bool,
    stage: Option<Stage>,
    pending: Option<(Start, f32)>,
    error: Option<&'static str>,
}

impl Title {
    pub(crate) fn report(&mut self, key: &'static str) {
        self.error = Some(key);
        self.changed = true;
    }

    pub(crate) fn new(lang: &Language) -> Self {
        Self {
            page: default(),
            game: NewGame {
                name: tr(lang, "unit/littlepip").into(),
                ..default()
            },
            editor: default(),
            name: default(),
            advice: 0,
            tips: advice_ids(lang),
            help: Target::Difficulty(2),
            hover: default(),
            pressed: None,
            cursor: None,
            preview: None,
            scroll: 0.,
            scroll_limit: 0.,
            hits: vec![],
            fills: default(),
            changed: true,
            stage: None,
            pending: None,
            error: None,
        }
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.name = default();
        self.error = None;
        self.preview = None;
        self.scroll = 0.;
        self.pressed = None;
        self.hover = Target::Outside;
        self.hits.clear();
        self.changed = true;
    }

    fn queue(&mut self, command: Start) {
        self.name = default();
        self.error = None;
        self.pending = Some((command, 3. / crate::room::REFERENCE_HZ));
        self.changed = true;
    }
}

fn tr<'a>(language: &'a Language, key: &str) -> &'a str {
    language.0.get(key).map_or("", |(s, _)| s)
}
fn advice_ids(language: &Language) -> Vec<usize> {
    // Localizations can retire a tip without renumbering the remaining source keys.
    let mut ids: Vec<_> = language
        .0
        .iter()
        .filter(|(_, (text, _))| !text.is_empty())
        .filter_map(|(key, _)| key.strip_prefix("advice/")?.parse::<usize>().ok())
        .collect();
    ids.sort_unstable();
    ids
}

#[cfg(test)]
#[path = "../../tests/unit/client/title.rs"]
mod tests;
