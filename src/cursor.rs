//! Window-local cursors from Grafon.createCursors. Winit drives movement
//! directly, including between frames. The game never moves or grabs the mouse.
use crate::{
    motor::Player,
    pip::Menu,
    play::{Focus, Health, Journey, Prop, Vitals},
    room::Room,
    story::StoryState,
    vector::Artwork,
};
use bevy::{
    prelude::*,
    window::{
        CursorIcon, CursorOptions, CursorSystems, CustomCursor, CustomCursorImage, PrimaryWindow,
    },
};
use std::collections::BTreeMap;

pub struct CursorPlugin;

impl Plugin for CursorPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Last,
            update
                .before(CursorSystems::Update)
                .run_if(resource_exists::<Artwork>)
                .run_if(any_with_component::<PrimaryWindow>),
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Arrow,
    Target,
    Combat,
    Action,
}

impl Shape {
    // Each row contains the square arrow followed by three equal odd-sized
    // crosshairs. Their logical hotspots at 100% are (0,0) and (13,13).
    fn region(self, size: UVec2) -> (URect, (u16, u16)) {
        let arrow = size.y;
        let side = (size.x - arrow) / 3;
        let index = match self {
            Self::Arrow => return (URect::new(0, 0, arrow, arrow), (0, 0)),
            Self::Target => 0,
            Self::Combat => 1,
            Self::Action => 2,
        };
        let x = arrow + side * index;
        let center = (side / 2) as u16;
        (URect::new(x, 0, x + side, side), (center, center))
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct Context<'w, 's> {
    menu: Res<'w, Menu>,
    story: Res<'w, StoryState>,
    clock: Res<'w, Time<Virtual>>,
    focus: Res<'w, Focus>,
    journey: Res<'w, Journey>,
    room: Res<'w, Room>,
    species: Res<'w, crate::creature::CreatureData>,
    actor: Query<'w, 's, &'static Vitals, With<Player>>,
    senses: Query<'w, 's, &'static crate::creature::Senses>,
    charges: Query<'w, 's, (&'static crate::play::toss::Toss, Option<&'static Health>)>,
    objects: Query<
        'w,
        's,
        (
            &'static Prop,
            Option<&'static Health>,
            Option<&'static crate::creature::Brain>,
            Option<&'static crate::creature::Turret>,
        ),
    >,
}

impl Context<'_, '_> {
    fn shape(&self) -> Shape {
        if self.menu.open
            || self.clock.is_paused()
            || self.story.input_blocked()
            || self.story.pose().is_some()
            || !self.actor.single().is_ok_and(|v| v.health > 0.)
        {
            return Shape::Arrow;
        }
        // World.cur overrides every in-world shape during combat.
        if self.journey.in_battle() {
            return Shape::Combat;
        }
        let focus = &self.focus;
        if focus.carried.is_some()
            || focus.working.is_some()
            || focus.selected.is_some() && focus.can_use
        {
            return Shape::Action;
        }
        let Some(entity) = focus.selected else {
            return Shape::Target;
        };
        let warning = if let Ok((prop, hp, brain, turret)) = self.objects.get(entity) {
            let provoked = brain.is_some_and(|b| b.hostility.player())
                || turret.is_some_and(|t| t.hostility.player());
            let pacified = self.senses.single().is_ok_and(|s| s.pacifies(provoked));
            self.species
                .target_warning(&self.room.objects[prop.0], hp, pacified)
        } else {
            self.charges
                .get(entity)
                .is_ok_and(|(charge, hp)| charge.dangerous(hp))
        };
        if warning {
            Shape::Combat
        } else {
            Shape::Target
        }
    }
}

struct Installed {
    window: Entity,
    shape: Shape,
    percent: u32,
    previous: Option<CursorIcon>,
    icon: CursorIcon,
}

#[derive(Default)]
struct State {
    images: BTreeMap<u32, Handle<Image>>,
    installed: Option<Installed>,
}

type MainWindow<'w, 's> = Single<
    'w,
    's,
    (
        Entity,
        &'static Window,
        &'static CursorOptions,
        Option<&'static CursorIcon>,
    ),
    With<PrimaryWindow>,
>;

fn update(
    mut commands: Commands,
    window: MainWindow,
    context: Context,
    prefs: Res<crate::options::GameOptions>,
    server: Res<Artwork>,
    images: Res<Assets<Image>>,
    mut state: Local<State>,
) {
    let (entity, window, options, current) = *window;
    if prefs.system_cursor
        || !window.visible
        || !window.focused
        || !options.visible
        || window.cursor_position().is_none()
    {
        if let Some(active) = state.installed.take()
            && active.window == entity
            && current == Some(&active.icon)
        {
            if let Some(icon) = active.previous {
                commands.entity(entity).insert(icon);
            } else {
                commands.entity(entity).remove::<CursorIcon>();
            }
        }
        return;
    }
    // The native backend accepts physical pixels. Keep cursor size independent
    // of camera zoom and refresh the sheet only on a monitor scale change.
    let percent = (window.scale_factor() * 4.).round().clamp(4., 20.) as u32 * 25;
    let shape = context.shape();
    if let Some(active) = &state.installed
        && active.window == entity
        && (current != Some(&active.icon) || (active.shape == shape && active.percent == percent))
    {
        // Leave a later override alone until the next window entry.
        return;
    }
    let handle = state
        .images
        .entry(percent)
        .or_insert_with(|| server.pixels(&format!("cursors/{percent}")));
    let Some(image) = images.get(&*handle) else {
        return;
    };
    let (rect, hotspot) = shape.region(image.size());
    let icon = CursorIcon::Custom(CustomCursor::Image(CustomCursorImage {
        handle: handle.clone(),
        rect: Some(rect),
        hotspot,
        ..default()
    }));
    if current == Some(&icon) {
        return;
    }
    if let Some(active) = &mut state.installed
        && active.window == entity
    {
        active.shape = shape;
        active.percent = percent;
        active.icon = icon.clone();
    } else {
        state.installed = Some(Installed {
            window: entity,
            shape,
            percent,
            previous: current.cloned(),
            icon: icon.clone(),
        });
    }
    commands.entity(entity).insert(icon);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_hotspots_and_scaled_centers_match_the_pixel_under_the_pointer() {
        let original = uvec2(32 + 27 * 3, 32);
        assert_eq!(
            Shape::Arrow.region(original),
            (URect::new(0, 0, 32, 32), (0, 0))
        );
        for (i, shape) in [Shape::Target, Shape::Combat, Shape::Action]
            .into_iter()
            .enumerate()
        {
            let (rect, hotspot) = shape.region(original);
            assert_eq!(rect.min.x, 32 + i as u32 * 27);
            assert_eq!(hotspot, (13, 13));
            let (rect, hotspot) = shape.region(uvec2(48 + 41 * 3, 48));
            assert_eq!(rect.size(), UVec2::splat(41));
            assert_eq!(hotspot, (20, 20));
        }
    }
}
