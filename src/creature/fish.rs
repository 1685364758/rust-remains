//! UnitFish steers on the actor clock. The terrain solver reflects the
//! current course between observations, including during a committed lunge.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Phase {
    #[default]
    Rest,
    Patrol,
    Search,
    Hunt,
    Windup,
    Lunge,
    Withdraw,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Swim {
    phase: Phase,
    pub(super) direction: Vec2,
    distance: f32,
}

impl Swim {
    pub(super) fn active(&self) -> bool {
        !matches!(self.phase, Phase::Rest | Phase::Patrol)
    }

    pub(super) fn alert(&mut self) {
        self.phase = Phase::Search;
    }

    pub(super) fn lunging(&self) -> bool {
        self.phase == Phase::Lunge
    }

    fn plan(&mut self, remaining: &mut u8, memory: u8, wet: bool) {
        use Phase::*;
        if *remaining > 0 {
            *remaining -= 1;
            return;
        }
        self.phase = match self.phase {
            Windup => Lunge,
            Lunge => Hunt,
            _ if memory == 0 => {
                self.direction = vec2(
                    if fastrand::bool() { 1. } else { -1. },
                    -(0.1 + fastrand::f32() * 0.2),
                );
                if fastrand::bool() { Patrol } else { Rest }
            }
            _ if memory < MEMORY => Search,
            _ if !wet && self.distance < 380. / TILE && fastrand::bool() => Windup,
            _ => Hunt,
        };
        *remaining = match self.phase {
            Windup | Lunge => 20,
            Rest | Patrol => fastrand::u8(40..90),
            _ => fastrand::u8(100..200),
        };
    }

    fn observe(&mut self, memory: &mut u8, immersed_target: bool, delta: Vec2) {
        if immersed_target {
            *memory = MEMORY + 10;
            if self.phase != Phase::Windup {
                self.phase = Phase::Hunt;
            }
        } else {
            *memory = memory.saturating_sub(1);
        }
        if self.active()
            && let Some(course) = delta.try_normalize()
        {
            self.direction = course;
            self.distance = delta.length();
        }
    }

    fn drive(&self, wet: bool) -> Vec2 {
        use Phase::*;
        // Unit.forces applies drag in water, without a maxSpeed clamp.
        // Both injured and uninjured pursuit use the same thrust.
        self.direction
            * match self.phase {
                Lunge => 3.,
                Patrol if wet => 0.2,
                Search | Hunt | Withdraw if wet => 1.,
                _ => 0.,
            }
    }
}

impl Brain {
    pub(super) fn swim(&mut self, stats: &Stats, body: &Body, view: &mut Perception) -> bool {
        let Mobility::Swim(mut swim) = self.mobility else {
            return false;
        };
        self.through = true;
        self.swimming = u8::from(body.wet);
        if body.wet && !body.lifted {
            self.velocity.y -= stats.water_gravity * SPEED;
            self.velocity *= 0.8;
        }
        if self.stun > 0 {
            self.stun -= 1;
            return false;
        }
        swim.plan(&mut self.decision, self.memory, body.wet);
        if self.decision % 10 == 1 {
            if !matches!(swim.phase, Phase::Lunge | Phase::Withdraw) {
                let observer = body.observer(stats, self.facing, self.level, self.notice_delay);
                let (contact, _) = self.scan_target(stats, body, observer, view);
                if contact == Detection::Heard {
                    self.target = heard_position(view.player);
                }
                let center = body.feet + Vec2::Y * body.size.y * 0.5;
                swim.observe(
                    &mut self.memory,
                    self.tracking
                        && if self.rival.is_some() {
                            body.room.wet(self.target)
                        } else {
                            view.player.immersed
                        },
                    self.target - center,
                );
            }
            if !body.wet {
                swim.direction.y = -swim.direction.y.abs();
                if self.ground.is_some() && !body.lifted {
                    self.velocity =
                        vec2((fastrand::f32() - 0.5) * 0.5, fastrand::f32()) * stats.jump * SPEED;
                }
            }
        }
        if swim.direction.x != 0. {
            self.facing = swim.direction.x.signum();
        }
        self.mobility = Mobility::Swim(swim);
        self.velocity += swim.drive(body.wet) * stats.acceleration * SPEED;
        self.tracking && (swim.lunging() || swim.phase == Phase::Hunt && self.shock == 0)
    }

    pub(super) fn fish_pose(&mut self) -> Clip {
        let Mobility::Swim(swim) = &self.mobility else {
            return Clip::Stay;
        };
        let tilt = if self.swimming == 0 { 4. } else { 3. };
        self.rotation = (self.facing * self.velocity.y / SPEED * tilt).to_radians();
        if self.swimming == 0 {
            Clip::Stay
        } else if swim.lunging() {
            Clip::Attack
        } else if swim.active() {
            Clip::Run
        } else {
            Clip::Plav
        }
    }

    pub(super) fn after_bite(&mut self) {
        if let Mobility::Swim(swim) = &mut self.mobility
            && fastrand::f32() < 0.25
        {
            swim.phase = Phase::Withdraw;
            self.tracking = false;
            self.decision = 40;
            self.target +=
                (vec2(fastrand::f32(), fastrand::f32()) - Vec2::splat(0.5)) * (800. / TILE);
        }
    }
}

#[test]
#[ignore = "requires compiled creature data"]
fn fish_tracks_a_wading_target_and_reflects_its_course_before_the_next_scan() {
    let data = &crate::content::CREATURES;
    let stats = &data.entries["fish1"].stats;
    let room = super::tests::arena();
    let body = Body {
        room: &room,
        feet: vec2(1., 2.),
        size: Vec2::splat(0.8),
        wet: true,
        lifted: false,
    };
    let mut player = Player::new(vec2(5., 1.525));
    let mut brain = Brain {
        mobility: Mobility::new(stats.rig, false),
        facing: 1.,
        decision: 12,
        ..default()
    };
    let mut senses = Senses::alerted();
    let mut journey = crate::play::Journey::default();
    let mut tick = |brain: &mut Brain, player: &Player| {
        brain.swim(
            stats,
            &body,
            &mut Perception {
                population: &mut default(),
                player,
                bonuses: &Bonuses::default(),
                senses: &mut senses,
                journey: &mut journey,
            },
        )
    };
    assert!(!tick(&mut brain, &player));
    assert_eq!(brain.memory, 0);
    assert_eq!(brain.velocity, Vec2::ZERO);
    player.immersed = true;
    for _ in 0..80 {
        tick(&mut brain, &player);
    }
    assert_eq!(brain.memory, MEMORY + 10);
    assert!((brain.velocity.x / SPEED - 10.).abs() < 0.01);
    let edge = Body {
        feet: vec2(7.6, 2.),
        ..body
    };
    let incoming = brain.velocity.x;
    brain.travel(&edge, 1. / crate::SIMULATION_HZ as f32, 0.);
    assert_eq!(brain.facing, -1.);
    assert!((brain.velocity.x + incoming * 0.2).abs() < 0.001);
    brain.decision = 5;
    tick(&mut brain, &player);
    assert!(brain.velocity.x < -incoming * 0.2);
}

#[test]
fn a_dry_lunge_commits_and_does_not_use_the_ground_melee_clock() {
    let mut swim = Swim {
        phase: Phase::Windup,
        direction: Vec2::X,
        distance: 1.,
    };
    let mut clock = 0;
    swim.plan(&mut clock, MEMORY, false);
    assert!(swim.lunging());
    assert_eq!(clock, 20);
    assert_eq!(swim.drive(false), Vec2::X * 3.);
    let mut brain = Brain {
        mobility: Mobility::Swim(swim),
        ..default()
    };
    assert!(brain.diving());
    assert!(brain.fish_pose() == Clip::Stay);
    brain.swimming = 1;
    assert!(brain.fish_pose() == Clip::Attack);
    assert!(brain.mode != Mode::Strike);
}
