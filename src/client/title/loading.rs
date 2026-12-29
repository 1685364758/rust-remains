use super::*;
use crate::{
    client::RoomArt,
    pip_data::PipData,
    play::{Journey, save::LoadScreen},
    story::StoryState,
};
use std::time::Duration;

pub(super) fn update(
    mut commands: Commands,
    mut screen: ResMut<LoadScreen>,
    mut shown: Local<Option<(Entity, Duration)>>,
    time: Res<Time<Real>>,
    title: Option<Res<Title>>,
    menu: Res<Menu>,
    journey: Res<Journey>,
    story: Res<StoryState>,
    room: Res<RoomArt>,
    server: Res<AssetServer>,
    (data, art, font, language): (Res<PipData>, Res<Artwork>, Res<UiFont>, Res<Language>),
) {
    let requested = match &title {
        Some(t) => t.pending.is_some() && t.page != Page::Prologue,
        None => {
            menu.saves.as_ref().is_some_and(|s| s.loading())
                || (journey.travel.is_some() && story.departed())
        }
    };
    #[cfg(target_arch = "wasm32")]
    let arriving = room.entering && title.is_none() && (room.pending || shown.is_some());
    #[cfg(not(target_arch = "wasm32"))]
    let arriving = false;
    if requested || arriving {
        let (_, since) = shown.get_or_insert_with(|| {
            (
                draw(&mut commands, &data, &art, &font, &language),
                time.elapsed(),
            )
        });
        screen.ready = requested && time.elapsed() - *since >= Duration::from_millis(100);
    } else if let Some((root, _)) = *shown {
        screen.ready = false;
        if title.is_some() || !room.pending || server.load_state(room.active.id()).is_failed() {
            commands.entity(root).despawn();
            *shown = None;
        }
    }
}

pub(super) fn draw(
    commands: &mut Commands,
    data: &PipData,
    art: &Artwork,
    font: &UiFont,
    lang: &Language,
) -> Entity {
    // The loading reel and the PipBuck illustrations share a 200px stage.
    // Some frames extend outside it. Keep their authored registration point.
    let mut root = commands.spawn((
        GlobalZIndex(500),
        Node {
            position_type: PositionType::Absolute,
            width: percent(100.),
            height: percent(100.),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        },
        BackgroundColor(Color::BLACK),
    ));
    root.with_children(|parent| {
        let frames = data
            .layout
            .iter()
            .filter(|(key, rect)| key.starts_with("skill_") && rect[3] >= 200.);
        if let Some((key, &[x, y, w, h])) = fastrand::choice(frames.collect::<Vec<_>>()) {
            let [cx, cy, ..] = data.layout["skill_tele"];
            parent.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(50.),
                    top: percent(50.),
                    margin: UiRect::left(px(x - cx - 100.)).with_top(px(y - cy - 110.)),
                    width: px(w),
                    height: px(h),
                    ..default()
                },
                ImageNode::new(art.load(format!("pip/{key}"))),
            ));
        }
        parent.spawn((
            Node {
                top: px(114.),
                ..default()
            },
            Text::new(tr(lang, "gui/loading")),
            font.text(28.),
            TextColor(Color::srgb_u8(0, 255, 153)),
        ));
    });
    root.id()
}
