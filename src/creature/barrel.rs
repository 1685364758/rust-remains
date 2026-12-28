use super::{Secretion, Vec2};

/// Weapon.actions uses the shortest arc, with zero meaning immediate aim.
pub(super) fn rotate(aim: Vec2, delta: Vec2, degrees: f32) -> Vec2 {
    let desired = delta.normalize_or(aim);
    if degrees <= 0. {
        return desired;
    }
    let limit = degrees.to_radians();
    let turn = aim.angle_to(desired).clamp(-limit, limit);
    Vec2::from_angle(aim.to_angle() + turn)
}

/// UnitDron and UnitThunderTurret both own a Weapon. A deck gun and an
/// interceptor can carry the same magazine, unlike a scout's fixed burst.
#[derive(Clone)]
pub(super) struct Barrel {
    spent: u16,
    reload: u16,
    warmup: u8,
    pub(super) held: bool,
    pub(super) aim: Vec2,
}

impl Barrel {
    pub(super) fn new() -> Self {
        Self {
            spent: 0,
            reload: 0,
            warmup: 0,
            held: false,
            aim: Vec2::X,
        }
    }

    // Weapon.actions keeps running while a pilot loses sight or a moving
    // mount temporarily leaves the firing area.
    pub(super) fn cycle(
        &mut self,
        spec: &Secretion,
        recovery: &mut u16,
        trigger: bool,
        delta: Vec2,
        burst: bool,
        reload_divisor: f32,
    ) -> bool {
        self.held = trigger && self.spent < spec.capacity;
        if self.held {
            if self.warmup < spec.warmup.saturating_add(10) {
                self.warmup = self.warmup.saturating_add(2);
            }
            if self.warmup >= spec.warmup && *recovery == 0 && self.reload == 0 {
                *recovery = if burst {
                    spec.delay * (spec.capacity + 1)
                } else {
                    spec.delay
                };
            }
        } else if trigger && self.reload == 0 {
            self.reload = (f32::from(spec.reload) / reload_divisor).round() as u16;
        }
        // drot2 limits only the barrel during spin-up and fire.
        let rate = if spec.tracking_turn > 0. && (self.warmup > 0 || *recovery > 0) {
            spec.tracking_turn
        } else {
            spec.turn
        };
        self.aim = rotate(self.aim, delta, rate);
        let shot = if burst {
            *recovery > spec.delay && recovery.is_multiple_of(spec.delay)
        } else {
            *recovery == spec.delay
        };
        if shot {
            self.spent += 1;
        }
        self.warmup = self.warmup.saturating_sub(1);
        *recovery = recovery.saturating_sub(1);
        if *recovery == 0 && self.reload > 0 {
            self.reload -= 1;
            // Weapon.reloadWeapon seats the magazine ten frames before
            // the next attack, so preparation can overlap that interval.
            if self.reload <= (10. / reload_divisor).round() as u16 {
                self.spent = 0;
            }
        }
        shot
    }
}
