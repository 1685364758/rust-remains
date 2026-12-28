//! The quick overview shows the same injury breakpoints as the player.
//! Layers are ordered back to front. Empty frames have no draw call.
use super::{HudArt, Inventory, Label, Vitals, favorites::Overview, quick, rect};
use crate::vector::Artwork;
use bevy::prelude::*;

#[derive(Default)]
pub(super) struct Diagram {
    parts: [Option<Entity>; 7],
    shown: Option<[usize; 7]>,
    offset: f32,
}

// GUI.setOtstup moves the quick item down by a row when a pet is
// present, including during recovery. Only then can it cover the head.
fn clearance(art: &HudArt, status: bool, item: Option<&Node>) -> f32 {
    let mut offset = if status { art.0["quick_status"][2] } else { 0. };
    if let Some(item) = item
        && let (Val::Px(y), Val::Px(h)) = (item.top, item.height)
    {
        let [head_x, head_y, ..] = art.0["status/head"];
        if y + h > head_y {
            let [left, _, width, _] = art.0["quick_name"];
            offset = offset.max(left + width - head_x);
        }
    }
    offset
}

#[test]
#[ignore = "requires the compiled quick item and injury layers"]
fn pet_row_keeps_quick_item_clear_of_injury_diagram() {
    let art: HudArt = crate::content::test_game().decode("hud").unwrap();
    let normal = quick::label_node(&art, 0.);
    let with_pet = quick::label_node(&art, 30.);
    assert_eq!(clearance(&art, false, Some(&normal)), 0.);
    let [left, _, width, _] = art.0["quick_name"];
    for status in [true, false] {
        let dx = clearance(&art, status, Some(&with_pet));
        assert!(dx + art.0["status/head"][0] >= left + width);
    }
}

pub(super) fn draw(
    mut commands: Commands,
    overview: Res<Overview>,
    mut diagram: Local<Diagram>,
    actor: Single<(&Inventory, &Vitals)>,
    (art, server): (Res<HudArt>, Res<Artwork>),
    labels: Query<(&Label, &Text)>,
    items: Query<&Node, (With<quick::Panel>, With<Text>)>,
) {
    if !overview.0 {
        if diagram.shown.take().is_some() {
            for &id in diagram.parts.iter().flatten() {
                commands.entity(id).insert(Visibility::Hidden);
            }
        }
        return;
    }
    let (bag, stats) = *actor;
    let [head, torso, legs, blood, magic] = stats.injury_stages();
    let armor = bag
        .worn()
        .and_then(|id| bag.durability(id))
        .map_or(0, Vitals::damage_stage);
    let stages = [0, torso, legs, head, magic, blood, armor];
    // GUI.setMana can grow to four lines. Its second line already reaches
    // the head of the diagram, and the quick item pushes it down further.
    let beside_status = labels
        .iter()
        .any(|(role, text)| matches!(role, Label::Status(_)) && !text.0.is_empty());
    let dx = clearance(&art, beside_status, items.single().ok());
    let moved = diagram.offset != dx;
    if !moved && diagram.shown == Some(stages) {
        return;
    }
    diagram.offset = dx;
    let old = diagram.shown.replace(stages);
    let names = ["tail", "tors", "legs", "head", "magic", "blood", "armor"];
    for (i, name) in names.into_iter().enumerate() {
        if !moved && old.is_some_and(|levels| levels[i] == stages[i]) {
            continue;
        }
        let track = format!("status/{name}");
        let [u, v, w, h] = art.0[&format!("{track}/{}", stages[i] + 1)];
        if w == 0. || h == 0. {
            if let Some(id) = diagram.parts[i] {
                commands.entity(id).insert(Visibility::Hidden);
            }
            continue;
        }
        let [x, y, width, height] = art.0[&track];
        let id = *diagram.parts[i]
            .get_or_insert_with(|| commands.spawn(GlobalZIndex(10 + i as i32)).id());
        commands.entity(id).insert((
            rect(x + dx, y, width, height),
            Visibility::Inherited,
            ImageNode {
                image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                rect: Some(Rect::new(u, v, u + w, v + h)),
                ..ImageNode::new(server.load("hud/status"))
            },
        ));
    }
}
