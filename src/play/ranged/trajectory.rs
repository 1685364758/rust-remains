//! Bullet.step integrates in source frames. Fixed ticks subdivide that
//! motion, while the renderer receives one trail segment per source frame.
use super::*;

// Bullet.step adds acceleration before moving. After n reference frames
// its displacement is v*n + a*n*(n+1)/2. Extending that polynomial to
// fractional frames makes the same arc independent of solver frequency.
fn ballistic_step(velocity: Vec2, acceleration: Vec2, dt: f32) -> Vec2 {
    (velocity + acceleration * (0.5 * (dt + 1.))) * dt
}

fn sample_arc(from: Vec2, to: Vec2, acceleration: Vec2, dt: f32, t: f32) -> Vec2 {
    if t == 1. {
        return to;
    }
    let chord = from.lerp(to, t);
    if acceleration == Vec2::ZERO {
        return chord;
    }
    chord - acceleration * (0.5 * dt * dt * t * (1. - t))
}

pub(crate) fn fan(index: u8, count: u8) -> f32 {
    (f32::from(index) - (f32::from(count) - 1.) * 0.5) * 0.5
}

pub(crate) enum WaterContact {
    Clear,
    Splash,
    Steam,
}

pub(crate) struct Trajectory {
    pub gunner: crate::pulse::Gunner,
    pub symbol: String,
    pub pos: Vec2,
    pub dir: Vec2,
    pub span: f32,
    origin: Vec2,
    start: Vec2,
    acceleration: Vec2,
    stream: Option<crate::pulse::Stream>,
    spectrum: Option<usize>,
    age: f32,
    distance: f32,
    wet: Option<bool>,
    splashed: bool,
}

impl Trajectory {
    pub fn launch(
        symbol: &str,
        spec: &RangedSpec,
        pos: Vec2,
        dir: Vec2,
        speed: f32,
        index: u8,
    ) -> Self {
        let launch = crate::pulse::launch_speed(spec.speed, spec.gravity, spec.wave);
        Self {
            gunner: crate::pulse::Gunner::Player,
            symbol: symbol.to_owned(),
            pos,
            origin: pos,
            start: pos,
            dir,
            span: launch * speed / TILE,
            acceleration: (dir * spec.acceleration - Vec2::Y * spec.gravity) / TILE,
            spectrum: spec.spectrum.then_some(usize::from(index)),
            stream: crate::pulse::Stream::from_kind(spec.stream),
            age: 0.,
            distance: 0.,
            wet: None,
            splashed: false,
        }
    }

    pub fn destination(&mut self, dt: f32) -> Vec2 {
        if let Some(stream) = &mut self.stream {
            stream.advance(&mut self.dir, &mut self.span, dt);
        } else if self.acceleration != Vec2::ZERO {
            let velocity = self.dir * self.span;
            let end = velocity + self.acceleration * dt;
            self.dir = end.normalize_or_zero();
            self.span = end.length();
            return self.pos + ballistic_step(velocity, self.acceleration, dt);
        }
        self.pos + self.dir * self.span * dt
    }

    pub(super) fn sample(&self, from: Vec2, to: Vec2, dt: f32, t: f32) -> Vec2 {
        sample_arc(from, to, self.acceleration, dt, t)
    }

    pub fn streaming(&self) -> bool {
        self.stream.is_some()
    }

    pub fn distance_at(&self, elapsed: f32) -> f32 {
        self.distance + self.span * elapsed
    }

    pub(super) fn alive_after(&self, dt: f32) -> bool {
        let age = self.age + dt;
        age < 100. && !self.stream.as_ref().is_some_and(|s| s.expired(age))
    }

    pub(super) fn advance_clock(&mut self, dt: f32) -> bool {
        self.age += dt;
        self.distance += self.span * dt;
        self.alive_after(0.)
    }

    pub(crate) fn cross(
        &mut self,
        edge: Vec2,
        entry: Vec2,
        elapsed: f32,
        fx: &mut MessageWriter<PulseFx>,
    ) {
        self.advance_clock(elapsed);
        self.trail_to(edge, true, fx);
        self.origin = entry;
        self.start = entry;
        self.pos = entry;
    }

    pub(super) fn resume_trail(&mut self) {
        // Start from the current sample. A beam fired in the previous room
        // cannot drag its afterglow to the player's newly positioned muzzle.
        self.origin = self.pos;
        self.start = self.pos;
        self.gunner = crate::pulse::Gunner::Fixed;
    }

    /// An offscreen round keeps its speed, age and range but emits no
    /// local trail or muzzle flashes until it reaches the visible room.
    pub(crate) fn advance_hidden(&mut self, to: Vec2, dt: f32) -> bool {
        self.pos = to;
        self.resume_trail();
        self.advance_clock(dt)
    }

    // A shot originating underwater splashes only on exit. Energy
    // dissipates even on the first underwater sample.
    pub fn water(
        &mut self,
        wet: bool,
        kind: u8,
        power: f32,
        fx: &mut MessageWriter<PulseFx>,
    ) -> WaterContact {
        let contact = self.water_contact(wet, kind);
        match contact {
            WaterContact::Steam => fx.write(PulseFx::Particle {
                name: "steam",
                at: self.pos,
            }),
            WaterContact::Splash => fx.write(PulseFx::splash(self.pos, self.dir, power, wet)),
            WaterContact::Clear => return contact,
        };
        contact
    }

    pub(super) fn water_contact(&mut self, wet: bool, kind: u8) -> WaterContact {
        let crossing = self.wet.replace(wet).is_some_and(|old| old != wet);
        let steam = wet && crate::pulse::dissipates_in_water(kind);
        if steam || crossing && kind <= 2 && !self.splashed {
            self.splashed = true;
            return if steam {
                WaterContact::Steam
            } else {
                WaterContact::Splash
            };
        }
        WaterContact::Clear
    }

    pub fn finish(
        &mut self,
        from: Vec2,
        to: Vec2,
        dt: f32,
        stopped: bool,
        fx: &mut MessageWriter<PulseFx>,
    ) -> bool {
        let next = self.age.floor() + 1.;
        let until_next = next - self.age;
        let alive = self.advance_clock(dt);
        if self.age >= next {
            let boundary = self.sample(from, to, dt, (until_next / dt).min(1.));
            if !stopped || from.distance_squared(boundary) < from.distance_squared(self.pos) {
                self.trail_to(boundary, false, fx);
            }
        }
        let done = stopped || !alive;
        if done {
            self.trail_to(self.pos, true, fx);
        }
        !done
    }

    fn trail_to(&mut self, to: Vec2, last: bool, fx: &mut MessageWriter<PulseFx>) {
        if !self.symbol.is_empty() {
            fx.write(PulseFx::Flight {
                gunner: self.gunner,
                symbol: self.symbol.clone(),
                origin: self.origin,
                last,
                from: self.start,
                to,
                span: self.span,
                frame: self
                    .spectrum
                    .unwrap_or_else(|| (self.age as usize).saturating_sub(usize::from(!last))),
            });
        }
        self.start = to;
    }
}

#[test]
fn grenade_and_rocket_follow_the_same_arc_between_reference_frames() {
    let dt = REFERENCE_HZ / crate::SIMULATION_HZ as f32;
    for (speed, acceleration) in [(35., Vec2::NEG_Y), (15., Vec2::X)] {
        let velocity = Vec2::X * speed / TILE;
        let a = acceleration / TILE;
        let mut start = Vec2::ZERO;
        // Sample inside a single tick and again after a long flight.
        for tick in 0..crate::SIMULATION_HZ {
            let elapsed = tick as f32 * dt;
            let end = start + ballistic_step(velocity + a * elapsed, a, dt);
            for fraction in [0.5, 1.] {
                let t = elapsed + dt * fraction;
                let expected = velocity * t + a * (t * (t + 1.) / 2.);
                let sample = sample_arc(start, end, a, dt, fraction);
                assert!(sample.distance(expected) * TILE < 0.001);
            }
            start = end;
        }
    }
}
