//! Unit.damage delays some deaths until the last frame of timerDie.
//! A second life preserves the same resident, script identity and hit bar.
use super::*;
use crate::room::Object;

impl Object {
    pub(crate) fn has_second_life(&self) -> bool {
        self.kind == Kind::Creature && matches!(self.id.as_str(), "bossalicorn" | "bossnecr")
    }
}

const COLLAPSE: u8 = 90;
const MELTDOWN: u8 = 150;

#[derive(Clone)]
pub(super) struct Collapse {
    ticks: u8,
}

impl Brain {
    pub(crate) fn collapsing(&self) -> bool {
        self.collapse.is_some()
    }

    #[cfg(feature = "client")]
    pub(super) fn collapse_shake(&self) -> Option<Vec2> {
        // One displacement per actor frame, stable during pause and at high FPS.
        if self.necr.is_some() {
            return None;
        }
        let ticks = self.collapse.as_ref()?.ticks;
        let mut rng = fastrand::Rng::with_seed(u64::from(ticks));
        let scale = f32::from(MELTDOWN - ticks) / (15. * TILE);
        Some(vec2(rng.f32() - 0.5, rng.f32() - 0.5) * scale)
    }

    pub(crate) fn defer_collapse(
        &mut self,
        commands: &mut Commands,
        hp: Health,
        damage: f32,
        _center: Vec2,
    ) -> bool {
        if self.collapsing() {
            return true;
        }
        if !hp.alive() {
            return false;
        }
        let mechanical = self.ultra.is_some() || self.mega_drone();
        if let Some(state) = &mut self.necr {
            state.hit(damage);
            if state.ghost() || damage < hp.0 {
                return false;
            }
        } else if let Some(moon) = &mut self.moon {
            if damage > 0. {
                self.veil = veil::Veil::None;
            }
            if damage < hp.0 {
                return false;
            }
            moon.interrupt(commands);
        } else if !mechanical || damage < hp.0 {
            return false;
        }
        self.collapse = Some(Collapse {
            ticks: if mechanical { MELTDOWN } else { COLLAPSE },
        });
        self.velocity = Vec2::ZERO;
        self.tracking = false;
        self.frame = 0;
        self.cursor = 0.;
        if mechanical {
            self.clip = Clip::Stay;
            return true;
        }
        self.clip = Clip::Die;
        #[cfg(feature = "client")]
        commands.write_message(view::Flash(
            if self.necr.is_some() {
                "necrblast2"
            } else {
                "bloodblast2"
            },
            _center,
        ));
        true
    }
}

impl CreatureItem<'_, '_> {
    /// A broken shell and a defeated boss have different rewards and
    /// scripts. Only the final collapse reaches react_to_damage.
    pub(super) fn collapse_step(
        &mut self,
        commands: &mut Commands,
        pulse: bool,
        obj: &Object,
        species: &Species,
    ) -> bool {
        let brain = &mut *self.brain;
        let Some(timer) = brain.collapse.as_mut() else {
            return false;
        };
        brain.previous = self.pos.0;
        if !pulse {
            return true;
        }
        timer.ticks -= 1;
        let mechanical = matches!(species.stats.rig, Rig::Bossultra | Rig::Bossdron);
        if timer.ticks > 0 && mechanical {
            // Both guardians stay present while the casing disintegrates.
            // Keep the delay on the actor clock, including the door script.
            brain.frame =
                usize::from(MELTDOWN - timer.ticks) % species.clips[&Clip::Stay].frames.len();
            #[cfg(feature = "client")]
            if let Some(drone) = &mut brain.drone {
                drone.discharge(false, 0, species.clips[&Clip::Signal].frames.len());
            }
            if fastrand::f32() < 0.3 - f32::from(timer.ticks) / 500. {
                let feet = self.pos.0 - Vec2::Y * obj.size[1] * 0.5;
                let point = feet + vec2(fastrand::f32() - 0.5, fastrand::f32()) * (120. / TILE);
                #[cfg(feature = "client")]
                for name in ["expl", "metal"] {
                    commands.write_message(view::StatusParticle {
                        source: self.entity,
                        position: point,
                        name,
                    });
                }
                commands.write_message(SpatialCue(Cue("expl_e".into(), 1.), point));
            }
            return true;
        }
        if timer.ticks > 0 {
            brain.frame =
                usize::from(COLLAPSE - timer.ticks).min(species.clips[&Clip::Die].frames.len() - 1);
            return true;
        }
        brain.collapse = None;
        if let Some(state) = &mut brain.necr {
            state.revive();
            self.health.0 = obj.full_health() - 0.1;
            brain.last_hp = self.health.0;
            brain.killed_by_rival = false;
            brain.clip = Clip::Stay;
            brain.frame = 0;
            brain.veil = veil::Veil::None;
            self.resistance.enabled = true;
            commands.entity(self.entity).remove::<Intangible>();
            commands.write_message(nest::Hatch::Revive(self.prop.0));
            return true;
        }
        if let Some(moon) = brain.moon.as_mut()
            && moon.break_field(&mut self.health, obj.full_health())
        {
            brain.last_hp = self.health.0;
            brain.killed_by_rival = false;
            brain.clip = if moon.flying { Clip::Fly } else { Clip::Stay };
            brain.frame = 0;
            commands.write_message(nest::Hatch::Revive(self.prop.0));
            #[cfg(feature = "client")]
            commands.write_message(view::StatusParticle {
                source: self.entity,
                position: self.pos.0,
                name: "blood",
            });
            return true;
        }
        self.health.0 = 0.;
        let feet = self.pos.0 - Vec2::Y * obj.size[1] * 0.5;
        impact::defeat(commands, self.prop.0, obj, Some(feet));
        commands.write_message(SpatialCue(Cue("bale_e".into(), 1.), feet));
        #[cfg(feature = "client")]
        if mechanical {
            commands.write_message(Burst {
                source: self.entity,
                center: self.pos.0,
                size: obj.size.into(),
                contact: self.pos.0,
                direction: Vec2::ZERO,
                wound: default(),
                periodic: false,
                death: Some(Death::Physical),
            });
        } else {
            commands.write_message(view::StatusParticle {
                source: self.entity,
                position: self.pos.0,
                name: "blood",
            });
            commands.write_message(view::Flash("bloodblast", self.pos.0));
        }
        false
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled military base library and creature table"]
fn carrier_destruction_commits_the_gate_and_reward_on_frame_150() {
    use crate::{
        play::{Experience, Trigger},
        room::expedition::Library,
    };
    use bevy::ecs::system::RunSystemOnce;
    let game = crate::content::test_game();
    let books: BTreeMap<String, Library> = game.decode("libraries").unwrap();
    let mut data: CreatureData = game.decode("creatures").unwrap();
    let species = data.entries.remove("bossdron").unwrap();
    let obj = books["random_mbase"]
        .templates
        .iter()
        .flat_map(|t| &t.room.objects)
        .find(|o| o.id == "bossdron")
        .unwrap()
        .clone();
    let mut world = World::new();
    world.init_resource::<Messages<SpatialCue>>();
    world.init_resource::<Messages<view::StatusParticle>>();
    world.init_resource::<Messages<Burst>>();
    world.init_resource::<Messages<Trigger>>();
    world.init_resource::<Messages<Experience>>();
    world.init_resource::<Messages<crate::play::QuestChange>>();
    let mut brain = Brain {
        drone: drone::Drone::spawn(&species.stats),
        ..default()
    };
    let position: Vec2 = obj.center.into();
    let entity = world.spawn_empty().id();
    let hp = Health(obj.hp);
    assert!(brain.defer_collapse(&mut world.commands(), hp, obj.hp, position));
    world.entity_mut(entity).insert((
        Prop(7),
        Position(position),
        hp,
        brain,
        Resistance::new(&species.stats),
    ));
    world
        .run_system_once(move |mut units: Query<Creature>, mut commands: Commands| {
            let mut actor = units.single_mut().unwrap();
            for _ in 1..MELTDOWN {
                assert!(actor.collapse_step(&mut commands, true, &obj, &species));
            }
            // An interpolated physics step cannot advance the actor's timer.
            assert!(actor.collapse_step(&mut commands, false, &obj, &species));
            assert!(actor.health.alive());
            assert!(!actor.collapse_step(&mut commands, true, &obj, &species));
            assert!(!actor.health.alive());
        })
        .unwrap();
    let mut triggers = world
        .resource::<Messages<Trigger>>()
        .iter_current_update_messages();
    assert!(matches!(triggers.next(), Some(Trigger::Destroy(7))));
    assert!(triggers.next().is_none());
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
}
