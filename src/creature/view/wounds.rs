//! Unit.damage uses a common particle pass for creatures and the player.
use super::{Cast, TILE, WoundFx};
use bevy::prelude::*;

pub(super) struct Body<'a> {
    pub center: Vec2,
    pub size: Vec2,
    /// Unit.massa uses multiples of the player's mass.
    pub mass: f32,
    pub blood: &'a str,
}

impl Body<'_> {
    pub(super) fn emit(
        &self,
        hit: WoundFx,
        projectile: Option<(Vec2, Vec2)>,
        spray: &mut impl FnMut(&str, u32, Vec2, Cast),
    ) {
        if !hit.bleeds() || self.blood == "metal" {
            return;
        }

        // A blade follows the same path as a bullet. Other wounds, including
        // bleeding pulses, emit at the body with no directional impulse.
        let (point, impulse, count) = match projectile {
            Some((at, direction)) => (at, direction * 5., crate::pulse::scatter(hit.amount)),
            None => (self.center, Vec2::ZERO, (hit.amount / 3.) as u32),
        };
        // Emitter.cast defaults to one when the supplied count rounds to zero.
        spray(
            self.blood,
            count.max(1),
            point,
            Cast {
                impulse,
                ..default()
            },
        );

        if self.blood != "blood"
            || self.mass <= 0.2
            || hit.kind == 13
            || !splat(hit, fastrand::f32())
        {
            return;
        }
        let left = projectile.map_or_else(fastrand::bool, |(_, direction)| direction.x < 0.);
        let side = if left { -1. } else { 1. };
        let from_feet = vec2(
            side * 80. / TILE + (fastrand::f32() - 0.5) * self.size.x * 0.5,
            40. / TILE + fastrand::f32() * self.size.y * 0.5,
        );
        let at = self.center - Vec2::Y * self.size.y * 0.5 + from_feet;
        let name = ["bloodexpl1", "bloodexpl2", "bloodexpl3"][fastrand::usize(0..3)];
        spray(
            name,
            1,
            at,
            Cast {
                mirror: left,
                ..default()
            },
        );
    }
}

fn splat(hit: WoundFx, mut roll: f32) -> bool {
    if hit.kind == 1 {
        roll *= roll;
    }
    if hit.boosted {
        roll *= 0.3;
    }
    hit.amount / 1000. > roll
}

#[test]
fn blade_and_critical_hits_use_one_roll_and_follow_the_projectile() {
    let mut hit = WoundFx {
        kind: 0,
        amount: 100.,
        boosted: false,
    };
    assert!(!splat(hit, 0.4));
    hit.kind = 1;
    assert!(!splat(hit, 0.4));
    hit.boosted = true;
    assert!(splat(hit, 0.4));

    let target = Body {
        center: vec2(4., 5.),
        size: vec2(1., 2.),
        mass: 1.,
        blood: "blood",
    };
    hit.amount = 1001.;
    let mut parts = Vec::new();
    let at = vec2(4.5, 5.);
    target.emit(hit, Some((at, Vec2::NEG_X)), &mut |_, _, p, cast| {
        parts.push((p, cast))
    });
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].0, at);
    assert_eq!(parts[0].1.impulse, vec2(-5., 0.));
    assert!(parts[1].1.mirror && parts[1].0.x < target.center.x);
    let steel = Body {
        blood: "metal",
        ..target
    };
    steel.emit(hit, Some((at, Vec2::X)), &mut |_, _, _, _| {
        panic!("metal is not blood")
    });
    let light = WoundFx {
        kind: 2,
        amount: 4.,
        boosted: false,
    };
    assert!(splat(light, 0.003));
    assert!(!splat(light, 0.005));
    hit.kind = 13;
    target.emit(hit, None, &mut |_, _, p, cast| parts.push((p, cast)));
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[2].0, target.center);
    assert_eq!(parts[2].1.impulse, Vec2::ZERO);
}
