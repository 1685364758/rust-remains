//! A window keeps its page, input history and system cursors. The inventory
//! itself stays on the actor, including during trades and crafting.
use super::*;
use crate::{
    options::{GameOptions, PickupFilter},
    play::coop::Client,
};
use bevy::ecs::message::MessageCursor;
use std::mem;

impl Menu {
    pub(crate) fn clear_views(&mut self) {
        self.panels = [0; 2];
    }
}

pub(crate) struct PipBuck {
    menu: Menu,
    events: Messages<WindowEvent>,
    capture: UiCapture,
    systems: Schedule,
}

impl PipBuck {
    pub(crate) fn new(owner: PlayerId, camera: Entity) -> Self {
        let mut systems = Schedule::default();
        crate::serial_executor(&mut systems);
        menu_systems(&mut systems);
        systems
            .add_systems(
                (scripted_page, process, work::rewards)
                    .chain()
                    .before(view::draw)
                    .before(selector::draw),
            )
            .add_systems(scroll::measure.after(scroll::sync));
        Self {
            menu: Menu {
                camera: Some(camera),
                owner,
                tab: 1,
                ..default()
            },
            systems,
            capture: default(),
            events: default(),
        }
    }

    // The campaign sees only unhandled input from its owner. Never look up
    // a shell window's entity number in the simulation world.
    fn story_input(&self, world: &mut World, mut fresh: MessageCursor<WindowEvent>) {
        if self.menu.owner == PlayerId::HOST {
            world.write_message_batch(
                fresh.read_with_id(&self.events).filter_map(|(event, id)| {
                    (!self.capture.consumed(id.id)).then(|| event.clone())
                }),
            );
        }
    }

    fn exchange(&mut self, world: &mut World, pickups: &mut PickupFilter) {
        mem::swap(
            &mut *world.resource_mut::<Messages<WindowEvent>>(),
            &mut self.events,
        );
        mem::swap(&mut *world.resource_mut::<UiCapture>(), &mut self.capture);
        mem::swap(&mut *world.resource_mut::<Menu>(), &mut self.menu);
        // Menu systems see this window's pickup rules. Borrowing them must
        // not mark the shared profile as edited each frame.
        mem::swap(
            &mut world
                .resource_mut::<GameOptions>()
                .bypass_change_detection()
                .pickups,
            pickups,
        );
    }

    pub(crate) fn update(
        &mut self,
        world: &mut World,
        window: Entity,
        events: &mut Vec<WindowEvent>,
        audible: bool,
    ) -> bool {
        let owner = self.menu.owner;
        let Some(actor) = world.resource::<crate::play::coop::Session>().entity(owner) else {
            return false;
        };
        self.menu.actor = Some(actor);
        self.menu.window = Some(window);
        let mut quiet = Messages::<Cue>::default();
        if !audible {
            mem::swap(&mut *world.resource_mut::<Messages<Cue>>(), &mut quiet);
        }
        self.events.update();
        let fresh = self.events.get_cursor_current();
        self.events.write_batch(events.drain(..));
        let mut pickups = world.get::<Client>(actor).unwrap().pickups;
        self.exchange(world, &mut pickups);
        self.systems.run(world);
        self.exchange(world, &mut pickups);
        if !audible {
            mem::swap(&mut *world.resource_mut::<Messages<Cue>>(), &mut quiet);
        }
        self.story_input(world, fresh);
        let mut client = world.get_mut::<Client>(actor).unwrap();
        client.pickups = pickups;
        client.menu(self.menu.open || self.capture.modal);
        let panel = &mut world.resource_mut::<Menu>().panels;
        if self.menu.open {
            panel[0] |= 1 << owner.0;
        }
        if self.menu.covers_gameplay_hud() {
            panel[1] |= 1 << owner.0;
        }
        mem::take(&mut self.menu.toggle_fullscreen)
    }
}

#[test]
fn guest_pickup_filter_reaches_only_their_input_stream() {
    use crate::{
        options::PickupRule,
        play::{Loadout, RoomVisit, coop},
    };
    let mut sim = App::new();
    let mut data = PipData::default();
    data.entries.entry(Kind::Item).or_default();
    sim.add_plugins(coop::local_players(2))
        .insert_resource(data)
        .insert_resource(Catalog::fixture(&[
            ("pip", Role::Outfit),
            ("potion_rat", Role::Stack),
        ]))
        .insert_resource(Room::test_grid(12, 8))
        .init_resource::<Loadout>()
        .init_resource::<Journey>()
        .init_resource::<RoomVisit>()
        .init_resource::<Bindings>()
        .init_resource::<GameOptions>()
        .init_resource::<UiCapture>()
        .init_resource::<Menu>()
        .add_message::<WindowEvent>();
    let room = sim.world_mut();
    room.spawn((
        Player::new(vec2(5., 3.)),
        Inventory::default(),
        Vitals::new(default()),
    ));
    room.run_schedule(Startup);
    room.run_schedule(PostStartup);
    let rule = PickupRule::AmmoAll;
    let mut pip = PipBuck::new(coop::GUEST, Entity::PLACEHOLDER);
    pip.systems = Schedule::default();
    pip.systems
        .add_systems(move |mut prefs: ResMut<GameOptions>| {
            options::Toggle::Pickup(rule).toggle(&mut prefs);
        });
    pip.update(room, Entity::PLACEHOLDER, &mut Vec::new(), true);
    assert!(room.resource::<GameOptions>().pickups.enabled(rule));
    for client in room.query::<&Client>().iter(room) {
        assert_eq!(
            client.pickups.enabled(rule),
            client.seat() == PlayerId::HOST
        );
    }
}

#[test]
fn only_unconsumed_host_clicks_can_advance_dialogue() {
    use bevy::input::{ButtonState, mouse::MouseButtonInput};
    let mut room = World::new();
    room.init_resource::<Messages<WindowEvent>>();
    for (id, open) in [
        (crate::play::coop::GUEST, false),
        (PlayerId::HOST, true),
        (PlayerId::HOST, false),
    ] {
        let mut panel = PipBuck::new(id, Entity::PLACEHOLDER);
        let fresh = panel.events.get_cursor_current();
        panel
            .events
            .write(WindowEvent::MouseButtonInput(MouseButtonInput {
                button: MouseButton::Right,
                state: ButtonState::Pressed,
                window: Entity::PLACEHOLDER,
            }));
        panel.capture.modal = open;
        panel.story_input(&mut room, fresh);
        assert_eq!(
            room.resource::<Messages<WindowEvent>>().len(),
            usize::from(id == PlayerId::HOST && !open)
        );
    }
}
