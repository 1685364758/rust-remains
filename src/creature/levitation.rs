//! Unit.findLevit observes the carried object independently of the player.
//! Snapshot its position and live grenades before moving any observers.
use super::*;
use crate::play::toss::Toss;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct LiftedMine {
    entity: Entity,
    faction: i32,
}

#[derive(Clone, Copy)]
pub(super) struct Lift {
    pub center: Vec2,
    pub mine: Option<LiftedMine>,
    pub half: Vec2,
}

/// A placed charge is a Toss with health. Other thrown projectiles can
/// draw attention too, but never become an enemy's priority mine target.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Bodies<'w, 's> {
    props: Query<'w, 's, (&'static Prop, &'static Position, Option<&'static Health>)>,
    thrown: Query<'w, 's, (&'static Toss, Option<&'static Health>)>,
}

impl Bodies<'_, '_> {
    fn get(&self, room: &Room, entity: Entity) -> Option<Lift> {
        let (center, half, faction) = if let Ok((prop, pos, hp)) = self.props.get(entity) {
            let obj = room.objects.get(prop.0)?;
            let mine = obj.kind == Kind::Mine
                && obj.enabled
                && !obj.broken
                && hp.is_some_and(Health::alive);
            (
                pos.0,
                Vec2::from(obj.size) * 0.5,
                mine.then(|| obj.mine_faction()),
            )
        } else {
            let (item, hp) = self.thrown.get(entity).ok()?;
            let bounds = item.bounds();
            (
                bounds.center(),
                bounds.half_size(),
                hp.is_some_and(Health::alive).then_some(100),
            )
        };
        Some(Lift {
            center,
            half,
            mine: faction.map(|faction| LiftedMine { entity, faction }),
        })
    }
}

pub(super) fn observe(
    focus: Res<crate::play::Focus>,
    journey: Res<crate::play::Journey>,
    room: Res<Room>,
    bodies: Bodies,
    sticky: Query<&flight::Droplet, With<flight::Sticky>>,
    items: Query<&Drop>,
    mut senses: Single<&mut Senses, With<Player>>,
) {
    // WThrow registers grenades separately from placed charges. Snapshot
    // only live explosives, including ones that the player caught in flight.
    senses.grenades.clear();
    for (item, _) in &bodies.thrown {
        if item.is_grenade() {
            senses.grenades.push(item.center());
        }
    }
    // WThrow also registers grenades thrown by mercenaries and soldiers.
    for item in &sticky {
        if item.room == journey.at {
            senses.grenades.push(item.position);
        }
    }
    senses.carried = focus.carried.and_then(|entity| {
        bodies.get(&room, entity).or_else(|| {
            items.get(entity).ok().map(|item| Lift {
                center: item.center(),
                mine: None,
                half: Vec2::ZERO,
            })
        })
    });
}

impl Lift {
    // Levitation changes who carries a mine, without changing who owns it.
    pub(super) fn enemy_mine(self, faction: i32) -> Option<Entity> {
        self.mine
            .filter(|mine| mine.faction != faction)
            .map(|mine| mine.entity)
    }

    pub(super) fn visible(
        self,
        observer: Vec2,
        height: f32,
        facing: Option<f32>,
        vision: f32,
        line: impl FnOnce(Vec2, Vec2) -> bool,
    ) -> bool {
        let delta = self.center - observer;
        vision > 0.
            && !facing.is_some_and(|side| delta.x * side < 0.)
            && delta.length_squared() < (vision * 1000. / TILE).powi(2)
            && line(observer + Vec2::Y * (height * 0.25), self.center)
    }
}

#[test]
fn a_levitated_mine_keeps_its_owners_faction() {
    let entity = Entity::PLACEHOLDER;
    let mine = |faction| Lift {
        center: Vec2::ZERO,
        half: Vec2::ONE,
        mine: Some(LiftedMine { entity, faction }),
    };
    assert_eq!(mine(4).enemy_mine(4), None);
    assert_eq!(mine(2).enemy_mine(4), Some(entity));
    assert_eq!(mine(100).enemy_mine(4), Some(entity));
    assert_eq!(mine(2).enemy_mine(2), None);
}

#[test]
fn levitation_checks_the_object_from_eye_height_without_revealing_the_player() {
    let point = Lift {
        center: vec2(3., 2.),
        mine: None,
        half: Vec2::ZERO,
    };
    let center = vec2(1., 1.);
    assert!(point.visible(center, 2., Some(1.), 1., |eye, target| {
        eye == vec2(1., 1.5) && target == point.center
    }));
    assert!(!point.visible(center, 2., Some(-1.), 1., |_, _| true));
    assert!(!point.visible(center, 2., None, 1., |_, _| false));
    assert!(!point.visible(center, 2., None, 0., |_, _| true));
    let far = Lift {
        center: center + Vec2::X * (1000. / TILE),
        ..point
    };
    assert!(!far.visible(center, 2., None, 1., |_, _| true));
}
