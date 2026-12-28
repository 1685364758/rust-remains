//! UnitMsp can go back to sleep if the player ducks away during the warning.
use super::*;

pub(in crate::creature) fn spider_mount(
    room: &Room,
    center: &mut Vec2,
    size: Vec2,
) -> Option<Anchor> {
    let (mount, cell) = field::Mount::locate(room, center, size)?;
    if mount == field::Mount::Ceiling {
        center.y += 39. / TILE - size.y;
    }
    Some(Anchor::Surface(mount, cell))
}

impl Brain {
    // UnitMsp measures to the current centre of celUnit, not the last aim point.
    pub(in crate::creature) fn spider_triggered(
        &self,
        body: &Body,
        player: &Player,
        senses: &Senses,
    ) -> bool {
        if !self.awake || self.emission > 0 || !self.tracking || self.shock > 0 {
            return false;
        }
        let target = match self.rival {
            Some(entity) => senses.population.get(entity).map(|mark| mark.center),
            None => Some(player.feet + Vec2::Y * player.height(body.room) * 0.5),
        };
        target.is_some_and(|center| body.feet.distance_squared(center) < (100. / TILE).powi(2))
    }

    fn spider_decide(&mut self, x: f32) {
        if self.emission > 0 {
            self.emission -= 1;
            if self.emission == 0 {
                self.awake = self.tracking;
                self.memory = if self.awake { MEMORY + 10 } else { 0 };
                let dx = self.target.x - x;
                if self.awake && dx.abs() > 1. {
                    self.facing = dx.signum();
                }
            }
        } else if self.decision > 0 {
            self.decision -= 1;
        } else {
            self.awake = self.memory >= MEMORY;
            self.decision = if self.memory == 0 {
                fastrand::u8(40..80)
            } else {
                fastrand::u8(40..90)
            };
        }
    }

    pub(super) fn spider_step(&mut self, stats: &Stats, body: &Body, view: &mut Perception) {
        self.spider_decide(body.feet.x);
        let timer = if self.emission > 0 {
            self.emission
        } else {
            self.decision
        };
        if timer % 10 == 1 {
            let observer = body.observer(stats, self.facing, self.level, self.notice_delay);
            let (contact, _) = self.scan_target(stats, body, observer, view);
            if contact == Detection::Heard {
                self.target = heard_position(view.player);
            }
            if contact == Detection::None {
                self.memory = self.memory.saturating_sub(1);
            } else if self.emission == 0 {
                if self.memory == 0 && !self.awake {
                    self.emission = fastrand::u8(30..40);
                    self.decision = 0;
                } else {
                    self.awake = true;
                }
            }
        }
        if !self.awake {
            self.mode = Mode::Idle;
            self.through = false;
            return;
        }
        self.anchor = None;
        self.mode = Mode::Pursue;
        let delta = self.target - (body.feet + Vec2::Y * body.size.y);
        self.crawler_step(stats, body, delta);
    }
}

#[test]
#[ignore = "requires compiled spider stats"]
fn spider_detonates_near_its_attacker_without_spotting_a_neutral_player() {
    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let stats = &data.entries["msp"].stats;
    let room = crate::creature::tests::arena();
    let body = Body {
        room: &room,
        feet: vec2(2., 1.),
        size: Vec2::ONE,
        wet: false,
        lifted: false,
    };
    let player = Player::new(body.feet);
    let pet = World::new().spawn_empty().id();
    let mut senses = Senses::with_socks();
    let mut journey = crate::play::Journey::default();
    let mut brain = Brain::default();
    let far = vec2(6., 1.5);
    senses.population.add_companion((pet, far, Vec2::ONE));
    brain.register_hit(Some(Offender::Companion(pet)), body.feet, Vec2::NEG_X);
    senses
        .population
        .observe(Entity::PLACEHOLDER, stats.group(), &mut brain);
    brain.spider_step(
        stats,
        &body,
        &mut Perception {
            player: &player,
            bonuses: &Bonuses::default(),
            senses: &mut senses,
            journey: &mut journey,
        },
    );
    assert_eq!(brain.rival, Some(pet));
    assert_eq!(brain.target, far);
    assert!(!journey.in_battle());
    brain.emission = 1;
    brain.spider_decide(body.feet.x);
    assert!(brain.awake && !brain.spider_triggered(&body, &player, &senses));
    senses.population.add_companion((pet, body.feet, Vec2::ONE));
    assert!(brain.spider_triggered(&body, &player, &senses));
}

#[test]
#[ignore = "requires compiled spider stats"]
fn spider_drops_when_its_own_support_breaks_without_acquiring_a_target() {
    let game = crate::content::test_game();
    let data: CreatureData = game.decode("creatures").unwrap();
    let books: std::collections::BTreeMap<String, crate::room::expedition::Library> =
        game.decode("libraries").unwrap();
    let mut obj = books["random_plant"].encounters["msp"].clone();
    obj.enabled = true;
    obj.initialize_unit(None);
    for support in [ivec2(2, 3), ivec2(4, 3), ivec2(3, 4)] {
        let mut room = crate::creature::tests::arena();
        let index = (support.y * room.columns + support.x) as usize;
        room.tiles[index].solid = true;
        let mut pos = Position(vec2(3.5, 3. + 1. / TILE + obj.size[1] * 0.5));
        let (mut brain, mut resistance) =
            data.resident(&room, &obj, &mut pos, Health(obj.hp), false);
        brain.emission = 13;
        let start = pos.0;
        brain.check_mount(&room, &mut resistance);
        assert!(brain.anchor.is_some() && !brain.needs_offscreen_step(false));
        // A new surface on the other side must not take over the old mount.
        room.tiles[3 * 8 + if support.x == 2 { 4 } else { 2 }].solid = true;
        room.tiles[index].solid = false;
        brain.check_mount(&room, &mut resistance);
        assert!(brain.needs_offscreen_step(false));
        assert!(!brain.awake && !brain.tracking && brain.emission == 13);
        brain.step_displaced(
            &room,
            &obj,
            &mut pos,
            &mut resistance,
            [0; 3],
            1.,
            &data,
            &mut [],
        );
        assert!(pos.0.y < start.y && pos.0.x == start.x);
    }
}

#[test]
fn wall_spider_waits_for_confirmation_and_the_ceiling_precedes_side_walls() {
    let mut room = crate::creature::tests::arena();
    let size = Vec2::splat(30. / TILE);
    let feet = vec2(3.5, 3. + 1. / TILE);
    let mut center = feet + Vec2::Y * size.y * 0.5;
    room.tiles[3 * 8 + 2].solid = true;
    let side = spider_mount(&room, &mut center, size);
    assert_eq!(
        side,
        Some(Anchor::Surface(field::Mount::Wall(-1.), ivec2(2, 3)))
    );
    assert!(center.x < feet.x);
    let attached = center;
    assert_eq!(spider_mount(&room, &mut center, size), side);
    assert_eq!(attached, center);
    room.tiles[4 * 8 + 3].solid = true;
    let ceiling = spider_mount(&room, &mut center, size);
    assert_eq!(
        ceiling,
        Some(Anchor::Surface(field::Mount::Ceiling, ivec2(3, 4)))
    );
    let mut brain = Brain {
        emission: 1,
        anchor: ceiling,
        ..default()
    };
    brain.spider_decide(feet.x);
    assert!(!brain.awake && brain.anchor == ceiling);
    brain.tracking = true;
    brain.emission = 1;
    brain.spider_decide(feet.x);
    assert!(brain.awake);
    assert_eq!(brain.memory, MEMORY + 10);
}
