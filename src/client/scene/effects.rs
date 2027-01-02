//! Fixed steps rotate the simulation queues independently of display frames.
//! Keep the display queues with their World, just like the readers in its schedules.
use crate::{
    breakable::{DoorBreak, TileImpact},
    creature::{
        Burst, GhoulWave, HitFx, Ripple,
        view::{ElectricArc, Flash, Fleck, Metal, StatusParticle, SummonBurst},
    },
    hud::SpeakerLine,
    motor::MotionEvent,
    play::{
        Bubble, CombatNumber, CriticalHealth, Freed, ItemTaken, LevelUp, PlayerEmission,
        RemoteUnlock, RoomVisit, TrapEffect, coop, save::Loaded,
    },
    pulse::PulseFx,
    story::StoryCommand,
};
use bevy::{ecs::message::MessageCursor, prelude::*};

struct Queue<T: Message> {
    source: MessageCursor<T>,
    display: Messages<T>,
}

impl<T: Message> Default for Queue<T> {
    fn default() -> Self {
        Self {
            source: default(),
            display: default(),
        }
    }
}

impl<T: Message + Clone> Queue<T> {
    fn collect(&mut self, world: &World, restart: bool) {
        let messages = world.resource::<Messages<T>>();
        if restart {
            // A previous visit or an unseen step can still occupy the older
            // buffer. Clear keeps the sequence numbers used by MessageReader.
            self.display.clear();
            self.source = messages.get_cursor_current();
            self.display
                .write_batch(messages.iter_current_update_messages().cloned());
        } else if !messages.is_empty() {
            self.display
                .write_batch(self.source.read(messages).cloned());
        }
    }

    fn swap(&mut self, world: &mut World) {
        std::mem::swap(
            &mut self.display,
            world
                .resource_mut::<Messages<T>>()
                .bypass_change_detection(),
        );
    }

    fn restore(&mut self, world: &mut World, mut added: MessageCursor<T>) {
        self.swap(world);
        // UI actions can also publish gameplay messages, e.g. a purchase.
        // Forward only these new writes and skip them on the next collection.
        if !added.is_empty(&self.display) {
            let mut messages = world.resource_mut::<Messages<T>>();
            messages.write_batch(added.read(&self.display).cloned());
            self.source = messages.get_cursor_current();
        }
        self.display.update();
    }
}

macro_rules! effects {
    ($($name:ident: $ty:ty),+ $(,)?) => {
        #[derive(Resource, Default)]
        pub(super) struct Effects {
            last: Option<(RoomVisit, u64)>,
            $($name: Queue<$ty>,)+
        }

        impl Effects {
            pub(super) fn collect(&mut self, world: &mut World) {
                let now = (*world.resource::<RoomVisit>(), coop::tick(world));
                let restart = self.last.replace(now).is_none_or(|(visit, tick)| {
                    visit != now.0 || now.1 > tick + 1
                });
                $(self.$name.collect(world, restart);)+
            }

            pub(super) fn show(&mut self, world: &mut World, draw: impl FnOnce(&mut World)) {
                // Pick up input feedback even on a frame with no fixed step.
                self.collect(world);
                $(
                    let $name = self.$name.display.get_cursor_current();
                    self.$name.swap(world);
                )+
                draw(world);
                $(self.$name.restore(world, $name);)+
            }
        }
    };
}

effects! {
    bursts: Burst,
    hits: HitFx,
    arcs: ElectricArc,
    flashes: Flash,
    flecks: Fleck,
    metal: Metal,
    statuses: StatusParticle,
    summons: SummonBurst,
    ripples: Ripple,
    waves: GhoulWave,
    bubbles: Bubble,
    emissions: PlayerEmission,
    unlocks: RemoteUnlock,
    traps: TrapEffect,
    doors: DoorBreak,
    tiles: TileImpact,
    motion: MotionEvent,
    pulses: PulseFx,
    levels: LevelUp,
    critical: CriticalHealth,
    numbers: CombatNumber,
    pickups: ItemTaken,
    freed: Freed,
    speech: SpeakerLine,
    story: StoryCommand,
    panels: crate::pip::OpenPanel,
    trades: crate::pip::OpenTrade,
    runes: crate::pip::OpenReturnRune,
    quests: crate::play::QuestUpdate,
    loaded: Loaded,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> World {
        let mut app = App::new();
        app.add_plugins((crate::play::PlayPlugin, crate::creature::CreaturePlugin))
            .init_resource::<RoomVisit>()
            .init_resource::<coop::Session>();
        crate::pip::shortcut::install(&mut app);
        std::mem::take(app.world_mut())
    }

    fn flashes(mut messages: MessageReader<Flash>) -> Vec<f32> {
        messages.read().map(|f| f.1.x).collect()
    }

    #[test]
    fn display_reads_every_fixed_step_once_and_drops_the_previous_visit() {
        let mut room = room();
        let mut effects = Effects::default();
        for steps in [0, 1, 4, 8, 0] {
            for i in 0..steps {
                room.resource_mut::<Messages<Flash>>().update();
                room.write_message(Flash("blast", Vec2::X * i as f32));
                effects.collect(&mut room);
            }
            effects.show(&mut room, |world| {
                let seen = world.run_system_cached(flashes).unwrap();
                assert!(seen.into_iter().eq((0..steps).map(|i| i as f32)));
            });
        }
        room.write_message(Flash("blast", Vec2::X));
        effects.collect(&mut room);
        room.resource_mut::<Messages<Flash>>().update();
        room.resource_mut::<RoomVisit>().0 += 1;
        room.write_message(Flash("blast", Vec2::X * 2.));
        effects.show(&mut room, |world| {
            assert_eq!(world.run_system_cached(flashes).unwrap(), [2.]);
        });
    }

    #[test]
    fn display_and_simulation_keep_independent_readers_for_shared_messages() {
        let mut room = room();
        let mut effects = Effects::default();
        let mut simulation = MessageCursor::<MotionEvent>::default();
        let mut display = MessageCursor::<MotionEvent>::default();
        room.write_message(MotionEvent::AirJump(Vec2::X));
        effects.collect(&mut room);
        effects.show(&mut room, |world| {
            assert_eq!(display.read(world.resource()).count(), 1);
            world.write_message(MotionEvent::AirJump(Vec2::Y));
        });
        assert_eq!(simulation.read(room.resource()).count(), 2);
        effects.show(&mut room, |world| {
            assert_eq!(display.read(world.resource()).count(), 1);
        });
        assert_eq!(simulation.read(room.resource()).count(), 0);
    }
}
