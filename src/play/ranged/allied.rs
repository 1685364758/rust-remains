use super::{Entry, RangedSpec, Vec2, turn_to};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AlliedCycle {
    pub(crate) angle: f32,
    charge: u16,
    recovery: u16,
    spent: u32,
    reload: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Discharge {
    Idle,
    Preparing,
    Fired,
    Reload,
}

impl AlliedCycle {
    pub(in crate::play) fn stowed(self) -> Self {
        Self {
            spent: self.spent,
            ..Self::default()
        }
    }

    pub(in crate::play) fn spinning(self) -> bool {
        self.charge > 0 || self.recovery > 0
    }

    pub(crate) fn track(&mut self, weapon: &RangedSpec, delta: Vec2) {
        let step = weapon.turn_rate(self.spinning());
        turn_to(&mut self.angle, delta, step);
    }

    pub(crate) fn support(
        &mut self,
        held: bool,
        spec: &RangedSpec,
        entry: &Entry,
        tier: usize,
    ) -> Discharge {
        let mag = entry.magazine(tier as u8);
        self.step(held, spec, mag.capacity, mag.cost, mag.reload_ticks)
    }

    // UnitNPC and UnitPet request an attack before Weapon.actions ticks.
    // Only an empty pull requests a refill. A weapon without a holder
    // has its own firing interval but never spends or reloads ammunition.
    pub(in crate::play) fn step(
        &mut self,
        held: bool,
        spec: &RangedSpec,
        capacity: u32,
        cost: u32,
        reload: u16,
    ) -> Discharge {
        let mut result = Discharge::Idle;
        if held && (capacity == 0 || capacity - self.spent >= cost) {
            result = Discharge::Preparing;
            if self.charge < spec.warmup + 10 {
                self.charge += 2;
            }
            if self.charge >= spec.warmup && self.recovery == 0 && self.reload == 0 {
                if capacity > 0 {
                    self.spent += cost;
                }
                self.recovery = spec.rapid as u16;
                result = Discharge::Fired;
            }
        } else if held && self.reload == 0 {
            self.reload = reload;
            result = Discharge::Reload;
        }
        self.charge = self.charge.saturating_sub(1);
        self.recovery = self.recovery.saturating_sub(1);
        if self.recovery == 0 && self.reload > 0 {
            self.reload -= 1;
            if self.reload == 10 {
                self.spent = 0;
            }
        }
        result
    }
}
