//! GUI.setItems and setOtstup. The slot survives when the panel times out.
use super::{HudArt, Label, Language, PipDisplay, UiFont, rect};
use crate::{
    inventory::{
        Inventory,
        quick::{QuickItems, QuickSlot},
    },
    pip::FitLine,
    pip_data::{Align, PipData},
    vector::Artwork,
};
use bevy::prelude::*;

#[derive(Component)]
pub(super) struct Panel;

#[derive(Default, PartialEq)]
pub(super) struct Layout {
    item: Option<(usize, u32)>,
    pet: bool,
}

pub(super) fn label_node(art: &HudArt, offset: f32) -> Node {
    let [x, y, w, h] = art.0["quick_name"];
    rect(x + 2., y + 2. + offset, w - 4., h - 4.)
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Display<'w> {
    clock: Res<'w, Time<Real>>,
    data: Res<'w, PipData>,
    items: Res<'w, QuickItems>,
    language: Res<'w, Language>,
    art: Res<'w, HudArt>,
    server: Res<'w, Artwork>,
    font: Res<'w, UiFont>,
}

pub(super) fn draw(
    mut commands: Commands,
    actor: Single<(&Inventory, &QuickSlot)>,
    hud: PipDisplay,
    ui: Display,
    mut previous: Local<Layout>,
    panels: Query<Entity, With<Panel>>,
    mut labels: Query<(&Label, &mut Node)>,
) {
    let (bag, slot) = *actor;
    let item = slot.visible(ui.clock.elapsed_secs_f64()).and_then(|index| {
        let count = bag.quantity(slot.selected(&ui.items)?);
        (count > 0 && hud.visible()).then_some((index, count))
    });
    let layout = Layout {
        item,
        pet: hud.pet_visible(),
    };
    if *previous == layout && !ui.language.is_changed() {
        return;
    }
    // The pet row stays occupied during recovery, even without a body.
    let offset = if layout.pet { 30. } else { 0. };
    if previous.pet != layout.pet || previous.item.is_some() != item.is_some() {
        let top = ui.art.0["quick_status"][1] + 2. + offset;
        for (label, mut node) in &mut labels {
            if matches!(label, Label::Status(_)) {
                node.top = px(if item.is_some() { top + 35. } else { top });
            }
        }
    }
    *previous = layout;
    for panel in panels {
        commands.entity(panel).despawn();
    }
    let Some((index, count)) = item else {
        return;
    };
    let item = &ui.data.quick_items[index];
    let name = &ui.language.0[&format!("item/{}", item.id)].0;
    let [x, y, w, h] = ui.art.0[&format!("quick_item/{}", item.id)];
    commands.spawn((
        Panel,
        rect(x, y + offset, w, h),
        ImageNode {
            image_mode: bevy::ui::widget::NodeImageMode::Stretch,
            ..ImageNode::new(ui.server.load(&item.art))
        },
    ));
    commands.spawn((
        Panel,
        label_node(&ui.art, offset),
        Text::new(format!("{name} ({count})")),
        TextLayout::default().with_no_wrap(),
        FitLine::new(Align::Left),
        UiFont::DENSE,
        ui.font.text(16.),
        TextColor(Color::srgb_u8(0, 255, 153)),
        crate::client::InkOutline,
    ));
}
