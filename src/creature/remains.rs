//! A body left by Unit.die keeps its original entity, mass and momentum.
//! The marker is independent of the optional client and its animation clock.
use super::*;

#[derive(Component, Clone, Copy)]
pub(crate) struct Remains {
    pub size: Vec2,
    pub selection: Rect,
    // Unit.damage keeps subtracting from negative HP. The live Health
    // stays at zero so death scripts, rewards and saves only settle once.
    // None closes the body to further hits before deferred removal.
    overkill: Option<f32>,
    pub(super) revival: u16,
}

impl Remains {
    fn new(species: &Species, facing: f32, overkill: f32) -> Self {
        // UnitAlicorn.die lowers its resting height below the living crouch.
        let height = if species.stats.rig == Rig::Alicorn {
            30.
        } else {
            species.stats.sit_y
        };
        let size = vec2(species.stats.sit_x, height) / TILE;
        let mut selection = Rect::from_center_size(Vec2::ZERO, size);
        // The seated collider can be buried under loot, while the resting
        // sprite extends well beyond it. Include the visible wings, head
        // and tail in the hover target without widening terrain contacts.
        // Death can be an airborne pose. Die ends in the resting pose.
        if let Some(frame) = species.clips.get(&Clip::Die).and_then(|a| a.frames.last()) {
            let [_, _, w, h] = frame.rect;
            let [x, y] = frame.anchor;
            let scale = frame.scale / TILE;
            let extent = vec2(w as f32, h as f32) * scale;
            let offset = vec2(
                (extent.x * 0.5 - x * scale) * facing,
                y * scale - (extent.y + size.y) * 0.5,
            );
            let mut visible = Rect::from_center_size(offset, extent);
            visible.min.y = visible.min.y.max(selection.min.y);
            selection = selection.union(visible);
        }
        Self {
            size,
            selection,
            overkill: Some(overkill),
            revival: if species.stats.resurrects { 300 } else { 0 },
        }
    }

    pub(crate) fn reforming(&self) -> bool {
        self.revival != 0 && self.intact()
    }

    // Tick before a transfer. Only the room that still owns the body after
    // motion and damage may turn it back into a living creature.
    pub(crate) fn step_revival(&mut self, alert: impl FnOnce(&'static str)) -> bool {
        if !self.reforming() {
            return false;
        }
        self.revival = (self.revival - 1).max(1);
        if self.revival == 25 {
            alert("zombie_res");
        }
        true
    }

    // UnitZombie.resurrect restores the standing collider at the same feet.
    // Remove overlapping breakable tiles, never embed an actor in solid rock.
    pub(crate) fn try_rise(
        &self,
        room: &Room,
        obj: &crate::room::Object,
        stats: &Stats,
        (pos, hp, brain): (&mut Position, &mut Health, &mut Brain),
        mut break_tile: impl FnMut(crate::breakable::WallHit),
    ) -> bool {
        if self.revival != 1 || !self.intact() {
            return false;
        }
        let feet = Brain::feet_at(pos.0, self.size);
        let size = Vec2::from(obj.size);
        let half = size.x * 0.5;
        let mut clear = true;
        for x in (feet.x - half).floor() as i32..(feet.x + half).ceil() as i32 {
            for y in feet.y.floor() as i32..(feet.y + size.y).ceil() as i32 {
                let tile = room.tile(x, y);
                if !tile.solid || feet.y >= y as f32 + 1. - f32::from(tile.cut) * 0.25 {
                    continue;
                }
                clear = false;
                if tile.hp > 0. {
                    break_tile(crate::breakable::WallHit {
                        impulse: bevy::prelude::Vec2::ZERO,
                        decal: 9,
                        audible: false,
                        cell: ivec2(x, y),
                        point: None,
                        damage: tile.hp.max(tile.threshold).ceil(),
                    });
                }
            }
        }
        if clear {
            hp.0 = obj.full_health();
            pos.0 = feet + Vec2::Y * size.y * 0.5;
            brain.rise(pos.0, hp.0, stats.ghoul_power);
        }
        clear
    }

    pub(crate) fn intact(&self) -> bool {
        self.overkill.is_some()
    }

    /// Aimed attacks use the resting silhouette, including any head or
    /// wings outside the compact collider used by terrain and explosions.
    pub(crate) fn shot_bounds(&self, center: Vec2) -> Rect {
        Rect::from_corners(center + self.selection.min, center + self.selection.max)
    }

    pub(crate) fn hit(
        &mut self,
        amount: f32,
        kind: u8,
        max_hp: f32,
        disintegrate: bool,
    ) -> Option<Death> {
        let loss = self.overkill.as_mut()?;
        if amount <= 0. || kind == 7 {
            return None;
        }
        *loss += amount;
        let death = Death::result(kind, Some(max_hp), *loss, disintegrate);
        if death == Death::Physical {
            return None;
        }
        self.overkill = None;
        Some(death)
    }
}

impl Brain {
    pub(crate) fn settle_inactive_death(&mut self) {
        self.last_hp = 0.;
    }
}

/// Only a physical death with a corpse carries damage into a new body.
#[derive(Clone, Copy)]
pub(crate) struct FatalHit {
    pub cause: Death,
    overkill: Option<f32>,
}

impl FatalHit {
    pub(crate) fn without_body(cause: Death) -> Self {
        Self {
            cause,
            overkill: None,
        }
    }

    // Unit.damage uses the negative remainder to decide disintegration and
    // overkill. Health itself still clamps to zero for saves and targeting.
    pub(crate) fn wound(
        hp: &mut Health,
        amount: f32,
        kind: u8,
        body_hp: Option<f32>,
        disintegrate: bool,
    ) -> Option<Self> {
        if !hp.alive() {
            return None;
        }
        let overkill = amount - hp.0;
        hp.hurt(amount);
        if hp.alive() {
            return None;
        }
        let cause = Death::result(kind, body_hp, overkill, disintegrate);
        Some(Self {
            cause,
            overkill: (cause == Death::Physical && body_hp.is_some()).then_some(overkill),
        })
    }

    pub(crate) fn body_parts(
        self,
        feet: Vec2,
        species: &Species,
        brain: &mut Brain,
    ) -> Option<(Remains, Position, Resistance)> {
        self.cause.body_parts(feet, species, brain, self.overkill?)
    }

    /// Returns true while the body can rise again. All callers must defer
    /// rewards and destruction hooks until the defeat becomes permanent.
    #[must_use]
    pub(crate) fn finish(
        self,
        commands: &mut Commands,
        entity: Entity,
        (center, feet): (Vec2, Vec2),
        (object, species): (&crate::room::Object, &Species),
        brain: &mut Brain,
        (data, catalog): (&PipData, &Catalog),
    ) -> bool {
        // UnitRaider.dropLoot needs the live grip and grenade cooldown.
        // Creating remains replaces that state, even on a non-weapon kill.
        brain.death_throws(
            species,
            object,
            center,
            data,
            catalog,
            |item, origin, sound| {
                commands.spawn((crate::play::Terrain, item));
                if !sound.is_empty() {
                    commands.write_message(SpatialCue(Cue(sound.into(), 1.), origin));
                }
            },
        );
        let Some(parts) = self.body_parts(feet, species, brain) else {
            return false;
        };
        commands.entity(entity).insert(parts);
        species.stats.resurrects
    }
}

impl Death {
    fn result(kind: u8, body_hp: Option<f32>, overkill: f32, disintegrate: bool) -> Self {
        match kind {
            6 | 10 => Self::Liquid,
            18 | 101 => Self::Magic,
            11 => Self::Freeze,
            3 if body_hp.is_none_or(|max| overkill >= max) => Self::Burn,
            5 if disintegrate
                || body_hp.is_none_or(|max| overkill >= 3. * max)
                || fastrand::bool() =>
            {
                Self::Burn
            }
            _ if body_hp.is_some_and(|max| overkill >= 2. * max) => Self::Shatter,
            _ => Self::Physical,
        }
    }

    pub(crate) fn body_parts(
        self,
        feet: Vec2,
        species: &Species,
        brain: &mut Brain,
        overkill: f32,
    ) -> Option<(Remains, Position, Resistance)> {
        let stats = &species.stats;
        if self != Self::Physical || !stats.corpse {
            return None;
        }
        let body = Remains::new(species, brain.facing, overkill);
        let center = feet + Vec2::Y * (body.size.y * 0.5);
        // Drop active behavior, keeping ongoing damage and motion. Keep
        // last_hp until react_to_damage has settled the killing hit once.
        *brain = Brain {
            previous: center,
            ailments: std::mem::take(&mut brain.ailments),
            velocity: brain.velocity,
            origin: brain.origin.clone(),
            shove: brain.shove,
            facing: brain.facing,
            ground: brain.ground,
            ground_mat: brain.ground_mat,
            ride: brain.ride,
            slope: brain.slope,
            immersion: brain.immersion,
            thrown: brain.thrown,
            player_throw: brain.player_throw,
            last_hp: brain.last_hp,
            killed_by_rival: brain.killed_by_rival,
            walk: brain.walk,
            level: brain.level,
            armor: brain.armor,
            ..default()
        };
        Some((body, Position(center), Resistance::new(stats)))
    }
}

#[test]
fn recoverable_body_gets_one_countdown_and_can_be_interrupted_at_the_last_frame() {
    let mut body = Remains {
        size: Vec2::ONE,
        selection: Rect::from_center_size(Vec2::ZERO, Vec2::ONE),
        overkill: Some(0.),
        revival: 300,
    };
    let mut cues = Vec::new();
    for expected in (1..300).rev() {
        assert!(body.step_revival(|cue| cues.push(cue)));
        assert_eq!(body.revival, expected);
    }
    assert_eq!(cues, ["zombie_res"]);
    let mut brain = Brain::default();
    brain.rise(Vec2::Y, 250., 9);
    assert_eq!(brain.last_hp, 250.);
    assert_eq!(brain.previous, Vec2::Y);
    assert_eq!(brain.decision, 30);
    assert!(brain.power.is_some());
    assert_eq!(body.hit(500., 2, 250., false), Some(Death::Shatter));
    assert!(!body.step_revival(|_| unreachable!()));
}

#[test]
fn corpse_damage_includes_the_fatal_remainder_and_stops_after_conversion() {
    let fatal = FatalHit::wound(&mut Health(5.), 20., 2, Some(20.), false).unwrap();
    let body = Remains {
        size: Vec2::ONE,
        selection: Rect::from_center_size(Vec2::ZERO, Vec2::ONE),
        overkill: fatal.overkill,
        revival: 0,
    };
    let mut burning = body;
    for _ in 0..4 {
        assert_eq!(burning.hit(1., 3, 20., false), None);
    }
    assert_eq!(burning.hit(1., 3, 20., false), Some(Death::Burn));
    assert!(!burning.intact());
    let mut mixed = body;
    assert_eq!(mixed.hit(9., 2, 20., false), None);
    assert_eq!(mixed.hit(0.25, 3, 20., false), Some(Death::Burn));
    assert_eq!(
        FatalHit::wound(&mut Health(5.), 25., 3, Some(20.), false).map(|hit| hit.cause),
        Some(Death::Burn)
    );
    assert_eq!(
        FatalHit::wound(&mut Health(5.), 5., 3, None, false).map(|hit| hit.cause),
        Some(Death::Burn)
    );
    let mut damaged = body;
    assert_eq!(damaged.hit(100., 7, 20., false), None);
    assert_eq!(damaged.hit(24., 2, 20., false), None);
    assert!(damaged.intact());
    assert_eq!(damaged.hit(1., 2, 20., false), Some(Death::Shatter));
    assert!(!damaged.intact());
    assert_eq!(damaged.hit(50., 10, 20., false), None);
    for (kind, death) in [
        (3, Death::Burn),
        (10, Death::Liquid),
        (11, Death::Freeze),
        (18, Death::Magic),
    ] {
        let mut target = body;
        assert_eq!(target.hit(45., kind, 20., false), Some(death));
    }
}

impl Brain {
    pub(super) fn move_body(
        &mut self,
        stats: &Stats,
        body: &Body,
        dt: f32,
        shelves: &mut dyn support::ShelfSource,
    ) -> (Vec2, Contacts) {
        // Dead fish no longer swim. Use the passive forces for every body
        // and recheck support even at rest, since the floor can disappear.
        shelves.move_on_boards(self, stats, *body, dt, Brain::integrate_body)
    }

    pub(super) fn integrate_body(
        &mut self,
        stats: &Stats,
        body: &Body,
        dt: f32,
    ) -> (Vec2, Contacts) {
        self.accelerate(stats, body, dt);
        self.sweep_body(body, dt, self.wall_damage(stats), 10. / TILE, 0., true)
    }
}

impl Body<'_> {
    pub(super) fn physical_feet(&self) -> Vec2 {
        vec2(
            self.physical_x(self.feet.x),
            self.feet.y.clamp(0., self.ceiling()),
        )
    }

    pub(super) fn physical_x(&self, x: f32) -> f32 {
        let half = self.size.x * 0.5;
        x.clamp(half, (self.room.columns as f32 - half).max(half))
    }

    pub(super) fn ceiling(&self) -> f32 {
        (self.room.rows as f32 - self.size.y).max(0.)
    }

    pub(super) fn over_pit(&self, x: f32) -> bool {
        crate::play::physical_pit(
            self.room,
            Rect::from_center_size(vec2(x, self.size.y * 0.5), self.size),
            crate::physics::Layer::Movable,
        )
    }

    pub(super) fn vertical_motion(
        &self,
        feet: Vec2,
        dy: f32,
        platforms: crate::terrain::Platforms,
    ) -> (crate::terrain::VerticalContact, bool) {
        if dy > 0. {
            // Sweep against authored ceiling tiles first. The seam only
            // limits upward velocity after real contacts are resolved.
            let mut hit = self
                .room
                .sweep_vertical(feet, self.size, dy, platforms, true);
            let ceiling = self.ceiling();
            if hit.y >= ceiling {
                hit.y = ceiling;
                return (hit, true);
            }
            return (hit, false);
        }
        (
            self.room.vertical_contact(feet, self.size, dy, platforms),
            false,
        )
    }
}

#[test]
fn a_thrown_body_preserves_lateral_motion_at_the_synthetic_ceiling() {
    let mut room = crate::creature::tests::arena();
    let mut brain = Brain {
        thrown: 45,
        player_throw: true,
        ..default()
    };
    let body = Body {
        room: &room,
        feet: vec2(3.5, 3.75),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    for physical in [false, true] {
        brain.velocity = vec2(1., 24. * SPEED);
        let (center, contact) = brain.sweep_body(&body, 0.25, 10., 0., 0., physical);
        assert!(center.abs_diff_eq(vec2(3.75, 4.5), 1e-5));
        assert_eq!(brain.velocity, Vec2::X);
        assert_eq!(brain.thrown, 45);
        assert!(brain.player_throw && contact.impact.is_none());
    }

    room.tiles[4 * 8 + 3].solid = true;
    let body = Body {
        room: &room,
        feet: vec2(3.5, 2.75),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    brain.velocity = vec2(0., 24. * SPEED);
    let (center, contact) = brain.sweep_body(&body, 0.125, 10., 0., 0., true);
    assert_eq!(center.y, 3.5);
    assert!(contact.impact.unwrap().player_throw);
}

#[test]
fn a_corpse_can_only_fall_through_an_uncovered_exit() {
    let mut room = crate::creature::tests::arena();
    room.tiles[3] = default();
    let mut brain = Brain {
        velocity: -Vec2::Y,
        thrown: 45,
        ..default()
    };
    let body = Body {
        room: &room,
        feet: vec2(3.5, 1.25),
        size: Vec2::ONE,
        wet: true,
        lifted: false,
    };
    let (center, contact) = brain.sweep_body(&body, 2., 10., 0., 0., true);
    assert!(contact.bottom && center.y == body.size.y * 0.5);
    assert!(contact.impact.is_none());

    room.tiles[3].shelf = true;
    let body = Body {
        room: &room,
        feet: vec2(3.5, 1.25),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    brain.thrown = 0;
    brain.velocity.y = -1.;
    let (center, contact) = brain.sweep_body(&body, 2., 10., 0., 0., true);
    assert!(!contact.bottom);
    assert_eq!(center.y, 1.5);
    assert!(brain.ground.is_some());
    brain.thrown = 45;
    brain.velocity.y = -24. * SPEED;
    let (center, contact) = brain.sweep_body(&body, 0.2, 10., 0., 0., true);
    assert!(!contact.bottom && center.y == 1.5);
    assert_eq!(contact.rim.y, 0.);
}
