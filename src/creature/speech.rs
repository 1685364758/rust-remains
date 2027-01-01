//! Unit.replic. Dialogue reacts to perception and orders without feeding
//! information back into combat or sharing the player's speech cooldown.
use super::*;
use crate::{hud::SpeakerLine, play::Focus};

pub(super) fn install(app: &mut App) {
    app.add_message::<SpeakerLine>().add_systems(
        FixedPostUpdate,
        speak
            .after(Decisions)
            .in_set(CreatureStep)
            .run_if(any_with_component::<Speaker>),
    );
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Situation {
    #[default]
    Calm,
    Heard,
    Reacting,
    Attack,
    Search,
    Dodge,
    Lifted,
    SeesLift,
}

#[derive(Component)]
pub(super) struct Speaker {
    previous: Situation,
    confirmed: bool,
    health: f32,
    delay: f32,
}

impl Speaker {
    pub(super) fn new(health: f32) -> Self {
        Self {
            previous: Situation::Calm,
            confirmed: false,
            health,
            delay: fastrand::f32() * 100. - 50.,
        }
    }

    fn observe(&self, brain: &Brain, lifted: bool) -> Situation {
        if lifted {
            Situation::Lifted
        } else if brain.combat.watching_lift() {
            Situation::SeesLift
        } else if brain.combat.escaping() {
            Situation::Dodge
        } else if brain.combat.reacting() {
            Situation::Reacting
        } else if brain.tracking {
            Situation::Attack
        } else if brain.memory == 0 {
            Situation::Calm
        } else if self.confirmed {
            Situation::Search
        } else {
            Situation::Heard
        }
    }

    fn transition(&mut self, current: Situation, healthy: bool) -> Option<&'static str> {
        use Situation::*;
        let previous = std::mem::replace(&mut self.previous, current);
        if matches!(current, Reacting | Attack) {
            self.confirmed = true;
        }
        let confirmed = self.confirmed;
        if current == Calm {
            self.confirmed = false;
        }
        if current == Dodge && previous != Dodge {
            self.delay -= 20.;
        }
        if self.delay > 0. {
            return None;
        }
        match current {
            Lifted => Some("levit"),
            Dodge if current != previous => Some("grenade"),
            Attack => Some("attack"),
            SeesLift => Some("tele"),
            Heard if current != previous => Some("ear"),
            Search => Some("find"),
            Calm if confirmed => Some("vse"),
            Calm if previous == Heard && fastrand::bool() => {
                Some(if healthy { "nope" } else { "dont" })
            }
            _ => None,
        }
    }
}

type Voices<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Prop,
        &'static Brain,
        &'static Health,
        &'static mut Speaker,
        Has<Remains>,
    ),
>;

fn speak(
    mut voices: Voices,
    time: Res<Time<Fixed>>,
    room: Res<Room>,
    data: Res<CreatureData>,
    players: Query<&Focus>,
    population: Res<opponents::Population>,
    mut lines: MessageWriter<SpeakerLine>,
) {
    // Population.tick has already consumed this tick's reference frame.
    // Between decisions only damage can interrupt an active line.
    let decision = population.phase < time.delta_secs() * REFERENCE_HZ;
    for (entity, prop, brain, hp, mut speaker, corpse) in &mut voices {
        if !decision && hp.0 == speaker.health {
            continue;
        }
        let obj = &room.objects[prop.0];
        if !obj.enabled || speaker.health <= 0. {
            continue;
        }
        let hurt = hp.0 < speaker.health;
        speaker.health = hp.0;
        speaker.delay -= f32::from(decision);
        let stats = &data.entries[&obj.id].stats;
        let Some(bank) = stats.speech.as_deref() else {
            continue;
        };
        let line = if !hp.alive() {
            (corpse && (speaker.delay <= 0. || fastrand::bool())).then_some("die")
        } else if hurt && fastrand::bool() && (speaker.delay <= 0. || fastrand::f32() < 0.05) {
            Some("dam")
        } else if !decision {
            None
        } else {
            let current = speaker.observe(brain, players.iter().any(|p| p.carried == Some(entity)));
            speaker
                .transition(current, hp.0 >= obj.full_health())
                .or_else(|| {
                    if current != Situation::Calm || brain.quiet || speaker.delay > 0. {
                        return None;
                    }
                    let speaks = if stats.raider() {
                        fastrand::f32() < 0.001
                    } else {
                        brain.decision % 30 == 1 && fastrand::f32() < 0.02
                    };
                    speaks.then_some("neutral")
                })
        };
        let Some(mut key) = line else { continue };
        // UnitRaider substitutes a warning for its two special weapon variants.
        if key == "attack" && fastrand::f32() < 0.3 {
            key = match stats.id.as_str() {
                "raider8" => "fire",
                "raider9" => "expl",
                _ => key,
            };
        }
        speaker.delay = if key == "attack" {
            50. + fastrand::f32() * 100.
        } else {
            110. + fastrand::f32() * 150.
        };
        lines.write(SpeakerLine(entity, format!("{bank}/{key}").into()));
    }
}

#[test]
fn guard_speech_distinguishes_hearing_reaction_and_loss_of_contact() {
    use Situation::*;
    let mut voice = Speaker::new(100.);
    voice.delay = 0.;
    assert_eq!(voice.transition(Heard, true), Some("ear"));
    assert_eq!(voice.transition(Heard, true), None);
    assert_eq!(voice.transition(Reacting, true), None);
    assert_eq!(voice.transition(Attack, true), Some("attack"));
    voice.delay = 10.;
    assert_eq!(voice.transition(Search, true), None);
    voice.delay = 0.;
    assert_eq!(voice.transition(Search, true), Some("find"));
    assert_eq!(voice.transition(Calm, true), Some("vse"));
    assert_eq!(voice.transition(Calm, true), None);
}

#[test]
#[ignore = "requires compiled rooms and creature data"]
fn placed_bodies_never_acquire_a_living_voice() {
    use bevy::ecs::system::RunSystemOnce;
    let mut world = World::new();
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let mut room = crate::content::test_land("stable_pi_surf")
        .rooms
        .into_values()
        .find(|r| r.objects.iter().any(crate::room::Object::starts_dead))
        .unwrap();
    let soldier = room
        .objects
        .iter()
        .find(|o| o.starts_dead())
        .unwrap()
        .clone();
    room.objects = vec![soldier.clone(), soldier];
    room.objects[1].actor.as_mut().unwrap().start_dead = false;
    let [body, living] = [0, 1].map(|i| {
        let obj = &room.objects[i];
        world
            .spawn((Prop(i), Position(obj.center.into()), Health(obj.hp)))
            .id()
    });
    world.insert_resource(room);
    world.insert_resource(data);
    world.run_system_once(attach).unwrap();
    assert!(world.entity(living).contains::<Speaker>());
    assert!(world.entity(body).contains::<Remains>());
    assert!(!world.entity(body).contains::<Speaker>());
}
