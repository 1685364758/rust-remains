//! Track geometry is shared between drawing and the ordered input stream.
use super::*;
use crate::options::{DamageDisplay, GameOptions, PickupRule};
use crate::{
    client::UiFont,
    sound::{Channel, Mix},
};
use bevy::input::mouse::MouseButtonInput;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Toggle {
    Training,
    Dialogue,
    Favorites,
    CameraShake,
    ShowDamage,
    GroupDamage,
    TelekinesisHints,
    SystemCursor,
    FilterLanguage,
    Errors,
    Pickup(PickupRule),
}

impl Toggle {
    pub(super) fn checked(self, prefs: &GameOptions) -> bool {
        match self {
            Self::Training => prefs.training,
            Self::Dialogue => prefs.dialogue,
            Self::Favorites => prefs.show_favorites,
            Self::CameraShake => prefs.camera_shake,
            Self::ShowDamage => prefs.damage != DamageDisplay::Hidden,
            Self::GroupDamage => prefs.damage == DamageDisplay::Grouped,
            Self::TelekinesisHints => prefs.telekinesis_hints,
            Self::SystemCursor => prefs.system_cursor,
            Self::FilterLanguage => prefs.filter_language,
            Self::Errors => prefs.show_errors,
            Self::Pickup(rule) => prefs.auto_take(rule),
        }
    }

    pub(super) fn toggle(self, prefs: &mut GameOptions) {
        let value = !self.checked(prefs);
        match self {
            Self::Training => prefs.training = value,
            Self::Dialogue => prefs.dialogue = value,
            Self::Favorites => prefs.show_favorites = value,
            Self::CameraShake => prefs.camera_shake = value,
            Self::ShowDamage => {
                prefs.damage = if value {
                    DamageDisplay::Individual
                } else {
                    DamageDisplay::Hidden
                }
            }
            Self::GroupDamage if prefs.damage == DamageDisplay::Hidden => {}
            Self::GroupDamage => {
                prefs.damage = if value {
                    DamageDisplay::Grouped
                } else {
                    DamageDisplay::Individual
                }
            }
            Self::TelekinesisHints => prefs.telekinesis_hints = value,
            Self::SystemCursor => prefs.system_cursor = value,
            Self::FilterLanguage => prefs.filter_language = value,
            Self::Errors => prefs.show_errors = value,
            Self::Pickup(rule) => prefs.toggle_auto_take(rule),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Item {
    Volume(Channel),
    Check(Toggle),
    Zoom,
    Fullscreen,
    AutoTake,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ZoomPart {
    Previous,
    Label,
    Next,
}

const GENERAL: &[(Item, &str)] = &[
    (Item::Fullscreen, "fullscreen"),
    (Item::Zoom, "zoom"),
    (Item::Check(Toggle::CameraShake), "quake"),
    (Item::Volume(Channel::Effects), "opt1_1"),
    (Item::Volume(Channel::Music), "opt1_2"),
    (Item::Volume(Channel::Steps), "opt1_3"),
    (Item::Check(Toggle::Training), "help_mess"),
    (Item::Check(Toggle::Dialogue), "dial_on"),
    (Item::Check(Toggle::ShowDamage), "show_hit1"),
    (Item::Check(Toggle::GroupDamage), "show_hit2"),
    (Item::Check(Toggle::TelekinesisHints), "hint_tele"),
    (Item::Check(Toggle::SystemCursor), "sys_cur"),
    (Item::Check(Toggle::Favorites), "show_favs"),
    (Item::Check(Toggle::FilterLanguage), "mat_filter"),
    (Item::Check(Toggle::Errors), "err_show"),
    (Item::AutoTake, "autotake"),
];

pub(super) struct Row {
    pub item: Item,
    pub key: &'static str,
    pub by: Vec2,
    area: Rect,
}

impl Row {
    pub fn square(&self, side: f32) -> Rect {
        Rect::from_center_size(
            vec2(self.area.min.x + 386., self.area.center().y),
            Vec2::splat(side),
        )
    }

    pub fn zoom_arrows(&self) -> [(ZoomPart, Rect); 2] {
        let button = self.square(self.area.height());
        let offset = Vec2::X * 60.;
        [
            (
                ZoomPart::Previous,
                Rect::from_center_size(button.center() - offset, button.size()),
            ),
            (
                ZoomPart::Next,
                Rect::from_center_size(button.center() + offset, button.size()),
            ),
        ]
    }

    pub fn inspected(&self, target: Target) -> bool {
        match self.item {
            Item::Volume(channel) => target == Target::Volume(channel),
            Item::Check(option) => matches!(target, Target::Preference(t, _) if t == option),
            Item::Zoom => matches!(target, Target::Zoom(_)),
            Item::Fullscreen => target == Target::Fullscreen,
            Item::AutoTake => target == Target::Section(Section::AutoTake),
        }
    }
}

pub(super) fn rows(data: &PipData, auto_take: bool) -> impl Iterator<Item = Row> {
    let [x, y, w, h] = data.layout["save_row"];
    let count = if auto_take {
        PickupRule::ALL.len()
    } else {
        GENERAL.len()
    };
    (0..count).map(move |i| {
        let (item, key) = if auto_take {
            let rule = PickupRule::ALL[i];
            (Item::Check(Toggle::Pickup(rule)), rule.key())
        } else {
            GENERAL[i]
        };
        let by = Vec2::Y * (i as f32 * ROW_HEIGHT);
        let area = Rect::from_corners(vec2(x, y) + by, vec2(x + w, y + h) + by);
        Row {
            item,
            key,
            by,
            area,
        }
    })
}

fn track(data: &PipData) -> Rect {
    let [x, y, _, height] = data.layout["save_row"];
    // visPipOptItem.scr has a 240px channel and two 14px end caps.
    Rect::new(x + 274., y, x + 486., y + height)
}

pub(super) fn hit(data: &PipData, pos: Vec2, auto_take: bool) -> Target {
    let Some(row) = rows(data, auto_take).find(|r| r.area.contains(pos)) else {
        return Target::Outside;
    };
    match row.item {
        Item::Volume(channel) => {
            let mut rail = track(data);
            rail.min.x -= 14.;
            rail.max.x += 14.;
            if rail.contains(pos - row.by) {
                Target::Volume(channel)
            } else {
                Target::Outside
            }
        }
        // The full row offers help. Only the square changes the preference.
        Item::Check(option) => {
            Target::Preference(option, row.square(row.area.height()).contains(pos))
        }
        Item::Zoom => Target::Zoom(
            row.zoom_arrows()
                .into_iter()
                .find_map(|(part, rect)| rect.contains(pos).then_some(part))
                .unwrap_or(ZoomPart::Label),
        ),
        Item::Fullscreen => Target::Fullscreen,
        Item::AutoTake => Target::Section(Section::AutoTake),
    }
}

impl Menu {
    pub(crate) fn adjusting(&self) -> bool {
        matches!(self.pressed, Some((Target::Volume(_), MouseButton::Left)))
    }
}

impl Interaction<'_, '_> {
    pub(super) fn drag_volume(&mut self, m: &Menu, data: &PipData) {
        if let Some((Target::Volume(channel), MouseButton::Left)) = m.pressed
            && let Some(pos) = m.cursor
        {
            let track = track(data);
            let percent = ((pos.x - track.min.x) / track.width()).clamp(0., 1.);
            let value = (percent * 100.).round() as u8;
            if value != self.mix.percent(channel) {
                self.mix.set(channel, value);
            }
        }
    }

    pub(super) fn volume_click(
        &mut self,
        m: &mut Menu,
        data: &PipData,
        button: &MouseButtonInput,
    ) -> bool {
        if m.adjusting() {
            if button.button == MouseButton::Left && !button.state.is_pressed() {
                // One preview per drag, even when the pointer passed over
                // other rows. Never play the test sound on the other channels.
                if let Some((Target::Volume(Channel::Effects), _)) = m.pressed.take()
                    && self.mix.percent(Channel::Effects) > 0
                {
                    self.sound.write(Cue("mine_bip".into(), 1.));
                }
            }
            return true;
        }
        if matches!(m.hover, Target::Volume(_))
            && button.button == MouseButton::Left
            && button.state.is_pressed()
        {
            m.pressed = Some((m.hover, button.button));
            self.drag_volume(m, data);
            return true;
        }
        false
    }
}

#[derive(Component)]
pub(super) struct Reading(Channel);

pub(super) fn slider(
    parent: &mut ChildSpawnerCommands,
    stage: view::Stage,
    data: &PipData,
    font: &UiFont,
    by: Vec2,
    channel: Channel,
    color: Color,
) {
    let rail = track(data);
    let y = rail.center().y;
    let rect = |area| stage.rect(area, by);
    for (left, width) in [
        (rail.min.x - 14., 14.),
        (rail.min.x, rail.width()),
        (rail.max.x, 14.),
    ] {
        parent.spawn((
            Node {
                border: UiRect::all(px(1.)),
                ..rect([left, y - 7., width, 14.])
            },
            BorderColor::all(color),
            BackgroundColor(Color::BLACK),
        ));
    }
    parent
        .spawn((
            Reading(channel),
            Node {
                border: UiRect::all(px(1.)),
                ..rect([0., y - 7., 20., 14.])
            },
            BorderColor::all(color),
            BackgroundColor(Color::BLACK),
        ))
        .with_children(|grip| {
            for x in [5., 7., 9., 11.] {
                grip.spawn((
                    stage.rect([x, 3., 1., 6.], Vec2::ZERO),
                    BackgroundColor(color),
                ));
            }
        });
    let field = &data.fields["save_date"];
    parent.spawn((
        Reading(channel),
        rect(field.rect),
        Text::default(),
        TextLayout::justify(Justify::Right),
        font.text(stage.text_size(field.size)),
        UiFont::DENSE,
        TextColor(color),
    ));
}

// Moving the knob changes only its position and numeric label. It never
// rebuilds the Pip-Buck hierarchy, including on a high-polling-rate mouse.
pub(super) fn sync(
    mix: Res<Mix>,
    data: Res<PipData>,
    menu: Res<Menu>,
    mut readings: Query<(Ref<Reading>, &mut Node, Option<&mut Text>)>,
) {
    for (reading, mut node, text) in &mut readings {
        if !mix.is_changed() && !reading.is_added() {
            continue;
        }
        let value = mix.percent(reading.0);
        if let Some(mut text) = text {
            text.0 = value.to_string();
        } else {
            let rail = track(&data);
            let x = rail.min.x + rail.width() * f32::from(value) / 100.;
            node.left = px((x - 10.) * menu.stage.unit);
        }
    }
}

#[test]
fn zoom_arrows_are_distinct_and_the_label_only_offers_help() {
    let mut data = PipData::default();
    data.layout
        .insert("save_row".into(), [195., 172., 561., 25.]);
    let row = rows(&data, false)
        .find(|r| matches!(r.item, Item::Zoom))
        .unwrap();
    let [(_, left), (_, right)] = row.zoom_arrows();
    let center = row.square(14.).center();
    assert_eq!((left.center() + right.center()) * 0.5, center);
    for (pos, part) in [
        (left.center(), ZoomPart::Previous),
        (center, ZoomPart::Label),
        (right.center(), ZoomPart::Next),
    ] {
        let target = hit(&data, pos, false);
        assert!(target == Target::Zoom(part) && row.inspected(target));
    }
}

#[test]
#[ignore = "requires the authored Pip-Buck layout"]
fn auto_take_rows_share_the_drawn_boxes_and_skip_the_volume_tracks() {
    let data: PipData = crate::content::test_game().decode("pip").unwrap();
    let mut menu = Menu::default();
    menu.open_title_options();
    let link = rows(&data, false)
        .find(|r| matches!(r.item, Item::AutoTake))
        .unwrap();
    menu.cursor = Some(link.area.center());
    assert!(menu.hit(&data) == Target::Section(Section::AutoTake));
    menu.section = Section::AutoTake;
    assert!(menu.confirmation().is_none());
    let mut prefs = GameOptions::default();
    assert!(Toggle::GroupDamage.checked(&prefs));
    for (choice, expected) in [
        (Toggle::ShowDamage, DamageDisplay::Hidden),
        (Toggle::GroupDamage, DamageDisplay::Hidden),
        (Toggle::ShowDamage, DamageDisplay::Individual),
        (Toggle::GroupDamage, DamageDisplay::Grouped),
    ] {
        choice.toggle(&mut prefs);
        assert_eq!(prefs.damage, expected);
    }
    for (i, row) in rows(&data, true).enumerate() {
        let rule = PickupRule::ALL[i];
        let toggle = Toggle::Pickup(rule);
        assert_eq!(row.key, rule.key());
        menu.cursor = Some(row.area.center());
        assert!(menu.hit(&data) == Target::Preference(toggle, false));
        menu.cursor = Some(row.square(data.fields["save_date"].size).center());
        assert!(menu.hit(&data) == Target::Preference(toggle, true));
        toggle.toggle(&mut prefs);
        assert!(!prefs.auto_take(rule));
    }
}
