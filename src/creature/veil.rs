//! Concealment rules for discovery, pointing and S.A.T.S.
use super::*;

/// UnitSlime.setNull halves World.oduplenie on entry.
pub(super) const SLIME_WARMUP: u8 = 100 / 2;

#[derive(Default, Clone)]
pub(super) enum Veil {
    #[default]
    None,
    Buried,
    // Sight confirmed, waiting for the next decision to start digging.
    Stirring,
    Listening,
    Sealed,
    Digging,
    Slime,
    Zebra {
        shine: u16,
        hold: u8,
        alpha: u8,
    },
    Cloaked(u8),
}

impl Veil {
    pub(super) fn new(obj: &crate::room::Object, rig: Rig) -> Self {
        if obj.actor.as_ref().is_some_and(|a| a.ai == "slmine") {
            Self::Slime
        } else if rig == Rig::Zebra && !obj.actor.as_ref().is_some_and(|a| a.always_visible) {
            Self::Zebra {
                shine: 0,
                hold: 0,
                alpha: 0,
            }
        } else {
            Self::None
        }
    }

    pub(super) fn slime(&self) -> bool {
        matches!(self, Self::Slime)
    }

    pub(super) fn underground(&self) -> bool {
        matches!(
            self,
            Self::Buried | Self::Stirring | Self::Listening | Self::Sealed | Self::Digging
        )
    }

    pub(super) fn exposure(&mut self, amount: f32) {
        if let Self::Zebra { shine, .. } = self {
            *shine = amount as u16;
        }
    }

    pub(super) fn conceal(&mut self, hidden: bool, fired: bool, moving: bool) {
        let mut alpha = if let Self::Cloaked(value) = self {
            *value
        } else {
            100
        };
        let target = if hidden {
            if moving { 5 } else { 0 }
        } else {
            100
        };
        if hidden && fired {
            alpha = 50;
        }
        alpha = if alpha > target {
            alpha - 5
        } else {
            (alpha + 5).min(target)
        };
        *self = if alpha == 100 {
            Self::None
        } else {
            Self::Cloaked(alpha)
        };
    }

    pub(super) fn alpha(&self) -> f32 {
        match self {
            Self::Buried | Self::Stirring | Self::Listening | Self::Sealed => 0.,
            Self::Zebra { alpha, .. } | Self::Cloaked(alpha) => f32::from(*alpha) / 100.,
            _ => 1.,
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
fn only_optical_cloaks_refract_the_scene() {
    let mut brain = Brain::default();
    brain.veil = Veil::Buried;
    assert_eq!(brain.cloak_distortion(), None);
    brain.veil = Veil::Cloaked(0);
    assert_eq!(brain.cloak_distortion(), Some(0.06));
    brain.veil = Veil::Zebra {
        shine: 0,
        hold: 0,
        alpha: 0,
    };
    assert_eq!(brain.cloak_distortion(), Some(0.06));
    brain.veil = Veil::Zebra {
        shine: 100,
        hold: 0,
        alpha: 100,
    };
    assert_eq!(brain.cloak_distortion(), None);
}

impl Brain {
    #[cfg(feature = "client")]
    pub(crate) fn cloak_distortion(&self) -> Option<f32> {
        // An alicorn's spell leaves a readable silhouette even at rest.
        // Keep the subtler refraction of zebra camouflage and boss fades.
        let floor = match self.veil {
            Veil::Cloaked(_) if self.wings.is_some() => 0.5,
            Veil::Cloaked(_) | Veil::Zebra { .. } => 0.06,
            _ => return None,
        };
        let alpha = self.veil.alpha();
        (alpha < 1.).then_some(floor + (1. - floor) * alpha)
    }

    // Casters toggle isVis with the spell. Fading and infrared affect only
    // the sprite, so neither can reveal a caster to the pointer early.
    fn exposed(&self) -> bool {
        !self.collapsing()
            && !self.veil.underground()
            && !self.wings.as_ref().is_some_and(|w| w.concealed())
            && !self.moon.as_ref().is_some_and(|m| m.summoning())
            && !self.necr.as_ref().is_some_and(|n| n.concealed())
    }

    pub(crate) fn can_point(&self) -> bool {
        // UnitZebra alone derives isVis from its rendered opacity.
        self.exposed()
            && !self.in_shadow()
            && !matches!(self.veil, Veil::Zebra { alpha, .. } if alpha <= 50)
    }

    pub(crate) fn visible_for_targeting(&self) -> bool {
        // Sats.getUnits and UnitPet.findCel test Unit.invis instead.
        self.exposed() && !matches!(self.veil, Veil::Zebra { shine, .. } if shine < 15)
    }

    pub(super) fn reveal_zebra(&mut self, body: &Body, actor: &Player, bonuses: &Bonuses) {
        let Veil::Zebra { shine, hold, alpha } = &mut self.veil else {
            return;
        };
        let room = body.room;
        if bonuses.value("infravis", 0.) > 0. {
            *shine = (*shine).max(100);
        }
        let speed = self.velocity.abs().max_element() / SPEED;
        if *shine < 150 && speed > 2. && self.decision % 10 == 5 {
            let eye = actor.feet
                + vec2(
                    room.player.width * f32::from(actor.facing) * 0.25,
                    actor.height(room) * 0.75,
                );
            let point = body.feet + Vec2::Y * body.size.y * 0.6;
            if eye.distance_squared(point) <= (1000. / TILE).powi(2) && room.line_open(eye, point) {
                *shine += if speed > 10. { 15 } else { 5 };
                *hold = 20;
                if self.combat.charging() {
                    *shine = (*shine).max(100);
                }
            }
        }
        if *hold > 0 {
            *hold -= 1;
        } else {
            *shine = shine.saturating_sub(1);
        }
        *alpha = (*alpha + 10).min((*shine).min(100) as u8);
    }

    // The dormant pose is visible from entry. Test the feet against its
    // flattened height, including the spawn marker's one-pixel clearance.
    pub(super) fn stepped_on(&self, body: &Body, actor: &Player) -> bool {
        self.notice_delay == 0
            && actor.support.is_some()
            && (actor.feet.x - body.feet.x).abs() * 2. < body.size.x + body.room.player.width
            && actor.feet.y + 1. / TILE >= body.feet.y
            && actor.feet.y <= body.feet.y + body.size.y * 0.5
    }
}

#[test]
#[ignore = "requires the compiled alicorn data"]
fn spell_visibility_changes_before_the_fade_but_zebra_hover_tracks_opacity() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let stats = &data.entries["alicorn1"].stats;
    let mut caster = Brain {
        wings: wings::Wings::new(stats, false),
        ..default()
    };
    caster.hide_at_rest();
    assert_eq!(caster.veil.alpha(), 1.);
    assert!(!caster.can_point());
    caster.wings = wings::Wings::new(stats, false);
    caster.veil = Veil::Cloaked(5);
    assert!(caster.can_point());

    for alpha in [50, 51] {
        let zebra = Brain {
            veil: Veil::Zebra {
                shine: 100,
                hold: 0,
                alpha,
            },
            ..default()
        };
        assert_eq!(zebra.can_point(), alpha > 50);
        assert!(zebra.visible_for_targeting());
    }
}

#[test]
fn floor_slime_is_visible_before_arming_and_trips_only_underfoot() {
    let room = super::tests::arena();
    let body = Body {
        room: &room,
        feet: vec2(3., 1. + 1. / TILE),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    let mut brain = Brain {
        veil: Veil::Slime,
        notice_delay: SLIME_WARMUP,
        ..default()
    };
    let mut player = Player::new(vec2(3., 1.));
    player.support = Some(crate::terrain::Support::Ground);
    assert_eq!(brain.veil.alpha(), 1.);
    assert!(brain.can_point() && !brain.opponent_visible());
    assert!(!brain.stepped_on(&body, &player));
    brain.notice_delay = 0;
    assert!(brain.stepped_on(&body, &player));
    player.feet.x += 1.5;
    assert!(!brain.stepped_on(&body, &player));
    player.feet = vec2(3., 2.);
    assert!(!brain.stepped_on(&body, &player));
    player.feet.y = 1.2;
    player.support = None;
    assert!(!brain.stepped_on(&body, &player));
}
