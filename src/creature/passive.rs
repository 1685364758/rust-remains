//! Passive movement for portable turrets, deployed mines and thrown explosives.
use super::*;
use crate::terrain::Support;

// Unit.forces applies (v - gravity) * 0.8 per reference frame.
// Interpolate about the terminal velocity for fractional steps.
pub(crate) fn water_drag(v: &mut Vec2, gravity: f32, frames: f32) {
    let drag = 0.8_f32.powf(frames);
    *v *= drag;
    v.y -= 4. * gravity * SPEED * (1. - drag);
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Motion {
    pub(crate) velocity: Vec2,
    pub(crate) thrown: f32,
    pub(crate) grounded: bool,
    pub(crate) slope: i8,
    pub(crate) ride: Option<support::Ride>,
}

impl Motion {
    pub(crate) fn launch(&mut self, velocity: Vec2, frames: u8) {
        self.velocity = velocity;
        self.thrown = f32::from(frames);
        self.grounded = false;
        self.slope = 0;
        self.ride = None;
    }

    pub(crate) fn mine(
        &mut self,
        room: &Room,
        center: Vec2,
        size: Vec2,
        lifted: bool,
        dt: f32,
        load: Option<(&mut dyn support::ShelfSource, f32)>,
    ) -> (Vec2, bool) {
        let body = Body {
            room,
            feet: Brain::feet_at(center, size),
            size,
            wet: room.wet(center),
            lifted,
        };
        // Mine inherits Unit's zero elasticity and sets brake to 100.
        let (center, _, fallen) = self.on_boards(body, dt, 0., 100., load, true);
        (center, fallen)
    }

    pub(super) fn on_boards(
        &mut self,
        mut body: Body,
        dt: f32,
        damwall: f32,
        brake: f32,
        load: Option<(&mut dyn support::ShelfSource, f32)>,
        physical: bool,
    ) -> (Vec2, Option<WallContact>, bool) {
        let prior = self.ride.take();
        let Some((shelves, mass)) =
            load.filter(|_| !body.lifted && self.thrown == 0. && self.velocity.y <= 0.)
        else {
            return self.advance(&body, dt, damwall, brake, physical);
        };
        let retained = shelves.carry(&mut body, prior, dt);
        let down = -self.velocity.y;
        let (mut center, impact, mut fallen) = self.advance(&body, dt, damwall, brake, physical);
        if let Some(hit) = shelves.land(&body, center, retained, self.grounded, mass, down) {
            self.ride = Some(hit.ride);
            self.grounded = true;
            self.slope = 0;
            self.velocity.y = 0.;
            center.y = hit.center_y;
            fallen = false;
        }
        (center, impact, fallen)
    }

    fn advance(
        &mut self,
        body: &Body,
        dt: f32,
        damwall: f32,
        brake: f32,
        physical: bool,
    ) -> (Vec2, Option<WallContact>, bool) {
        let mut motion = body.for_motion(physical);
        let Body {
            room,
            size,
            wet,
            lifted,
            ..
        } = motion;
        let v = &mut self.velocity;
        // Unit.forces uses the passive motor after detachment. Guidance
        // already supplied all drag for a levitated body.
        if !lifted {
            let frames = dt * REFERENCE_HZ;
            if wet {
                water_drag(v, 1., frames);
            } else {
                if room.wading_at(motion.feet, size.y) {
                    v.x *= 0.5_f32.powf(frames);
                }
                if self.grounded {
                    v.x = v.x.move_towards(0., brake * SPEED * frames);
                }
                v.y = body.fall_velocity(v.y, dt);
            }
        }

        // The leading-edge tile probes can visit at most one new cell
        // per axis. Apply forces once, then sweep even a fast throw.
        let steps = (v.abs().max_element() * dt).ceil().max(1.) as u32;
        let step = dt / steps as f32;
        let free = lifted || wet;
        let mut impact = None;
        let mut fallen = false;
        for _ in 0..steps {
            let rise = if free || self.thrown > 0. {
                0.
            } else if self.grounded {
                10. / TILE
            } else {
                4. / TILE
            };
            let dx = v.x * step;
            let (next, _) = motion.horizontal_step(dx, rise, physical);
            if next.x != motion.feet.x + dx {
                if self.thrown > 0.
                    && let Some(wall) = WallContact::new(*v, Vec2::X, damwall)
                {
                    impact = Some(wall);
                    self.thrown = 0.;
                }
                v.x = 0.;
            }
            let follow = self.grounded.then_some((self.slope, false));
            let (mut hit, seam) =
                motion.vertical_step(next, v.y * step, false, self.thrown > 0., follow, physical);
            fallen = physical && !lifted && v.y < 0. && hit.y == 0. && body.over_pit(next.x);
            if fallen {
                // An open floor transfers the body's velocity to the room below.
                hit.support = None;
            } else if seam {
                v.y = 0.;
                hit.support = None;
            } else if hit.y != next.y + v.y * step || hit.support.is_some() {
                if self.thrown > 0.
                    && (v.y > 0. || !free && hit.support == Some(Support::Ground))
                    && let Some(wall) = WallContact::new(*v, Vec2::Y, damwall)
                {
                    impact = Some(wall);
                    self.thrown = 0.;
                }
                v.y = 0.;
            }
            motion.feet = vec2(next.x, hit.y);
            self.grounded = !free && hit.support.is_some();
            self.slope = hit.slope;
            if *v == Vec2::ZERO || fallen {
                break;
            }
        }
        self.thrown = (self.thrown - dt * REFERENCE_HZ).max(0.);
        (motion.feet + Vec2::Y * (size.y * 0.5), impact, fallen)
    }
}

#[test]
fn detached_turret_crosses_a_shelf_and_strikes_the_floor_once() {
    let mut room = crate::creature::tests::arena();
    room.tiles[2 * 8 + 3].shelf = true;
    let mut body = Body {
        room: &room,
        feet: vec2(3.5, 4.),
        size: Vec2::ONE,
        wet: false,
        lifted: true,
    };
    let mut motion = Motion::default();
    assert_eq!(motion.advance(&body, 0.1, 4., 1., true).0, vec2(3.5, 4.5));
    body.lifted = false;
    motion.thrown = 45.;
    motion.velocity.y = -24. * SPEED;
    let (center, wall, fallen) = motion.advance(&body, 4. / (24. * SPEED), 4., 1., true);
    assert_eq!(center, vec2(3.5, 1.5));
    assert!(!fallen);
    assert!((wall.unwrap().amount - 4.).abs() < 1e-5);
    assert!(motion.grounded && motion.thrown == 0.);
    body.feet.y = 1.;
    assert!(
        motion
            .advance(&body, 1. / REFERENCE_HZ, 4., 1., true)
            .1
            .is_none()
    );
}

#[test]
fn detached_chassis_and_mine_use_the_same_silent_ceiling_and_open_pit() {
    let mut room = crate::creature::tests::arena();
    room.tiles[3] = default();
    let body = Body {
        room: &room,
        feet: vec2(3.5, 3.75),
        size: Vec2::ONE,
        wet: false,
        lifted: true,
    };
    let mut motion = Motion::default();
    motion.launch(vec2(1., 24. * SPEED), 45);
    let (center, impact, fallen) = motion.advance(&body, 0.125, 4., 1., true);
    assert!(center.abs_diff_eq(vec2(3.625, 4.5), 1e-5));
    assert!(impact.is_none() && !fallen);
    assert_eq!(motion.velocity, Vec2::X);
    assert_eq!(motion.thrown, 45. - 0.125 * REFERENCE_HZ);

    motion.launch(-24. * SPEED * Vec2::Y, 45);
    assert!(
        motion
            .mine(&room, vec2(3.5, 0.75), Vec2::ONE, false, 0.1, None)
            .1
    );
    motion.launch(-24. * SPEED * Vec2::Y, 45);
    assert!(
        !motion
            .mine(&room, vec2(3.5, 0.75), Vec2::ONE, true, 0.1, None)
            .1
    );
}
