//! One in-game warning at a time. Workers never wait on the UI.
use super::UiFont;
use crate::{
    options::GameOptions,
    play::{Focus, save::recovery},
    room::Language,
};
use bevy::{
    log::{
        BoxedLayer,
        tracing::{
            Event, Level,
            field::{Field, Visit},
        },
        tracing_subscriber::{Layer, Registry, layer::Context},
    },
    prelude::*,
};
use std::sync::{Mutex, mpsc};

struct Report {
    panel: mpsc::SyncSender<String>,
    recovery: mpsc::Sender<(&'static str, String)>,
}
struct MessageText(String);
impl Visit for MessageText {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Layer<Registry> for Report {
    fn on_event(&self, event: &Event, _: Context<Registry>) {
        let meta = event.metadata();
        if *meta.level() == Level::ERROR
            || (*meta.level() == Level::WARN && meta.target().starts_with("rust_remains"))
        {
            let mut text = MessageText(String::new());
            event.record(&mut text);
            if matches!(meta.target(), recovery::REPAIR | recovery::TRAVEL) {
                let key = if meta.target() == recovery::TRAVEL {
                    "info/travelFailed"
                } else {
                    "info/saveRecovery"
                };
                let _ = self.recovery.send((key, text.0.clone()));
            }
            let _ = self
                .panel
                .try_send(format!("{}  {}\n{}", meta.level(), meta.target(), text.0));
        }
    }
}

#[derive(Resource)]
struct Reports(Mutex<mpsc::Receiver<String>>);

pub(super) fn capture(app: &mut App) -> Option<BoxedLayer> {
    let (tx, rx) = mpsc::sync_channel(16);
    // A burst of repairs must not displace the final travel failure.
    let (recovery, pending) = mpsc::channel::<(&'static str, String)>();
    let pending = Mutex::new(pending);
    app.insert_resource(Reports(Mutex::new(rx)))
        .add_systems(Update, show)
        // A world transition replaces Focus. Publish once after its commands.
        .add_systems(Last, move |mut commands: Commands| {
            let pending = pending.lock().unwrap();
            let mut messages = pending.try_iter().peekable();
            if messages.peek().is_none() {
                return;
            }
            let mut details = String::new();
            let mut key = "info/saveRecovery";
            for (kind, line) in messages {
                if kind == "info/travelFailed" {
                    key = kind;
                }
                details.push_str(&line);
                details.push('\n');
            }
            commands.queue(move |world: &mut World| {
                recovery::log(world, &details);
                if let Ok(mut focus) = world
                    .query_filtered::<&mut Focus, Without<crate::RemotePlayer>>()
                    .single_mut(world)
                {
                    focus.notify(key);
                }
            });
        });
    Some(Box::new(Report {
        panel: tx,
        recovery,
    }))
}

#[derive(Default)]
struct Panel {
    visible: Option<Entity>,
    last: String,
}

fn show(
    mut commands: Commands,
    mut panel: Local<Panel>,
    reports: Res<Reports>,
    options: Res<GameOptions>,
    keys: Res<ButtonInput<KeyCode>>,
    font: Res<UiFont>,
    lang: Res<Language>,
    #[cfg(target_os = "linux")] mut clipboard: ResMut<Clipboard>,
) {
    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let reports = reports.0.lock().unwrap();
    if !options.show_errors || ctrl && keys.just_pressed(KeyCode::Delete) {
        if let Some(entity) = panel.visible.take() {
            commands.entity(entity).despawn();
        }
        reports.try_iter().for_each(drop);
        if !options.show_errors {
            panel.last.clear();
        }
        return;
    }
    if panel.visible.is_some() {
        #[cfg(any(windows, target_os = "linux"))]
        if ctrl && keys.just_pressed(KeyCode::Insert) {
            #[cfg(windows)]
            let _ = clipboard_win::set_clipboard_string(&panel.last);
            #[cfg(target_os = "linux")]
            if let Err(error) = clipboard.set_text(panel.last.as_str()) {
                warn!("Cannot copy diagnostic report: {error}");
            }
        }
        return;
    }
    let Some(next) = reports.try_iter().find(|s| s != &panel.last) else {
        return;
    };
    panel.last = next;
    let hint = lang.0.get("info_pip/err_show").map_or("", |(s, _)| s);
    let text = format!(
        "{}\n\n{hint}",
        panel.last.chars().take(420).collect::<String>()
    );
    panel.visible = Some(
        commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: px(12.),
                    right: px(12.),
                    width: px(460.),
                    padding: UiRect::all(px(12.)),
                    ..default()
                },
                GlobalZIndex(1000),
                BackgroundColor(Color::srgba(0.01, 0.05, 0.035, 0.95)),
                Text::new(text),
                font.console(15.),
                TextColor(Color::srgb_u8(255, 219, 134)),
            ))
            .id(),
    );
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn recovery_reaches_the_new_focus_once_even_with_the_debug_panel_disabled() {
    use bevy::log::{tracing::subscriber, tracing_subscriber::layer::SubscriberExt};

    // No save Storage is installed, so this exercises the client path without
    // opening the user's recovery log.
    let mut app = App::new();
    #[cfg(target_os = "linux")]
    app.add_plugins(ClipboardPlugin);
    app.init_resource::<GameOptions>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<Language>()
        .init_resource::<bevy::text::FontAtlasSet>()
        .init_resource::<Assets<Font>>();
    app.world_mut().spawn(Focus::default());
    UiFont::install(&mut app).unwrap();
    let _subscription =
        subscriber::set_default(Registry::default().with(capture(&mut app).unwrap()));
    let world = app.world_mut();
    assert!(!world.resource::<GameOptions>().show_errors);

    recovery::warn(format_args!("first repair"));
    recovery::warn(format_args!("second repair"));
    world.run_schedule(Update);
    assert!(crate::local::<Focus>(world).notices.is_empty());
    *crate::local_mut::<Focus>(world) = Focus::default();
    world.run_schedule(Last);
    let notices = &crate::local::<Focus>(world).notices;
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].key, "info/saveRecovery");

    for n in 0..80 {
        recovery::warn(format_args!("before failed travel {n}"));
    }
    recovery::travel_failed(format_args!("invalid destination"));
    recovery::warn(format_args!("after failed travel"));
    world.run_schedule(Update);
    world.run_schedule(Last);
    world.run_schedule(Last);
    let notices = &crate::local::<Focus>(world).notices;
    assert_eq!(notices.len(), 2);
    assert_eq!(notices[1].key, "info/travelFailed");
}
