//! Window-local cursors from Grafon.createCursors. Winit drives movement
//! directly, including between frames. The game never moves or grabs the mouse.
use crate::{
    client::GuestView,
    motor::Player,
    pip::Menu,
    play::{Focus, Health, Journey, PlayerId, Prop, Vitals},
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
    journey: Res<'w, Journey>,
    room: Res<'w, Room>,
    species: Res<'w, crate::creature::CreatureData>,
    players: Query<
        'w,
        's,
        (
            &'static PlayerId,
            &'static Vitals,
            &'static Focus,
            &'static crate::play::sats::Sats,
            Option<&'static crate::play::coop::Client>,
            Option<&'static crate::creature::Senses>,
        ),
        With<Player>,
    >,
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
    fn shape(&self, id: PlayerId) -> Shape {
        let Some((_, stats, focus, sats, client, senses)) =
            self.players.iter().find(|(owner, ..)| **owner == id)
        else {
            return Shape::Arrow;
        };
        if self.clock.is_paused()
            || self
                .story
                .for_actor(id)
                .is_some_and(|s| self.menu.open || s.input_blocked() || s.pose().is_some())
            || client.is_some_and(crate::play::coop::Client::inspecting)
            || sats.planning()
            || stats.health <= 0.
        {
            return Shape::Arrow;
        }
        // World.cur overrides every in-world shape during combat.
        if self.journey.in_combat(id) {
            return Shape::Combat;
        }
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
            let pacified = senses.is_some_and(|senses| {
                let provoked = brain.is_some_and(|b| b.hostility.player(id))
                    || turret.is_some_and(|t| t.hostility.player(id));
                senses.pacifies(provoked)
            });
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

#[derive(Component)]
struct Installed {
    shape: Shape,
    percent: u32,
    previous: Option<CursorIcon>,
    icon: CursorIcon,
}

type Windows<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Window,
        &'static CursorOptions,
        Option<&'static CursorIcon>,
        Option<&'static GuestView>,
        Option<&'static Installed>,
    ),
    Or<(With<PrimaryWindow>, With<GuestView>)>,
>;

fn update(
    mut commands: Commands,
    windows: Windows,
    context: Context,
    prefs: Res<crate::options::GameOptions>,
    server: Res<Artwork>,
    images: Res<Assets<Image>>,
    mut sheets: Local<BTreeMap<u32, Handle<Image>>>,
) {
    for (entity, window, options, current, guest, installed) in &windows {
        if prefs.system_cursor
            || !window.visible
            || !window.focused
            || !options.visible
            || window.cursor_position().is_none()
        {
            if let Some(active) = installed {
                let mut target = commands.entity(entity);
                target.remove::<Installed>();
                if current == Some(&active.icon) {
                    if let Some(icon) = &active.previous {
                        target.insert(icon.clone());
                    } else {
                        target.remove::<CursorIcon>();
                    }
                }
            }
            continue;
        }
        // The native backend accepts physical pixels. Keep cursor size independent
        // of camera zoom and refresh the sheet only on a monitor scale change.
        let percent = (window.scale_factor() * 4.).round().clamp(4., 20.) as u32 * 25;
        let shape = context.shape(GuestView::seat(guest));
        if let Some(active) = installed
            && (current != Some(&active.icon)
                || (active.shape == shape && active.percent == percent))
        {
            // Leave a later override alone until the next window entry.
            continue;
        }
        let handle = sheets
            .entry(percent)
            .or_insert_with(|| server.pixels(&format!("cursors/{percent}")));
        let Some(image) = images.get(&*handle) else {
            continue;
        };
        let (rect, hotspot) = shape.region(image.size());
        let icon = CursorIcon::Custom(CustomCursor::Image(CustomCursorImage {
            handle: handle.clone(),
            rect: Some(rect),
            hotspot,
            ..default()
        }));
        if current == Some(&icon) {
            continue;
        }
        let previous = installed.map_or_else(|| current.cloned(), |active| active.previous.clone());
        commands.entity(entity).insert((
            Installed {
                shape,
                percent,
                previous,
                icon: icon.clone(),
            },
            icon,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_follow_each_players_grip_and_life_state() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.init_resource::<Menu>();
        world.init_resource::<Time<Virtual>>();
        world.init_resource::<StoryState>();
        world.init_resource::<Journey>();
        world.init_resource::<crate::creature::CreatureData>();
        world.insert_resource(Room::test_grid(8, 5));
        let host = world
            .spawn((Player::new(Vec2::ZERO), Vitals::new(default())))
            .id();
        let guest = world
            .spawn((PlayerId(1), Player::new(Vec2::X), Vitals::new(default())))
            .id();
        world.get_mut::<Focus>(guest).unwrap().carried = Some(Entity::PLACEHOLDER);
        let cursors = |context: Context| [PlayerId::HOST, PlayerId(1)].map(|id| context.shape(id));
        assert_eq!(
            world.run_system_once(cursors).unwrap(),
            [Shape::Target, Shape::Action]
        );
        world.get_mut::<Vitals>(host).unwrap().health = 0.;
        assert_eq!(
            world.run_system_once(cursors).unwrap(),
            [Shape::Arrow, Shape::Action]
        );
    }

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
