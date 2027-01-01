//! GUI.setItems and setOtstup. The slot survives when the panel times out.
use super::{
    HudArt, Language, PipDisplay, PlayerView, UiFont, ViewOf, Vitals, rect, spawn_readout,
};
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

#[derive(Component, Default, PartialEq)]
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
    cameras: Query<&PlayerView>,
    players: Query<(&Inventory, &QuickSlot, &Vitals)>,
    hud: PipDisplay,
    ui: Display,
    panels: Query<(Entity, &ViewOf), With<Panel>>,
    mut labels: Query<(&ViewOf, &mut Layout, &mut Node)>,
) {
    for (view, mut previous, mut node) in &mut labels {
        let actors = cameras.get(view.0).unwrap();
        let Ok((bag, slot, stats)) = players.get(actors.owner) else {
            continue;
        };
        let visible = hud.visible(actors.seat, stats);
        let item = slot.visible(ui.clock.elapsed_secs_f64()).and_then(|index| {
            let count = bag.quantity(slot.selected(&ui.items)?);
            (count > 0 && visible).then_some((index, count))
        });
        let layout = Layout {
            item,
            pet: visible && stats.pets.selected.is_some(),
        };
        if *previous == layout && !ui.language.is_changed() {
            continue;
        }
        // The pet row stays occupied during recovery, even without a body.
        let offset = if layout.pet { 30. } else { 0. };
        if previous.pet != layout.pet || previous.item.is_some() != item.is_some() {
            let top = ui.art.0["quick_status"][1] + 2. + offset;
            node.top = px(if item.is_some() { top + 35. } else { top });
        }
        *previous = layout;
        for (panel, owner) in &panels {
            if owner.0 == view.0 {
                commands.entity(panel).despawn();
            }
        }
        let Some((index, count)) = item else {
            continue;
        };
        let item = &ui.data.quick_items[index];
        let name = &ui.language.0[&format!("item/{}", item.id)].0;
        let [x, y, w, h] = ui.art.0[&format!("quick_item/{}", item.id)];
        spawn_readout(
            &mut commands,
            view.0,
            (
                Panel,
                rect(x, y + offset, w, h),
                ImageNode {
                    image_mode: bevy::ui::widget::NodeImageMode::Stretch,
                    ..ImageNode::new(ui.server.load(&item.art))
                },
            ),
        );
        spawn_readout(
            &mut commands,
            view.0,
            (
                Panel,
                label_node(&ui.art, offset),
                Text::new(format!("{name} ({count})")),
                TextLayout::default().with_no_wrap(),
                FitLine::new(Align::Left),
                UiFont::DENSE,
                ui.font.text(16.),
                TextColor(Color::srgb_u8(0, 255, 153)),
                crate::client::InkOutline,
            ),
        );
    }
}
