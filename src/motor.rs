//! Player-controlled motion in tiles and seconds. The animation clock and
//! the source's 30 Hz tuning are independent of the fixed update frequency.
use crate::{
    input::{Action, Controls},
    room::{Clip, REFERENCE_HZ, Room, TILE},
    terrain::{Platforms, Support, VerticalContact, body_columns},
};
use bevy::prelude::*;

mod cover;
#[cfg(feature = "physics")]
pub(crate) use cover::CoverProp;
pub(crate) use cover::Surfaces;

const SOURCE_SPEED: f32 = REFERENCE_HZ / TILE;
pub const GRAVITY: f32 = REFERENCE_HZ * SOURCE_SPEED; // World.ddy = 1

/// A field limits acceleration along gravity. Crossing a portal or a
/// field boundary must not erase incoming momentum in either direction.
pub(crate) fn fall_velocity(speed: f32, field: f32, gravity: f32, terminal: f32, dt: f32) -> f32 {
    let limit = -terminal * field;
    if field < 0. && speed < limit || field > 0. && speed > limit {
        speed.move_towards(limit, gravity * field.abs() * dt)
    } else {
        speed
    }
}

pub(crate) const CROUCH_RATIO: f32 = 0.5;
const RAT_SIZE: Vec2 = vec2(30. / TILE, 17. / TILE);
// Pers.defaultParams sets jumpdy in pixels per source frame.
pub(crate) const BASE_JUMP: f32 = 12.;
const WALK_STEP: f32 = 20. / TILE;
const JUMP_HOLD: f32 = 8.0 / REFERENCE_HZ;
// UnitPlayer decrements maxdjumpp (10) before the first airborne thrust.
const AIR_JUMP_HOLD: f32 = 9.0 / REFERENCE_HZ;
// Dash is a low horizontal dodge. Keep the original recovery and evasion
// windows independent of the launch velocity and the visual trail.
const DASH_SPEED: f32 = 27. * SOURCE_SPEED;
const DASH_LIFT: f32 = 1.25 * SOURCE_SPEED;
const DASH_BLUR: f32 = 6.;
const KICK_HIT: f32 = 8.0 / REFERENCE_HZ;
const KICK_LENGTH: f32 = 13.0 / REFERENCE_HZ;

// Swimming, climbing and levitation use the same source-frame damping.
// Keep their integration order: a directed impulse is capped only after
// external forces, and inherited momentum may already exceed that cap.
const MOTION_DRAG: f32 = 0.8;

fn steering_limit(previous: f32, desired: f32, cap: f32) -> f32 {
    desired.clamp(previous.min(-cap), previous.max(cap))
}

// Unit.damageWall tests the normal component, then scales damage by the
// entire incoming speed, before the collision removes that component.
pub(crate) fn wall_impact_scale(velocity: Vec2, normal: f32) -> Option<f32> {
    const THRESHOLD: f32 = 12. * SOURCE_SPEED;
    (normal.abs() > THRESHOLD).then(|| velocity.length() / THRESHOLD)
}

pub(crate) fn thrown_unit_damage(velocity: Vec2, normal: f32, damwall: f32) -> Option<f32> {
    let scale = wall_impact_scale(velocity, normal)?;
    (damwall > 0.).then_some(scale * damwall * 0.5)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoofStroke {
    Front,
    Crouched,
    Low,
    Rear,
}

impl Strike {
    pub fn rear(self) -> bool {
        self.stroke == HoofStroke::Rear
    }
    pub fn low(self) -> bool {
        self.stroke == HoofStroke::Low
    }
    pub(crate) fn reach(self) -> f32 {
        if self.rear() { 70. / TILE } else { 60. / TILE }
    }
    pub(crate) fn near(self) -> f32 {
        if self.low() { 0. } else { 20. / TILE }
    }
    pub(crate) fn direction(self) -> Vec2 {
        let dir = f32::from(self.facing);
        match self.stroke {
            HoofStroke::Rear => vec2(-dir, 0.1),
            HoofStroke::Front | HoofStroke::Crouched => vec2(dir, 0.1),
            HoofStroke::Low => vec2(dir, -1.).normalize(),
        }
    }
    #[cfg(feature = "client")]
    pub(crate) fn pitch(self) -> f32 {
        if !self.low() {
            return 0.;
        }
        // Pose the hoof from the normal 30px line down to the 10px line.
        let t = if self.elapsed < KICK_HIT {
            self.elapsed / KICK_HIT
        } else {
            (KICK_LENGTH - self.elapsed) / (KICK_LENGTH - KICK_HIT)
        };
        -f32::from(self.facing) * ((20. / TILE) / self.reach()).atan() * t * t * (3. - 2. * t)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Strike {
    pub stroke: HoofStroke,
    pub facing: i8,
    pub elapsed: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct Shelf {
    pub id: Entity,
    pub top: Vec2,
    /// A driven platform can rise through falling feet during this tick.
    pub previous_top: Option<f32>,
    pub width: f32,
    pub mat: u8,
}

impl Shelf {
    fn spans(&self, x: f32, width: f32) -> bool {
        (x - self.top.x).abs() <= (width + self.width) * 0.5
    }
}

// One-way surfaces share one policy. Dropping onto a lower part of the
// same rigid body is the only case where a specific shelf stays eligible.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ShelfPass {
    All,
    Lower(Entity),
    Ignore,
}

#[derive(Component, Debug, Clone)]
#[require(Controls)]
#[cfg_attr(feature = "physics", require(crate::play::PlayerId))]
pub struct Player {
    pub feet: Vec2,
    pub previous: Vec2,
    pub velocity: Vec2,
    // The room border clips displacement like a wall. Keep the velocity
    // that actually crossed it until the adjacent room accepts the move.
    pub(crate) outward: Vec2,
    pub facing: i8,
    /// Includes forced running, excludes recoil, knockback and moving platforms.
    pub(crate) walking: bool,
    pub support: Option<Support>,
    support_mat: u8,
    metal_touch: Option<Vec2>,
    slope: i8,
    pub ladder: i8,
    rat: bool,
    pub crouched: bool,
    pub swimming: bool,
    pub(crate) immersed: bool,
    wade_timer: f32,
    pub strike: Option<Strike>,
    pub pose: Pose,
    // Replaying movement on a client must not roll the next hit or jam.
    idle_rng: fastrand::Rng,
    pub riding: Option<(Entity, Vec2)>,
    // One drop command moves to the next surface on the same body.
    step_down: Option<Entity>,
    /// Downward tiles/s before the motor clipped this tick's landing.
    pub(crate) landing_speed: f32,
    pub(crate) thrown_impact: Option<(Vec2, f32)>,
    pub(crate) force_stomp: bool,
    punch_pending: bool,
    jump_time: f32,
    jumping: bool,
    /// Hard inventory checks the button even if a low ceiling blocks takeoff.
    pub(crate) grounded_jump_pressed: bool,
    aerial: Aerial,
    pub(crate) air_jump: f32,
    pub(crate) can_hover: bool,
    pub(crate) magic_glow: f32,
    down_time: f32,
    up_frames: f32,
    pub(crate) armor_requested: bool,
    cover: Option<cover::Cover>,
    pub(crate) fetter: Option<Vec2>,
    run_time: f32,
    dash_cooldown: f32,
    kinetic_frames: f32,
    pub(crate) crystal: bool,
    recoil: f32,
    pub stamina: f32,
    exhausted: bool,
    pub(crate) exertion: Exertion,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Aerial {
    Ready,
    Boost,
    Resisting,
    Hover { rising: bool, drift: Vec2 },
    Flight { phase: f32, boosting: bool },
    Interrupted,
    Spent,
}

impl Aerial {
    const TAKEOFF: Self = Self::Flight {
        phase: 0.,
        boosting: false,
    };
}

// Resolved once from the current Controls, after item use. A forced run
// can move the body but cannot supply a lateral jump or spend wing mana.
#[derive(Clone, Copy)]
struct Steering {
    manual: i8,
    axis: i8,
    thrust: i8,
    sideways: bool,
    up: bool,
    down: bool,
    run: bool,
    sprint: bool,
    interact: bool,
}

// UnitPlayer.setSpeeds first caps walking. Only the run multiplier
// receives a second cap. All slower gaits derive from that same walk.
struct Gait {
    walk: f32,
    run: f32,
    climb: f32,
    crawl: f32,
    traction: f32,
    jump: f32,
    mobile: bool,
}

#[derive(Clone, Copy)]
struct Drive {
    cap: f32,
    acceleration: f32,
}

impl Drive {
    fn accelerate(self, vx: &mut f32, axis: i8, dt: f32) {
        let sign = f32::from(axis);
        if axis != 0 && *vx * sign < self.cap {
            *vx = vx.move_towards(sign * self.cap, self.acceleration * dt);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Exertion {
    pub ground_drag: f32,
    pub knocked: f32,
    pub weapon_speed: f32,
    pub fetter_radius: f32,
    pub run_noise: f32,
    pub ear_mult: f32,
    pub burden: u8,
    pub swim_speed: f32,
    pub swim_gravity: f32,
    pub can_fly: bool,
    pub lift_ratio: f32,
    pub fast_flight: f32,
    pub disoriented: bool,
    pub panic: bool,
    pub lifted: bool,
    pub thrown: bool,
    pub forced_attack: bool,
    pub breathless: bool,
    pub battle: bool,
    pub torso: crate::pip_data::TorsoTrauma,
    pub walk_mult: f32,
    pub run_mult: f32,
    pub jump: f32,
}

impl Default for Exertion {
    fn default() -> Self {
        Self {
            ground_drag: 1.,
            knocked: 1.,
            weapon_speed: 1.,
            fetter_radius: 0.,
            run_noise: 200.,
            ear_mult: 1.,
            burden: 0,
            swim_speed: 1.,
            swim_gravity: 1.,
            can_fly: false,
            lift_ratio: 0.25,
            fast_flight: 1.,
            disoriented: false,
            panic: false,
            lifted: false,
            thrown: false,
            forced_attack: false,
            breathless: false,
            battle: false,
            torso: Default::default(),
            walk_mult: 1.,
            run_mult: 2.,
            jump: BASE_JUMP,
        }
    }
}

impl Exertion {
    fn gait(&self, room: &Room) -> Gait {
        // Safe rooms waive weight penalties. Dash still checks raw burden.
        let burden = if room.base || room.practice() {
            0
        } else {
            self.burden
        };
        let (limit, traction, jump) = match burden {
            0 => (100. * SOURCE_SPEED, 1., 1.),
            1 => (7. * SOURCE_SPEED, 0.7, 1.),
            2 => (3.5 * SOURCE_SPEED, 0.5, 0.5),
            _ => (0., 0.1, 0.),
        };
        let walk = (room.player.speed * self.walk_mult).min(limit);
        Gait {
            walk,
            run: (walk * self.run_mult).min(limit),
            climb: walk * 0.75,
            crawl: walk * 0.5,
            traction,
            jump,
            mobile: burden < 3,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct LedgePose {
    frame: f32,
    past_center: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    gaze: Gaze,
    pub clip: Clip,
    pub elapsed: f32,
    // UnitPlayer.t_walk continues across ground clips, unlike the visual frame.
    walk_phase: u32,
    walk_wait: f32,
    climb_frame: u32,
    blink_counter: f32,
    eye: u8,
    pub(crate) iris_shift: [i8; 2],
    shock: f32,
    idle_phase: f32,
    balance: Option<LedgePose>,
    ground_time: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Gaze {
    aim: f32,
    target: f32,
    angle: f32,
    #[cfg(feature = "client")]
    history: crate::motion::ControlHistory<f32>,
    still: f32,
    elapsed: f32,
}

impl Gaze {
    fn update(&mut self, aim: f32, cover: bool, dt: f32, rng: &mut fastrand::Rng) {
        self.elapsed += dt * REFERENCE_HZ;
        let aim = aim.clamp(-85., 85.);
        while self.elapsed >= 1. {
            self.elapsed -= 1.;
            #[cfg(feature = "client")]
            self.history.push(self.angle);
            let mut divisor = 3.;
            if cover {
                self.target = 25.;
            } else if (self.aim - aim).abs() > 1. {
                self.target = aim;
                self.still = 0.;
            } else {
                divisor = 6.;
                self.still += 1.;
                if self.still >= 100. {
                    self.still = 100. - rng.u8(10..110) as f32;
                    self.target = rng.f32() * 70. - 25.;
                }
            }
            let delta = self.target - self.angle;
            self.angle = if delta.abs() <= 1. {
                self.target
            } else {
                self.angle + delta / divisor
            }
            .clamp(-35., 55.);
            self.aim = aim;
        }
    }
}

impl Player {
    pub(crate) fn look_at(&mut self, cursor: Option<Vec2>, dt: f32) {
        let aim = cursor
            .filter(|p| p.is_finite())
            // Flash uses -(celY - Y). World Y increases upwards here.
            .map_or(self.pose.gaze.aim, |p| (p.y - self.feet.y) * TILE / 10.);
        self.pose
            .gaze
            .update(aim, self.in_cover(), dt, &mut self.idle_rng);
    }
}

impl Pose {
    // Entry points in body_levit_484 (zero based).
    const HOVER_LOOP: f32 = 16.;
    const HOVER_FROM_FALL: f32 = 50.;
    const HOVER_RELEASE: f32 = 66.;

    pub(crate) fn pitch(&self) -> i8 {
        if matches!(self.clip, Clip::Die | Clip::Res) {
            return 0;
        }
        self.gaze.angle.round() as i8
    }

    pub fn eye(&self) -> u8 {
        self.eye
    }

    #[cfg(feature = "client")]
    pub(crate) fn display_pitch(&self, t: f32) -> i8 {
        let phase = crate::motion::control_phase(self.gaze.elapsed, t);
        let (a, b, f) = self.gaze.history.segment(self.gaze.angle, phase);
        (a + (b - a) * f).round() as i8
    }

    /// One-based, with separate ranges for drifting and dropping straight down.
    fn air_phase(&self, velocity: Vec2, facing: i8) -> f32 {
        let step = velocity / SOURCE_SPEED;
        let flash_dy = -step.y;
        if self.clip == Clip::Jump {
            (16.0 + flash_dy).clamp(1.0, 32.0)
        } else if flash_dy > 2.0 && step.x.abs() < 6.0 {
            (31.0 + flash_dy).clamp(33.0, 42.0)
        } else {
            (16.0 + step.x * f32::from(facing)).clamp(1.0, 32.0)
        }
    }

    fn air_frame(&self, velocity: Vec2, facing: i8) -> usize {
        self.air_phase(velocity, facing).round() as usize
    }

    fn next_rung(frame: u32, up: bool) -> u32 {
        match (up, frame) {
            (true, 0 | 12) => 1,
            (true, n) => n + 1,
            (false, 0 | 1) => 12,
            (false, n) => n - 1,
        }
    }

    pub fn frame(&self, velocity: Vec2, facing: i8, length: usize) -> usize {
        self.frame_at(
            velocity,
            facing,
            length,
            (self.elapsed * REFERENCE_HZ) as usize,
        )
    }

    fn frame_at(&self, velocity: Vec2, facing: i8, length: usize, frame: usize) -> usize {
        let selected = match self.clip {
            Clip::Climb => self.climb_frame as usize,
            Clip::Balance => self.balance.map_or(0, |p| p.frame.round() as usize),
            Clip::Jump | Clip::Fall => self.air_frame(velocity, facing) - 1,
            Clip::TrotUp | Clip::TrotDown if velocity.x == 0. => 0,
            Clip::Walk | Clip::Trot | Clip::TrotUp | Clip::TrotDown if frame > 0 && length > 1 => {
                1 + (frame - 1) % (length - 1)
            }
            Clip::Crawl | Clip::Run | Clip::Swim => frame % length,
            _ => frame,
        };
        selected.min(length - 1)
    }

    /// Advance within the current take only. Air and ledge poses follow the
    /// player's motion rather than the elapsed time of the clip.
    #[cfg(feature = "client")]
    pub(crate) fn display_frames(
        &self,
        velocity: Vec2,
        facing: i8,
        length: usize,
        t: f32,
    ) -> (usize, usize, f32) {
        use Clip::*;
        let tick = self.elapsed * REFERENCE_HZ;
        let mut clock = crate::motion::control_phase(tick, t).max(0.);
        // A timeline jump must not look back into an unrelated take.
        if self.clip == Levitate {
            for entry in [Self::HOVER_LOOP, Self::HOVER_FROM_FALL, Self::HOVER_RELEASE] {
                if tick >= entry {
                    clock = clock.max(entry);
                }
            }
        }
        let i = clock as usize;
        let at = |n| self.frame_at(velocity, facing, length, n);
        match self.clip {
            Jump | Fall | Balance => {
                let phase = if self.clip == Balance {
                    self.balance.map_or(0., |p| p.frame)
                } else {
                    self.air_phase(velocity, facing) - 1.
                };
                (phase as usize, phase.ceil() as usize, phase.fract())
            }
            // The cover clock can stop on an interior key. Looking back
            // while stopped would replay the last quarter on every tick.
            CoverRecess | CoverEdge | CoverCenter => {
                (at(tick as usize), at(tick.ceil() as usize), tick.fract())
            }
            Climb if self.climb_frame != 0 => {
                let up = velocity.y > 0.;
                let from = if i < tick as usize {
                    Self::next_rung(self.climb_frame, !up)
                } else {
                    self.climb_frame
                };
                (
                    from as usize,
                    Self::next_rung(from, up) as usize,
                    clock.fract(),
                )
            }
            _ => (at(i), at(i + 1), clock.fract()),
        }
    }

    // UnitPlayer.getStayFrame maps overhang to four sequences of eleven poses.
    // Convert once to the zero-based index of the exported stay[27..70].
    fn balance_frame(
        x: f32,
        width: f32,
        span: Vec2,
        facing: i8,
        crouched: bool,
    ) -> Option<LedgePose> {
        let left = 0.5 + (span.x - x) / width;
        let right = 0.5 + (x - span.y) / width;
        let (front, back) = if facing > 0 {
            (right, left)
        } else {
            (left, right)
        };
        let (base, threshold, scale) = if crouched {
            (22, 0., 10.)
        } else {
            (0, 0.3, 13.)
        };
        for (amount, offset) in [(front, 0), (back, 11)] {
            if amount > threshold && amount < 1. {
                return Some(LedgePose {
                    frame: (base + offset) as f32 + (amount - threshold) * scale,
                    past_center: amount > 0.5,
                });
            }
        }
        None
    }

    fn sample(
        &mut self,
        mut clip: Clip,
        dy: f32,
        dt: f32,
        hovering: bool,
        compelled: bool,
        rng: &mut fastrand::Rng,
    ) {
        // UnitPlayer.animate uses the extended pose while crawling only
        // after the center has passed the supporting edge.
        if self.balance.is_some_and(|edge| {
            matches!(clip, Clip::Idle | Clip::Crouch)
                || edge.past_center && matches!(clip, Clip::Crawl | Clip::Roll)
        }) {
            clip = Clip::Balance;
        } else if clip == Clip::Idle {
            if matches!(self.clip, Clip::FreeOne | Clip::FreeTwo | Clip::FreeThree) {
                if self.elapsed + dt < 49. / REFERENCE_HZ {
                    clip = self.clip;
                }
            } else {
                self.idle_phase += dt * REFERENCE_HZ;
                if self.idle_phase >= 1. {
                    self.idle_phase -= 1.;
                    if rng.f32() < 0.01 {
                        clip = [Clip::FreeOne, Clip::FreeTwo, Clip::FreeThree][rng.usize(0..3)];
                    }
                }
            }
        }
        // Eye frames advance independently of locomotion. An existing blink
        // finishes before shock can open the eye again (UnitPlayer.animate).
        self.shock = (self.shock - dt * REFERENCE_HZ).max(0.);
        if self.eye != 3 {
            self.eye = if compelled || self.shock > 0. { 2 } else { 1 };
        }
        let previous = self.blink_counter;
        self.blink_counter -= dt * REFERENCE_HZ;
        if previous > 5. && self.blink_counter <= 5. && self.eye == 1 {
            self.eye = 3;
        }
        if previous > 1. && self.blink_counter <= 1. {
            self.eye = 1;
        }
        // UnitPlayer.animate rolls once per ten authored frames, not per
        // physics step. A blink replaces the nested iris with a fresh one.
        let frame = self.blink_counter.ceil() as i32;
        if self.eye == 3 {
            self.iris_shift = [0; 2];
        } else if frame % 10 == 3 && frame != previous.ceil() as i32 && rng.f32() < 0.2 {
            let [x, y] = self.iris_shift;
            // Preserve the authored registration of each eye shape. The
            // default iris at x=-13 moves between -20 and -11.
            self.iris_shift = [
                (x + (rng.f32() * 8. - 4.).round() as i8).clamp(-7, 2),
                (y + (rng.f32() * 4. - 2.).round() as i8).clamp(-2, 2),
            ];
        }
        if self.blink_counter <= -1. {
            self.blink_counter += 1. + rng.u32(50..250) as f32;
        }
        let old = self.clip;
        let before = (self.elapsed * REFERENCE_HZ) as u32;
        if old != clip {
            self.elapsed = 0.;
            self.clip = clip;
            self.climb_frame = 0;
        } else {
            self.elapsed += dt;
        }
        if clip == Clip::Levitate {
            // body_levit_484: enter from a fall at 51, redirect 50 and 65
            // to 17, release at 67 and stop at 75 (last exported sample).
            let frame = self.elapsed * REFERENCE_HZ;
            if !hovering {
                self.elapsed = self.elapsed.max(Self::HOVER_RELEASE / REFERENCE_HZ);
            } else if old == Clip::Fall {
                self.elapsed = Self::HOVER_FROM_FALL / REFERENCE_HZ;
            } else if before < 49 && frame >= 49. || frame >= 64. {
                self.elapsed = (Self::HOVER_LOOP + frame.fract()) / REFERENCE_HZ;
            }
        }
        if clip == Clip::Climb {
            if dy == 0. {
                self.climb_frame = 0;
                self.elapsed = 0.;
            } else if self.climb_frame == 0 || (self.elapsed * REFERENCE_HZ) as u32 != before {
                self.climb_frame = Self::next_rung(self.climb_frame, dy > 0.);
            }
        }
    }
}

/// One-shot simulation signals. Presentation consumes these even on frames
/// containing multiple FixedUpdate invocations.
#[derive(Message, Debug, Clone, Copy)]
pub enum MotionEvent {
    Strike(Strike),
    AirJump(Vec2),
    Land {
        x: f32,
        speed: f32,
        mat: u8,
    },
    /// Mixer-only landing. Residents raise their own AI noise at the source.
    UnitLand {
        x: f32,
        mat: u8,
        attenuation: f32,
    },
    Water {
        x: f32,
        vy: f32,
    },
    /// World position and width, with speed in pixels per reference frame.
    Splash {
        position: Vec2,
        width: f32,
        speed: f32,
        count: u32,
    },
    Step {
        x: f32,
        clip: Clip,
        phase: u32,
        mat: u8,
        attenuation: f32,
    },
}

impl MotionEvent {
    #[cfg(feature = "physics")]
    pub(crate) fn drip(feet: Vec2, height: f32) -> Self {
        Self::Splash {
            position: feet + Vec2::Y * (height * 0.25),
            speed: 0.,
            width: 0.,
            count: 1,
        }
    }

    pub(crate) fn unit_splash(feet: Vec2, height: f32, vy: f32, mass: f32) -> Self {
        let speed = vy.abs() / SOURCE_SPEED;
        Self::Splash {
            position: feet + Vec2::Y * (height * 0.25 + vy / REFERENCE_HZ),
            speed,
            width: 0.,
            count: (speed * mass * 2. + 1.) as u32,
        }
    }
}

impl Player {
    /// Unit.getXmlParam normalizes Littlepip's 50 kg by 50, as for scenery.
    pub const MASS: f32 = 1.;
    pub(crate) const LAND_SPEED: f32 = 5. * SOURCE_SPEED;

    pub(crate) fn audible_landing(&self) -> Option<f32> {
        (!self.rat && self.landing_speed > Self::LAND_SPEED).then_some(self.landing_speed)
    }

    /// Horizontal blur in source pixels. The dodge window ends before
    /// the visual tail has finished fading.
    pub fn dash_blur(&self) -> f32 {
        let elapsed = (1. - self.dash_cooldown) * REFERENCE_HZ;
        DASH_BLUR * ((20. - elapsed) / 10.).clamp(0., 1.)
    }

    pub fn evading(&self) -> bool {
        self.kinetic_frames > 0. || self.dash_cooldown > 1. - 10. / REFERENCE_HZ
    }

    #[cfg(feature = "physics")]
    pub(crate) fn kinetic_dash(&mut self, offset: Vec2, speed: f32) {
        let travel = offset.length() * TILE / speed;
        self.kinetic_frames = if travel < 15. {
            (travel.round() + 1.).max(7.)
        } else {
            15.
        };
        self.release_anchors();
        self.jump_time = 0.;
        // Obj.norma limits the impulse without stretching a close aim to
        // maximum speed. The spell starts the 20-frame levitation glow.
        self.velocity += offset.clamp_length_max(speed / TILE) * REFERENCE_HZ;
        self.magic_glow = 1.;
    }

    #[cfg(feature = "physics")]
    pub(crate) fn knockback(&mut self, impulse: Vec2) {
        if impulse != Vec2::ZERO {
            // Unit.otbros scales bullet and blast impulses before the cap.
            let scatter = 0.8 + 0.4 * fastrand::f32();
            self.velocity += impulse * (scatter * self.exertion.knocked / Self::MASS).min(3.);
        }
    }

    /// UnitPlayer.pinok takes the raw impact, while shok uses actual HP loss.
    /// Returns whether the impact also dislodges the telekinetic target.
    pub fn impact(&mut self, fraction: f32, shock: u8) -> bool {
        self.recoil = (self.recoil + fraction * 200. * self.exertion.knocked).min(100.);
        if self.recoil > 30. {
            self.ladder = 0;
        }
        if self.recoil > 60. && self.hovering().is_some() {
            self.aerial = Aerial::Interrupted;
        }
        self.startle(shock);
        self.recoil > 60.
    }

    pub(crate) fn startle(&mut self, shock: u8) {
        self.pose.shock = self.pose.shock.max(f32::from(shock));
        if self.pose.eye == 1 && shock > 0 {
            self.pose.eye = 2;
        }
    }

    /// Damage can arrive in any combat phase. Claim the old hold before
    /// the next control pass, preserving a fresh press between ticks.
    #[cfg(feature = "physics")]
    pub(crate) fn release_interrupted_hover(&mut self, input: &mut Controls) {
        if self.aerial == Aerial::Interrupted {
            self.aerial = Aerial::Spent;
            let button = input.hover_button();
            if !input.pressed(button) {
                input.consume(&[button]);
            }
        }
    }

    #[cfg(feature = "physics")]
    pub(crate) fn staggered(&self) -> bool {
        self.recoil > 0.
    }

    #[cfg(feature = "physics")]
    pub(crate) fn shock_shadow(&mut self) {
        self.recoil = 90.;
    }

    /// UnitPlayer checks tykMat before the ladder, standing and water
    /// probes. The contact is measured from the feet in source pixels.
    #[cfg(feature = "physics")]
    pub(crate) fn conductive_contact(&self) -> Option<Vec2> {
        let point = if let Some(offset) = self.metal_touch {
            offset
        } else if self.ladder != 0 {
            vec2(20. * f32::from(self.facing), 10.)
        } else if self.support.is_some() && self.support_mat == 1 {
            vec2((fastrand::f32() - 0.5) * 50., -20.)
        } else {
            return None;
        };
        Some(self.feet + point / TILE)
    }

    fn spend(&mut self, frames: f32) {
        if self.exertion.battle {
            self.stamina -= 5. * self.exertion.torso.stamina_run * frames;
        }
    }

    fn spend_jump(&mut self) {
        if self.stamina > -100. {
            self.spend(20.);
        }
    }

    // UnitPlayer.actions updates stamina and pinok after movement.
    fn finish_motion(&mut self, running: bool, dt: f32, emit: &mut impl FnMut(MotionEvent)) {
        // WKick retains the type of attack, but takes the direction from
        // the owner after control and movement on the frame of contact.
        if let Some(strike) = &mut self.strike {
            let last = strike.elapsed;
            strike.facing = self.facing;
            strike.elapsed += dt;
            if last < KICK_HIT && strike.elapsed >= KICK_HIT {
                emit(MotionEvent::Strike(*strike));
            }
            if strike.elapsed >= KICK_LENGTH {
                self.strike = None;
            }
        }
        let frames = dt * REFERENCE_HZ;
        let decay = if self.support.is_some() || self.ladder != 0 {
            1.
        } else {
            3.
        };
        self.recoil = (self.recoil - decay * frames).max(0.);
        if running {
            if self.stamina > 0. {
                self.spend(frames);
            } else {
                self.exhausted = true;
            }
        } else if self.stamina < 1000. {
            self.stamina =
                (self.stamina + 2. * self.exertion.torso.stamina_recovery * frames).min(1000.);
            if self.stamina > 200. {
                self.exhausted = false;
            }
        }
    }

    pub fn new(feet: Vec2) -> Self {
        Self {
            feet,
            previous: feet,
            velocity: Vec2::ZERO,
            outward: Vec2::ZERO,
            facing: 1,
            walking: false,
            support: None,
            support_mat: 0,
            metal_touch: None,
            slope: 0,
            ladder: 0,
            rat: false,
            crouched: false,
            swimming: false,
            immersed: false,
            wade_timer: 0.,
            strike: None,
            idle_rng: fastrand::Rng::new(),
            pose: Pose {
                gaze: Gaze::default(),
                clip: Clip::Idle,
                elapsed: 0.,
                walk_phase: 3,
                walk_wait: 0.,
                climb_frame: 0,
                blink_counter: 300.,
                eye: 1,
                iris_shift: [0; 2],
                shock: 0.,
                idle_phase: 0.,
                balance: None,
                ground_time: 0.,
            },
            riding: None,
            step_down: None,
            landing_speed: 0.,
            thrown_impact: None,
            force_stomp: false,
            punch_pending: false,
            jump_time: 0.,
            jumping: false,
            grounded_jump_pressed: false,
            aerial: Aerial::Ready,
            air_jump: 0.,
            can_hover: false,
            magic_glow: 0.,
            down_time: 0.,
            up_frames: 0.,
            armor_requested: false,
            cover: None,
            fetter: None,
            run_time: 0.,
            dash_cooldown: 0.,
            kinetic_frames: 0.,
            crystal: false,
            recoil: 0.,
            stamina: 1000.,
            exhausted: false,
            exertion: default(),
        }
    }

    pub fn rat_form(&self) -> bool {
        self.rat
    }

    pub fn standing_size(&self, room: &Room) -> Vec2 {
        if self.rat {
            RAT_SIZE
        } else {
            vec2(room.player.width, room.player.height)
        }
    }

    pub fn size(&self, room: &Room) -> Vec2 {
        let mut size = self.standing_size(room);
        if self.crouched {
            size.y *= CROUCH_RATIO;
        }
        size
    }

    /// Center and full size in the current stance.
    pub(crate) fn bounds(&self, room: &Room) -> (Vec2, Vec2) {
        let size = self.size(room);
        (self.feet + Vec2::Y * size.y * 0.5, size)
    }

    pub(crate) fn center(&self, room: &Room) -> Vec2 {
        self.bounds(room).0
    }

    pub(crate) fn rect(&self, room: &Room) -> Rect {
        let (center, size) = self.bounds(room);
        Rect::from_center_size(center, size)
    }

    pub fn height(&self, room: &Room) -> f32 {
        self.size(room).y
    }

    fn try_stand(&mut self, room: &Room) {
        if self.crouched && room.clear_for(self.feet, self.standing_size(room)) {
            self.crouched = false;
        }
    }

    fn airborne(&self) -> bool {
        self.support.is_none() && self.ladder == 0 && !self.swimming
    }

    fn dry_footing(&self) -> bool {
        self.support.is_some() && self.slope == 0 && !self.immersed && !self.swimming
    }

    fn place_feet(&mut self, hit: &VerticalContact) {
        self.feet.y = hit.y;
        self.support = hit.support;
        self.support_mat = hit.mat;
        self.slope = hit.slope;
    }

    // Unit.checkWater tests the lower quarter for contact but only the
    // upper quarter for swimming. A short, crouching body uses one probe.
    fn check_water(&mut self, room: &Room, dt: f32, emit: &mut impl FnMut(MotionEvent)) {
        let height = self.height(room);
        self.swimming = room.swimming_at(self.feet, height);
        // Unit.checkWater clears stay even on a solid pool floor. A
        // flooded crawlspace still needs room to unfold the full collider.
        if self.swimming {
            self.support = None;
            self.riding = None;
            self.slope = 0;
            self.pose.balance = None;
            self.pose.ground_time = 0.;
            self.try_stand(room);
        }
        let immersed = self.swimming || room.wading_at(self.feet, height);
        if immersed != self.immersed {
            self.immersed = immersed;
            emit(MotionEvent::unit_splash(
                self.feet,
                height,
                self.velocity.y,
                Self::MASS,
            ));
            if self.velocity.y.abs() > 5. * SOURCE_SPEED {
                emit(MotionEvent::Water {
                    x: self.feet.x,
                    vy: self.velocity.y,
                });
            }
        }
        if immersed && !self.swimming && self.velocity.x.abs() > 3. * SOURCE_SPEED {
            self.wade_timer -= dt * REFERENCE_HZ;
            while self.wade_timer < 0. {
                emit(MotionEvent::Splash {
                    position: self.feet + Vec2::Y * height * 0.25,
                    width: self.size(room).x,
                    speed: 0.,
                    count: 1,
                });
                self.wade_timer += 1.;
            }
        } else {
            self.wade_timer = 0.;
        }
    }

    // Unit.run clips these bodies against solid tiles without setting stay.
    fn can_land(&self) -> bool {
        !self.flying() && self.hovering().is_none() && !self.exertion.lifted && !self.swimming
    }

    #[cfg(feature = "physics")]
    pub(crate) fn stop_at_bottom(&mut self) {
        // A downward probe suppresses the border's artificial ground contact.
        // Restore it if the next room is unavailable or cannot accept us.
        if self.outward.y < 0. && self.feet.y == 0. && self.can_land() {
            self.ladder = 0;
            self.velocity.y = 0.;
            self.support = Some(Support::Ground);
            self.jumping = false;
            self.aerial = Aerial::Ready;
        }
    }

    // UnitPlayer.outLoc uses the same resolved jumpdy as takeoff, without
    // the encumbrance multiplier applied by UnitPlayer.control.
    fn jump_speed(&self) -> f32 {
        self.exertion.jump * SOURCE_SPEED
    }

    #[cfg(any(feature = "physics", test))]
    pub(crate) fn jump_from_edge(&mut self, room: &Room) {
        self.ladder = 0;
        self.velocity = vec2(
            room.player.speed * f32::from(self.facing),
            self.jump_speed(),
        );
    }

    // Keep the lower-quarter sample height. A narrow updraft must keep
    // accelerating a diagonal landing until the body clears its side.
    fn gravity_field(point: Vec2, width: f32, sample: impl Fn(Vec2) -> f32) -> f32 {
        let center = sample(point);
        if center != 1. {
            return center;
        }
        body_columns(point.x, width)
            .filter(|&x| x != point.x.floor() as i32)
            .map(|x| sample(vec2(x as f32 + 0.5, point.y)))
            .find(|&field| field < 0.)
            .unwrap_or(center)
    }

    fn apply_gravity(&mut self, field: f32, gravity: f32, terminal: f32, dt: f32) {
        if field < 0. {
            self.velocity.x *= 0.8_f32.powf(dt * REFERENCE_HZ);
        }
        self.velocity.y = fall_velocity(self.velocity.y, field, gravity, terminal, dt);
    }

    fn levitate(&mut self, drift: Vec2, pull: Vec2, cap: f32, dt: f32) {
        let drag = MOTION_DRAG.powf(dt * REFERENCE_HZ);
        self.velocity = self.velocity * drag + pull * ((1. - drag) / (1. - MOTION_DRAG));
        let external = self.velocity.x;
        self.velocity += drift * (1. - drag);
        if self.crystal {
            // UnitPlayer.control applies sitSpeed after levitation. It
            // limits steering, not a hostile pull or inherited momentum.
            self.velocity.x = steering_limit(external, self.velocity.x, cap);
        }
    }

    #[cfg(feature = "physics")]
    pub(crate) fn fall_on_defeat(&mut self) {
        self.force_stomp = false;
        self.strike = None;
        self.ladder = 0;
        self.aerial = Aerial::Spent;
        self.kinetic_frames = 0.;
        self.punch_pending = false;
    }

    #[cfg(feature = "physics")]
    pub(crate) fn reshape(&mut self, feet: Vec2, rat: bool) {
        self.rat = rat;
        self.teleport(feet);
        self.up_frames = 0.;
        self.crouched = false;
        self.strike = None;
        self.aerial = Aerial::Ready;
        self.kinetic_frames = 0.;
        self.dash_cooldown = 0.;
    }

    #[cfg(feature = "physics")]
    pub(crate) fn respawn(&mut self, feet: Vec2) {
        *self = Player {
            rat: self.rat,
            ..Player::new(feet)
        };
    }

    #[cfg(feature = "physics")]
    pub(crate) fn refill_stamina(&mut self) {
        self.stamina = 1000.;
        self.exhausted = false;
    }

    #[cfg(feature = "client")]
    pub(crate) fn recover(&mut self) {
        self.refill_stamina();
        self.recoil = 0.;
        self.fetter = None;
        self.crystal = false;
        self.kinetic_frames = 0.;
        self.dash_cooldown = 0.;
        self.exertion = Default::default();
    }

    // Both instant moves and kinetic dashes release levitation without
    // spending an unused air jump or cancelling winged flight.
    #[cfg(any(feature = "physics", test))]
    pub(crate) fn release_anchors(&mut self) {
        self.cover = None;
        self.support = None;
        self.riding = None;
        self.ladder = 0;
        if self.hovering().is_some() {
            self.aerial = Aerial::Spent;
        }
    }

    #[cfg(any(feature = "physics", test))]
    pub(crate) fn teleport(&mut self, feet: Vec2) {
        self.release_anchors();
        self.force_stomp = false;
        self.previous = feet;
        self.feet = feet;
        self.step_down = None;
        self.outward = Vec2::ZERO;
    }

    #[cfg(any(feature = "physics", test))]
    pub(crate) fn enter_room(&mut self, room: &Room, feet: Vec2, passage_dy: Option<i32>) {
        self.cover = None;
        self.step_down = None;
        let old = self.ladder;
        if passage_dy.is_none() {
            self.up_frames = 0.;
        }
        let floating = self.hovering().is_some() || self.flying();
        if room.levit_off && floating {
            self.aerial = Aerial::Spent;
        }
        let vertical = passage_dy.unwrap_or_default();
        // The rim clipped the leader's speed. A teammate still on approach
        // has no clipped component and carries their own movement across.
        let axis = usize::from(vertical != 0);
        if passage_dy.is_none() || self.outward[axis] != 0. {
            self.velocity[axis] = self.outward[axis];
        }
        // Horizontal passages leave one pixel of clearance above the sill.
        // Resolve the new support before control() can treat a crawl as a fall.
        let crossing = passage_dy == Some(0) && self.support.is_some();
        self.outward = Vec2::ZERO;
        self.feet = feet;
        self.metal_touch = None;
        self.pose.balance = None;
        let mut contact = VerticalContact::free(feet.y);
        if crossing {
            let hit = room.vertical_contact(feet, self.size(room), -1. / TILE, Platforms::All);
            if hit.support.is_some() {
                contact = hit;
            }
        }
        self.place_feet(&contact);
        self.riding = None;
        self.ladder = 0;
        if vertical != 0 && old != 0 {
            // UnitPlayer.outLoc searches the entry column, then both neighbors.
            let x = f32::from(old);
            for dx in [0., -x, x] {
                if self.attach_ladder(room, feet + Vec2::X * dx, true, false) {
                    self.velocity.y = 0.;
                    break;
                }
            }
        }
        if vertical < 0 && self.ladder == 0 {
            if floating && !room.levit_off {
                self.velocity.y = self.jump_speed();
            } else {
                self.jump_from_edge(room);
            }
        }
        self.previous = self.feet;
    }

    fn water(&mut self, room: &Room, dt: f32, up: bool, down: bool, jump: bool, pull: f32) {
        // World.ddy, UnitPlayer.forces and control. Scale the original drag
        // exponentially to preserve the terminal speed at any fixed step.
        let drag = MOTION_DRAG.powf(dt * REFERENCE_HZ);
        let swim = room.player.acceleration / REFERENCE_HZ * 0.5 * self.exertion.swim_speed;
        let lift = if up || jump { swim } else { 0. } - if down { swim * 0.5 } else { 0. };
        let sink = 0.8 * SOURCE_SPEED * self.exertion.swim_gravity;
        self.velocity.y =
            self.velocity.y * drag + (pull + lift - sink) * (1. - drag) / (1. - MOTION_DRAG);
        // UnitPlayer restores the jump counter while swimming. Remaining
        // thrust lets a held jump carry the actor clear of the surface.
        self.jumping = jump;
        self.jump_time = if jump { 4.0 / REFERENCE_HZ } else { 0. };
    }

    #[cfg(feature = "physics")]
    pub(crate) fn jump_thrust(&self) -> bool {
        self.jump_time > 0. && !self.swimming && !self.crouched
    }

    pub(crate) fn resisting_lift(&self) -> bool {
        self.exertion.lifted && self.aerial == Aerial::Resisting && !self.swimming
    }

    pub(crate) fn hovering(&self) -> Option<bool> {
        match self.aerial {
            Aerial::Hover { rising, .. } => Some(rising),
            _ => None,
        }
    }

    pub(crate) fn flying(&self) -> bool {
        matches!(self.aerial, Aerial::Flight { .. })
    }

    pub(crate) fn boosting_flight(&self) -> bool {
        matches!(self.aerial, Aerial::Flight { boosting: true, .. })
    }

    // Both wing timelines fold on 1 and loop frames 2..9 independently of
    // the body. They remain visible between flights until the effect ends.
    #[cfg(any(feature = "client", test))]
    pub(crate) fn wing_frame(&self) -> f32 {
        if !self.exertion.can_fly {
            return 0.;
        }
        if let Aerial::Flight { phase, .. } = self.aerial
            && self.airborne()
        {
            return 2. + phase * 10.;
        }
        1.
    }

    fn toggle_wings(&mut self) {
        self.jump_time = 0.;
        self.aerial = if self.flying() {
            Aerial::Spent
        } else {
            Aerial::TAKEOFF
        };
    }

    // Jump taps survive a whole press/release between physics ticks. Hover
    // needs an actual hold, so a short tap after a boost never burns mana.
    fn air_input(
        &mut self,
        input: &Controls,
        steer: Steering,
        acceleration: f32,
        emit: &mut impl FnMut(MotionEvent),
    ) {
        use Action::Jump;
        let button = input.hover_button();
        let press = input.pressed(Jump);
        // UnitPlayer uses the next airborne jump for wings before either
        // the double-jump impulse or self-levitation. Flight is a toggle.
        if self.exertion.can_fly
            && (press
                || self.jumping
                    && self.jump_time <= 0.
                    && self.aerial == Aerial::Ready
                    && input.held(Jump))
        {
            self.toggle_wings();
            return;
        }
        if self.flying() {
            return;
        }
        let hold = self.can_hover && input.held(button);
        let start = hold && input.pressed(button);
        let independent = button != Jump;
        let direct = independent && hold && (start || self.aerial == Aerial::Ready);
        match self.aerial {
            Aerial::Ready if !direct && press && self.air_jump > 0. => {
                self.jumping = true;
                self.jump_time = AIR_JUMP_HOLD;
                let impulse = f32::from(steer.manual) * self.air_jump * 0.5 * SOURCE_SPEED;
                self.velocity.x =
                    (self.velocity.x + impulse).clamp(-25. * SOURCE_SPEED, 25. * SOURCE_SPEED);
                emit(MotionEvent::AirJump(self.feet));
                self.aerial = Aerial::Boost;
            }
            Aerial::Ready | Aerial::Spent | Aerial::Interrupted if !direct && !start => return,
            Aerial::Boost
                if !direct
                    && !press
                    && input.held(Jump)
                    && self.jump_time > 0.
                    && self.air_jump > 0. =>
            {
                return;
            }
            // Holding the self-levitation command weakens hostile telekinesis.
            // It is not a mana-consuming hover until the grip actually breaks.
            _ if hold && self.exertion.lifted => {
                self.jump_time = 0.;
                self.aerial = Aerial::Resisting;
            }
            _ if hold => {
                self.jump_time = 0.;
                let lift = if steer.up { 0.7 } else { 0. } - if steer.down { 1. } else { 0. };
                let thrust = vec2(
                    f32::from(steer.thrust) * 0.3,
                    lift * self.exertion.lift_ratio,
                ) * (acceleration / REFERENCE_HZ);
                self.aerial = Aerial::Hover {
                    rising: steer.up,
                    drift: thrust / (1. - MOTION_DRAG),
                };
            }
            _ => {
                self.jump_time = 0.;
                self.aerial = Aerial::Spent;
                return;
            }
        }
        if independent && start && !press {
            self.spend_jump();
        }
    }

    fn start_strike(&mut self, input: &Controls, switching: bool) {
        use Action::*;
        let pressed = input.pressed(Punch);
        if self.support.is_none() || self.swimming || self.ladder != 0 {
            // An airborne press permits neutral hits, never a buffered ground punch.
            self.punch_pending = false;
            if pressed && !switching && self.airborne() && self.hovering().is_none() {
                self.force_stomp = true;
            }
            return;
        }
        self.punch_pending = pressed || self.punch_pending && input.held(Punch);
        if switching || self.strike.is_some() || !self.punch_pending {
            return;
        }
        let rear = if pressed {
            input.chord(Punch, Run)
        } else {
            input.held(Run)
        };
        if input.held(Left) || input.held(Right) {
            return;
        }
        self.punch_pending = false;
        if rear && self.crouched {
            return;
        }
        self.strike = Some(Strike {
            stroke: if self.crouched {
                HoofStroke::Crouched
            } else if rear {
                HoofStroke::Rear
            } else {
                HoofStroke::Front
            },
            facing: self.facing,
            elapsed: 0.,
        });
    }

    fn probe_vertical_edge(&mut self, room: &Room, dt: f32) {
        let next = self.feet.y + self.velocity.y * dt;
        if (self.velocity.y < 0. && next < 0.)
            || (self.velocity.y > 0. && next + self.height(room) > room.rows as f32)
        {
            self.outward.y = self.velocity.y;
        }
    }

    pub(crate) fn bind_fetter(&mut self, anchor: Vec2) {
        self.fetter = Some(anchor);
        if self.ladder != 0 {
            self.ladder = 0;
            self.velocity.y = 0.;
        }
    }

    // Velocity change per reference frame. UnitPlayer.forces adds the
    // pull after drag, before control can cap thrust or set jump speed.
    fn fetter_pull(&mut self) -> Vec2 {
        let radius = self.exertion.fetter_radius;
        let Some(origin) = self.fetter else {
            return Vec2::ZERO;
        };
        // UnitPlayer.forces measures from the chest to a pin at foot level.
        let delta = origin - self.feet - Vec2::Y * (30. / TILE);
        let distance = delta.length();
        if distance > 2. * radius {
            self.fetter = Some(self.feet);
        } else if distance > 0.95 * radius {
            let tension = (20. * distance / radius - 19.).min(1.);
            return delta * (tension * REFERENCE_HZ / 20.);
        }
        Vec2::ZERO
    }

    // On a ladder Unit.run pins X, while forces still damps dx and
    // control still adds thrust. A sideways jump inherits this velocity.
    fn ladder_forces(&mut self, axis: i8, acceleration: f32, cap: f32, dt: f32) {
        self.velocity.y = 0.;
        let drag = MOTION_DRAG.powf(dt * REFERENCE_HZ);
        let v = self.velocity.x * drag;
        let thrust = f32::from(axis) * 1.4 * acceleration / REFERENCE_HZ;
        self.velocity.x = steering_limit(v, v + thrust * (1. - drag) / (1. - MOTION_DRAG), cap);
    }

    fn attach_ladder(&mut self, room: &Room, probe: Vec2, up: bool, side: bool) -> bool {
        let size = self.standing_size(room);
        let Some(grip) = room.ladder_for(probe, up, side, self.facing, size.x) else {
            return false;
        };
        let start = vec2(grip.x, probe.y);
        if !room.clear_for(start, size) {
            return false;
        }
        self.feet = start;
        self.ladder = grip.facing;
        self.facing = grip.facing;
        true
    }

    fn grip(&mut self, room: &Room, up: bool, down: bool, climb_speed: f32, dt: f32) -> bool {
        let old = self.ladder;
        let probe_below = down && (old != 0 || self.dry_footing());
        if !up && !probe_below {
            return old != 0;
        }
        let shelf = self.support == Some(Support::Shelf);
        if !self.attach_ladder(room, self.feet, up, !up && shelf) {
            return false;
        }
        let start = self.feet;
        self.crouched = false;
        self.jumping = false;
        self.jump_time = 0.;
        let direction = if up {
            1.
        } else if old == 0 {
            -1.
        } else {
            -1.5
        };
        let speed = direction * climb_speed;
        self.velocity.y = speed;
        self.probe_vertical_edge(room, dt);
        let size = self.standing_size(room);
        let hit = room.vertical_for(start, size, speed * dt, true);
        self.pose.balance = None;
        self.pose.ground_time = 0.;
        self.place_feet(&hit);
        // Preserve the descent grip until outLoc can reattach it below.
        if self.outward.y < 0. {
            self.support = None;
            // Keep the attempted crossing in outward, but do not advance
            // the climb cycle or play rung contacts against a closed exit.
            if hit.y == start.y {
                self.velocity.y = 0.;
            }
            return true;
        }
        if hit.support.is_some() || (hit.y == start.y && up) {
            self.velocity.y = 0.;
            if hit.support.is_some() {
                self.ladder = 0;
            }
        }
        // On crossing a ladder cap, finish on the ledge before allowing
        // horizontal motion. The cap itself is authored as a one-way floor.
        let cap = (start.y + 1. / TILE).floor() + 1.;
        let column = start.x.floor() as i32;
        let ledge = room.tile(column, cap as i32 - 1);
        if up
            && hit.y + 1. / TILE >= cap
            && ledge.shelf
            && room.tile(column, cap as i32).ladder == 0
            && room.clear_for(vec2(start.x, cap), size)
        {
            let top = vec2(column as f32 + 0.5, cap);
            self.place_feet(&VerticalContact::shelf(top, 1., ledge.mat));
            self.ladder = 0;
            self.velocity.y = 0.;
        }
        true
    }

    pub fn advance(
        &mut self,
        room: &Room,
        input: &Controls,
        dt: f32,
        emit: impl FnMut(MotionEvent),
    ) {
        self.step(room, input, dt, &Surfaces::default(), false, emit);
    }

    fn step(
        &mut self,
        room: &Room,
        input: &Controls,
        dt: f32,
        surfaces: &Surfaces,
        switching: bool,
        emit: impl FnMut(MotionEvent),
    ) {
        self.begin_step(room, input, dt, surfaces, switching);
        self.move_body(room, input, dt, surfaces, emit);
    }

    /// Process support, cover and kicks before item commands. Consumables
    /// can change the movement parameters used later in the same step.
    pub(crate) fn begin_step(
        &mut self,
        room: &Room,
        input: &Controls,
        dt: f32,
        surfaces: &Surfaces,
        strike_blocked: bool,
    ) {
        self.previous = self.feet;
        self.outward = Vec2::ZERO;
        self.metal_touch = None;
        self.landing_speed = 0.;
        self.thrown_impact = None;
        // The previous step's final sweep includes the tick of contact. Clear
        // before a moving support can detach or the next jump can start.
        if !self.airborne() {
            self.force_stomp = false;
        }
        self.grounded_jump_pressed = false;
        if self.exertion.fetter_radius <= 0. {
            self.fetter = None;
        } else if self.fetter.is_none() {
            // Re-establish the anchor if the motor was replaced mid-effect.
            self.bind_fetter(self.feet);
        }
        if let Some((id, last)) = self.riding
            && (self.support != Some(Support::Shelf)
                || !self.follow_support(room, &surfaces.shelves, id, last, dt))
        {
            self.riding = None;
            if self.support == Some(Support::Shelf) {
                self.support = None;
            }
        }
        self.armor_requested = false;
        self.cover_step(room, input, dt, surfaces, strike_blocked);
        self.armor_requested |= input.pressed(Action::Armor) && !self.cover_blocks_actions(input);
        self.start_strike(
            self.motion_input(input, &Controls::default()),
            strike_blocked,
        );
    }

    fn follow_support(
        &mut self,
        room: &Room,
        shelves: &[Shelf],
        id: Entity,
        last: Vec2,
        dt: f32,
    ) -> bool {
        let Some(shelf) = shelves.iter().filter(|s| s.id == id).min_by(|a, b| {
            (a.top.y - last.y)
                .abs()
                .total_cmp(&(b.top.y - last.y).abs())
        }) else {
            return false;
        };
        let size = self.size(room);
        let delta = shelf.top - last;
        // Fast loose bodies release the rider before ground actions.
        if shelf.previous_top.is_none() && delta.abs().max_element() > 10. * SOURCE_SPEED * dt {
            return false;
        }
        // A wall can stop the rider without stopping the support. Even a
        // subpixel drift into the bank must not cancel a jump from a crate.
        let x = room.horizontal_for(self.feet, size, delta.x);
        let next = vec2(x, shelf.top.y);
        if !shelf.spans(x, size.x) || !room.clear_for(next, size) {
            return false;
        }
        self.feet = next;
        true
    }

    fn motion_input<'a>(&self, input: &'a Controls, neutral: &'a Controls) -> &'a Controls {
        if self.cover.is_some() { neutral } else { input }
    }

    fn steer(&mut self, input: &Controls, jump: bool, forced_run: bool, dt: f32) -> Steering {
        use Action::*;
        let direction = |key| {
            if jump {
                input.chord(key, Jump)
            } else {
                input.active(key)
            }
        };
        let left = direction(Left);
        let right = direction(Right);
        let movement = i8::from(right) - i8::from(left);
        let manual = if self.exertion.disoriented {
            -movement
        } else {
            movement
        };
        let axis = if manual == 0 && forced_run {
            self.facing
        } else {
            manual
        };
        let run = input.held(Run);
        // Shift delays thrust for four source frames across all gaits.
        self.walking = axis != 0;
        self.run_time = if self.walking { self.run_time + dt } else { 0. };
        Steering {
            manual,
            axis,
            thrust: if run && self.run_time <= 4. / REFERENCE_HZ {
                0
            } else {
                axis
            },
            sideways: left || right,
            up: direction(Up),
            down: direction(Down),
            run,
            sprint: (run && !self.exhausted || forced_run) && !self.exertion.breathless,
            interact: input.held(Interact),
        }
    }

    // A new crouch affects braking immediately, but starts limiting the
    // speed on the next step. A sprint may therefore roll into a crawl.
    fn drive(
        &self,
        room: &Room,
        gait: &Gait,
        steer: Steering,
        was_climbing: bool,
        was_crouched: bool,
    ) -> Drive {
        let ground = self.support.is_some();
        let flying = self.flying();
        let fast = flying && steer.run && self.exertion.fast_flight > 0.;
        // Interact can reduce thrust even when Run overrides its speed cap.
        const CAREFUL: f32 = 3. * SOURCE_SPEED;
        let slow = ground && steer.interact && gait.walk > CAREFUL;
        let cap = if self.crystal {
            gait.crawl
        } else if fast {
            gait.run * self.exertion.fast_flight * if room.open_sky { 2. } else { 1. }
        } else {
            let mut speed = if self.swimming {
                gait.climb * self.exertion.swim_speed
            } else if self.slope != 0 {
                gait.climb
            } else if ground && was_crouched {
                gait.crawl
            } else if ground && steer.sprint {
                gait.run
            } else {
                let walk = if slow { CAREFUL } else { gait.walk };
                if room.open_sky { walk * 3. } else { walk }
            };
            if speed > gait.walk {
                speed *= self.exertion.weapon_speed;
            }
            if flying { speed * 1.3 } else { speed }
        };
        let traction = if self.swimming {
            0.3 * self.exertion.swim_speed
        } else if fast {
            1.
        } else if flying {
            0.5
        } else if was_climbing {
            1.4
        } else if !ground {
            0.1
        } else if slow {
            0.4
        } else {
            gait.traction
        };
        Drive {
            cap,
            acceleration: room.player.acceleration * traction,
        }
    }

    fn walk_forces(&mut self, drive: Drive, steer: Steering, pull: f32, dt: f32) {
        // Integrate the 30 Hz walk recurrence in order. Wading and ground
        // drag slow inherited velocity before braking, pull and fresh thrust.
        let (ground, brake) = if self.support.is_some() {
            (
                self.exertion.ground_drag,
                if self.crouched { 0.4 } else { 1. },
            )
        } else {
            (1., 0.1)
        };
        let drag = if self.immersed && !self.swimming {
            0.5 * ground
        } else {
            ground
        };
        let dt = if drag == 1. {
            dt
        } else {
            let decay = drag.powf(dt * REFERENCE_HZ);
            self.velocity.x *= decay;
            (1. - decay) / ((1. - drag) * REFERENCE_HZ)
        };
        let vx = &mut self.velocity.x;
        let sign = f32::from(steer.axis);
        if steer.axis == 0 || *vx * sign > drive.cap {
            let braking = 2. * SOURCE_SPEED * REFERENCE_HZ * brake * dt * ground;
            *vx = vx.move_towards(drive.cap * sign, braking);
        }
        *vx += pull * (dt * REFERENCE_HZ);
        drive.accelerate(vx, steer.thrust, dt);
    }

    // Resolve each axis before clearing that velocity. Only the first
    // sufficiently hard contact spends a throw, even in a corner.
    fn wall_impact(&mut self, normal: f32, at: Vec2) {
        if self.exertion.thrown
            && let Some(scale) = wall_impact_scale(self.velocity, normal)
        {
            self.exertion.thrown = false;
            self.thrown_impact = Some((at, scale));
        }
    }

    /// Returns whether UnitPlayer.control released the current Jump hold.
    pub(crate) fn move_body(
        &mut self,
        room: &Room,
        input: &Controls,
        dt: f32,
        surfaces: &Surfaces,
        mut emit: impl FnMut(MotionEvent),
    ) -> bool {
        use Action::*;
        let was_flying = self.flying();
        // UnitPlayer.forces replaces passive forces during a magic dash.
        // UnitPlayer.control still runs, including steering and jumping.
        let kinetic = self.kinetic_frames > 0.;
        let phase_through = self.kinetic_frames > 3.;
        if kinetic {
            let remaining = (self.kinetic_frames - dt * REFERENCE_HZ).max(0.);
            // Distribute the single last-frame slowdown over its fixed ticks.
            let braking = self.kinetic_frames.min(1.) - remaining.min(1.);
            if braking > 0. {
                self.velocity *= 0.3_f32.powf(braking);
            }
            self.kinetic_frames = remaining;
        }
        let forced_run = self.exertion.panic && !self.cover_blocks_actions(input);
        // Settled cover still allows item use. Only locomotion is pinned.
        let neutral = Controls::default();
        let input = self.motion_input(input, &neutral);
        let jump_pressed = input.pressed(Jump);
        let double_down = input.double_tapped(Down);
        if !input.held(Jump) && !input.held(Down) || jump_pressed || double_down {
            self.step_down = None;
        }
        let jump = jump_pressed || input.held(Jump) && self.step_down.is_none();
        let steer = self.steer(input, jump, forced_run, dt);
        let Steering {
            axis,
            up,
            down,
            sprint,
            ..
        } = steer;
        let gait = self.exertion.gait(room);
        let was_grounded = self.support.is_some();
        let was_crouched = self.crouched;
        let was_climbing = self.ladder != 0;
        let shelf = self.support == Some(Support::Shelf);
        let wet = room.swimming_at(self.feet, self.height(room));
        self.swimming = wet;
        let airborne = self.airborne();
        if room.open_sky {
            self.exertion.can_fly = true;
            if !self.flying() {
                self.aerial = Aerial::TAKEOFF;
            }
        } else if self.flying() && (!self.exertion.can_fly || room.levit_off) {
            self.aerial = Aerial::Spent;
        }
        if !airborne {
            self.aerial = Aerial::Ready;
        }
        self.dash_cooldown = (self.dash_cooldown - dt).max(0.);
        if axis != 0 && !was_climbing {
            self.facing = axis;
        }
        if !was_grounded || up && !down {
            self.try_stand(room);
        }
        // UnitPlayer.control counts the held key even while a ladder,
        // fire or a fall prevents sitting. Only the edge requests a crouch.
        let delay = if shelf { 5. } else { 1. } / REFERENCE_HZ;
        let request_crouch = down && self.down_time < delay && self.down_time + dt >= delay;
        self.down_time = if down { self.down_time + dt } else { 0. };
        let dash = input
            .dash_direction(self.facing, self.exertion.disoriented)
            .filter(|_| {
                was_grounded
                    && !self.crouched
                    && !self.rat
                    && self.dash_cooldown == 0.
                    && self.exertion.burden == 0
                    && self.stamina > 200.
            });
        // Both dash paths clear keyJump before the ladder, platform and
        // swimming checks. A rejected dash leaves the jump untouched.
        let jump = jump && dash.is_none();
        // UnitPlayer.control charges once on the edge before checking
        // swimming, ceiling clearance, or whether a shelf lets us through.
        let jump_enabled = self.dash_cooldown < 0.5 && dash.is_none();
        if jump_enabled && jump_pressed {
            self.grounded_jump_pressed = was_grounded;
            self.spend_jump();
        }
        let fall_through = shelf && (down && jump || double_down);
        if fall_through {
            self.step_down = self.riding.and_then(|(id, top)| {
                surfaces
                    .shelves
                    .iter()
                    .any(|s| s.id == id && s.top.y < top.y - surfaces.contact_tolerance)
                    .then_some(id)
            });
        }
        let leave_ladder = was_climbing && jump_enabled && jump;
        let ladder_jump = leave_ladder && steer.sideways;
        if was_climbing && !kinetic {
            let cap = if self.crystal { gait.crawl } else { gait.walk };
            // A launch is a single impulse. Using only a fraction of the
            // ladder thrust here would incorrectly qualify for an extra
            // push below at high simulation rates.
            let step = if ladder_jump && !up {
                1. / REFERENCE_HZ
            } else {
                dt
            };
            self.ladder_forces(steer.thrust, room.player.acceleration, cap, step);
        }
        if leave_ladder && !steer.sideways && self.exertion.can_fly {
            self.toggle_wings();
        }
        // A crystal prevents the upward probe, but leaves an existing
        // grip and descent intact. Down probes precede a double-tap drop.
        let climb_up = up && !self.crystal && self.recoil < 30. && !self.crouched;
        let can_maneuver =
            !self.rat && !self.exertion.panic && gait.mobile && self.fetter.is_none();
        if can_maneuver
            && !surfaces.strong_quake
            && !self.flying()
            && !self.exertion.lifted
            && (!jump || up)
            && self.grip(room, climb_up, down && dash.is_none(), gait.climb, dt)
        {
            self.riding = None;
            if climb_up {
                // t_up marks the climb as a long hold even if we just
                // mounted the top ledge. Releasing W must not use armor.
                self.up_frames = 10.;
            }
            self.aerial = Aerial::Ready;
            self.finish_motion(false, dt, &mut emit);
            self.check_water(room, dt, &mut emit);
            self.animate(dt, false, false, was_grounded, was_crouched, &mut emit);
            return false;
        }
        self.ladder = 0;
        if request_crouch
            && can_maneuver
            && self.dry_footing()
            && dash.is_none()
            && !fall_through
            && !jump
        {
            self.crouched = true;
        }
        if !room.open_sky && airborne && !self.crouched && jump_enabled {
            self.air_input(input, steer, room.player.acceleration, &mut emit);
        }
        let lifted = self.exertion.lifted;
        let hovering = self.hovering().is_some();
        let flying = self.flying();
        let drive = self.drive(room, &gait, steer, was_climbing, was_crouched);
        let Drive { cap, acceleration } = drive;
        let pull = self.fetter_pull();
        // UnitPlayer.control keeps the wings' vertical thrust even when
        // hostile levitation takes over damping and horizontal acceleration.
        let wing_thrust = if let Aerial::Flight { boosting, .. } = &mut self.aerial {
            *boosting = steer.run && (up || steer.sideways);
            let vertical = f32::from(i8::from(up) - i8::from(down));
            vertical * room.player.acceleration * self.exertion.lift_ratio / REFERENCE_HZ
        } else {
            0.
        };
        if kinetic {
            self.velocity += pull * (dt * REFERENCE_HZ);
            drive.accelerate(&mut self.velocity.x, steer.thrust, dt);
        } else if lifted {
            // Hostile lifts retain the player's reduced steering.
            let thrust = vec2(
                f32::from(steer.thrust) * (0.3 * room.player.acceleration / REFERENCE_HZ),
                wing_thrust,
            );
            self.levitate(thrust / (1. - MOTION_DRAG), pull, cap, dt);
        } else if let Aerial::Flight { phase, .. } = &mut self.aerial {
            // Match UnitPlayer.forces at 30 Hz by applying fractional drag
            // and integrating thrust over the fixed tick. Wing lift does
            // not incur self-levitation strain.
            let step = dt * REFERENCE_HZ;
            // UnitPlayer.forces skips ordinary flight drag during a throw.
            // Holding Run still applies its own damping.
            let response = if self.exertion.thrown && !steer.run {
                step
            } else {
                let drag = if steer.run { 0.96_f32 } else { 0.9_f32 };
                let decay = drag.powf(step);
                self.velocity *= decay;
                (1. - decay) / (1. - drag)
            };
            *phase += 0.1 * step;
            let drift = if room.electro_damage() > 0. {
                vec2(
                    f32::from(self.facing) * phase.cos() * 0.5,
                    -phase.sin() * 0.7,
                )
            } else {
                Vec2::NEG_Y * (phase.sin() / 5.)
            };
            self.velocity += (drift * SOURCE_SPEED + pull) * response;
            // The speed cap limits new thrust, never an inherited impulse.
            let dx = f32::from(steer.thrust) * acceleration * response / REFERENCE_HZ;
            let vx = self.velocity.x;
            self.velocity.x = steering_limit(vx, vx + dx, cap);
            self.velocity.y += wing_thrust * response;
        } else if let Aerial::Hover { drift, .. } = self.aerial {
            self.levitate(drift, pull, cap, dt);
        } else if !was_climbing {
            self.walk_forces(drive, steer, pull.x, dt);
            if !wet {
                if dash.is_none() && !fall_through {
                    let gravity = if self.dash_cooldown > 1. - 11. / REFERENCE_HZ {
                        GRAVITY * 0.1
                    } else {
                        GRAVITY
                    };
                    let field = Self::gravity_field(
                        self.feet + Vec2::Y * self.height(room) * 0.25,
                        self.size(room).x,
                        |p| room.gravity_at(p),
                    );
                    self.apply_gravity(field, gravity, room.player.terminal_speed, dt);
                }
                self.velocity.y += pull.y * (dt * REFERENCE_HZ);
            }
        }
        self.align_cover();
        // Staying on a ladder refreshes the jump counter each frame.
        // Releasing Up can complete an already held sideways jump.
        let start_jump = ladder_jump || self.grounded_jump_pressed && !(shelf && self.recoil > 70.);
        if let Some(direction) = dash {
            self.spend(40.);
            let sign = f32::from(direction);
            self.velocity.x =
                sign * (self.velocity.x * sign).max(DASH_SPEED * self.exertion.walk_mult);
            self.velocity.y += DASH_LIFT;
            self.aerial = Aerial::Spent;
            self.dash_cooldown = 1.;
            self.jumping = true;
            self.jump_time = 0.;
        } else if fall_through {
            self.jump_time = 0.;
            self.velocity.y = if double_down {
                -10. * SOURCE_SPEED
            } else {
                -GRAVITY * dt
            };
        } else if wet && !lifted && !kinetic {
            self.water(room, dt, up && !jump, down, jump && jump_enabled, pull.y);
        } else if !hovering && !flying {
            if !jump {
                self.jump_time = 0.;
            }
            if start_jump {
                // On a solid floor Down does not cancel takeoff. Unit.unsit
                // only keeps the player crouched when the standing body hits.
                self.try_stand(room);
            }
            if start_jump && gait.jump > 0. && !self.crouched {
                // Ground retains the first jump frame. An attached ladder
                // already counts as airborne when UnitPlayer spends it.
                self.jump_time = if was_climbing {
                    JUMP_HOLD - 1. / REFERENCE_HZ
                } else {
                    JUMP_HOLD
                };
                self.jumping = true;
                if steer.manual != 0 {
                    self.facing = steer.manual;
                    let sign = f32::from(steer.manual);
                    let impulse = acceleration / REFERENCE_HZ;
                    if self.velocity.x * sign < cap - impulse {
                        self.velocity.x += sign * impulse;
                    }
                }
            }
            if self.jump_time > 0. {
                self.jump_time = (self.jump_time - dt).max(0.);
                self.velocity.y = if self.aerial == Aerial::Boost {
                    self.air_jump * SOURCE_SPEED * gait.jump
                } else {
                    self.jump_speed() * gait.jump
                };
            }
        }
        if surfaces.sky_above && self.feet.y >= room.rows as f32 && (flying || hovering || lifted) {
            // Free jumps stay ballistic. Sustained lift must not allow
            // indefinite travel above the playable area.
            self.velocity.y = self.velocity.y.min(-GRAVITY * dt);
        }
        let pass =
            if phase_through || surfaces.strong_quake || self.recoil > 70. || !self.can_land() {
                ShelfPass::Ignore
            } else if fall_through || !was_grounded && down {
                self.step_down.map_or(ShelfPass::Ignore, ShelfPass::Lower)
            } else {
                ShelfPass::All
            };
        let can_step =
            !was_climbing && !hovering && !flying && (!self.crouched || pass == ShelfPass::All);
        let x = self.sweep_sideways(room, surfaces, dt, steer, can_step);
        let hit = self.sweep_feet(room, surfaces, x, self.velocity.y * dt, steer, pass);
        let leave_pose = jump && self.dash_cooldown < 0.5 || fall_through;
        self.land(room, hit, dt, leave_pose, &mut emit);
        let grounded = self.support.is_some();
        self.check_cover();
        self.check_water(room, dt, &mut emit);
        self.finish_motion(
            sprint && axis != 0 && grounded && !self.crouched && self.velocity.x != 0.,
            dt,
            &mut emit,
        );
        // UnitPlayer.control computes the run cap before sit(true), so a
        // forward sprint entering a crouch can roll once before crawling.
        let slow_pose = cap < 5. * SOURCE_SPEED;
        let run_pose = sprint
            && was_grounded
            && !was_crouched
            && cap > gait.walk * 1.6
            && (self.crouched || !slow_pose)
            && axis != 0
            && self.velocity.x * f32::from(self.facing) > 0.;
        self.animate(
            dt,
            run_pose,
            slow_pose,
            was_grounded,
            was_crouched,
            &mut emit,
        );
        dash.is_some() || self.exertion.can_fly && !room.open_sky && was_flying != self.flying()
    }

    fn sweep_sideways(
        &mut self,
        room: &Room,
        surfaces: &Surfaces,
        dt: f32,
        steer: Steering,
        can_step: bool,
    ) -> f32 {
        let Steering {
            axis,
            up,
            down,
            sprint,
            ..
        } = steer;
        let was_grounded = self.support.is_some();
        let dx = self.velocity.x * dt;
        let standing = self.standing_size(room);
        let half = standing.x * 0.5;
        let next = self.feet.x + dx;
        if (dx < 0. && next < half) || (dx > 0. && next + half >= room.columns as f32) {
            self.outward.x = self.velocity.x;
        }
        self.probe_vertical_edge(room, dt);
        let approaching = was_grounded && self.velocity.y <= 0. && dx * f32::from(axis) > 0.;
        // UnitPlayer.control restores the walking threshold on releasing
        // Down. Let a deliberate crawl keep it while Down is held too.
        let step_input = if self.crouched { approaching } else { !down };
        let rise = if !can_step || !step_input {
            0.
        } else if was_grounded && axis != 0 {
            WALK_STEP
        } else if !was_grounded && (sprint || up) && self.aerial == Aerial::Ready {
            10. / TILE
        } else {
            0.
        };
        // Even a coasting rider can cross the contact seam when a dynamic
        // support settles slightly below a flush tile lip.
        let rise = if self.riding.is_some() && self.velocity.y <= 0. {
            rise.max(surfaces.contact_tolerance)
        } else {
            rise
        };
        // Only the portion inside the authored map can hit a wall. The
        // sides stay closed above it so a jump cannot skip an exit.
        let mut collision_height = self.height(room);
        if surfaces.sky_above {
            collision_height = collision_height.min(room.rows as f32 - self.feet.y);
            if self.outward.y > 0. {
                self.outward.y = 0.;
            }
        }
        let (mut horizontal, wall) = if collision_height <= 0. {
            self.outward.x = 0.;
            (
                vec2(next.clamp(half, room.columns as f32 - half), self.feet.y),
                None,
            )
        } else {
            room.step_for(self.feet, vec2(standing.x, collision_height), dx, rise)
        };
        // Up + movement can tuck into a low opening after the ladder check.
        if horizontal.x != next && up && approaching && !down {
            let height = if self.rat {
                standing.y
            } else {
                standing.y * CROUCH_RATIO
            };
            if let Some(at) = room.climb_step(self.feet, dx, standing, height) {
                horizontal = at;
                self.crouched = !room.clear_for(at, standing);
            }
        }
        let height = self.height(room);
        let x = horizontal.x;
        self.feet.y = horizontal.y;
        if x != next {
            if self.outward.x == 0. {
                let at = vec2(x + half * dx.signum(), self.feet.y + height * 0.5);
                self.wall_impact(self.velocity.x, at);
            }
            self.velocity.x = 0.;
            if matches!(wall, Some((_, 1))) {
                self.metal_touch = Some(vec2(45. * f32::from(self.facing), 10.));
            }
        }
        x
    }

    fn sweep_feet(
        &mut self,
        room: &Room,
        surfaces: &Surfaces,
        x: f32,
        dy: f32,
        steer: Steering,
        pass: ShelfPass,
    ) -> VerticalContact {
        let size = self.size(room);
        // A throw passes through beams but may land on a slope or box.
        // A horizontal collision can already have spent the throw.
        let platforms = match pass {
            ShelfPass::All if self.exertion.thrown => Platforms::SlopesOnly,
            ShelfPass::All => Platforms::All,
            ShelfPass::Lower(_) | ShelfPass::Ignore => Platforms::None,
        };
        let follow = self.support.is_some() && dy <= 0. && pass == ShelfPass::All;
        if follow
            && platforms == Platforms::All
            && (x - self.feet.x) * f32::from(steer.axis) > 0.
            && let Some(top) = room.beam_step(self.feet, x, size, WALK_STEP)
        {
            self.feet.y = top;
        }
        let diagonal = if follow && !self.crouched {
            room.follow_slope_for(self.feet, size, x - self.feet.x, self.slope, steer.up)
        } else {
            None
        };
        self.feet.x = x;
        let mut hit = diagonal.unwrap_or_else(|| {
            room.sweep_vertical(self.feet, size, dy, platforms, surfaces.sky_above)
        });
        if self.outward.y < 0. && hit.y <= 0. {
            hit.support = None;
            // A real exit transfers at the seam. Over a void, keep falling
            // at the current speed until the body's midpoint crosses it.
            if surfaces.cliff_below {
                let limit = -size.y * 0.5;
                hit.y = (self.feet.y + dy).max(limit);
                if hit.y > limit {
                    self.outward.y = 0.;
                }
            }
        }
        // Box.shelf and Unit.checkShelf: only the top face supports feet,
        // and only when crossed from above. A lifted box cannot support anyone.
        let riding = self.riding.take();
        if dy < 0. && pass != ShelfPass::Ignore {
            for shelf in &surfaces.shelves {
                if let ShelfPass::Lower(id) = pass
                    && (shelf.id != id || riding.is_some_and(|(_, top)| shelf.top.y >= top.y))
                {
                    continue;
                }
                let from = shelf
                    .previous_top
                    .filter(|_| riding.is_none_or(|(id, _)| id != shelf.id))
                    .unwrap_or(shelf.top.y);
                if shelf.spans(self.feet.x, size.x)
                    && self.feet.y >= from
                    && hit.y < shelf.top.y
                    && (self.feet.y >= shelf.top.y
                        || room.clear_for(vec2(self.feet.x, shelf.top.y), size))
                {
                    hit = VerticalContact::shelf(shelf.top, shelf.width, shelf.mat);
                    self.riding = Some((shelf.id, shelf.top));
                }
            }
        }
        hit
    }

    fn land(
        &mut self,
        room: &Room,
        mut hit: VerticalContact,
        dt: f32,
        leave_pose: bool,
        emit: &mut impl FnMut(MotionEvent),
    ) {
        let was_grounded = self.support.is_some();
        let dy = self.velocity.y * dt;
        let can_land = self.can_land();
        let height = self.height(room);
        let blocked = hit.y != self.feet.y + dy || hit.support.is_some();
        if hit.support.is_some() {
            self.outward.y = 0.;
            if !can_land {
                hit.support = None;
            }
        }
        self.place_feet(&hit);
        let grounded = self.support.is_some();
        self.pose.balance = if grounded && hit.slope == 0 {
            Pose::balance_frame(
                self.feet.x,
                self.size(room).x,
                hit.span,
                self.facing,
                self.crouched,
            )
        } else {
            None
        };
        // t_stay carries the ground pose briefly over a ledge and into a
        // dash. A real jump clears it. It never extends physical contact.
        self.pose.ground_time = if grounded {
            5. / REFERENCE_HZ
        } else if leave_pose || self.swimming {
            0.
        } else {
            (self.pose.ground_time - dt).max(0.)
        };
        if blocked {
            if (dy > 0. || can_land)
                && self.outward.y == 0.
                && self.support != Some(Support::Shelf)
                && hit.slope == 0
            {
                let at = vec2(self.feet.x, if dy > 0. { hit.y + height } else { hit.y });
                self.wall_impact(self.velocity.y, at);
            }
            if self.metal_touch.is_none() && hit.mat == 1 && (dy > 0. || !grounded) {
                self.metal_touch = Some(vec2(0., if dy > 0. { 70. } else { -20. }));
            }
            if grounded && !was_grounded {
                self.landing_speed = (-self.velocity.y).max(0.);
                if let Some(speed) = self.audible_landing() {
                    emit(MotionEvent::Land {
                        x: self.feet.x,
                        speed,
                        mat: hit.mat,
                    });
                }
            }
            // Unit.run stops the upward motion at the ceiling. The held
            // jump keeps ticking, so moving past the lip can resume lift
            // and an automatic wing toggle still waits for the last pulse.
            self.velocity.y = 0.;
        }
        if grounded {
            self.jump_time = 0.;
            self.jumping = false;
            self.aerial = Aerial::Ready;
        }
    }

    fn animate(
        &mut self,
        dt: f32,
        running: bool,
        slow: bool,
        was_grounded: bool,
        was_crouched: bool,
        emit: &mut impl FnMut(MotionEvent),
    ) {
        use Clip::*;
        let prior = self.pose.clip;
        let hovering = self.hovering().is_some();
        let glow_rate = match self.aerial {
            Aerial::Boost => 10.,
            Aerial::Hover { .. } => 2.,
            _ => -1.,
        };
        self.magic_glow = (self.magic_glow + glow_rate * dt * REFERENCE_HZ / 20.).clamp(0., 1.);
        if let Some(cover) = self.cover {
            cover.sample(&mut self.pose);
            return;
        }
        let tick = (self.pose.elapsed * REFERENCE_HZ) as u32;
        let previous_rung_frame = self.pose.climb_frame;
        // UnitPlayer.animate tolerates more drift when the hooves are
        // planted. A small shove must not restart the trot and step sounds.
        let moving = self.velocity.x.abs() > SOURCE_SPEED * if self.walking { 1. } else { 4. };
        let clip = if self.ladder != 0 {
            Climb
        } else if self.swimming {
            Swim
        } else if self.support.is_none() && self.pose.ground_time == 0. {
            let air = if self.jumping || self.flying() {
                Jump
            } else {
                Fall
            };
            let transition = if self.jumping { 14..=18 } else { 10..=22 };
            // Holding Up can maintain a speed above the jump transition
            // forever. Blend once the launch momentum has settled, even
            // while the player is steering the levitation.
            if prior == Levitate
                || matches!(self.aerial,
                    Aerial::Hover { drift, .. } if prior == air &&
                    transition.contains(&self.pose.air_frame(self.velocity - drift, self.facing))
                )
            {
                Levitate
            } else {
                air
            }
        } else if let Some(strike) = self.strike {
            match strike.stroke {
                HoofStroke::Rear => Kick,
                HoofStroke::Crouched => CrouchPunch,
                _ => Punch,
            }
        } else if self.slope != 0 {
            if self.slope == self.facing {
                TrotUp
            } else {
                TrotDown
            }
        } else if moving {
            if self.crouched {
                if running || prior == Roll && (self.pose.elapsed + dt) * REFERENCE_HZ < 15. {
                    Roll
                } else {
                    Crawl
                }
            } else if running {
                Run
            } else if slow {
                Walk
            } else {
                Trot
            }
        } else if !was_grounded && matches!(prior, Jump | Fall | Levitate)
            || prior == Land && tick < 5
        {
            Land
        } else if self.crouched {
            if !was_crouched || prior == CrouchIn && tick < 8 {
                CrouchIn
            } else {
                Crouch
            }
        } else if was_crouched || prior == CrouchOut && tick < 8 {
            CrouchOut
        } else {
            Idle
        };
        self.pose.sample(
            clip,
            self.velocity.y,
            dt,
            hovering,
            self.exertion.panic || self.exertion.forced_attack,
            &mut self.idle_rng,
        );
        let mut step = |clip, phase| {
            emit(MotionEvent::Step {
                x: self.feet.x,
                clip,
                phase,
                mat: self.support_mat,
                attenuation: 0.,
            });
        };
        let gait = match clip {
            Climb if self.velocity.y != 0. && previous_rung_frame != self.pose.climb_frame => {
                // UnitPlayer reads the one-based ladder frame before advancing.
                step(Climb, previous_rung_frame + 1);
                return;
            }
            TrotUp | TrotDown if self.velocity.x != 0. => Trot,
            Trot if self.velocity.x * f32::from(self.facing) > 0. => Trot,
            Walk | Run => clip,
            Idle | Land | Crouch | CrouchIn | CrouchOut | TrotUp | TrotDown => {
                if matches!(clip, TrotUp | TrotDown) {
                    self.pose.elapsed = 0.;
                }
                self.pose.walk_phase = 0;
                self.pose.walk_wait = 0.;
                return;
            }
            // Air, crawling, attacks and reversing mid-trot suspend the cadence.
            _ => return,
        };
        // Keep the fractional reference frame when changing gait between fixed ticks.
        while self.pose.walk_wait <= 0. {
            step(gait, self.pose.walk_phase);
            self.pose.walk_phase = self.pose.walk_phase.wrapping_add(1);
            self.pose.walk_wait += 1.;
        }
        self.pose.walk_wait -= dt * REFERENCE_HZ;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_updraft_catches_a_diagonal_landing_before_the_body_clears_it() {
        let sample = |p: Vec2| {
            if (10.0..12.0).contains(&p.x) && (9.0..10.0).contains(&p.y) {
                -10.
            } else {
                1.
            }
        };
        let width = 50. / TILE;
        let mut p = vec2(11.9, 10.);
        let mut player = Player::new(Vec2::ZERO);
        player.velocity = vec2(7., -20.) * SOURCE_SPEED;
        let dt = 1. / 128.;
        for _ in 0..24 {
            let field = Player::gravity_field(p, width, sample);
            player.apply_gravity(field, GRAVITY, 20. * SOURCE_SPEED, dt);
            p += player.velocity * dt;
            assert!(p.y >= 9.);
        }
        assert!(p.y > 10. && player.velocity.y > 0.);
        assert_eq!(
            Player::gravity_field(vec2(12. + width * 0.5, 9.5), width, sample),
            1.
        );
    }

    fn platform_room() -> Room {
        let mut room = Room::test_grid(6, 6);
        room.player.speed = 7. * SOURCE_SPEED;
        room
    }

    fn floor_room() -> Room {
        let mut room = platform_room();
        for tile in &mut room.tiles[..6] {
            tile.solid = true;
        }
        room
    }

    #[test]
    fn burden_caps_both_run_inputs_before_weapon_drag_and_crouch() {
        use Action::*;
        let mut room = floor_room();
        room.player.acceleration = 2. * SOURCE_SPEED * REFERENCE_HZ;
        let dt = 1. / REFERENCE_HZ;
        for forced in [false, true] {
            let mut player = Player::new(vec2(2., 1.));
            player.support = Some(Support::Ground);
            player.exertion.battle = true;
            player.exertion.burden = 1;
            player.exertion.panic = forced;
            player.exertion.walk_mult = 0.75;
            player.exertion.weapon_speed = 0.8;
            let input = Controls::holding(if forced { &[] } else { &[Right, Run] });
            for _ in 0..10 {
                player.advance(&room, &input, dt, |_| {});
            }
            // 5.25 walk, 10.5 run capped to 7, then the weapon takes 20%.
            assert!((player.velocity.x / SOURCE_SPEED - 5.6).abs() < 1e-5);
            assert_eq!(player.pose.clip, Clip::Trot);
            assert!(player.stamina < 1000.);

            player.exertion.burden = 2;
            for _ in 0..3 {
                player.advance(&room, &input, dt, |_| {});
            }
            assert_eq!(player.velocity.x, 3.5 * SOURCE_SPEED);
            assert_eq!(player.pose.clip, Clip::Walk);
            player.exertion.panic = false;
            let crawl = Controls::holding(&[Right, Down]);
            for _ in 0..4 {
                player.advance(&room, &crawl, dt, |_| {});
            }
            assert_eq!(player.velocity.x, 1.75 * SOURCE_SPEED);
        }
    }

    #[test]
    fn crawl_reaches_over_a_gap_without_stopping_the_player() {
        for facing in [-1, 1] {
            let mut p = Player::new(vec2(2., 1.));
            p.crouched = true;
            p.walking = true;
            p.facing = facing;
            p.support = Some(Support::Ground);
            p.velocity.x = f32::from(facing) * 3. * SOURCE_SPEED;
            let speed = p.velocity.x;
            let span = if facing == 1 {
                vec2(0., 2.)
            } else {
                vec2(2., 4.)
            };
            for (x, expected) in [
                (0., Clip::Crawl),
                (0.01, Clip::Balance),
                (0.3, Clip::Balance),
                (-0.1, Clip::Crawl),
            ] {
                p.feet.x = 2. + x * f32::from(facing);
                p.pose.balance = Pose::balance_frame(p.feet.x, 1., span, facing, true);
                p.animate(1. / 128., false, false, true, true, &mut |_| {});
                assert_eq!(p.pose.clip, expected);
                assert_eq!(p.velocity.x, speed);
            }
        }
    }

    #[test]
    fn crawling_across_a_sill_keeps_support_only_over_a_real_floor() {
        for floor in [true, false] {
            let mut room = platform_room();
            for tile in &mut room.tiles[12..18] {
                tile.solid = floor;
                tile.mat = 1;
            }
            let mut p = Player::new(vec2(5., 3.));
            p.support = Some(Support::Ground);
            p.support_mat = 2;
            p.metal_touch = Some(Vec2::X);
            p.slope = 1;
            p.crouched = true;
            p.outward.x = SOURCE_SPEED;
            p.enter_room(&room, vec2(1., 3. + 1. / TILE), Some(0));
            assert_eq!(p.feet, p.previous);
            assert_eq!(p.support_mat, u8::from(floor));
            assert_eq!(p.metal_touch, None);
            assert_eq!(p.slope, 0);
            p.advance(
                &room,
                &Controls::holding(&[Action::Right]),
                1. / 128.,
                |_| {},
            );
            assert_eq!(p.crouched, floor);
            assert_eq!(p.support.is_some(), floor);
        }
    }

    #[test]
    fn crouched_down_jump_uses_the_floor_and_standing_clearance() {
        let input = Controls::pressing(&[KeyCode::KeyS, KeyCode::Space]);
        let dt = 1. / REFERENCE_HZ;
        for panic in [false, true] {
            for (support, low) in [
                (Support::Ground, false),
                (Support::Ground, true),
                (Support::Shelf, false),
            ] {
                let mut room = platform_room();
                for tile in &mut room.tiles[12..18] {
                    tile.solid = support == Support::Ground;
                    tile.shelf = support == Support::Shelf;
                }
                for tile in &mut room.tiles[24..30] {
                    tile.solid = low;
                }
                let mut p = Player::new(vec2(3., 3.));
                p.support = Some(support);
                p.crouched = true;
                p.exertion.panic = panic;
                p.exertion.battle = true;
                p.advance(&room, &input, dt, |_| {});
                assert!(p.grounded_jump_pressed);
                assert_eq!(p.stamina, 902.); // One jump attempt and one frame of recovery.
                if support == Support::Shelf {
                    assert!(p.feet.y < 3. && p.support.is_none());
                    p.advance(&room, &Controls::holding(&[Action::Down]), dt, |_| {});
                    assert!(!p.crouched);
                } else if low {
                    assert!(p.crouched && p.feet.y == 3.);
                } else {
                    assert!(!p.crouched && p.feet.y > 3.);
                }
            }
        }
    }

    #[test]
    fn forced_run_keeps_steering_and_drop_through_until_the_effect_ends() {
        use Action::*;
        let mut room = platform_room();
        room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
        for tile in &mut room.tiles[12..18] {
            tile.shelf = true;
        }
        let mut player = Player::new(vec2(3., 3.));
        player.support = Some(Support::Shelf);
        player.exertion.panic = true;
        let step = |p: &mut Player, keys: &[Action]| {
            p.advance(&room, &Controls::holding(keys), 1. / 128., |_| {});
        };
        step(&mut player, &[]);
        assert!(player.velocity.x > 0. && player.walking);
        assert_eq!(player.pose.eye, 2);
        for _ in 0..3 {
            step(&mut player, &[Left]);
        }
        assert_eq!(player.facing, -1);
        assert!(player.velocity.x < 0.);
        step(&mut player, &[Right, Left]);
        let speed = player.velocity.x;
        for _ in 0..23 {
            step(&mut player, &[Down]);
        }
        assert!(player.velocity.x < speed && !player.crouched);
        step(&mut player, &[Down, Jump]);
        assert!(player.feet.y < 3. && player.support.is_none());
        player.exertion.disoriented = true;
        step(&mut player, &[Left]);
        assert_eq!(player.facing, 1);
        player.exertion.panic = false;
        let speed = player.velocity.x;
        step(&mut player, &[]);
        assert!(player.velocity.x.abs() < speed.abs() && !player.walking);
        assert_eq!(player.pose.eye, 1);
    }

    #[test]
    fn forced_run_consumes_crouch_and_shares_shift_startup_across_lift() {
        use Action::*;
        let mut room = floor_room();
        let mut player = Player::new(vec2(3., 1.));
        player.support = Some(Support::Ground);
        player.exertion.panic = true;
        let dt = 1. / 128.;
        let down = Controls::holding(&[Down]);
        for _ in 0..30 {
            player.advance(&room, &down, dt, |_| {});
        }
        player.exertion.panic = false;
        for _ in 0..10 {
            player.advance(&room, &down, dt, |_| {});
        }
        assert!(!player.crouched);
        player.advance(&room, &Controls::default(), dt, |_| {});
        for _ in 0..5 {
            player.advance(&room, &down, dt, |_| {});
        }
        assert!(player.crouched);

        room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
        let mut player = Player::new(vec2(3., 3.));
        player.exertion.panic = true;
        player.exertion.lifted = true;
        let shift = Controls::holding(&[Run]);
        for _ in 0..4 {
            player.advance(&room, &shift, 1. / REFERENCE_HZ, |_| {});
            assert_eq!(player.velocity.x, 0.);
        }
        player.exertion.lifted = false;
        player.advance(&room, &shift, 1. / REFERENCE_HZ, |_| {});
        assert!(player.velocity.x > 0.);
    }

    #[test]
    fn forced_run_does_not_supply_a_jump_direction() {
        use KeyCode::{KeyA, Space};
        let mut room = platform_room();
        room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
        let jump = |support, ladder, keys: &[KeyCode]| {
            let mut p = Player::new(vec2(3., 3.));
            p.exertion.panic = true;
            p.support = support;
            p.ladder = ladder;
            p.air_jump = 10.;
            p.advance(&room, &Controls::pressing(keys), 1. / REFERENCE_HZ, |_| {});
            p.velocity
        };
        let ground = jump(Some(Support::Ground), 0, &[Space]);
        assert!(ground.y > 0.);
        assert!((ground.x - SOURCE_SPEED).abs() < 1e-5);
        assert!(jump(None, 1, &[Space]).y <= 0.);
        assert!(jump(None, 1, &[KeyA, Space]).y > 0.);
        let air = jump(None, 0, &[Space]);
        assert!(air.y > 0. && air.x > 0. && air.x < SOURCE_SPEED);
        assert!(jump(None, 0, &[KeyA, Space]).x <= -5. * SOURCE_SPEED);
    }

    #[test]
    fn forced_run_wades_without_swimming_at_fixed_tick_rates() {
        let mut room = floor_room();
        room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
        for tile in &mut room.tiles[6..12] {
            tile.water = true;
        }
        for hz in [30, 128] {
            let mut p = Player::new(vec2(2., 1.));
            let input = Controls::default();
            let dt = 1. / hz as f32;
            p.advance(&room, &input, dt, |_| {});
            assert!(p.immersed && !p.swimming);
            p.exertion.panic = true;
            p.velocity.x = 10. * SOURCE_SPEED;
            for _ in 0..hz {
                p.advance(&room, &input, dt, |_| {});
            }
            assert!((p.velocity.x - 2. * SOURCE_SPEED).abs() < 1e-5);
            // Stupor and shallow water stack before the 1 px/frame thrust.
            p.exertion.ground_drag = 0.25;
            for _ in 0..hz {
                p.advance(&room, &input, dt, |_| {});
            }
            assert!((p.velocity.x - SOURCE_SPEED / (1. - 0.5 * 0.25)).abs() < 1e-5);
        }
    }

    #[test]
    fn swimming_passes_through_shelves_without_standing_on_the_pool_floor() {
        let mut room = floor_room();
        for tile in &mut room.tiles[6..12] {
            tile.shelf = true;
        }
        for tile in &mut room.tiles[6..] {
            tile.water = true;
        }
        let mut p = Player::new(vec2(3., 2.25));
        p.crouched = true;
        p.exertion.panic = true;
        for _ in 0..128 {
            p.advance(&room, &Controls::default(), 1. / 128., |e| {
                assert!(!matches!(e, MotionEvent::Land { .. }));
            });
        }
        assert!(p.swimming && !p.crouched);
        assert_eq!((p.feet.y, p.support, p.velocity.y), (1., None, 0.));
    }

    #[test]
    fn fetter_pulls_before_jump_and_steering_but_after_drag() {
        let mut room = platform_room();
        room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
        let radius = 130. / TILE;
        for rate in [REFERENCE_HZ, crate::SIMULATION_HZ as f32] {
            let dt = 1. / rate;
            let mut p = Player::new(vec2(1., 1.));
            p.exertion.fetter_radius = radius;
            p.support = Some(Support::Ground);
            p.bind_fetter(p.feet + Vec2::X * radius);
            // The chain alone takes us to the walk cap. D must not add
            // another push, and the jump sets dy despite the low anchor.
            p.velocity.x = room.player.speed - 6.5 * SOURCE_SPEED * REFERENCE_HZ * dt;
            p.advance(
                &room,
                &Controls::pressing(&[KeyCode::KeyD, KeyCode::Space]),
                dt,
                |_| {},
            );
            assert!((p.velocity.x - room.player.speed).abs() < 1e-5);
            assert_eq!(p.velocity.y, p.jump_speed());

            // A vertical chain stretched by 130 pixels pulls at 6.5
            // pixels per reference frame in both water and levitation.
            let drag = 0.8_f32.powf(dt * REFERENCE_HZ);
            let expected = (4. * drag - 6.5 * (1. - drag) / (1. - 0.8)) * SOURCE_SPEED;
            for swimming in [true, false] {
                for tile in &mut room.tiles {
                    tile.water = swimming;
                }
                let mut p = Player::new(vec2(3., 3.));
                p.exertion.fetter_radius = radius;
                p.exertion.swim_gravity = 0.;
                p.exertion.lifted = !swimming;
                p.bind_fetter(vec2(3., 0.5));
                p.velocity.y = 4. * SOURCE_SPEED;
                p.advance(&room, &Controls::default(), dt, |_| {});
                assert!((p.velocity.y - expected).abs() < 1e-5);
            }
        }
    }

    fn cover_room() -> Room {
        let mut room = floor_room();
        for tile in &mut room.tiles[6..12] {
            tile.cover = true;
        }
        room
    }

    #[test]
    fn armor_shortcut_requires_settled_cover() {
        use KeyCode::{KeyA, KeyN, KeyW};
        let room = cover_room();
        let mut player = Player::new(vec2(3., 1.));
        let dt = 1. / REFERENCE_HZ;
        player.advance(&room, &Controls::default(), dt, |_| {});
        player.try_cover(&room, &Surfaces::default());
        player.advance(&room, &Controls::pressing(&[KeyN]), dt, |_| {});
        assert!(!player.armor_requested);
        for _ in 0..30 {
            player.advance(&room, &Controls::default(), dt, |_| {});
        }
        assert!(player.in_cover());
        for (keys, toggle) in [
            (&[KeyA, KeyN][..], false),
            (&[KeyN][..], true),
            (&[KeyW, KeyN][..], false),
        ] {
            player.advance(&room, &Controls::pressing(keys), dt, |_| {});
            assert_eq!(player.armor_requested, toggle);
        }
    }

    #[test]
    fn forced_run_releases_ladder_and_respects_cover_turns() {
        use Action::*;
        let mut room = cover_room();
        room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
        for tile in &mut room.tiles[6..12] {
            tile.ladder = 1;
        }
        let mut player = Player::new(vec2(3., 1.));
        let dt = 1. / 128.;
        let climb = Controls::holding(&[Up]);
        player.advance(&room, &climb, dt, |_| {});
        assert_ne!(player.ladder, 0);
        player.exertion.panic = true;
        let y = player.feet.y;
        player.advance(&room, &climb, dt, |_| {});
        assert_eq!(player.ladder, 0);
        assert_eq!((player.feet.y, player.velocity.y), (y, 0.));
        player.exertion.panic = false;
        player.advance(&room, &climb, dt, |_| {});
        assert_ne!(player.ladder, 0);

        let mut player = Player::new(vec2(3., 1.));
        let idle = Controls::default();
        player.advance(&room, &idle, dt, |_| {});
        player.exertion.fetter_radius = 130. / TILE;
        player.bind_fetter(player.feet);
        player.try_cover(&room, &Surfaces::default());
        assert!(player.in_cover());
        player.exertion.panic = true;
        let turn = Controls::holding(&[Left]);
        for _ in 0..100 {
            player.advance(&room, &turn, dt, |_| {});
        }
        player.bind_fetter(player.feet);
        assert!(player.in_cover());
        assert_eq!(player.facing, -1);
        assert_eq!(player.feet.x, 3.);
        player.advance(&room, &idle, dt, |_| {});
        assert!(player.velocity.x < 0.);
    }

    #[test]
    fn ladder_keeps_sideways_momentum_until_release_and_only_stops_at_the_last_rung() {
        use Action::*;
        let mut room = platform_room();
        room.player.acceleration = 3.5 * SOURCE_SPEED * REFERENCE_HZ;
        for row in [1, 2] {
            let tile = &mut room.tiles[6 * row + 3];
            tile.ladder = 1;
            tile.shelf = true;
        }
        let dt = 1. / REFERENCE_HZ;
        let up = Controls::holding(&[Up]);
        let mut p = Player::new(vec2(3.3, 1.9));
        p.advance(&room, &up, dt, |_| {});
        assert!(p.feet.y > 2. && p.ladder != 0);
        let anchor = p.feet.x;
        for rate in [REFERENCE_HZ, crate::SIMULATION_HZ as f32] {
            let mut jump = Player::new(p.feet);
            jump.ladder = p.ladder;
            jump.advance(
                &room,
                &Controls::pressing(&[KeyCode::KeyA, KeyCode::Space]),
                1. / rate,
                |_| {},
            );
            assert!((jump.velocity.x + 4.9 * SOURCE_SPEED).abs() < 1e-5);
            assert!(jump.velocity.y > 0.);
        }
        let lead = Controls::holding(&[Left, Up, Jump]);
        p.advance(&room, &lead, dt, |_| {});
        assert_eq!(p.feet.x, anchor);
        assert!((p.velocity.x + 4.9 * SOURCE_SPEED).abs() < 1e-5);
        p.advance(&room, &Controls::holding(&[Left, Jump]), dt, |_| {});
        assert_eq!(p.ladder, 0);
        assert!(p.velocity.x < 0. && p.velocity.y > 0. && p.feet.x < anchor);

        let mut p = Player::new(vec2(3.3, 2.9));
        p.advance(&room, &up, dt, |_| {});
        assert_eq!(p.support, Some(Support::Shelf));
        p.advance(&room, &up, dt, |_| {});
        assert!(p.raised());

        let mut p = Player::new(vec2(3.3, 2.1));
        p.advance(&room, &up, dt, |_| {});
        p.crystal = true;
        let y = p.feet.y;
        p.advance(&room, &up, dt, |_| {});
        assert_eq!((p.ladder, p.feet.y), (1, y));
        p.advance(&room, &Controls::holding(&[Down]), dt, |_| {});
        assert!(p.ladder != 0 && p.feet.y < y);
        p.exertion.can_fly = true;
        p.crystal = false;
        p.advance(&room, &Controls::pressing(&[KeyCode::Space]), dt, |_| {});
        assert!(p.flying() && p.ladder == 0);
    }

    #[cfg(feature = "physics")]
    #[test]
    fn recoil_interrupts_a_hover_hold_and_prevents_a_shelf_jump_without_erasing_launch() {
        let dt = 1. / REFERENCE_HZ;
        let mut room = platform_room();
        for tile in &mut room.tiles[6..12] {
            tile.shelf = true;
        }
        let jump = Controls::pressing(&[KeyCode::Space]);
        let mut actor = Player::new(vec2(3., 2.));
        actor.can_hover = true;
        actor.advance(&room, &jump, dt, |_| {});
        assert!(actor.hovering().is_some());
        assert!(actor.impact(0.4, 0));
        let mut held = Controls::holding(&[Action::Jump]);
        actor.release_interrupted_hover(&mut held);
        assert!(actor.hovering().is_none() && !held.held(Action::Jump));
        actor.support = Some(Support::Shelf);
        actor.velocity.y = 3. * SOURCE_SPEED;
        actor.advance(&room, &jump, dt, |_| {});
        assert!(actor.velocity.y > 0. && actor.velocity.y < 3. * SOURCE_SPEED);
        assert_eq!(actor.jump_time, 0.);

        for tile in &mut room.tiles {
            tile.water = true;
        }
        actor.exertion.battle = true;
        actor.advance(&room, &jump, dt, |_| {});
        actor.advance(&room, &Controls::holding(&[Action::Jump]), dt, |_| {});
        assert_eq!(actor.stamina, 904.);
    }

    #[test]
    fn strong_quake_drops_ladders_and_passes_beams_until_it_subsides() {
        let mut room = floor_room();
        for tile in &mut room.tiles[6..12] {
            tile.ladder = 1;
            tile.shelf = true;
        }
        let mut actor = Player::new(vec2(3., 1.));
        let climb = Controls::holding(&[Action::Up]);
        let dt = 1. / 128.;
        let quake = Surfaces {
            strong_quake: true,
            ..default()
        };
        actor.advance(&room, &climb, dt, |_| {});
        assert_ne!(actor.ladder, 0);
        actor.step(&room, &climb, dt, &quake, false, |_| {});
        assert_eq!(actor.ladder, 0);
        actor.advance(&room, &climb, dt, |_| {});
        assert_ne!(actor.ladder, 0);

        let mut actor = Player::new(vec2(3., 2.1));
        actor.velocity.y = -16. * SOURCE_SPEED;
        for _ in 0..4 {
            actor.step(
                &room,
                &Controls::default(),
                1. / REFERENCE_HZ,
                &quake,
                false,
                |_| {},
            );
        }
        assert_eq!((actor.feet.y, actor.support), (1., Some(Support::Ground)));
    }

    #[test]
    fn hostile_lift_suspends_gravity_and_resists_only_on_a_hover_command() {
        let room = platform_room();
        let mut player = Player::new(vec2(3., 2.));
        player.exertion.lifted = true;
        player.can_hover = true;
        player.velocity.y = SOURCE_SPEED;
        let dt = 1. / 128.;
        for _ in 0..32 {
            player.advance(&room, &Controls::default(), dt, |_| {});
        }
        assert!((player.velocity.y - SOURCE_SPEED * 0.8_f32.powf(7.5)).abs() < 1e-5);
        assert!(!player.resisting_lift());
        // The double jump has exhausted its impulse; the held key now
        // requests self-levitation on the next control tick.
        player.aerial = Aerial::Boost;
        let held = Controls::holding(&[Action::Jump]);
        player.advance(&room, &held, dt, |_| {});
        assert!(player.resisting_lift());
        assert_eq!(player.hovering(), None);
        player.exertion.lifted = false;
        player.advance(&room, &held, dt, |_| {});
        assert_eq!(player.hovering(), Some(false));
        assert!(!player.resisting_lift());
    }

    #[test]
    fn crystal_limits_hover_steering_without_braking_an_external_throw() {
        let mut room = platform_room();
        room.player.acceleration = 4. * SOURCE_SPEED * REFERENCE_HZ;
        let input = Controls::holding(&[Action::Right, Action::Jump]);
        let cap = room.player.speed * 0.5;
        for hz in [30, 128] {
            let dt = 1. / hz as f32;
            let mut player = Player::new(vec2(1., 2.));
            player.can_hover = true;
            player.aerial = Aerial::Boost;
            player.crystal = true;
            player.velocity.x = 10. * SOURCE_SPEED;
            player.advance(&room, &input, dt, |_| {});
            let inherited = 10. * SOURCE_SPEED * 0.8_f32.powf(dt * REFERENCE_HZ);
            assert!((player.velocity.x - inherited).abs() < 1e-5);
            for _ in 0..hz / 3 {
                player.advance(&room, &input, dt, |_| {});
            }
            assert_eq!(player.velocity.x, cap);
            player.crystal = false;
            player.advance(&room, &input, dt, |_| {});
            assert!(player.velocity.x > cap);
        }
    }

    #[test]
    fn grabbed_flyer_keeps_wing_controls_under_levitation_drag() {
        use Action::{Down, Run, Up};
        let mut room = platform_room();
        room.player.acceleration = 4. * SOURCE_SPEED * REFERENCE_HZ;
        for ratio in [0.25, 0.5] {
            let mut player = Player::new(vec2(3., 2.));
            player.exertion.can_fly = true;
            player.exertion.lifted = true;
            player.exertion.lift_ratio = ratio;
            player.toggle_wings();
            let dt = 1. / REFERENCE_HZ;
            let thrust = 4. * SOURCE_SPEED * ratio;
            player.advance(&room, &Controls::holding(&[Up, Run]), dt, |_| {});
            assert!((player.velocity.y - thrust).abs() < 1e-5);
            assert!(player.boosting_flight() && !player.resisting_lift());
            player.advance(&room, &Controls::holding(&[Down]), dt, |_| {});
            assert!((player.velocity.y - (0.8 * thrust - thrust)).abs() < 1e-5);
            assert!(player.flying() && !player.boosting_flight());
        }
    }

    #[cfg(feature = "physics")]
    #[test]
    fn kinetic_dash_caps_the_impulse_and_keeps_close_aim() {
        let inherited = vec2(1., -2.);
        for (aim, speed) in [(2., 2.), (200., 20.)] {
            let mut player = Player::new(Vec2::ZERO);
            player.velocity = inherited;
            player.kinetic_dash(Vec2::X * (aim / TILE), 20.);
            let expected = inherited + Vec2::X * (speed * SOURCE_SPEED);
            assert!(player.velocity.abs_diff_eq(expected, 1e-5));
            assert_eq!(player.magic_glow, 1.);
            assert_eq!(player.dash_blur(), 0.);
        }
    }

    #[cfg(feature = "physics")]
    #[test]
    fn kinetic_dash_steers_through_the_upper_beam_and_lands_on_the_lower_one() {
        let mut room = platform_room();
        room.player.acceleration = SOURCE_SPEED * REFERENCE_HZ;
        for row in [0, 2] {
            for tile in &mut room.tiles[row * 6..row * 6 + 6] {
                tile.shelf = true;
            }
        }
        let input = Controls::holding(&[Action::Left]);
        for hz in [30, 128] {
            let mut player = Player::new(vec2(3., 4.1));
            player.kinetic_dash(Vec2::NEG_Y, 20.);
            let dt = 1. / hz as f32;
            while player.kinetic_frames > 3. {
                player.advance(&room, &input, dt, |_| {});
                assert_eq!(player.support, None);
            }
            assert_eq!(player.facing, -1);
            assert!(player.velocity.x < 0. && player.feet.y < 3.);
            assert!((player.velocity.y + 20. * SOURCE_SPEED).abs() < 1e-5);
            while player.evading() {
                player.advance(&room, &input, dt, |_| {});
            }
            assert_eq!((player.feet.y, player.support), (1., Some(Support::Shelf)));
        }
    }

    #[test]
    fn flight_and_throws_pass_beams_but_preserve_solid_ground() {
        let mut room = platform_room();
        room.player.acceleration = 2. * SOURCE_SPEED * REFERENCE_HZ;
        for tile in &mut room.tiles[..6] {
            tile.solid = true;
            tile.mat = 1;
        }
        for tile in &mut room.tiles[6..12] {
            tile.shelf = true;
        }
        let dt = 1. / REFERENCE_HZ;
        for (flying, thrown) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut actor = Player::new(vec2(2., 2.1));
            actor.exertion.thrown = thrown;
            actor.velocity.y = -16. * SOURCE_SPEED;
            if flying {
                actor.exertion.can_fly = true;
                actor.aerial = Aerial::Flight {
                    phase: 0.,
                    boosting: false,
                };
                actor.velocity.x = 20. * SOURCE_SPEED;
            }
            actor.advance(&room, &Controls::default(), dt, |_| {});
            if !flying && !thrown {
                assert_eq!(actor.support, Some(Support::Shelf));
                continue;
            }
            assert!(actor.feet.y < 2. && actor.support.is_none());
            if flying {
                let speed = if thrown { 20. } else { 18. };
                assert!((actor.velocity.x - speed * SOURCE_SPEED).abs() < 1e-5);
            }
            for _ in 0..4 {
                actor.advance(&room, &Controls::default(), dt, |event| {
                    if flying {
                        assert!(!matches!(event, MotionEvent::Land { .. }));
                    }
                });
            }
            assert_eq!((actor.feet.y, actor.velocity.y), (1., 0.));
            if flying {
                assert!(actor.thrown_impact.is_none());
                assert!(actor.flying() && actor.support.is_none());
                assert_eq!(actor.metal_touch, Some(vec2(0., -20.)));
                actor.advance(&room, &Controls::holding(&[Action::Up]), dt, |_| {});
                assert!(actor.feet.y > 1. && actor.flying());
            } else {
                assert_eq!(actor.support, Some(Support::Ground));
            }
        }
    }

    #[test]
    fn thrown_impact_uses_incoming_speed_on_tiles_but_not_box_tops() {
        let room = floor_room();
        let mut surfaces = Surfaces::default();
        surfaces.shelves.push(Shelf {
            id: Entity::PLACEHOLDER,
            top: vec2(3., 2.),
            previous_top: None,
            width: 2.,
            mat: 0,
        });
        let dt = 1. / 128.;
        for (start, thrown, hits) in [
            (2.05, true, false),
            (1.05, false, false),
            (1.05, true, true),
        ] {
            let mut actor = Player::new(vec2(3., start));
            actor.exertion.thrown = thrown;
            actor.velocity.y = -16. * SOURCE_SPEED;
            actor.step(&room, &Controls::default(), dt, &surfaces, false, |_| {});
            assert_eq!(actor.velocity.y, 0.);
            assert_eq!(actor.thrown_impact.is_some(), hits);
            if let Some((at, scale)) = actor.thrown_impact {
                assert_eq!(at, vec2(3., 1.));
                let speed = 16. * SOURCE_SPEED + GRAVITY * dt;
                assert!((scale - speed / (12. * SOURCE_SPEED)).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn a_side_hit_spends_the_throw_before_the_beam_below_is_tested() {
        let mut room = platform_room();
        room.tiles[3].shelf = true;
        room.tiles[3].mat = 2;
        room.tiles[6 + 4].solid = true;
        room.tiles[6 + 4].mat = 1;
        let mut p = Player::new(vec2(4. - room.player.width * 0.5 - 0.05, 1.05));
        p.exertion.thrown = true;
        p.velocity = vec2(16., -16.) * SOURCE_SPEED;
        p.advance(&room, &Controls::default(), 1. / 128., |_| {});
        assert_eq!(p.thrown_impact.unwrap().0.x, 4.);
        assert_eq!(p.feet.y, 1.);
        assert_eq!(p.support, Some(Support::Shelf));
        assert_eq!(p.support_mat, 2);
        assert_eq!(p.velocity, Vec2::ZERO);
    }

    #[test]
    fn dropping_one_level_keeps_the_seat_of_the_same_body() {
        let room = platform_room();
        let id = Entity::PLACEHOLDER;
        let shelves = [2.5, 2.].map(|y| Shelf {
            id,
            top: vec2(2.5, y),
            previous_top: None,
            width: 2.,
            mat: 1,
        });
        let mut player = Player::new(shelves[0].top);
        player.support = Some(Support::Shelf);
        player.riding = Some((id, shelves[0].top));
        let surfaces = Surfaces {
            shelves: shelves.into(),
            ..default()
        };
        for _ in 0..48 {
            player.step(
                &room,
                &Controls::holding(&[Action::Down, Action::Jump]),
                1. / 128.,
                &surfaces,
                false,
                |_| {},
            );
        }
        assert_eq!(player.riding, Some((id, vec2(2.5, 2.))));
        assert_eq!(player.feet.y, 2.);
    }
    #[test]
    fn only_a_void_delays_exit_until_halfway_down() {
        let room = platform_room();
        for cliff_below in [false, true] {
            let mut player = Player::new(vec2(2.5, 0.05));
            player.velocity.y = -6.;
            let surfaces = Surfaces {
                cliff_below,
                ..default()
            };
            for _ in 0..64 {
                player.step(
                    &room,
                    &Controls::holding(&[]),
                    1. / 128.,
                    &surfaces,
                    false,
                    |_| {},
                );
                if player.outward.y < 0. {
                    break;
                }
            }
            assert!(player.outward.y < 0.);
            assert_eq!(
                player.feet.y,
                if cliff_below {
                    -player.height(&room) * 0.5
                } else {
                    0.
                }
            );
        }
    }

    #[test]
    fn sky_jump_returns_through_the_top_but_cannot_bypass_a_roof() {
        let mut room = platform_room();
        let top = room.rows as f32;
        let mut player = Player::new(vec2(2.5, top + 1.));
        player.velocity.y = -1.;
        player.probe_vertical_edge(&room, 1. / 128.);
        assert_eq!(player.outward, Vec2::ZERO);
        let size = Vec2::ONE;
        let sweep = |r: &Room, y, dy, sky| {
            r.sweep_vertical(vec2(2.5, y), size, dy, Platforms::All, sky)
                .y
        };
        assert_eq!(sweep(&room, top - 1., 2., true), top + 1.);
        assert_eq!(sweep(&room, top + 1., -2., true), top - 1.);
        assert_eq!(sweep(&room, top - 1., 2., false), top - 1.);
        room.tiles[((room.rows - 1) * room.columns + 2) as usize].solid = true;
        assert_eq!(sweep(&room, top - 2., 2., true), top - 2.);
        assert_eq!(sweep(&room, top + 1., -2., true), top);
    }

    #[test]
    fn low_ceiling_preserves_jump_thrust_until_the_wings_take_over() {
        let mut room = platform_room();
        room.tiles[3 * 6 + 2].solid = true;
        let mut actor = Player::new(vec2(3., 1.));
        actor.support = Some(Support::Ground);
        actor.velocity.x = room.player.speed;
        actor.exertion.can_fly = true;
        let dt = 1. / 128.;
        let press = Controls::pressing(&[KeyCode::KeyD, KeyCode::Space]);
        let hold = Controls::holding(&[Action::Right, Action::Jump]);
        actor.advance(&room, &press, dt, |_| {});
        for _ in 1..8 {
            actor.advance(&room, &hold, dt, |_| {});
        }
        let lip = 3. - room.player.height;
        assert_eq!((actor.feet.y, actor.velocity.y), (lip, 0.));
        for _ in 8..(JUMP_HOLD / dt).ceil() as u32 {
            actor.advance(&room, &hold, dt, |_| {});
        }
        assert!(actor.feet.y > lip && !actor.flying());
        actor.advance(&room, &hold, dt, |_| {});
        assert!(actor.flying());
    }

    #[test]
    fn winged_flight_coasts_without_hover_and_stops_when_the_effect_expires() {
        let room = platform_room();
        let mut player = Player::new(vec2(3., 3.));
        player.exertion.can_fly = true;
        assert_eq!(player.wing_frame(), 1.);
        player.aerial = Aerial::Flight {
            phase: 0.,
            boosting: true,
        };
        assert_eq!(player.wing_frame(), 2.);
        player.velocity.x = SOURCE_SPEED;
        let dt = 1. / REFERENCE_HZ;
        let controls = Controls::default();
        player.advance(&room, &controls, dt, |_| {});
        assert!(player.flying() && !player.boosting_flight());
        assert_eq!(player.wing_frame(), 3.);
        assert_eq!(player.hovering(), None);
        assert!((player.velocity.x - 0.9 * SOURCE_SPEED).abs() < 1e-5);
        assert!(player.velocity.y.abs() < GRAVITY * dt);
        player.exertion.can_fly = false;
        player.advance(&room, &controls, dt, |_| {});
        assert!(!player.flying());
        assert_eq!(player.wing_frame(), 0.);
        assert!(player.velocity.y <= -GRAVITY * dt);

        let mut player = Player::new(vec2(3., 3.));
        player.exertion.can_fly = true;
        player.exertion.battle = true;
        player.exertion.torso.stamina_recovery = 0.;
        player.jumping = true;
        player.advance(&room, &Controls::holding(&[Action::Jump]), dt, |_| {});
        assert!(player.flying());
        assert_eq!(player.stamina, 1000.);
        for (flying, stamina) in [(false, 900.), (true, 800.)] {
            player.advance(&room, &controls, dt, |_| {});
            player.advance(&room, &Controls::pressing(&[KeyCode::Space]), dt, |_| {});
            assert_eq!(player.flying(), flying);
            assert_eq!(player.stamina, stamina);
        }
    }

    #[test]
    fn crawling_steps_over_a_low_sill_only_with_clearance() {
        use Action::*;
        // A cut floor leads into a one-tile passage.
        for (cut, keys, sealed, enters) in [
            (1, &[Right][..], false, true),
            (2, &[Right, Down], false, true),
            (3, &[Right, Down], false, false),
            (1, &[Right], true, false),
            (0, &[Right, Up], false, true),
            (2, &[Right, Up], false, true),
            (3, &[Right, Up], false, true),
            (1, &[Right, Up], true, false),
        ] {
            let mut room = platform_room();
            for x in 0..6 {
                room.tiles[2 * 6 + x].solid = true;
                room.tiles[2 * 6 + x].cut = if x < 3 { cut } else { 0 };
                room.tiles[4 * 6 + x].solid = x >= 3;
            }
            room.tiles[3 * 6 + 3].solid = sealed;
            let start = vec2(3. - room.player.width * 0.5, 3. - f32::from(cut) * 0.25);
            let mut player = Player::new(start);
            player.support = Some(Support::Ground);
            player.crouched = true;
            player.velocity.x = room.player.speed * 0.5;
            player.advance(&room, &Controls::holding(keys), 1. / 128., |_| {});
            if enters {
                assert!(player.feet.x > start.x && player.crouched);
                assert_eq!(player.feet.y, 3.);
            } else {
                assert_eq!(player.feet, start);
            }
        }
    }

    #[test]
    fn crawl_from_crate_to_beam_accepts_a_quarter_tile_lip() {
        let mut room = platform_room();
        room.player.acceleration = 3.5 * SOURCE_SPEED * REFERENCE_HZ;
        for x in 3..6 {
            room.tiles[2 * 6 + x].shelf = true;
            room.tiles[4 * 6 + x].solid = true;
        }
        let top = vec2(2., 2.75);
        let shelf = Shelf {
            id: Entity::PLACEHOLDER,
            top,
            previous_top: None,
            width: 1.5,
            mat: 1,
        };
        let mut player = Player::new(vec2(3. - room.player.width * 0.5, top.y));
        player.crouched = true;
        player.support = Some(Support::Shelf);
        player.riding = Some((shelf.id, top));
        let surfaces = Surfaces {
            shelves: vec![shelf],
            ..default()
        };
        let crawl = Controls::holding(&[Action::Right, Action::Down]);
        for _ in 0..128 {
            player.step(&room, &crawl, 1. / 128., &surfaces, false, |_| {});
        }
        assert!(player.feet.x > 3.5 && player.crouched, "{:?}", player.feet);
        assert_eq!(player.feet.y, 3.);
        assert_eq!(player.support, Some(Support::Shelf));
        assert!(player.riding.is_none());
    }

    #[test]
    fn coasting_crouched_rider_can_cross_a_flush_seam_but_not_a_step() {
        let mut room = platform_room();
        room.tiles[2 * 6 + 3].solid = true;
        room.tiles[4 * 6 + 3].solid = true;
        let edge = 3. - room.player.width * 0.5;
        let margin = 1. / TILE;
        for gap in [margin / 2., 0.25] {
            let top = vec2(edge, 3. - gap);
            let shelf = Shelf {
                id: Entity::PLACEHOLDER,
                top,
                previous_top: None,
                width: 32. / TILE,
                mat: 1,
            };
            let mut player = Player::new(top);
            player.crouched = true;
            player.support = Some(Support::Shelf);
            player.riding = Some((shelf.id, top));
            player.velocity.x = room.player.speed * 0.5;
            let surfaces = Surfaces {
                shelves: vec![shelf],
                contact_tolerance: margin,
                ..default()
            };
            player.step(
                &room,
                &Controls::default(),
                1. / 128.,
                &surfaces,
                false,
                |_| {},
            );
            if gap < margin {
                assert!(player.feet.x > edge && player.crouched);
                assert_eq!(player.feet.y, 3.);
                assert_eq!(player.support, Some(Support::Ground));
                assert!(player.riding.is_none());
            } else {
                assert_eq!(player.feet, top);
                assert!(player.riding.is_some());
            }
        }
    }

    #[test]
    fn hoof_attacks_need_dry_support_and_crouching_limits_the_stroke() {
        let forward = Controls::pressing(&[KeyCode::KeyF]);
        let back = Controls::pressing(&[KeyCode::ShiftLeft, KeyCode::KeyF]);
        for (grounded, swimming, crouched) in [
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            let mut player = Player::new(vec2(3., 3.));
            player.support = grounded.then_some(Support::Ground);
            player.swimming = swimming;
            player.crouched = crouched;
            player.start_strike(&back, false);
            assert!(player.strike.is_none() && !player.punch_pending);
            player.start_strike(&forward, false);
            assert_eq!(
                player.strike.map(|hit| hit.stroke),
                crouched.then_some(HoofStroke::Crouched)
            );
            assert!(!player.punch_pending);
        }
    }

    #[test]
    fn a_displaced_or_lifted_crate_releases_the_rider_before_a_kick() {
        let room = platform_room();
        let start = vec2(3., 3.);
        let input = Controls::pressing(&[KeyCode::ShiftLeft, KeyCode::KeyF]);
        for dt in [1. / REFERENCE_HZ, 1. / 128.] {
            for (velocity, carried) in [
                (Some(vec2(10., -10.)), true),
                (Some(vec2(11., 0.)), false),
                (Some(vec2(0., -11.)), false),
                (None, false),
            ] {
                let id = Entity::PLACEHOLDER;
                let mut player = Player::new(start);
                player.riding = Some((id, start));
                player.support = Some(Support::Shelf);
                let mut surfaces = Surfaces::default();
                let top = start + velocity.unwrap_or_default() * SOURCE_SPEED * dt;
                if velocity.is_some() {
                    surfaces.shelves.push(Shelf {
                        id,
                        top,
                        previous_top: None,
                        width: 2.,
                        mat: 1,
                    });
                }
                player.begin_step(&room, &input, dt, &surfaces, false);
                assert_eq!(player.feet, if carried { top } else { start });
                assert_eq!(player.support.is_some(), carried);
                assert_eq!(player.strike.is_some(), carried);
            }
        }
    }

    #[test]
    fn rising_platform_catches_feet_and_releases_under_a_ceiling() {
        let room = platform_room();
        let mut player = Player::new(vec2(3., 4.));
        let mut surfaces = Surfaces::default();
        surfaces.shelves.push(Shelf {
            id: Entity::PLACEHOLDER,
            top: player.feet - Vec2::Y / TILE,
            previous_top: None,
            width: 3.,
            mat: 1,
        });
        for y in [4.025, 4.05, 4.025, 4.125, 4.25, 4.275] {
            let shelf = &mut surfaces.shelves[0];
            shelf.previous_top = Some(shelf.top.y);
            shelf.top.y = y;
            player.step(
                &room,
                &Controls::default(),
                1. / 128.,
                &surfaces,
                false,
                |_| {},
            );
            assert!(room.clear_for(player.feet, player.standing_size(&room)));
            if y <= 4.25 {
                assert_eq!(player.feet.y, y);
                assert!(player.riding.is_some());
            }
        }
        assert!(player.riding.is_none());
        assert!(player.feet.y < 4.25);
    }

    #[test]
    fn forced_stomp_needs_a_fresh_air_press_and_includes_the_landing_step() {
        let room = floor_room();
        let dt = 1. / 128.;
        let press = Controls::pressing(&[KeyCode::KeyF]);
        let idle = Controls::default();
        for armed in [false, true] {
            let mut actor = Player::new(vec2(3., 3.));
            actor.velocity.y = -8. * SOURCE_SPEED;
            actor.advance(&room, if armed { &press } else { &idle }, dt, |_| {});
            assert_eq!(actor.force_stomp, armed);
            for _ in 0..128 {
                actor.advance(&room, &idle, dt, |_| {});
                assert_eq!(actor.force_stomp, armed);
                assert!(actor.strike.is_none());
                if actor.support.is_some() {
                    break;
                }
            }
            assert_eq!(actor.support, Some(Support::Ground));
            assert!(actor.landing_speed > 5. * SOURCE_SPEED);
            actor.advance(&room, &Controls::holding(&[Action::Punch]), dt, |_| {});
            assert!(!actor.force_stomp && actor.strike.is_none());
            actor.advance(&room, &press, dt, |_| {});
            assert!(!actor.force_stomp && actor.strike.is_some());
        }
    }

    #[test]
    fn kick_samples_the_turn_at_contact_even_when_jump_takes_the_pose() {
        let room = floor_room();
        let mut player = Player::new(vec2(3., 1.));
        player.support = Some(Support::Ground);
        let dt = 1. / 128.;
        let kick = Controls::pressing(&[KeyCode::ShiftLeft, KeyCode::KeyF]);
        let idle = Controls::default();
        let mut hits = Vec::new();
        let mut collect = |event| {
            if let MotionEvent::Strike(hit) = event {
                hits.push((hit.rear(), hit.facing));
            }
        };
        player.advance(&room, &kick, dt, &mut collect);
        while player.strike.unwrap().elapsed + dt < KICK_HIT {
            player.advance(&room, &idle, dt, &mut collect);
        }
        assert_eq!(player.pose.clip, Clip::Kick);
        let turn = Controls::pressing(&[KeyCode::KeyA, KeyCode::Space]);
        player.advance(&room, &turn, dt, collect);
        assert_eq!(hits, [(true, -1)]);
        assert_eq!(player.pose.clip, Clip::Jump);
        assert!(player.strike.is_some());
    }

    #[cfg(feature = "client")]
    #[test]
    fn display_looks_back_across_strides_but_not_timeline_jumps() {
        let mut pose = Player::new(Vec2::ZERO).pose;
        let down = Vec2::NEG_Y;
        // The simulation just wrapped; the displayed feet are still one step behind.
        for (clip, length, end, start) in [
            (Clip::Run, 8, 7, 0),
            (Clip::Walk, 25, 24, 1),
            (Clip::Climb, 13, 1, 12),
        ] {
            pose.clip = clip;
            pose.elapsed = length as f32 / REFERENCE_HZ;
            pose.climb_frame = 12;
            let (from, to, t) = pose.display_frames(down, -1, length, 0.);
            assert_eq!((from, to), (end, start));
            assert_eq!(t, 1. - REFERENCE_HZ / crate::SIMULATION_HZ as f32);
            assert_eq!(pose.frame(down, -1, length), start);
        }
        pose.clip = Clip::Fall;
        pose.sample(
            Clip::Levitate,
            0.,
            1. / crate::SIMULATION_HZ as f32,
            true,
            false,
            &mut fastrand::Rng::with_seed(1),
        );
        let (from, _, t) = pose.display_frames(Vec2::ZERO, 1, 75, 0.);
        assert_eq!((from, t), (50, 0.));
        for clip in [
            Clip::Punch,
            Clip::CrouchPunch,
            Clip::Kick,
            Clip::Roll,
            Clip::CoverEdge,
        ] {
            pose.clip = clip;
            for phase in [0.25, 0.5, 0.75] {
                pose.elapsed = (4. + phase) / REFERENCE_HZ;
                let (a, b, f) = pose.display_frames(Vec2::ZERO, 1, 13, 1.);
                assert_eq!((a, b), (4, 5));
                assert!((f - phase).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn ground_cadence_survives_incline_and_gait_changes_between_beats() {
        let dt = 1. / 128.;
        let mut player = Player::new(Vec2::ZERO);
        player.support = Some(Support::Ground);
        player.animate(dt, false, false, true, false, &mut |_| {});
        player.velocity.x = 3. * SOURCE_SPEED;
        player.animate(dt, false, false, true, false, &mut |_| {
            panic!("uncommanded step")
        });
        assert_eq!(player.pose.clip, Clip::Idle);
        player.walking = true;
        let mut phases = Vec::new();
        for tick in 0..32 {
            player.slope = match tick {
                20..=23 => 1,
                29.. => -1,
                _ => 0,
            };
            let run = (24..29).contains(&tick);
            player.animate(dt, run, false, true, false, &mut |event| {
                if let MotionEvent::Step { clip, phase, .. } = event {
                    phases.push((tick, clip, phase));
                }
            });
            if tick == 20 {
                assert_eq!((player.pose.clip, player.pose.elapsed), (Clip::TrotUp, 0.));
            }
        }
        assert_eq!(phases.len(), 8);
        assert_eq!(
            &phases[5..],
            &[(22, Clip::Trot, 5), (26, Clip::Run, 6), (30, Clip::Trot, 7)]
        );
    }
}

#[test]
fn head_tracks_aim_and_settles_in_cover() {
    let mut p = Player::new(Vec2::ZERO);
    p.look_at(Some(-Vec2::Y * 30.), 1. / REFERENCE_HZ);
    assert_eq!(p.pose.pitch(), -28);
    p.look_at(None, 0.25);
    assert_eq!(p.pose.pitch(), -35);
    p.look_at(Some(Vec2::Y * 30.), 0.5);
    assert_eq!(p.pose.pitch(), 55);
    // An unchanged target keeps the slower easing used by UnitPlayer.animate.
    p.look_at(Some(Vec2::ZERO), 1. / REFERENCE_HZ);
    assert_eq!(p.pose.pitch(), 37);
    p.look_at(Some(Vec2::Y * 0.25), 1. / REFERENCE_HZ);
    assert_eq!(p.pose.pitch(), 31);
    p.pose.gaze.update(0., true, 0.5, &mut p.idle_rng);
    assert_eq!(p.pose.pitch(), 25);
}
