//! A window keeps its page, input history and system cursors. The inventory
//! itself stays on the actor, including during trades and crafting.
use super::*;
use crate::play::coop::Client;
use bevy::ecs::message::MessageCursor;
use std::mem;

impl Menu {
    pub(crate) fn open_for(&self, seat: PlayerId) -> bool {
        (self.open && self.owner == seat) || self.panels[0] & (1 << seat.0) != 0
    }

    pub(crate) fn covers_for(&self, seat: PlayerId) -> bool {
        (self.covers_gameplay_hud() && self.owner == seat) || self.panels[1] & (1 << seat.0) != 0
    }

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

    fn exchange(&mut self, world: &mut World, actor: Entity) {
        mem::swap(
            &mut *world.resource_mut::<Messages<WindowEvent>>(),
            &mut self.events,
        );
        mem::swap(&mut *world.resource_mut::<UiCapture>(), &mut self.capture);
        mem::swap(&mut *world.resource_mut::<Menu>(), &mut self.menu);
        world.resource_scope(|world, mut bindings: Mut<Bindings>| {
            world.resource_scope(|world, mut options: Mut<crate::options::GameOptions>| {
                let mut client = world.get_mut::<Client>(actor).unwrap();
                let client = client.bypass_change_detection();
                mem::swap(bindings.bypass_change_detection(), &mut client.bindings);
                mem::swap(
                    &mut options.bypass_change_detection().pickups,
                    &mut client.pickups,
                );
            });
        });
    }

    pub(crate) fn update(
        &mut self,
        world: &mut World,
        window: Entity,
        events: &mut Vec<WindowEvent>,
        audible: bool,
    ) -> bool {
        let owner = self.menu.owner;
        let mut actor = None;
        // Scope the existing single-operator UI to its actor, history and
        // input. No campaign ownership or gameplay component changes hands.
        let mut others = smallvec::SmallVec::<[Entity; 5]>::new();
        for (id, &seat) in world.query::<(Entity, &PlayerId)>().iter(world) {
            if seat == owner {
                actor = Some(id);
            } else {
                others.push(id);
            }
        }
        let Some(actor) = actor else { return false };
        for id in world.query_filtered::<Entity, With<Window>>().iter(world) {
            if id != window {
                others.push(id);
            }
        }
        for &id in &others {
            world.entity_mut(id).insert(OtherOperator);
        }
        let mut quiet = Messages::<Cue>::default();
        if !audible {
            mem::swap(&mut *world.resource_mut::<Messages<Cue>>(), &mut quiet);
        }
        self.events.update();
        let fresh = self.events.get_cursor_current();
        self.events.write_batch(events.drain(..));
        self.exchange(world, actor);
        self.systems.run(world);
        self.exchange(world, actor);
        if !audible {
            mem::swap(&mut *world.resource_mut::<Messages<Cue>>(), &mut quiet);
        }
        self.story_input(world, fresh);
        for id in others {
            world.entity_mut(id).remove::<OtherOperator>();
        }
        let mut client = world.get_mut::<Client>(actor).unwrap();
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
        options::{GameOptions, PickupRule},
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
    coop::with_player(room, coop::GUEST, |room, actor| {
        let mut window = PipBuck::new(coop::GUEST, Entity::PLACEHOLDER);
        window.exchange(room, actor);
        options::Toggle::Pickup(rule).toggle(&mut room.resource_mut::<GameOptions>());
        window.exchange(room, actor);
    })
    .unwrap();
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
