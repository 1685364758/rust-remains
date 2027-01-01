//! Unit.damage uses a common particle pass for creatures and the player.
use super::{Brain, Burst, Cast, Death, HitFx, Player, Rig, Stats, TILE, WoundFx};
use bevy::prelude::*;

pub(super) fn player(hit: &HitFx, spray: &mut impl FnMut(&str, u32, Vec2, Cast)) {
    let avatar = |body: Rect| Body {
        center: body.center(),
        size: body.size(),
        mass: Player::MASS,
        blood: "blood",
    };
    match *hit {
        HitFx::Projectile {
            body,
            at,
            direction,
            wound,
        } => avatar(body).emit(wound, Some((at, direction)), spray),
        HitFx::Contact {
            contact,
            wound,
            body,
            scale,
        } => {
            if let Some(body) = body {
                avatar(body).emit(wound, None, spray);
            }
            if let Some(contact) = contact {
                let effect = match wound.kind {
                    10 => "buma",
                    16 => "bumn",
                    _ => "bum",
                };
                spray(effect, 1, contact, Cast { scale, ..default() });
            }
        }
    }
}

#[test]
fn bleeding_and_blocked_contacts_keep_their_own_effects() {
    let center = vec2(4., 3.);
    let contact = vec2(4.5, 2.7);
    let mut effects = Vec::new();
    for (body, contact, kind, amount) in [
        (
            Some(Rect::from_center_size(center, Vec2::ONE)),
            None,
            13,
            6.,
        ),
        (None, Some(contact), 16, 0.),
    ] {
        let hit = HitFx::Contact {
            contact,
            body,
            scale: 1.5,
            wound: WoundFx {
                kind,
                amount,
                boosted: false,
            },
        };
        player(&hit, &mut |name, count, p, cast| {
            effects.push((name.to_owned(), count, p, cast.scale));
        });
    }
    assert_eq!(
        effects,
        [
            ("blood".to_owned(), 2, center, 1.),
            ("bumn".to_owned(), 1, contact, 1.5)
        ]
    );
}

pub(super) fn creature(
    burst: &Burst,
    brain: &Brain,
    actor: &crate::room::Object,
    stats: &Stats,
    spray: &mut impl FnMut(&str, u32, Vec2, Cast),
) {
    let rig = stats.rig;
    let machine = rig.machine();
    if machine && burst.wound.amount <= 0. && burst.death.is_none() {
        return;
    }
    if brain.warded() {
        spray("pole", 1, burst.contact, default());
        return;
    }
    if rig == Rig::Scythe || brain.ghost_form() {
        return;
    }
    if rig == Rig::Necros {
        if burst.death.is_some() {
            spray("black", 24, burst.center, default());
        }
        return;
    }

    let projectile = (!burst.periodic && burst.direction != Vec2::ZERO)
        .then_some((burst.contact, burst.direction));
    let explodes = burst.death == Some(Death::Physical) && (!stats.corpse || actor.in_wave());
    if machine {
        // Thunderhead's field flashes at the contact, even on a killing hit.
        if rig == Rig::Thunderhead && projectile.is_some() {
            spray("pole2", 1, burst.contact, default());
        }
        // Projectile impacts own sparks. Only a broken chassis sheds metal.
        if explodes || burst.death == Some(Death::Shatter) {
            let (metal, blast) = match rig {
                Rig::Bossultra | Rig::Bossdron => (22, None),
                Rig::Thunderhead => (22, Some("miniexpl")),
                Rig::Sentinel => (12, Some("expl")),
                Rig::Ttur => (4, Some("expl")),
                Rig::Eqd => (4, None),
                _ => (4, Some("miniexpl")),
            };
            spray("metal", metal, burst.center, default());
            if let Some(name) = blast {
                spray(name, 1, burst.center, default());
            }
        }
        return;
    }
    if explodes {
        let feet = burst.center - Vec2::Y * burst.size.y * 0.5;
        spray(
            &stats.blood,
            stats.mass as u32,
            feet,
            Cast::spread(burst.size * 0.5),
        );
        spray(
            if stats.id == "eant" {
                "schep"
            } else {
                "shmatok"
            },
            u32::from(stats.fragments),
            burst.center,
            // UnitMonstrik.expl and UnitBloat.expl select different
            // one-based variants of the same fragment symbol.
            Cast {
                cell: Some(u32::from(stats.flying || stats.fixed)),
                ..default()
            },
        );
        if stats.flying {
            spray("bloat_kap", fastrand::u32(4..=6), burst.center, default());
        }
    }
    let target = Body {
        center: burst.center,
        size: burst.size,
        mass: stats.mass / 50.,
        blood: &stats.blood,
    };
    target.emit(burst.wound, projectile, spray);
}

struct Body<'a> {
    center: Vec2,
    size: Vec2,
    /// Unit.massa uses multiples of the player's mass.
    mass: f32,
    blood: &'a str,
}

impl Body<'_> {
    fn emit(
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
