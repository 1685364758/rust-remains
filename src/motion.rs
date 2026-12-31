//! Render control poses at the same instant as interpolated physics bodies.
use crate::{SIMULATION_HZ, room::REFERENCE_HZ};
use std::f32::consts::{PI, TAU};

pub(crate) fn angle_delta(from: f32, to: f32) -> f32 {
    (to - from + PI).rem_euclid(TAU) - PI
}

pub(crate) fn lerp_angle(from: f32, to: f32, t: f32) -> f32 {
    let delta = to - from;
    from + t * if delta.abs() < PI {
        delta
    } else {
        angle_delta(from, to)
    }
}

// The renderer is between the last two physics steps. If a control tick
// occurred inside that step, part of it still belongs to the preceding pair.
pub(crate) fn control_phase(phase: f32, t: f32) -> f32 {
    phase - (1. - t) * (REFERENCE_HZ / SIMULATION_HZ as f32)
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ControlHistory<T>(T, T);

impl<T: Copy> ControlHistory<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(value, value)
    }

    pub(crate) fn push(&mut self, value: T) {
        *self = Self(self.1, value);
    }

    pub(crate) fn segment(self, current: T, phase: f32) -> (T, T, f32) {
        if phase < 0. {
            (self.0, self.1, phase + 1.)
        } else {
            (self.1, current, phase)
        }
    }
}

impl ControlHistory<f32> {
    pub(crate) fn angle(self, current: f32, phase: f32) -> f32 {
        let (from, to, t) = self.segment(current, phase);
        lerp_angle(from, to, t)
    }
}
