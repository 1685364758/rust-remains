//! Movement, animation phase and visible pose have separate directions.
//! Keep the forward animation clock for the authored hoof contacts.
use super::*;

pub(super) fn bloat_wing_loop(id: &str) -> bool {
    // UnitBloat stops the outer movie clip, not its looping `osn` wings.
    matches!(
        id,
        "bloat0"
            | "bloat1"
            | "bloat2"
            | "bloat3"
            | "bloat4"
            | "bloat5"
            | "bloat6"
            | "bloat7"
            | "bloat8"
            | "bloat9"
            | "bloat10"
    )
}

impl Brain {
    pub(super) fn pose_frame(&self, species: &Species) -> usize {
        let reverse = match (species.stats.rig, self.clip) {
            (Rig::Merc, Clip::Walk) | (Rig::Encl, Clip::Trot) => {
                self.facing * self.look_direction() < 0.
            }
            (Rig::Eqd, Clip::Walk | Clip::Trot) | (Rig::Protect, Clip::Walk) => {
                self.guard.heading(self.facing) * self.facing < 0.
            }
            _ => false,
        };
        if reverse {
            species.clips[&self.clip].frames.len() - 1 - self.frame
        } else {
            self.frame
        }
    }

    pub(super) fn animate(&mut self, species: &Species, lifted: bool) {
        let clip = match species.stats.rig {
            Rig::Ant if self.combat.climbing() => {
                if self.velocity.y.abs() > SPEED {
                    Clip::Walk
                } else {
                    Clip::Stay
                }
            }
            _ if self.combat.climbing() => Clip::Laz,
            Rig::Necros | Rig::Dron | Rig::Dront | Rig::Bossdron => Clip::Stay,
            Rig::Bossnecr => self.necr_pose(lifted),
            Rig::Bossalicorn if self.soaring() => Clip::Fly,
            Rig::Bossalicorn | Rig::Scythe => Clip::Stay,
            Rig::Bossraider if self.quaking() => Clip::Bac,
            Rig::Bossraider if self.ground.is_none() => Clip::Jump,
            Rig::Bossraider if self.velocity.x.abs() < SPEED => Clip::Stay,
            Rig::Bossraider if self.mode == Mode::Pursue => Clip::Run,
            Rig::Bossraider => Clip::Trot,
            // UnitRanger.animate never selects the unarmored shake/swim
            // tracks. Lifted rangers use the velocity-indexed jump strip.
            Rig::Ranger if self.ground.is_none() || lifted => Clip::Jump,
            Rig::Ranger => self.raider_gait(species),
            Rig::Bossencl => Clip::Fly,
            Rig::Encl if self.soaring() || lifted || self.swimming > 0 => Clip::Fly,
            Rig::Encl if self.ground.is_none() => Clip::Fly,
            Rig::Encl => self.raider_gait(species),
            Rig::Hellhound if self.combat.crouched && self.velocity.x.abs() > SPEED => Clip::Polz,
            Rig::Hellhound if self.combat.crouched => Clip::Sit,
            Rig::Hellhound if self.ground.is_none() => Clip::Jump,
            Rig::Hellhound if self.velocity.x.abs() > 6. * SPEED => Clip::Run,
            Rig::Hellhound if self.velocity.x.abs() > SPEED => Clip::Walk,
            Rig::Hellhound => Clip::Stay,
            Rig::Merc | Rig::Alicorn if self.soaring() => Clip::Fly,
            Rig::Merc if lifted || self.swimming > 0 => Clip::Fly,
            Rig::Merc if self.ground.is_none() => Clip::Jump,
            Rig::Merc if self.velocity.x == 0. => Clip::Stay,
            Rig::Merc => Clip::Walk,
            Rig::Alicorn => match (
                self.combat.crouched,
                self.ground.is_some() && self.velocity.x.abs() > SPEED,
            ) {
                (true, true) => Clip::Polz,
                (true, false) => Clip::Sit,
                (false, true) => Clip::Walk,
                (false, false) => Clip::Stay,
            },
            Rig::Roller | Rig::Spritebot if self.awake => Clip::Attack,
            Rig::Roller | Rig::Spritebot | Rig::Gutsy | Rig::Vortex | Rig::Bossultra => Clip::Stay,
            Rig::Sentinel if self.ground.is_none() && self.mobility.rising() => Clip::Jump,
            Rig::Sentinel => Clip::Stay,
            Rig::Eqd if self.ground.is_none() => Clip::Jump,
            Rig::Eqd if self.velocity.x == 0. => Clip::Stay,
            Rig::Eqd if self.velocity.x.abs() > 9. * SPEED => Clip::Run,
            Rig::Eqd if self.velocity.x.abs() < 4. * SPEED => Clip::Walk,
            Rig::Eqd => Clip::Trot,
            Rig::Robot if self.velocity.x.abs() < SPEED => Clip::Stay,
            Rig::Robot => Clip::Walk,
            Rig::Protect if self.ground.is_none() && self.mobility.flying() => Clip::Fly,
            Rig::Protect if self.ground.is_none() => Clip::Jump,
            Rig::Protect if self.velocity.x == 0. => Clip::Stay,
            Rig::Protect if self.velocity.x.abs() < 3. * SPEED => Clip::Walk,
            Rig::Protect => Clip::Trot,
            Rig::Msp if self.emission > 0 || !self.awake && self.memory > 0 => Clip::Wake,
            Rig::Msp if !self.awake => Clip::Stay,
            Rig::Msp if self.ground.is_some() || lifted => Clip::Walk,
            Rig::Msp => Clip::Jump,
            Rig::Fish => self.fish_pose(),
            _ => match self.ground {
                _ if species.stats.fixed || species.stats.slime => Clip::Stay,
                _ if lifted && species.stats.pony => Clip::Derg,
                _ if ((self.emission > 0 && species.punch().is_some()) || self.diving())
                    && species.clips.contains_key(&Clip::Attack) =>
                {
                    Clip::Attack
                }
                _ if self
                    .flight
                    .as_ref()
                    .is_some_and(|f| f.phase == flight::Phase::Hanging) =>
                {
                    Clip::Stay
                }
                _ if self.flight.is_some() => Clip::Fly,
                Some(_) if species.stats.ghoul => {
                    match (self.velocity.x.abs() / SPEED, self.mode) {
                        (v, _) if v < 1. => Clip::Stay,
                        (_, Mode::Pursue) => Clip::Run,
                        (_, Mode::Search) => Clip::Trot,
                        (v, _) if v > 6. => Clip::Trot,
                        _ => Clip::Walk,
                    }
                }
                None if species.stats.ghoul => Clip::Jump,
                Some(_) if species.stats.raider() => self.raider_gait(species),
                Some(_) if self.velocity.x == 0. => Clip::Stay,
                Some(_) if self.velocity.x.abs() > 5. * SPEED => Clip::Run,
                Some(_) => Clip::Walk,
                None if lifted || self.swimming > 0 => Clip::Plav,
                None => Clip::Jump,
            },
        };
        let clip = self
            .power
            .as_ref()
            .and_then(|power| power.clip(species))
            .unwrap_or(clip);
        self.select_animation(species, clip);
    }

    pub(super) fn select_animation(&mut self, species: &Species, clip: Clip) {
        if self.clip != clip {
            self.clip = clip;
            self.cursor = 0.;
        }
        let anim = &species.clips[&clip];
        self.frame = self.cursor as usize;
        let last = (anim.frames.len() - 1) as f32;
        if clip == Clip::Laz && self.velocity.y < 0. && anim.repeat >= 0 {
            // Keep the same handhold on a reversal, then run the looping
            // rungs backwards on descent, as the player clip does.
            let first = anim.repeat as f32;
            self.cursor = if self.cursor <= first {
                last
            } else {
                (self.cursor - anim.rate).max(first)
            };
            return;
        }
        if matches!(species.stats.rig, Rig::Bossraider | Rig::Bossnecr) && clip == Clip::Jump {
            self.frame = ((15. - self.velocity.y / SPEED).round().clamp(0., last)) as usize;
            return;
        }
        if (species.stats.pony
            || species.stats.ghoul
            || matches!(species.stats.rig, Rig::Eqd | Rig::Merc | Rig::Hellhound))
            && clip == Clip::Jump
        {
            // BlitAnim.setStab scales the full strip. AS uses positive
            // downwards speed and truncates the result for blitting.
            let progress = (8. - 0.6 * self.velocity.y / SPEED) / 16.;
            self.frame =
                ((anim.frames.len() as f32 * progress) as usize).min(anim.frames.len() - 1);
            return;
        }
        if self.cursor < last {
            self.cursor = (self.cursor + anim.rate).min(last);
        } else if anim.repeat >= 0 {
            self.cursor = anim.repeat as f32;
        }
    }
}

#[test]
#[ignore = "requires the packed creature data"]
fn ladder_reverses_on_descent_without_jumping_to_the_other_end_of_the_strip() {
    let data = crate::content::test_game()
        .decode::<CreatureData>("creatures")
        .unwrap();
    let species = &data.entries["raider1"];
    let mut brain = Brain {
        velocity: Vec2::Y,
        ..default()
    };
    brain.select_animation(species, Clip::Laz);
    let up = brain.cursor;
    assert!(up > 0.);
    brain.velocity.y = -1.;
    brain.select_animation(species, Clip::Laz);
    assert_eq!(brain.frame, up as usize);
    assert!(brain.cursor < up);
}

#[test]
#[ignore = "requires the packed creature data"]
fn bloat_uses_three_continuous_wing_frames() {
    let data = crate::content::test_game()
        .decode::<CreatureData>("creatures")
        .unwrap();
    for n in 0..=10 {
        let id = format!("bloat{n}");
        assert!(bloat_wing_loop(&id));
        let species = &data.entries[&id];
        let mut brain = Brain::default();
        for expected in [0, 1, 2, 0, 1, 2] {
            brain.select_animation(species, Clip::Fly);
            assert_eq!(brain.pose_frame(species), expected, "{id}");
        }
    }
    assert!(!bloat_wing_loop("ebloat"));
    assert!(!bloat_wing_loop("bloodwing"));
}
