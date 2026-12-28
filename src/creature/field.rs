//! UnitTransmitter and UnitSpectre share a source clock but have no
//! ordinary patrol or weapon.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Field {
    Transmitter { gain: f32 },
    Spectre { visible: bool },
}

/// UnitMsp and UnitTransmitter probe the ground first. Only a suspended
/// placement can use the ceiling or the first available side wall.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Mount {
    Ceiling,
    Wall(f32),
}

impl Mount {
    pub(super) fn locate(room: &Room, center: &mut Vec2, size: Vec2) -> Option<(Self, IVec2)> {
        let feet = Brain::feet_at(*center, size);
        let support = |offset: Vec2| {
            let point = feet + offset / TILE;
            room.solid_support(point).then(|| point.floor().as_ivec2())
        };
        if support(vec2(0., -10.)).is_some() {
            return None;
        }
        if let Some(cell) = support(vec2(0., 50.)) {
            // A saved transform may already contain the mounting offset.
            // Rebuild it from the authored cell to keep reloads idempotent.
            center.y = feet.y.floor() + size.y * 0.5 + 1. / TILE;
            return Some((Self::Ceiling, cell));
        }
        for side in [-1., 1.] {
            if let Some(cell) = support(vec2(side * 40., 10.)) {
                center.x = feet.x.floor() + 0.5 + side * ((40. / TILE - size.x) * 0.5 - 1. / TILE);
                return Some((Self::Wall(side), cell));
            }
        }
        None
    }
}

pub(super) fn transmitter_mount(
    room: &Room,
    center: &mut Vec2,
    obj: &crate::room::Object,
    facing: &mut f32,
    rotation: &mut f32,
) -> Option<Anchor> {
    // A box-borne speaker must not attach to a passing wall.
    *facing = 1.;
    if obj.shelf_transmitter() {
        return None;
    }
    let (mount, cell) = Mount::locate(room, center, obj.size.into())?;
    match mount {
        Mount::Ceiling => {
            center.y += 10. / TILE;
            *rotation = -std::f32::consts::FRAC_PI_2;
        }
        Mount::Wall(side) => *facing = -side,
    }
    Some(Anchor::Surface(mount, cell))
}

fn attenuation(distance: f32, radius: f32) -> f32 {
    (2. * (1. - distance / radius)).clamp(0., 1.)
}

impl Brain {
    pub(crate) fn reveal_spectre(&mut self) -> bool {
        if let Some(Field::Spectre { visible }) = &mut self.field {
            *visible = true;
            return true;
        }
        false
    }

    #[cfg(feature = "client")]
    pub(crate) fn opacity(&self) -> f32 {
        if matches!(self.field, Some(Field::Spectre { visible: false })) {
            0.
        } else {
            self.veil.alpha()
        }
    }

    fn spectre_step(&mut self, body: &Body, stats: &Stats, target: &mut Victim, pip: &PipData) {
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        let player = target.player.feet + Vec2::Y * target.player.height(body.room) * 0.5;
        if self.decision.is_multiple_of(10) {
            let observer = body.observer(stats, self.facing, self.level, self.notice_delay);
            // UnitSpectre keeps aiState=1 after findCel clears celUnit.
            // It can still follow through walls, but loses its attacks.
            let (contact, alerted) = if body.room.protects_player() {
                (Detection::None, false)
            } else {
                target.senses.find_target(
                    body.room,
                    target.player,
                    &target.vitals.bonuses,
                    observer,
                )
            };
            self.tracking = contact == Detection::Seen;
            if alerted {
                self.mode = Mode::Pursue;
                self.reveal_spectre();
                self.walk = (self.walk + 0.01).min(stats.run);
            }
            self.target = player;
            self.facing = if self.target.x > center.x { 1. } else { -1. };
        }
        if self.mode == Mode::Pursue {
            self.velocity += flight::steer(self.target - center, stats.acceleration * SPEED);
            if self.velocity.length_squared() > (self.walk * SPEED).powi(2) {
                self.velocity *= 0.8;
            }
            if body.wet {
                self.velocity *= 0.9;
            }
            if self.tracking && self.decision == 0 && target.vitals.add_effect(pip, "horror", 3.) {
                target.focus.notify("eff_start/horror");
            }
        }
        let angle = (-4. * self.velocity.x / SPEED).to_radians();
        self.rotation += (angle - self.rotation) * 0.25;
    }
}

impl Victim<'_> {
    pub(super) fn field_step(
        &mut self,
        brain: &mut Brain,
        body: &Body,
        species: &Species,
        source: Entity,
        events: &mut FieldEvents,
    ) {
        let tick = brain.decision;
        let stats = &species.stats;
        match brain.field {
            Some(Field::Spectre { .. }) => {
                brain.spectre_step(body, stats, self, events.pip);
                if brain.tracking
                    && !body.room.protects_player()
                    && self.senses.touch(body, self.player)
                {
                    self.contact(
                        events.commands,
                        Contact::Body,
                        (
                            brain,
                            species,
                            None,
                            body.feet + Vec2::Y * body.size.y * 0.5,
                        ),
                        (body.room, events.catalog, events.pip),
                        events.time,
                    );
                }
            }
            Some(Field::Transmitter { ref mut gain }) if tick.is_multiple_of(3) => {
                *gain = (*gain + 0.05).min(1.);
                let emitter = body.feet + Vec2::Y * body.size.y * 0.5;
                let target = self.player.feet + Vec2::Y * self.player.height(body.room) * 0.75;
                let distance = emitter.distance(target) * TILE;
                let volume = attenuation(distance, 1000.).min(*gain);
                if volume > 0. {
                    events
                        .sounds
                        .write(SpatialCue(Cue("transmitter".into(), volume), body.feet));
                    if tick.is_multiple_of(15) {
                        events.noises.transmitter(
                            source,
                            body.feet + Vec2::Y * (10. / TILE),
                            volume,
                        );
                    }
                }
                let intensity = attenuation(distance, 400.);
                if tick == 0 && intensity > 0. && !body.room.protects_player() {
                    let protection = Protection::equipped(self.bag, events.catalog, events.pip);
                    let raw = stats.damage * brain.level.contact() * intensity;
                    let amount = protection.hit_with_impact(
                        self.player,
                        self.vitals,
                        raw,
                        stats.contact,
                        self.bag,
                        self.focus,
                    );
                    if amount > 0. {
                        events.commands.write_message(CombatNumber {
                            kind: NumberKind::Player,
                            center: self.player.feet
                                + Vec2::Y * self.player.height(body.room) * 0.5,
                            amount,
                            time: events.time,
                        });
                    }
                }
            }
            _ => {}
        }
        brain.decision = (tick + 1) % 30;
    }
}
pub(super) struct FieldEvents<'a, 'w, 's> {
    pub(super) sounds: &'a mut MessageWriter<'w, SpatialCue>,
    pub(super) noises: &'a mut Noises<'w>,
    pub(super) catalog: &'a Catalog,
    pub(super) pip: &'a PipData,
    pub(super) commands: &'a mut Commands<'w, 's>,
    pub(super) time: f64,
}

#[test]
#[ignore = "requires the compiled spectre and psychic effects"]
fn spectre_keeps_pursuing_but_cannot_refresh_horror_through_walls() {
    let game = crate::content::test_game();
    let pip: PipData = game.decode("pip").unwrap();
    let data: CreatureData = game.decode("creatures").unwrap();
    let stats = &data.entries["spectre"].stats;
    let mut room = super::tests::arena();
    let mut target = Victim {
        player: &mut Player::new(vec2(6., 1.)),
        vitals: &mut Vitals::new(pip.physiology),
        bag: &mut Inventory::default(),
        focus: &mut default(),
        senses: &mut default(),
    };
    let mut brain = Brain {
        facing: 1.,
        walk: stats.walk,
        ..default()
    };
    for blocked in [false, true, false] {
        room.tiles[2 * 8 + 4].solid = blocked;
        let body = Body {
            room: &room,
            feet: vec2(1., 1.),
            size: Vec2::splat(2.),
            wet: false,
            lifted: false,
        };
        brain.spectre_step(&body, stats, &mut target, &pip);
        assert!(brain.mode == Mode::Pursue);
        assert_eq!(brain.tracking, !blocked);
        let fear = &mut target.vitals.effects[0];
        assert_eq!(fear.id, "horror");
        assert_eq!(fear.seconds, if blocked { 2. } else { 3. });
        fear.seconds = 2.;
    }
}

#[test]
fn transmitter_ranges_for_damage_and_sound_are_independent() {
    assert_eq!(attenuation(200., 400.), 1.);
    assert_eq!(attenuation(300., 400.), 0.5);
    assert_eq!(attenuation(400., 400.), 0.);
    assert_eq!(attenuation(400., 1000.), 1.);
    assert_eq!(attenuation(750., 1000.), 0.5);
    assert_eq!(attenuation(1000., 1000.), 0.);
}
