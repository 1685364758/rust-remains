//! WKick samples horizontal sweeps in a particular order. A closed panel
//! absorbs the blow even when too strong to damage. A grate leaves it clear.
mod damage;
pub(super) use damage::Attack;
pub(crate) use damage::Wound;

use super::*;
#[cfg(test)]
use crate::content::LIBRARIES;
use crate::{
    breakable::WallHit,
    creature::{
        Ailments, Alarm, Brain, CreatureData, Death, Group, Intangible, LowProfile, Offender,
        Provocation, Remains, Stats,
    },
    motor::Strike,
    pip_data::{Affliction, Entry, TossSpec},
    room::{ImpactSwitch, Object},
};

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct ContactTarget {
    pub(super) entity: Entity,
    pub(super) prop: &'static Prop,
    position: &'static mut Position,
    low: Option<&'static LowProfile>,
    pub(super) rotation: Option<&'static Rotation>,
    pub(super) health: Option<&'static mut Health>,
    switch: Option<&'static ImpactSwitch>,
    pub(super) remains: Option<&'static mut Remains>,
}

// Both the read-only sweeps and damage resolution exclude scenery and phasing units.
pub(super) type Contacts<'w, 's, Q = ContactTargetReadOnly> = Query<
    'w,
    's,
    Q,
    (
        Without<Intangible>,
        Or<(With<Health>, With<ImpactSwitch>, With<Remains>)>,
    ),
>;

pub(super) enum HitArea {
    Body,
    Silhouette,
}

impl HitArea {
    /// A fallen pose may extend beyond the compact seated collider. Use it
    /// for aimed shots and melee sweeps, never for the blast or a moving box.
    pub(super) fn bounds(
        self,
        obj: &Object,
        pose: (&Position, Option<&LowProfile>),
        health: Option<&Health>,
        remains: Option<&Remains>,
    ) -> Option<(Vec2, Vec2)> {
        let (center, size) = obj.impact_bounds(pose, health, remains)?;
        match (self, remains) {
            (Self::Silhouette, Some(body)) => {
                let bounds = body.shot_bounds(center);
                Some((bounds.center(), bounds.size()))
            }
            _ => Some((center, size)),
        }
    }
}

impl ContactTargetReadOnlyItem<'_, '_> {
    pub(super) fn bounds(&self, obj: &Object, area: HitArea) -> Option<(Vec2, Vec2)> {
        area.bounds(obj, (self.position, self.low), self.health, self.remains)
    }

    pub(super) fn sample(
        &self,
        obj: &Object,
        area: HitArea,
        from: Vec2,
        to: Vec2,
    ) -> Option<(Vec2, Vec2)> {
        let (center, size) = self.bounds(obj, area)?;
        let contact = obj
            .hit_shape(size)
            .contact(center, self.rotation, from, to)?;
        Some((center, contact))
    }

    pub(super) fn activates(&self, obj: &Object, kind: u8) -> bool {
        self.switch.is_some_and(|s| s.accepts(obj, kind))
    }
}

#[test]
fn sweeps_and_damage_share_solid_targets_including_healthless_switches() {
    let mut world = World::new();
    let prop = || (Prop(0), Position(Vec2::ZERO));
    let switch = ImpactSwitch {
        damage_type: Some(2),
    };
    let switch = world.spawn((prop(), switch)).id();
    let unit = world.spawn((prop(), Health(1.))).id();
    world.spawn((prop(), Health(1.), Intangible));
    world.spawn(prop());
    let mut state = bevy::ecs::system::SystemState::<Contacts<ContactTarget>>::new(&mut world);
    let mut targets = state.get_mut(&mut world).unwrap();
    assert_eq!(targets.iter().count(), 2);
    assert!(targets.get_mut(switch).unwrap().health.is_none());
    let sweep = targets.as_readonly();
    assert!(sweep.get(unit).unwrap().health.is_some_and(Health::alive));
}

/// A solid creature can receive a physical contact independently of attack
/// targeting. Each source chooses its contact point and whether to hit remains.
#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct ImpactBody {
    pub(super) entity: Entity,
    pub(super) prop: &'static Prop,
    pub(super) position: &'static Position,
    pub(super) low: Option<&'static LowProfile>,
    pub(super) remains: Option<&'static Remains>,
    pub(super) health: &'static mut Health,
    pub(super) brain: &'static mut Brain,
}

pub(super) type ImpactBodies<'w, 's, F = ()> = Query<'w, 's, ImpactBody, (Without<Intangible>, F)>;

impl ImpactBodyItem<'_, '_> {
    pub(super) fn at<'a>(
        &'a mut self,
        center: Vec2,
        room: &'a Room,
        species: &'a crate::creature::Species,
        weapons: (&'a crate::pip_data::PipData, &'a Catalog),
    ) -> crate::creature::ImpactTarget<'a> {
        crate::creature::ImpactTarget {
            object: &room.objects[self.prop.0],
            species,
            weapons,
            entity: self.entity,
            prop: self.prop.0,
            center,
            health: &mut self.health,
            brain: &mut self.brain,
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Avoidance<'w, 's> {
    actors: Query<'w, 's, &'static mut Brain>,
    creatures: Res<'w, CreatureData>,
    data: Res<'w, crate::pip_data::PipData>,
    numbers: MessageWriter<'w, CombatNumber>,
    vision: Res<'w, vision::Vision>,
    clock: Res<'w, Time<Fixed>>,
}

pub(super) enum Reaction {
    Ordinary { dexter: f32, material: u8 },
    Sidestep,
    Immune,
    Transparent,
}

impl Reaction {
    pub(super) fn assess(
        obj: &Object,
        brain: Option<&mut Brain>,
        data: &crate::pip_data::PipData,
        creatures: &CreatureData,
        kind: u8,
        direction: Vec2,
        attack: crate::creature::Incoming,
    ) -> Self {
        let ordinary = |dexter, warded| Reaction::Ordinary {
            dexter,
            material: if obj.mechanical_trap() || obj.is_turret() {
                obj.mat
            } else {
                hit_material(obj.mat, warded)
            },
        };
        let dexter = data
            .targets
            .get(obj.combat_profile())
            .map_or(1., |target| target.dexterity);
        let Some(unit) = creatures.entries.get(&obj.id) else {
            return ordinary(dexter, false);
        };
        if unit.stats.rig == crate::creature::Rig::Necros && unit.stats.damage_taken(1., kind) == 0.
        {
            return Reaction::Immune;
        }
        let Some(brain) = brain else {
            return ordinary(dexter, false);
        };
        if unit.stats.rig == crate::creature::Rig::Thunderhead {
            if !brain.hull_hit(attack) {
                return Reaction::Transparent;
            }
        } else if unit.stats.rig == crate::creature::Rig::Dron
            && brain.evade(&unit.stats, direction, attack)
        {
            return Reaction::Sidestep;
        }
        ordinary(brain.target_dexterity(&unit.stats, dexter), brain.warded())
    }
}
impl Avoidance<'_, '_> {
    /// Unit.udarBullet runs once per crossed target, including a WClub
    /// sweep. Neither an immune swarm nor a sidestep stops that sweep.
    pub(super) fn assess(
        &mut self,
        entity: Entity,
        obj: &Object,
        kind: u8,
        direction: Vec2,
        attack: crate::creature::Incoming,
    ) -> Reaction {
        Reaction::assess(
            obj,
            self.actors.get_mut(entity).ok().as_deref_mut(),
            &self.data,
            &self.creatures,
            kind,
            direction,
            attack,
        )
    }

    pub(super) fn miss(&mut self, entity: Entity, position: Vec2) {
        // Unit.udarBullet only labels a visible unit. A shot can still hit a
        // concealed target, but a miss must not give away its position.
        if self.vision.sees_unit(position)
            && self.actors.get(entity).ok().is_none_or(Brain::can_point)
        {
            self.numbers.write(CombatNumber {
                kind: NumberKind::CreatureMiss(entity),
                center: position,
                amount: 0.,
                time: self.clock.elapsed_secs_f64(),
            });
        }
    }
}

pub(super) enum ContainerHit {
    Ignored,
    Intact,
    Broken,
}

pub(super) enum HitShape<'a> {
    Rect(Vec2),
    Outline(&'a Object),
}

impl HitShape<'_> {
    /// Preserve point sampling for rectangular units. A thin compound part
    /// can fit between two samples, so intersect the whole step against it.
    pub(super) fn contact(
        &self,
        center: Vec2,
        rotation: Option<&Rotation>,
        from: Vec2,
        to: Vec2,
    ) -> Option<Vec2> {
        match self {
            Self::Rect(size) => {
                crate::physics::inside_rect(to - center, *size, rotation).then_some(to)
            }
            Self::Outline(obj) => {
                obj.outline_contact(center, rotation.copied().unwrap_or_default(), from, to)
            }
        }
    }

    fn horizontal_hit(
        &self,
        offset: Vec2,
        rotation: Option<&Rotation>,
        dir: f32,
        near: f32,
        far: f32,
    ) -> Option<f32> {
        match self {
            Self::Rect(size) => {
                crate::physics::horizontal_hit(offset, *size, rotation, dir, near, far)
            }
            Self::Outline(_) => {
                let direction = Vec2::X * dir;
                self.contact(
                    Vec2::ZERO,
                    rotation,
                    offset + direction * near,
                    offset + direction * far,
                )
                .map(|point| (point.x - offset.x) * dir)
            }
        }
    }
}

impl Object {
    pub(super) fn hit_shape(&self, size: Vec2) -> HitShape<'_> {
        if self.kind == Kind::Training || self.severed() {
            HitShape::Outline(self)
        } else {
            HitShape::Rect(size)
        }
    }

    pub(crate) fn outline_contact(
        &self,
        center: Vec2,
        rotation: Rotation,
        from: Vec2,
        to: Vec2,
    ) -> Option<Vec2> {
        self.outline_entry(center, rotation, from, to)
            .map(|t| from.lerp(to, t))
    }

    /// Fraction along the segment, so enemy fire can order a hit against cover.
    /// The mount's damage rectangle clips the muzzle even at zero rotation.
    pub(crate) fn outline_entry(
        &self,
        center: Vec2,
        rotation: Rotation,
        from: Vec2,
        to: Vec2,
    ) -> Option<f32> {
        let assembled;
        let shape = if self.kind == Kind::Training {
            boxes::training::collider(self)
        } else {
            let bounds = self.body_bounds(rotation);
            if (from.min(to) - center).cmpgt(bounds.max).any()
                || (from.max(to) - center).cmplt(bounds.min).any()
            {
                return None;
            }
            assembled = self.complete_collider();
            &assembled
        };
        let delta = to - from;
        let length = delta.length();
        if length <= f32::EPSILON {
            return shape.contains_point(center, rotation, to).then_some(0.);
        }
        shape
            .cast_ray(center, rotation, from, delta / length, length, true)
            .map(|(d, _)| d / length)
    }

    // The active room supplies ECS health. A sleeping room owns its saved HP.
    pub(super) fn damage_container(&mut self, hp: &mut Health, force: f32) -> ContainerHit {
        if self.prize || self.broken || self.opened {
            return ContainerHit::Ignored;
        }
        hp.hurt((force - self.threshold).max(0.));
        if hp.alive() {
            return ContainerHit::Intact;
        }
        self.broken = true;
        self.opened = true;
        self.sign = false;
        self.lock.level = 0;
        ContainerHit::Broken
    }

    /// Keep the physical seated box distinct from the wider hover silhouette.
    /// Switches have no Health. A dead unit is solid to hits only while its
    /// remains are intact, even if its last particles are still visible.
    pub(crate) fn impact_bounds(
        &self,
        (pos, low): (&Position, Option<&LowProfile>),
        health: Option<&Health>,
        remains: Option<&Remains>,
    ) -> Option<(Vec2, Vec2)> {
        if health.is_some_and(|h| !h.alive()) {
            return remains
                .filter(|body| body.intact())
                .map(|body| (pos.0, body.size));
        }
        Some(self.stance_bounds(pos.0, low))
    }

    pub(crate) fn stance_bounds(&self, mut center: Vec2, low: Option<&LowProfile>) -> (Vec2, Vec2) {
        let mut size = Vec2::from(self.size);
        if let Some(height) = low {
            center.y -= (size.y - height.0) * 0.5;
            size.y = height.0;
        }
        (center, size)
    }
}

impl ImpactSwitch {
    pub(crate) fn accepts(self, obj: &Object, damage_type: u8) -> bool {
        obj.enabled && !obj.broken && self.damage_type.is_none_or(|d| d == damage_type)
    }

    /// CreatureStep runs after hit. Resolve this room-local index in the
    /// late trigger pass, before a transition can replace its owner.
    pub(crate) fn contact(commands: &mut Commands, index: usize, at: Vec2, kind: u8, mat: u8) {
        if let Some((sample, volume)) = impact_sound(mat, kind) {
            commands.write_message(SpatialCue(Cue(sample.into(), volume), at));
        }
        commands.write_message(Trigger::Use(index));
    }
}

#[test]
#[ignore = "requires compiled expedition, inventory and pulse data"]
fn rainbow_trial_has_six_distinct_usable_elemental_contacts() {
    use crate::{catalog::Detail, pulse::PulseData};
    use std::collections::BTreeSet;

    let game = crate::content::test_game();
    let room = &LIBRARIES["random_stable"]
        .templates
        .iter()
        .find(|t| t.name == "buttons4")
        .unwrap()
        .room;
    let (catalog, pip) = game.test_inventory();
    let pulses: PulseData = game.decode("pulse").unwrap();
    let mut kinds = BTreeSet::new();
    for &index in &room.trial.as_ref().unwrap().goals {
        let button = &room.objects[index];
        let switch = button.impact.unwrap();
        assert!(!button.interactive && !switch.accepts(button, 0));
        assert!(kinds.insert(switch.damage_type.unwrap()));
        assert!(catalog.entries().any(|(_, def)| {
            let Detail::Image { symbol, .. } = &def.detail else {
                return false;
            };
            def.role.kind() == GoodKind::Weapon
                && pip.ranged.get(def.name.as_ref()).is_some_and(|profiles| {
                    profiles
                        .get(usize::from(def.variant))
                        .or_else(|| profiles.first())
                        .is_some_and(|profile| switch.accepts(button, profile.kind))
                })
                && pulses.emit(symbol).is_some()
        }));
    }
    assert_eq!(kinds, BTreeSet::from([3, 5, 6, 9, 10, 11]));
}

#[derive(Clone, Copy)]
pub(super) enum Impact {
    Surface(Vec2, u8),
    Creature {
        entity: Entity,
        contact: Vec2,
        direction: Vec2,
        // A piercing round may already have resolved armor in flight.
        wound: Option<Wound>,
    },
    // A leftward kick touches the right edge of the struck cell.
    // Rounding the contact point down would select its neighbour.
    Wall(IVec2, Vec2),
    Container(Entity, Vec2),
    Switch(usize, Vec2),
}

impl Impact {
    pub(super) fn creature(entity: Entity, contact: Vec2, direction: Vec2) -> Self {
        Self::Creature {
            entity,
            contact,
            direction,
            wound: None,
        }
    }
}

const LOW_LEVELS: [f32; 3] = [10., 5., 20.];
const FRONT_LEVELS: [f32; 3] = [30., 40., 50.];

impl Strike {
    /// Low strikes move diagonally, but the contact sweep still uses the
    /// entire horizontal reach. Scenery and unit attacks share this geometry.
    pub(super) fn horizontal(self) -> f32 {
        f32::from(self.facing) * if self.rear() { -1. } else { 1. }
    }

    pub(super) fn impulse(self, power: f32) -> Vec2 {
        self.direction() * power * 5. * SPEED_UNIT * if self.rear() { 1.5 } else { 1. }
    }
}

// Choose the stroke once when winding up. The sweep at frame eight
// resolves actual contacts independently, including an intervening wall.
pub(super) fn aim_front(actor: &mut Player, room: &Room, props: &Contacts) {
    let Some(strike) = &mut actor.strike else {
        return;
    };
    if strike.rear() || strike.stroke == crate::motor::HoofStroke::Crouched {
        return;
    }
    let dir = f32::from(strike.facing);
    use crate::motor::HoofStroke;
    let mut low_only = false;
    let mut normal_only = false;
    let mut closest = None;
    for target in props {
        let obj = &room.objects[target.prop.0];
        if !obj.combat_target() || target.health.is_none() {
            continue;
        }
        let Some((center, size)) = target.bounds(obj, HitArea::Silhouette) else {
            continue;
        };
        let rotation = target.rotation;
        let shape = obj.hit_shape(size);
        let delta = center - actor.feet;
        if dir * delta.x < 0. {
            continue;
        }
        let bounds = match shape {
            HitShape::Rect(_) => {
                Rect::from_center_size(Vec2::ZERO, crate::physics::rotated_size(size, rotation))
            }
            HitShape::Outline(_) => obj.body_bounds(rotation.copied().unwrap_or_default()),
        };
        if dir * delta.x - bounds.min.x.abs().max(bounds.max.x.abs()) > strike.reach() {
            continue;
        }
        let reachable = |levels: &[f32], near: f32| {
            levels
                .iter()
                .filter_map(|dy| {
                    let start = actor.feet + Vec2::Y * (*dy / TILE);
                    let d = shape.horizontal_hit(
                        start - center,
                        rotation,
                        dir,
                        near,
                        strike.reach(),
                    )?;
                    room.line_open(start, start + Vec2::X * dir * d)
                        .then_some(d)
                })
                .min_by(f32::total_cmp)
        };
        match (
            reachable(&LOW_LEVELS, 0.),
            reachable(&FRONT_LEVELS, 20. / TILE),
        ) {
            (Some(_), None) => low_only = true,
            (None, Some(_)) => normal_only = true,
            (Some(low), Some(high)) => {
                // Clip to hoof height so a raised or partly buried target aims naturally.
                let bottom = ((delta.y + bounds.min.y) * TILE).max(0.);
                let top = ((delta.y + bounds.max.y) * TILE).min(FRONT_LEVELS[2]);
                let prefer_low = bottom + top < LOW_LEVELS[2] + FRONT_LEVELS[0];
                let candidate = (low.min(high), target.prop.0, prefer_low);
                if closest.is_none_or(|old| candidate < old) {
                    closest = Some(candidate);
                }
            }
            (None, None) => {}
        }
    }
    strike.stroke = if !normal_only && (low_only || closest.is_some_and(|(_, _, low)| low)) {
        HoofStroke::Low
    } else {
        HoofStroke::Front
    };
}

pub(super) fn hoof_levels(room: &Room, origin: Vec2, strike: Strike) -> impl Iterator<Item = f32> {
    let dir = strike.horizontal();
    let threshold = |dy: f32| {
        room.ray_blocker(origin + vec2(dir * 60., dy) / TILE)
            .map_or(0., |tile| tile.threshold)
    };
    let mut levels = [30., 50., 10., 20., 40.];
    if threshold(50.) < threshold(30.) {
        levels.swap(0, 1);
    } else if !strike.rear() {
        levels[..FRONT_LEVELS.len()].copy_from_slice(&FRONT_LEVELS);
        levels[3..].copy_from_slice(&[10., 20.]);
    }
    let count = if strike.low() || strike.stroke == crate::motor::HoofStroke::Crouched {
        levels[..LOW_LEVELS.len()].copy_from_slice(&LOW_LEVELS);
        LOW_LEVELS.len()
    } else if strike.rear() {
        2
    } else {
        levels.len()
    };
    levels
        .into_iter()
        .take(count)
        .map(move |dy| origin.y + dy / TILE)
}

fn contact<'a>(
    actor: &Player,
    strike: Strike,
    room: &'a Room,
    props: &Contacts<'_, '_>,
    bodies: &toss::Bodies<'_, '_>,
) -> Vec<Impact> {
    let dir = strike.horizontal();
    let reach = strike.reach();
    let origin = actor.feet;
    for y in hoof_levels(room, origin, strike) {
        let mut hits = Vec::new();
        let mut probe = |entity, index, switch, center, shape: HitShape<'a>, rotation| {
            let Some(at) = shape.horizontal_hit(
                vec2(origin.x, y) - center,
                rotation,
                dir,
                strike.near(),
                reach,
            ) else {
                return;
            };
            let contact = vec2(origin.x + dir * at, y);
            hits.push((
                at,
                index,
                shape,
                center,
                rotation,
                if switch {
                    Impact::Switch(index, contact)
                } else {
                    Impact::creature(entity, contact, Vec2::X * dir)
                },
            ));
        };
        for target in props {
            let obj = &room.objects[target.prop.0];
            let switch = target.activates(obj, 2);
            if !switch && !(obj.combat_target() && target.health.is_some()) {
                continue;
            }
            if let Some((center, size)) = target.bounds(obj, HitArea::Silhouette) {
                probe(
                    target.entity,
                    target.prop.0,
                    switch,
                    center,
                    obj.hit_shape(size),
                    target.rotation,
                );
            }
        }
        for (entity, bounds, _) in toss::living(bodies) {
            probe(
                entity,
                usize::MAX,
                false,
                bounds.center(),
                HitShape::Rect(bounds.size()),
                None,
            );
        }
        let start = (origin.x + dir * strike.near()).floor() as i32;
        let end = (origin.x + dir * reach).floor() as i32;
        for i in 0..=start.abs_diff(end) {
            let cell = ivec2(start + dir as i32 * i as i32, y.floor() as i32);
            let t = room.tile(cell.x, cell.y);
            if room.blocks_ray(t) && y.fract() < 1. - f32::from(t.cut) * 0.25 {
                let edge = cell.x as f32 + if dir < 0. { 1. } else { 0. };
                hits.retain(|(at, ..)| *at < (edge - origin.x) * dir);
                if hits.is_empty() {
                    return vec![Impact::Wall(cell, vec2(edge, y))];
                }
                break;
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if let Some(&(at, _, ref shape, center, rotation, _)) = hits.first() {
            // Only contacts overlapping the first target on this scanline share the kick.
            let far = shape
                .horizontal_hit(
                    vec2(origin.x + dir * reach, y) - center,
                    rotation,
                    -dir,
                    0.,
                    reach - strike.near(),
                )
                .map_or(at, |back| reach - back);
            return hits
                .into_iter()
                .filter_map(|(d, _, _, _, _, hit)| (d <= far.max(at)).then_some(hit))
                .collect();
        }
    }
    Vec::new()
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled factory labyrinth"]
fn rear_kick_selects_wood_above_indestructible_steel() {
    let room = &LIBRARIES["random_plant"]
        .templates
        .iter()
        .find(|t| t.name == "labirint")
        .unwrap()
        .room;
    let mut world = World::new();
    let mut state = bevy::ecs::system::SystemState::<(Contacts, toss::Bodies)>::new(&mut world);
    let actor = Player::new(vec2(9., 18.025));
    let strike = Strike {
        stroke: crate::motor::HoofStroke::Rear,
        facing: 1,
        elapsed: 0.,
    };
    let (props, bodies) = state.get(&world).unwrap();
    let hit = contact(&actor, strike, room, &props, &bodies)
        .first()
        .copied();
    assert!(
        matches!(hit, Some(Impact::Wall(cell, point)) if cell == ivec2(7, 19) && point.x == 8.)
    );
    assert_eq!(room.tile(7, 18).hp, 0.);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled creature prototypes"]
fn low_front_strike_samples_contact_again_after_windup() {
    let encounters = &LIBRARIES["random_plant"].encounters;
    let mut room = crate::creature::tests::arena();
    let mut small = encounters["molerat"].clone();
    small.size = [0.45, 0.35];
    small.enabled = true;
    room.objects.push(small);
    let mut world = World::new();
    let target = world
        .spawn((Prop(0), Position(vec2(2.35, 1.175)), Health(10.)))
        .id();
    let mut state = bevy::ecs::system::SystemState::<(Contacts, toss::Bodies)>::new(&mut world);
    let mut actor = Player::new(vec2(2., 1.));
    actor.strike = Some(Strike {
        stroke: crate::motor::HoofStroke::Front,
        facing: 1,
        elapsed: 0.,
    });
    let (props, bodies) = state.get(&world).unwrap();
    aim_front(&mut actor, &room, &props);
    let swing = actor.strike.unwrap();
    assert!(swing.low());
    assert!(
        matches!(contact(&actor,swing,&room,&props,&bodies).first().copied(), Some(Impact::Creature{entity,..}) if entity == target)
    );
    world.get_mut::<Position>(target).unwrap().0.x = 6.;
    let (props, bodies) = state.get(&world).unwrap();
    assert!(contact(&actor, swing, &room, &props, &bodies).is_empty());

    let data: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let (body, pos) = fallen_target(&data, vec2(2.35, 1.));
    let stacked = [1, 2].map(|index| {
        room.objects.push(room.objects[0].clone());
        world
            .spawn((Prop(index), Position(pos.0), Health(0.), body))
            .id()
    });
    let bounds = body.shot_bounds(pos.0);
    let mut button = room.objects[0].clone();
    button.kind = Kind::Button;
    button.actor = None;
    button.size = bounds.size().to_array();
    room.objects.push(button);
    let switch = world
        .spawn((
            Prop(3),
            Position(bounds.center()),
            ImpactSwitch {
                damage_type: Some(2),
            },
        ))
        .id();
    let (props, bodies) = state.get(&world).unwrap();
    aim_front(&mut actor, &room, &props);
    let hits = contact(&actor, actor.strike.unwrap(), &room, &props, &bodies);
    assert_eq!(hits.len(), 3);
    assert!(hits.iter().any(|hit| matches!(hit, Impact::Switch(3, _))));
    world.despawn(switch);
    for id in stacked {
        assert!(
            hits.iter()
                .any(|h| matches!(h, Impact::Creature {entity,..} if *entity == id))
        );
        world.despawn(id);
    }
    room.objects.truncate(1);

    let small = std::mem::replace(&mut room.objects[0], encounters["scorp1"].clone());
    room.objects[0].enabled = true;
    let feet = actor.feet;
    for (rise, down) in [(0., true), (12., false)] {
        world.get_mut::<Position>(target).unwrap().0 =
            feet + vec2(1., room.objects[0].size[1] * 0.5 + rise / TILE);
        let (props, _) = state.get(&world).unwrap();
        aim_front(&mut actor, &room, &props);
        assert_eq!(actor.strike.unwrap().low(), down);
    }
    room.objects[0] = small;
    world.get_mut::<Position>(target).unwrap().0.y = 1.175;

    // The second target first spans both attack heights, then moves up.
    world.get_mut::<Position>(target).unwrap().0.x = 2.35;
    let mut tall = room.objects[0].clone();
    tall.size = [0.7, 1.];
    room.objects.push(tall);
    let upper = world
        .spawn((Prop(1), Position(vec2(2.7, 1.5)), Health(10.)))
        .id();
    let (props, _) = state.get(&world).unwrap();
    aim_front(&mut actor, &room, &props);
    assert!(actor.strike.unwrap().low());
    world.get_mut::<Position>(upper).unwrap().0.y = 2.1;
    let (props, bodies) = state.get(&world).unwrap();
    aim_front(&mut actor, &room, &props);
    let swing = actor.strike.unwrap();
    assert!(!swing.low());
    assert!(
        matches!(contact(&actor,swing,&room,&props,&bodies).first().copied(),Some(Impact::Creature{entity,..}) if entity == upper)
    );
}

#[test]
#[ignore = "requires compiled door and creature prototypes"]
fn a_closed_grate_stops_movement_but_leaves_the_target_exposed() {
    let factory = &LIBRARIES["random_plant"];
    let mut room = crate::creature::tests::arena();
    let mut gate = factory
        .templates
        .iter()
        .flat_map(|t| &t.room.objects)
        .find(|o| o.id == "grate")
        .unwrap()
        .clone();
    gate.center = [3.5, 2.5];
    gate.size = [1., 3.];
    room.objects.push(gate);
    let mut rat = factory.encounters["molerat"].clone();
    rat.size = [0.5, 0.5];
    room.objects.push(rat);
    let mut world = World::new();
    let point = vec2(4.25, 1.75);
    let target = world.spawn((Prop(1), Position(point), Health(1.))).id();
    let mut state = bevy::ecs::system::SystemState::<(Contacts, toss::Bodies)>::new(&mut world);
    let (props, bodies) = state.get(&world).unwrap();
    let actor = Player::new(vec2(2.375, 1.));
    let strike = Strike {
        stroke: crate::motor::HoofStroke::Rear,
        facing: -1,
        elapsed: 0.,
    };
    let eye = vec2(actor.feet.x, point.y);
    let rail = vec2(3.5, point.y);
    room.set_door(0, false);
    assert!(!room.clear_for(rail, Vec2::splat(0.5)));
    assert_eq!(room.tile(3, 1).opacity, 0.);
    assert!(room.line_open(eye, point) && room.line_open(point, eye));
    assert!(room.ray_blocker(rail).is_none());
    assert_eq!(swing::clipped(&room, eye, point, false), point);
    let kick = |room: &Room| {
        contact(&actor, strike, room, &props, &bodies)
            .first()
            .copied()
    };
    assert!(matches!(kick(&room), Some(Impact::Creature { entity, .. }) if entity == target));

    room.objects[0].permeable = false;
    room.set_door(0, false);
    assert!(!room.line_open(eye, point));
    assert!(room.ray_blocker(rail).is_some());
    assert!(swing::clipped(&room, eye, point, false).x < point.x);
    assert!(matches!(kick(&room), Some(Impact::Wall(..))));
}

#[cfg(all(test, feature = "client"))]
pub(super) fn fallen_target(data: &CreatureData, feet: Vec2) -> (Remains, Position) {
    let (body, pos, _) = Death::Physical
        .body_parts(feet, &data.entries["molerat"], &mut Brain::default(), 0.)
        .unwrap();
    (body, pos)
}

#[cfg(test)]
pub(super) fn mortal_target() -> (World, Schedule, Entity, Vec2) {
    let factory = &LIBRARIES["random_plant"];
    let mut room = factory.templates[0].room.clone();
    room.objects.clear();
    let game = crate::content::test_game();
    let (catalog, pip) = game.test_inventory();
    let mut world = World::new();
    world.spawn((
        Player::new(Vec2::ZERO),
        Vitals::new(pip.physiology),
        Inventory::default(),
    ));
    world.insert_resource(catalog);
    world.insert_resource(pip);
    world.insert_resource(game.decode::<CreatureData>("creatures").unwrap());
    world.insert_resource(room);
    world.init_resource::<Journey>();
    world.init_resource::<Time<Fixed>>();
    world.init_resource::<LootRolls>();
    world.init_resource::<Focus>();
    world.init_resource::<Messages<MotionEvent>>();
    world.init_resource::<Messages<crate::creature::Alarm>>();
    #[cfg(feature = "client")]
    {
        world.init_resource::<Messages<crate::creature::view::Metal>>();
        world.init_resource::<Messages<crate::creature::Burst>>();
    }
    world.init_resource::<Messages<Blow>>();
    world.init_resource::<vision::Vision>();
    world.init_resource::<ranged::Flights>();
    world.init_resource::<Messages<crate::pulse::PulseFx>>();
    world.init_resource::<Messages<WallHit>>();
    world.init_resource::<Messages<CombatNumber>>();
    world.init_resource::<Messages<Experience>>();
    world.init_resource::<Messages<quests::Change>>();
    world.init_resource::<Messages<ItemTaken>>();
    world.init_resource::<Messages<Trigger>>();
    world.init_resource::<Messages<SpatialCue>>();
    let pos = vec2(5., 5.);
    let target = spawn_target(&mut world, factory.encounters["molerat"].clone(), pos, 1.);
    let mut step = Schedule::default();
    step.add_systems(hit);
    (world, step, target, pos)
}

#[cfg(test)]
fn spawn_target(world: &mut World, obj: Object, pos: Vec2, hp: f32) -> Entity {
    let mut room = world.resource_mut::<Room>();
    let index = room.objects.len();
    room.objects.push(obj);
    world
        .spawn((Prop(index), Position(pos), Health(hp), Brain::default()))
        .id()
}

#[cfg(test)]
fn resolve_hits(world: &mut World, step: &mut Schedule) {
    world.flush();
    step.run(world);
}

#[test]
#[ignore = "requires compiled creature definitions"]
fn thrown_box_reports_the_killing_hit_but_not_a_push_or_a_corpse() {
    use crate::creature::BOX_DAMAGE_SPEED2;
    use bevy::ecs::system::RunSystemOnce;

    let (mut world, _, target, center) = mortal_target();
    world.resource_mut::<Room>().objects[0] =
        LIBRARIES["random_mbase"].encounters["zebra2"].clone();
    #[derive(Resource, Default)]
    struct Reports(usize);
    world.init_resource::<Reports>();
    world.add_observer(|hit: On<Provocation>, mut reports: ResMut<Reports>| {
        assert_eq!(hit.who, Offender::Player);
        reports.0 += 1;
    });
    let fast = BOX_DAMAGE_SPEED2 + 1000.;
    for (speed2, witnessed) in [(BOX_DAMAGE_SPEED2, false), (fast, true), (fast, false)] {
        world
            .run_system_once(
                move |mut commands: Commands,
                      room: Res<Room>,
                      data: Res<CreatureData>,
                      pip: Res<crate::pip_data::PipData>,
                      catalog: Res<Catalog>,
                      mut bodies: ImpactBodies| {
                    let species = &data.entries[&room.objects[0].id];
                    bodies
                        .get_mut(target)
                        .unwrap()
                        .at(center, &room, species, (&pip, &catalog))
                        .hit_box(
                            &mut commands,
                            0.,
                            (1., speed2, true),
                            &mut vec2(speed2.sqrt(), 0.),
                        );
                },
            )
            .unwrap();
        let reports = std::mem::take(&mut world.resource_mut::<Reports>().0);
        assert_eq!(reports, usize::from(witnessed));
        let grenades = world.query::<&toss::Toss>().iter(&world).count();
        assert_eq!(grenades, usize::from(speed2 == fast));
    }
    assert!(!world.get::<Health>(target).unwrap().alive());
}

#[test]
#[ignore = "requires the compiled armor and creature definitions"]
fn a_piercing_enemy_round_spends_the_rangers_armor_only_once() {
    use crate::creature::{Penetration, ResidentRound};
    let (mut world, mut step, target, point) = mortal_target();
    {
        let mut room = world.resource_mut::<Room>();
        let obj = &mut room.objects[0];
        obj.id = "ranger1".into();
        obj.hp = 200.;
        obj.actor.as_mut().unwrap().spawn_hp = Some(obj.hp);
    }
    let room = world.resource::<Room>();
    let actors = world.resource::<CreatureData>();
    let (mut brain, resistance) = actors.resident(
        room,
        &room.objects[0],
        &mut Position(point),
        Health(200.),
        false,
    );
    let armor = brain.armor_health().unwrap().0;
    let mut round = ResidentRound {
        wound: None,
        damage: 40.,
        kind: 5,
        direction: Vec2::X,
        knock: 0.,
        effects: HitEffects::plain().rival(),
    };
    let pen = Penetration {
        power: 40.,
        pierce: 1.,
        stats: &Vitals::new(default()),
        data: world.resource(),
        catalog: world.resource(),
        actors,
    };
    let left = pen.through(room, (0, 200.), Some(&mut brain), None, &mut round);
    let wound = round.wound.unwrap();
    assert_eq!(left, 40. - wound.defense.armor);
    let after = brain.armor_health().unwrap();
    assert!(after.0 < armor && left > 0.);
    world
        .entity_mut(target)
        .insert((Health(200.), brain, resistance));
    round.deliver(&mut world.commands(), target, point);
    resolve_hits(&mut world, &mut step);
    assert_eq!(
        world.get::<Brain>(target).unwrap().armor_health(),
        Some(after)
    );
    assert_eq!(world.get::<Health>(target).unwrap().0, 200. - wound.amount);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled actor and material definitions"]
fn hoof_contacts_spark_once_even_on_indestructible_walls_and_during_sound_cooldown() {
    use crate::{motor::HoofStroke, pulse::PulseFx, room::Tile};
    let (mut world, mut schedule, _, _) = mortal_target();
    world
        .query::<&mut Player>()
        .single_mut(&mut world)
        .unwrap()
        .feet = vec2(2., 2.);
    world.resource_mut::<Room>().tiles.fill(default());
    for (stroke, facing, mat, power) in [
        (HoofStroke::Rear, -1, 1, 50.),
        (HoofStroke::Front, 1, 2, 25.),
        (HoofStroke::Low, 1, 5, 25.),
        (HoofStroke::Rear, -1, 7, 50.),
        (HoofStroke::Front, 1, 3, 0.),
        (HoofStroke::Rear, -1, 4, 0.),
    ] {
        let mut room = world.resource_mut::<Room>();
        let cell = (2 * room.columns + 3) as usize;
        room.tiles[cell] = Tile {
            solid: true,
            mat,
            ..default()
        };
        world.write_message(MotionEvent::Strike(Strike {
            stroke,
            facing,
            elapsed: 0.,
        }));
        schedule.run(&mut world);
        let events = world
            .resource_mut::<Messages<PulseFx>>()
            .drain()
            .collect::<Vec<_>>();
        if power == 0. {
            assert!(events.is_empty());
        } else {
            assert!(
                matches!(&events[..], [PulseFx::Impact { art: crate::pulse::ImpactArt::Emitter(None), material, at, direction, power: hit, .. }]
                if *material == mat && at.x == 3. && direction.x > 0. && *hit == power),
                "{events:?}"
            );
        }
    }
}

#[cfg(all(test, feature = "client"))]
fn challenge_actor(id: &str) -> Object {
    let lands: std::collections::BTreeMap<String, Vec<u8>> =
        crate::content::test_game().decode("lands").unwrap();
    let camp: crate::room::Region = postcard::from_bytes(&lands["rbl"]).unwrap();
    camp.rooms
        .into_values()
        .flat_map(|r| r.objects)
        .find(|o| o.id == id)
        .unwrap()
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled boss challenge"]
fn collapse_hits_show_damage_without_committing_another_kill() {
    let obj = &challenge_actor("bossultra");
    let (mut world, mut step, entity, point) = mortal_target();
    world.resource_mut::<Room>().objects[0] = obj.clone();
    let hp = Health(obj.hp);
    let (mut brain, resistance) = world.resource::<CreatureData>().resident(
        world.resource::<Room>(),
        obj,
        &mut Position(point),
        hp,
        false,
    );
    assert!(brain.defer_collapse(&mut world.commands(), hp, obj.hp, point));
    world.entity_mut(entity).insert((brain, resistance, hp));
    for _ in 0..2 {
        support_hit(&mut world.commands(), entity, point, 200., 1);
        resolve_hits(&mut world, &mut step);
    }
    let numbers = world.resource::<Messages<CombatNumber>>();
    assert_eq!(numbers.len(), 2);
    assert!(
        numbers
            .iter_current_update_messages()
            .all(|n| n.amount > 0.)
    );
    assert!(world.get::<Brain>(entity).unwrap().collapsing());
    assert_eq!(world.get::<Health>(entity).unwrap().0, hp.0);
    assert!(world.resource::<Messages<Experience>>().is_empty());
    assert!(world.resource::<Messages<Trigger>>().is_empty());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled weapons and creature tables"]
fn training_target_takes_companion_hits_status_and_off_center_impulse_without_dying() {
    let (mut world, mut step, entity, pos) = mortal_target();
    let mut room = world.resource_mut::<Room>();
    let obj = &mut room.objects[0];
    obj.kind = Kind::Training;
    obj.id = "training".into();
    obj.actor = None;
    obj.hp = 500.;
    obj.threshold = 0.;
    obj.size = [60. / TILE, 75. / TILE];
    obj.mass = 2.4;
    world.entity_mut(entity).remove::<Brain>().insert((
        Health(500.),
        Ailments::default(),
        Falling::default(),
        LinearVelocity::default(),
        AngularVelocity::default(),
        Rotation::IDENTITY,
        ComputedCenterOfMass::ZERO,
        ComputedAngularInertia::new(1.),
    ));
    support_hit(&mut world.commands(), entity, pos, 20., 1);
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Health>(entity).unwrap().0 < 500.);
    let mut effects = HitEffects::plain();
    effects.inflict(Some(Affliction::Burning), 1., 5.);
    support_impact(
        &mut world.commands(),
        entity,
        pos + Vec2::Y * 0.5,
        Vec2::X,
        (1000., 3),
        2.,
        effects,
    );
    resolve_hits(&mut world, &mut step);
    assert_eq!(world.get::<Health>(entity).unwrap().0, 500.);
    assert!(world.get::<AngularVelocity>(entity).unwrap().0 < 0.);
    assert!(
        world
            .resource_mut::<Messages<CombatNumber>>()
            .drain()
            .any(|n| { matches!(n.kind, NumberKind::Status(e, "eff/burning") if e == entity) })
    );
    assert!(world.resource::<Messages<Experience>>().is_empty());
    use crate::creature::view::Metal;
    {
        let mut room = world.resource_mut::<Room>();
        let steel = &mut room.objects[0];
        steel.threshold = 20.;
        steel.mat = 1;
    }
    world.resource_mut::<Messages<Metal>>().clear();
    for (source, kind) in [
        (Periodic::Affliction { rival: false }, 13),
        (Periodic::Environment, 10),
        (Periodic::PlayerCloud, 10),
    ] {
        source.damage(&mut world.commands(), entity, pos, 50., kind);
        resolve_hits(&mut world, &mut step);
    }
    assert!(world.resource::<Messages<Metal>>().is_empty());
    support_hit(&mut world.commands(), entity, pos, 50., 1);
    resolve_hits(&mut world, &mut step);
    // A direct hit does not destroy a mechanism. The projectile owns sparks.
    assert!(world.resource::<Messages<Metal>>().is_empty());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled weapons and creature tables"]
fn penetrating_round_resolves_armor_before_reaching_the_second_target() {
    let (mut world, mut step, first, pos) = mortal_target();
    // Keep the close-range accuracy roll out of the penetration check.
    world
        .resource_mut::<crate::pip_data::PipData>()
        .ranged
        .get_mut("anti")
        .unwrap()[0]
        .precision = 0.;
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_secs_f64(1. / 128.));
    {
        let mut room = world.resource_mut::<Room>();
        room.tiles.fill(default());
        let obj = &mut room.objects[0];
        obj.kind = Kind::Training;
        obj.actor = None;
        obj.id.clear();
        obj.enabled = true;
        obj.mat = 1;
        obj.size = [0.6, 1.];
        obj.hp = 100.;
        obj.threshold = 0.;
        let other = obj.clone();
        room.objects.push(other);
    }
    let second = world
        .spawn((Prop(1), Position(pos + Vec2::X), Health(100.)))
        .id();
    for (armor, offset) in [(55., 1.), (55., 0.), (0., 0.), (0., 1.)] {
        world.get_mut::<Position>(second).unwrap().0 = pos + Vec2::X * offset;
        world.resource_mut::<Room>().objects[0].threshold = armor;
        let mut flights = ranged::Flights::default();
        let spec = &world.resource::<crate::pip_data::PipData>().ranged["anti"][0];
        flights.companion(Entity::PLACEHOLDER, "anti", spec, pos - Vec2::X * 0.5, 0.);
        world.insert_resource(flights);
        step.run(&mut world);
        let hits = world
            .resource_mut::<Messages<CombatNumber>>()
            .drain()
            .filter_map(|n| match n.kind {
                NumberKind::Creature { target, .. } => Some(target),
                _ => None,
            })
            .collect::<Vec<_>>();
        if armor > 0. {
            assert_eq!(hits, [first]);
        } else {
            assert_eq!(hits, [first, second]);
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creatures and character rules"]
fn a_wild_phoenix_flees_from_a_small_hit_without_triggering_its_perch_or_rewarding_a_kill() {
    let (mut world, mut hit, perch, _) = mortal_target();
    let room = world.resource::<Room>().clone();
    // The active world and a newly loaded save may disagree about this perch.
    let mut loaded = Journey::default();
    loaded.triggers.insert(format!("perch/{}/0", room.name));
    summon::wild::place(
        &mut world.commands(),
        &room,
        &loaded,
        0,
        perch,
        room.objects[0].center.into(),
    );
    world.flush();
    assert!(
        world
            .query::<&summon::wild::Wild>()
            .iter(&world)
            .next()
            .is_none()
    );
    loaded.triggers.clear();
    summon::wild::place(
        &mut world.commands(),
        &room,
        &loaded,
        0,
        perch,
        room.objects[0].center.into(),
    );
    world.flush();
    let (entity, bird) = world
        .query::<(Entity, &summon::wild::Wild)>()
        .single(&world)
        .unwrap();
    let center = bird.bounds().center();
    // Poison is ignored by charges. Even a fractional dose affects the bird.
    for (damage, alive) in [(0., true), (0.01, false)] {
        support_hit(&mut world.commands(), entity, center, damage, 7);
        resolve_hits(&mut world, &mut hit);
        assert_eq!(world.get::<Health>(entity).unwrap().alive(), alive);
    }
    assert!(world.get::<Health>(perch).unwrap().alive());
    assert!(world.resource::<Messages<Experience>>().is_empty());
    assert!(world.resource::<Messages<Trigger>>().is_empty());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled mine, throw and character definitions"]
fn a_shot_detonates_a_mine_once_only_after_its_health_runs_out() {
    let (mut world, mut hit, target, pos) = mortal_target();
    let region: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let mine = region
        .encounters
        .values()
        .find(|o| o.kind == Kind::Mine)
        .unwrap()
        .clone();
    assert!(mine.hp > 1. && mine.combat_target());
    let pip = world.resource::<crate::pip_data::PipData>();
    assert_eq!(pip.targets[&mine.label].dexterity, 5.);
    let catalog = world.resource::<Catalog>();
    let bat = catalog.find(GoodKind::Weapon, "bat", 0).unwrap();
    let durability = pip.entry(catalog.get(bat)).max_hp as f32;
    let mut bag = Inventory::default();
    bag.take(catalog, bat, default()).unwrap();
    let player = world
        .query_filtered::<Entity, With<Player>>()
        .single(&world)
        .unwrap();
    world.entity_mut(player).insert(bag);
    let effects = HitEffects {
        weapon: Some(PlayerWeapon::Melee),
        source_gear: Some(bat),
        ..HitEffects::plain()
    };
    let hp = mine.hp;
    world.resource_mut::<Room>().objects[0] = mine;
    world
        .entity_mut(target)
        .remove::<Brain>()
        .insert((Health(hp), hazards::Clock::default()));
    world.init_resource::<StoryState>();
    world.init_resource::<Messages<burst::Burst>>();
    let mut sensor = Schedule::default();
    sensor.add_systems(hazards::animate);
    for (damage, expected, wear) in [(1., 0, 1.), (hp * 2., 1, 16.)] {
        world.write_message(Blow {
            target: Impact::creature(target, pos, Vec2::X),
            damage,
            force: 0.,
            impulse: Vec2::ZERO,
            kind: 1,
            audible: false,
            effects,
        });
        hit.run(&mut world);
        sensor.run(&mut world);
        sensor.run(&mut world);
        assert_eq!(world.resource::<Messages<burst::Burst>>().len(), expected);
        let left = world
            .get::<Inventory>(player)
            .unwrap()
            .durability(bat)
            .unwrap();
        assert_eq!((left * durability).round(), durability - wear);
    }
    assert!(world.get::<Health>(target).is_none());
    assert!(world.resource::<Room>().objects[0].broken);
    assert!(world.resource::<Messages<Experience>>().is_empty());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creatures and character rules"]
fn environment_and_afflictions_both_award_enemy_xp() {
    let (mut world, mut step, target, pos) = mortal_target();
    let obj = world.resource::<Room>().objects[0].clone();
    let xp = obj.defeat_xp();
    let other = spawn_target(&mut world, obj, pos, 1.);
    Periodic::Environment.damage(&mut world.commands(), target, pos, 2., 100);
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Remains>(target).is_some());
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
    assert_eq!(world.resource::<Messages<Trigger>>().len(), 1);
    Periodic::Affliction { rival: false }.damage(&mut world.commands(), other, pos, 2., 13);
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Remains>(other).is_some());
    let rewards = world.resource::<Messages<Experience>>();
    assert_eq!(rewards.len(), 2);
    assert!(
        rewards
            .iter_current_update_messages()
            .all(|r| r.amount == xp)
    );
    assert_eq!(world.resource::<Messages<Trigger>>().len(), 2);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creatures and character rules"]
fn slime_contact_sizzles_once_and_only_provokes_on_health_loss() {
    let (mut world, mut step, target, pos) = mortal_target();
    let mut slime = world.resource::<Room>().objects[0].clone();
    slime.id = "slime".into();
    world.resource_mut::<Room>().objects.push(slime);
    world.spawn((Prop(1), Position(pos), Health(50.)));
    let source = world.resource::<Room>().objects[1].offender(1);
    let damage = world.resource::<CreatureData>().entries["slime"]
        .stats
        .damage;
    for skin in [0., 100.] {
        world
            .resource_mut::<CreatureData>()
            .entries
            .get_mut("molerat")
            .unwrap()
            .stats
            .skin = skin;
        world
            .entity_mut(target)
            .insert((Health(50.), Brain::default()));
        world.resource_mut::<Messages<SpatialCue>>().clear();
        let mut effects = HitEffects::plain().slime_contact(source);
        effects.inflict(Some(Affliction::Chemburn), 1., damage / 5.);
        for _ in 0..2 {
            support_impact(
                &mut world.commands(),
                target,
                pos,
                Vec2::X,
                (damage, 10),
                0.,
                effects,
            );
        }
        resolve_hits(&mut world, &mut step);
        let sounds = world.resource::<Messages<SpatialCue>>();
        assert_eq!(sounds.len(), 1);
        let SpatialCue(Cue(sample, _), _) = sounds.iter_current_update_messages().next().unwrap();
        assert_eq!(sample, "acid");
        let brain = world.get::<Brain>(target).unwrap();
        assert_eq!(
            brain.hostility.hostile_to(Offender::Resident(1, 0)),
            skin == 0.
        );
        assert!(brain.rival.is_none() && !brain.tracks_player());
        let after_contact = world.get::<Health>(target).unwrap().0;
        assert_eq!(after_contact, 50. - (damage - skin).max(0.));
        tick_wounds(&mut world, &mut step);
        assert!(world.get::<Health>(target).unwrap().0 < after_contact);
        let brain = world.get::<Brain>(target).unwrap();
        assert!(brain.hostility.hostile_to(Offender::Resident(1, 0)));
        assert!(!brain.hostility.player() && brain.rival.is_none());
        assert_eq!(world.resource::<Messages<SpatialCue>>().len(), 1);
    }
}

#[cfg(all(test, feature = "client"))]
fn tick_wounds(world: &mut World, step: &mut Schedule) {
    use crate::pip_data::PipData;
    use bevy::ecs::system::RunSystemOnce;

    world.init_resource::<Messages<crate::creature::view::StatusParticle>>();
    world
        .run_system_once(
            |mut commands: Commands,
             data: Res<PipData>,
             mut targets: Query<(Entity, &Position, &mut Brain)>| {
                for (entity, pos, mut brain) in &mut targets {
                    brain
                        .ailments
                        .tick(&mut commands, entity, pos.0, (pos.0, 1.), false, &data);
                }
            },
        )
        .unwrap();
    step.run(world);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creatures and character rules"]
fn rival_hits_and_their_delayed_wounds_award_enemy_xp_once() {
    let (mut world, mut step, direct, pos) = mortal_target();
    let obj = world.resource::<Room>().objects[0].clone();
    assert!(obj.xp > 0);
    {
        let mut creatures = world.resource_mut::<CreatureData>();
        let stats = &mut creatures.entries.get_mut(&obj.id).unwrap().stats;
        stats.fire = 1.;
        stats.acid = 1.;
        stats.poison = 1.;
        stats.bleed = 1.;
    }
    let rival = HitEffects::plain().rival();
    support_impact(
        &mut world.commands(),
        direct,
        pos,
        Vec2::X,
        (2., 100),
        0.,
        rival,
    );
    let mut wounded = Vec::new();
    for status in [
        Some(Affliction::Burning),
        Some(Affliction::Chemburn),
        Some(Affliction::Poison),
        None,
    ] {
        let entity = spawn_target(&mut world, obj.clone(), pos, 2.);
        wounded.push(entity);
        let mut effects = rival;
        effects.inflict(status, 1., 4.);
        if status.is_none() {
            effects.bleed = 4.;
        }
        support_impact(
            &mut world.commands(),
            entity,
            pos,
            Vec2::X,
            (1., 100),
            0.,
            effects,
        );
    }
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Brain>(direct).unwrap().killed_by_rival);
    assert!(
        wounded
            .iter()
            .all(|&e| world.get::<Health>(e).unwrap().alive())
    );
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
    tick_wounds(&mut world, &mut step);
    for entity in wounded {
        assert!(!world.get::<Health>(entity).unwrap().alive());
        assert!(world.get::<Brain>(entity).unwrap().killed_by_rival);
    }
    let rewards = world.resource::<Messages<Experience>>();
    assert_eq!(rewards.len(), 5);
    assert!(
        rewards
            .iter_current_update_messages()
            .all(|r| r.amount == obj.defeat_xp())
    );
    assert_eq!(world.resource::<Messages<Trigger>>().len(), 5);
}

#[cfg(all(test, feature = "client"))]
pub(super) fn kill_target(
    world: &mut World,
    step: &mut Schedule,
    target: Entity,
    pos: Vec2,
) -> Remains {
    support_hit(&mut world.commands(), target, pos, 15., 2);
    resolve_hits(world, step);
    *world.get::<Remains>(target).unwrap()
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creatures and character rules"]
fn corpse_followup_hits_use_the_seated_body_and_never_pay_twice() {
    use crate::creature::Burst;
    let (mut world, mut step, target, pos) = mortal_target();
    let obj = &world.resource::<Room>().objects[0];
    let low = LowProfile(obj.size[1] * 0.5);
    let (center, size) = obj
        .impact_bounds(
            (&Position(pos), Some(&low)),
            world.get::<Health>(target),
            None,
        )
        .unwrap();
    assert_eq!(size.y, low.0);
    assert!((center.y - size.y * 0.5 - (pos.y - obj.size[1] * 0.5)).abs() < 0.00001);
    world.entity_mut(target).insert(low);
    let body = kill_target(&mut world, &mut step, target, pos);
    let obj = &world.resource::<Room>().objects[0];
    assert_eq!(
        obj.impact_bounds(
            (
                world.get::<Position>(target).unwrap(),
                world.get::<LowProfile>(target)
            ),
            world.get::<Health>(target),
            Some(&body)
        )
        .map(|(_, size)| size),
        Some(body.size)
    );
    let mut large = body;
    large.selection.max += vec2(3., 2.);
    let (center, extent) = HitArea::Silhouette
        .bounds(
            obj,
            (world.get::<Position>(target).unwrap(), None),
            world.get::<Health>(target),
            Some(&large),
        )
        .unwrap();
    assert!(extent.abs_diff_eq(large.selection.size(), 1e-5));
    assert!(center.abs_diff_eq(
        world.get::<Position>(target).unwrap().0 + large.selection.center(),
        1e-5,
    ));
    assert_eq!(large.hit(1., 6, 10000., false), Some(Death::Liquid));
    // A repeated hit in one tick must not convert an already removed body.
    for _ in 0..2 {
        support_hit(&mut world.commands(), target, pos, 1000., 2);
    }
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Remains>(target).is_none());
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
    assert_eq!(world.resource::<Messages<Trigger>>().len(), 1);
    assert_eq!(world.resource::<Messages<CombatNumber>>().len(), 1);
    assert_eq!(world.resource::<Messages<Burst>>().len(), 2);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "compiled creature and fire effects"]
fn corpse_bleeds_from_both_inherited_and_new_wounds() {
    let (mut world, mut step, entity, at) = mortal_target();
    world
        .get_mut::<Brain>(entity)
        .unwrap()
        .ailments
        .bleed(4., false);
    kill_target(&mut world, &mut step, entity, at);
    tick_wounds(&mut world, &mut step);
    let last = world
        .resource::<Messages<crate::creature::Burst>>()
        .iter_current_update_messages()
        .last()
        .unwrap();
    assert_eq!(last.wound.kind, 13);
    assert!(last.wound.amount > 0.);
    world.get_mut::<Brain>(entity).unwrap().ailments = Default::default();
    let mut effects = HitEffects::plain();
    effects.bleed = 4.;
    support_impact(
        &mut world.commands(),
        entity,
        at,
        Vec2::X,
        (4., 2),
        0.,
        effects,
    );
    resolve_hits(&mut world, &mut step);
    tick_wounds(&mut world, &mut step);
    assert_eq!(
        world
            .resource::<Messages<crate::creature::Burst>>()
            .iter_current_update_messages()
            .last()
            .unwrap()
            .wound
            .kind,
        13
    );
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "compiled creature and fire effects"]
fn corpse_fire_ticks_reach_burn_without_another_reward() {
    let (mut world, mut step, entity, at) = mortal_target();
    kill_target(&mut world, &mut step, entity, at);
    let mut fire = HitEffects::plain();
    fire.incendiary = Some(5.);
    support_impact(
        &mut world.commands(),
        entity,
        at,
        Vec2::ZERO,
        (8., 3),
        0.,
        fire,
    );
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Brain>(entity).unwrap().ailments.burning());
    Periodic::Affliction { rival: false }.damage(&mut world.commands(), entity, at, 10000., 3);
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Remains>(entity).is_none());
    assert_eq!(
        world
            .resource::<Messages<crate::creature::Burst>>()
            .iter_current_update_messages()
            .last()
            .unwrap()
            .death,
        Some(Death::Burn)
    );
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled Canterlot creatures"]
fn recoverable_body_defers_xp_and_script_until_final_conversion() {
    let (mut world, mut step, target, pos) = mortal_target();
    world.resource_mut::<Room>().objects[0].id = "zombie9".into();
    support_hit(&mut world.commands(), target, pos, 2., 100);
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Remains>(target).is_some());
    assert!(world.resource::<Messages<Experience>>().is_empty());
    assert!(world.resource::<Messages<Trigger>>().is_empty());
    for _ in 0..2 {
        support_hit(&mut world.commands(), target, pos, 1000., 100);
    }
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Remains>(target).is_none());
    assert_eq!(world.resource::<Messages<Experience>>().len(), 1);
    assert_eq!(world.resource::<Messages<Trigger>>().len(), 1);

    // A trial wave keeps the physical death effect but skips revival.
    let mut wave = world.resource::<Room>().objects[0].clone();
    wave.actor.as_mut().unwrap().wave = Some(crate::room::WaveOrigin::Trial);
    let next = spawn_target(&mut world, wave, pos, 1.);
    support_hit(&mut world.commands(), next, pos, 2., 100);
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Remains>(next).is_none());
    let effects = world.resource::<Messages<crate::creature::Burst>>();
    assert_eq!(
        effects.iter_current_update_messages().last().unwrap().death,
        Some(Death::Physical)
    );
    assert_eq!(world.resource::<Messages<Experience>>().len(), 2);
    assert_eq!(world.resource::<Messages<Trigger>>().len(), 2);
}

// Material contacts and enemy hearing share the same onset. Breaking a
// container is a change of state and must not manufacture a second sound.
/// Material sets the maximum gain. At ten points of force a hit
/// carries half the sound energy, with no abrupt cutoff for light hits.
pub(crate) fn impact_gain(force: f32) -> f32 {
    let power = force.max(0.);
    (power / (power + 10.)).sqrt()
}

fn scenery_contact(
    target: Impact,
    material: u8,
    kind: u8,
    audible: bool,
) -> Option<(&'static str, f32, bool)> {
    if !audible {
        return None;
    }
    let (sample, volume) = impact_sound(material, kind)?;
    Some((
        sample,
        volume,
        matches!(target, Impact::Wall(..) | Impact::Container(..)),
    ))
}

#[test]
fn scenery_noise_follows_the_contact_and_not_the_loot_event() {
    assert_eq!(impact_gain(0.), 0.);
    assert!(impact_gain(1.) < impact_gain(15.) && impact_gain(15.) < impact_gain(200.));
    let wood = 3;
    let target = Impact::Container(Entity::PLACEHOLDER, Vec2::ZERO);
    assert!(matches!(
        scenery_contact(target, wood, 2, true),
        Some(("hit_wood", _, true))
    ));
    assert!(scenery_contact(target, wood, 3, false).is_none());
    assert!(scenery_contact(Impact::Wall(IVec2::ZERO, Vec2::ZERO), wood, 3, false).is_none());
    assert!(scenery_contact(target, 0, 2, true).is_none());
    assert!(matches!(
        scenery_contact(Impact::Surface(Vec2::ZERO, 11), 11, 2, true),
        Some((_, _, false))
    ));
}

// Bullet.sound gates all material samples on the same short delay.
pub(crate) fn impact_sound(material: u8, kind: u8) -> Option<(&'static str, f32)> {
    Some(match material {
        1 => ("hit_metal", 0.4),
        2 | 4 | 6 => ("hit_concrete", 0.5),
        3 => ("hit_wood", 0.5),
        5 => ("hit_glass", 0.5),
        7 => ("hit_pole", 0.5),
        10 if kind == 0 => ("hit_bullet", 0.8),
        10 if kind == 1 => ("hit_blade", 0.8),
        10 => ("hit_flesh", 0.5),
        11 => ("hit_water", 0.5),
        12 => ("hit_slime", 0.5),
        _ => return None,
    })
}

// Unit.udarBullet reports blocked hits as metal. Slime keeps its own
// material even for blades and bullets.
fn hit_material(material: u8, blocked: bool) -> u8 {
    match material {
        _ if blocked => 1,
        1 | 12 => material,
        _ => 10,
    }
}

#[test]
#[ignore = "requires the compiled encounter and creature tables"]
fn slime_poses_and_hit_response_follow_the_authored_variants() {
    use crate::creature::Clip;

    let units: CreatureData = crate::content::test_game().decode("creatures").unwrap();
    let actors = &LIBRARIES["random_stable"].encounters;
    for id in ["msp", "dron1", "robobrain"] {
        let material = hit_material(actors[id].mat, false);
        assert_eq!(impact_sound(material, 0), Some(("hit_metal", 0.4)), "{id}");
    }
    assert_eq!(hit_material(actors["rat"].mat, false), 10);
    for (id, blood) in [
        ("slime", "gblood"),
        ("cryoslime", "gblood"),
        ("pinkslime", "pblood"),
    ] {
        let body = &units.entries[id];
        let mat = actors[id].mat;
        let clip = &body.clips[&Clip::Stay];
        assert_eq!((clip.frames.len(), clip.repeat), (60, 0));
        assert_eq!(body.stats.blood, blood);
        assert!(body.stats.retaliates && !body.stats.corpse);
        assert_eq!(body.stats.knockback(1.), 0.);
        for kind in 0..=2 {
            assert_eq!(
                impact_sound(hit_material(mat, false), kind),
                Some(("hit_slime", 0.5))
            );
        }
        assert_eq!(hit_material(mat, true), 1);
    }
    assert!(units.effects.contains_key("buma"));
}

// Weapon.setPers is evaluated when an attack starts. A projectile retains
// its modifiers even if the player changes equipment before contact.
pub(crate) struct WeaponStats {
    pub confidence: f32,
    #[cfg(feature = "client")]
    pub sats_proficiency: f32,
    pub skill: f32,
    #[cfg(feature = "client")]
    pub nominal_precision: f32,
    pub precision: f32,
    pub mazil: f32,
    pub deviation: f32,
    pub speed: f32,
    pub knock: f32,
    #[cfg(feature = "client")]
    pub cost: f32,
    pub effects: HitEffects,
    pub(super) damage_multiplier: f32,
    rank_bonus: f32,
    damage_add: f32,
}

impl WeaponStats {
    // UnitNPC uses the action's own parameters. The player's perks,
    // inventory and damage reflection do not belong to this actor.
    pub(super) fn support(scale: f32) -> Self {
        Self {
            confidence: 1.,
            #[cfg(feature = "client")]
            sats_proficiency: 1.,
            skill: 1.,
            #[cfg(feature = "client")]
            nominal_precision: 1.,
            precision: 1.,
            mazil: 0.,
            deviation: 1.,
            speed: 1.,
            knock: 1.,
            #[cfg(feature = "client")]
            cost: 1.,
            effects: HitEffects::plain(),
            damage_multiplier: scale,
            rank_bonus: 1.,
            damage_add: 0.,
        }
    }

    pub fn new(stats: &Vitals, entry: &Entry, thrown: Option<&TossSpec>) -> Self {
        let b = &stats.bonuses;
        let skill = b.weapon_skill(entry.skill);
        // WMagic overrides resultDamage and resultPrec. Its skill scales
        // damage, but the surplus rank and gun handling bonuses do not apply.
        let (rank_bonus, handling) = if matches!(entry.skill, 6 | 7) {
            (1., 1.)
        } else {
            let excess = (stats.progress.weapon_rank(entry.skill) - entry.rank).max(0);
            (
                1. + 0.1 * excess as f32,
                (1. + (skill - 1.) * 0.5) * b.value("precMultCont", 1.),
            )
        };
        let category = match entry.skill {
            1 => b.value("meleeDamMult", 1.),
            2..=4 => b.value("gunsDamMult", 1.),
            6 | 7 => stats.parameter("spellsDamMult"),
            _ => 1.,
        };
        // The content's perk prefix groups the modifiers of each class.
        let mut key = String::with_capacity(entry.perk.len() + 6);
        key.push_str(&entry.perk);
        let mut modifier = |suffix: &str, fallback: f32| {
            key.truncate(entry.perk.len());
            key.push_str(suffix);
            b.value(&key, fallback)
        };
        let mut effects = HitEffects::new(stats);
        effects.critical.chance += modifier("Critch", 0.);
        effects.penetration = modifier("Pier", 0.);
        effects.stun = modifier("Stun", 0.) as u8;
        // WThrow applies its own penalty to damage and range. Sats.onoff
        // charges for the same throw using ordinary weapon proficiency.
        let confidence = entry.weapon_confidence(&stats.progress, thrown);
        // PipPage.infoStr shows the weapon's range before handling modifiers.
        let nominal_precision = stats.parameter("allPrecMult") * modifier("Prec", 1.);
        Self {
            confidence,
            #[cfg(feature = "client")]
            sats_proficiency: if thrown.is_some() {
                stats.progress.weapon_confidence(entry.skill, entry.rank)
            } else {
                confidence
            },
            skill,
            #[cfg(feature = "client")]
            nominal_precision,
            precision: handling * nominal_precision,
            mazil: stats.dispersion(),
            deviation: modifier("Dev", 1.),
            speed: modifier("Speed", 1.),
            knock: modifier("Knock", 1.),
            #[cfg(feature = "client")]
            cost: b.value("satsMult", 1.) * modifier("Cons", 1.),
            effects,
            damage_multiplier: stats.parameter("allDamMult") * category * modifier("Dam", 1.),
            rank_bonus,
            damage_add: modifier("Det", 0.),
        }
    }

    pub fn damage(&self, base: f32) -> f32 {
        (base + self.damage_add) * self.damage_multiplier * self.skill * self.rank_bonus
    }

    pub(super) fn bypass_chance(stats: &Vitals, crit: f32) -> f32 {
        // Weapon.setBullet uses the weapon's base chance, before character bonuses.
        stats.bonuses.value("modTarget", 0.) * 0.1 * crit
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Infliction {
    pub kind: Affliction,
    pub chance: f32,
    pub power: f32,
}

impl Infliction {
    // Unit.damage checks dopCh on the wounded unit. An explosion or a
    // piercing shot can therefore affect some recipients but not others.
    pub(crate) fn triggered(self) -> bool {
        self.chance >= 1. || self.chance > 0. && fastrand::f32() < self.chance
    }
}

// Weapon.setBullet copies the owner's bonuses. Each unit rolls separately
// on contact, including when multiple targets share an explosion.
#[derive(Clone, Copy, Default)]
pub(crate) struct Critical {
    pub chance: f32,
    pub multiplier: f32,
}

impl Critical {
    // Weapon binds the owner's modifiers before WClub and ranged attacks
    // diverge. NPC weapons and thrown explosives use their own critical rules.
    pub(super) fn apply_player_weapon(&mut self, kind: u8, crit: f32, extra: f32) {
        self.chance += (crit - 1.) * 0.1;
        self.multiplier += extra
            + match kind {
                0 => 0.2,
                6 => -0.2,
                _ => 0.,
            };
    }

    pub(crate) fn weapon(crit: f32, extra: f32, owner_level: f32) -> Self {
        Self {
            chance: 0.1 * crit + 0.01 * owner_level,
            multiplier: 2. + extra,
        }
    }

    // WThrow retains the visual critical roll but overrides its multiplier.
    pub(crate) fn thrown(crit: f32, owner_level: f32) -> Self {
        Self {
            multiplier: 1.,
            ..Self::weapon(crit, 0., owner_level)
        }
    }

    pub(crate) fn roll(self) -> Option<f32> {
        (self.chance > 0. && fastrand::f32() < self.chance).then_some(self.multiplier)
    }
}

#[test]
fn player_weapon_criticals_preserve_owner_and_type_modifiers() {
    for (kind, expected) in [(0, 2.7), (2, 2.5), (6, 2.3)] {
        let mut critical = Critical {
            chance: 0.15,
            multiplier: 2.25,
        };
        critical.apply_player_weapon(kind, 2., 0.25);
        assert_eq!(critical.chance, 0.25);
        assert_eq!(critical.multiplier, expected);
    }
    assert_eq!(Critical::weapon(1., 0.25, 1.).multiplier, 2.25);
    assert_eq!(Critical::thrown(1., 1.).multiplier, 1.);
}

/// WKick has a weapon owner, but only WClub has weapon type 1.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PlayerWeapon {
    Hoof,
    Melee,
    Projectile,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct HitEffects {
    /// Weapon.tipDecal controls wall marks independently of damage type.
    pub(crate) decal: u8,
    /// Sweep travel is independent of the knockback applied to the target.
    pub(crate) sweep: Option<(Vec2, Option<crate::pip_data::Flare>)>,
    pub(super) source_gear: Option<crate::catalog::Id>,
    pub(crate) resident_attacker: Option<Offender>,
    pub(super) companion: Option<Entity>,
    pub critical: Critical,
    pub armor: f32,
    pub penetration: f32,
    pub affliction: Option<Infliction>,
    pub(super) incendiary: Option<f32>,
    pub bleed: f32,
    pub(super) weapon: Option<PlayerWeapon>,
    pub(super) periodic: Option<Periodic>,
    sneak: f32,
    disintegrate: f32,
    stun: u8,
    stun_chance: f32,
}

impl HitEffects {
    /// Room-local identity survives unloading an entity. Contact also
    /// requires a clear path back to the source, unlike a projectile.
    fn source(
        self,
        victim: Entity,
        contact: Vec2,
        room: &Room,
        props: &Contacts,
    ) -> Option<(Offender, Group)> {
        self.source_in_room(room, contact, |index| {
            props.iter().find_map(|s| {
                (s.prop.0 == index && s.entity != victim && s.health.is_some_and(Health::alive))
                    .then_some(s.position.0)
            })
        })
    }

    pub(in crate::play) fn source_in_room(
        self,
        room: &Room,
        contact: Vec2,
        live: impl FnOnce(usize) -> Option<Vec2>,
    ) -> Option<(Offender, Group)> {
        if let Some(id) = self.companion {
            return Some((Offender::Companion(id), Group::Companions));
        }
        if self.credits_player() {
            return Some((Offender::Player, Group::Player));
        }
        let (who, touch) = match self.periodic {
            None
            | Some(Periodic::Rival | Periodic::CreatureBlast(_) | Periodic::CreatureCloud(_)) => {
                (self.resident_attacker?, false)
            }
            Some(
                Periodic::RivalContact(id) | Periodic::SlimeContact(id) | Periodic::SlimeBurn(id),
            ) => (id, true),
            _ => return None,
        };
        let (index, shooter) = who.resident_in(room)?;
        let at = live(index)?;
        if touch && !room.line_open(contact, at) {
            return None;
        }
        Some((who, Group::of(shooter)?))
    }

    pub(crate) fn rival_contact(mut self, source: Offender) -> Self {
        self.periodic = Some(Periodic::RivalContact(source));
        self
    }

    pub(crate) fn slime_contact(mut self, source: Offender) -> Self {
        self.periodic = Some(Periodic::SlimeContact(source));
        self
    }

    pub(super) fn body_contact(self) -> bool {
        matches!(
            self.periodic,
            Some(Periodic::RivalContact(_) | Periodic::SlimeContact(_))
        )
    }

    pub(crate) fn rival(mut self) -> Self {
        self.periodic = Some(Periodic::Rival);
        self
    }

    // Unit.damage takes these modifiers from the projectile's owner.
    // Friendly support and stray enemy shots also use the direct-hit path.
    fn species_multiplier(&self, player: &Vitals, traits: &[String]) -> f32 {
        if self.weapon.is_none() {
            return 1.;
        }
        traits
            .iter()
            .map(|key| player.bonuses.value(key, 1.))
            .product()
    }

    // A sting can deal ordinary damage even where its Pink Cloud is
    // ineffective. Check the effect independently in the target's room.
    pub(super) fn for_unit(mut self, room: &Room, data: &crate::pip_data::PipData) -> Self {
        if matches!(self.affliction.map(|p| p.kind), Some(Affliction::PinkCloud))
            && room.unit_immunity(data, 19)
        {
            self.affliction = None;
        }
        self
    }

    fn apply_status(
        self,
        target: &mut Ailments,
        stats: Option<(&Stats, u8)>,
        data: &crate::pip_data::PipData,
        absorbed: bool,
    ) -> Option<&'static str> {
        let mut label = None;
        if let Some(proc) = self.affliction
            && target.accepts_status(stats, proc.kind)
            && proc.triggered()
        {
            let key = target.weapon_effect(proc.kind, proc.power, self.by_rival(), data);
            // Only the player receives a notice for a new cut.
            label = (!matches!(proc.kind, Affliction::Cut)).then_some(key);
            if absorbed
                && matches!(proc.kind, Affliction::Chemburn)
                && let Some(Periodic::SlimeContact(source)) = self.periodic
            {
                target.blocked_splash(source, proc.power);
            }
        }
        // Incendiary ammunition can ignite even after another affliction.
        if let Some(power) = self.incendiary {
            label = Some(target.weapon_effect(Affliction::Burning, power, self.by_rival(), data));
        }
        label
    }

    pub(crate) fn plain() -> Self {
        Self {
            armor: 1.,
            ..default()
        }
    }

    // Roll once per projectile or complete WClub stroke. Contacts and the
    // projectile's blast inherit the same exposed weak point.
    pub(super) fn apply_round(&mut self, round: Option<&Entry>, bypass: f32) {
        if let Some(ammo) = round {
            self.armor = ammo.ammo_armor;
            self.penetration += ammo.ammo_pier.unwrap_or_default();
            self.incendiary = ammo.ammo_burn;
        }
        if bypass > 0. && fastrand::f32() < bypass {
            self.penetration = 1000.;
        }
    }

    pub(super) fn inflict(&mut self, status: Option<Affliction>, chance: f32, power: f32) {
        self.affliction = status.map(|kind| Infliction {
            kind,
            chance,
            power,
        });
    }

    pub(crate) fn projectile(
        decal: u8,
        penetration: f32,
        affliction: Option<Infliction>,
        critical: Critical,
    ) -> Self {
        Self {
            decal,
            penetration,
            affliction,
            critical,
            ..Self::plain()
        }
    }

    pub(crate) fn secretion(spec: &crate::creature::Secretion, critical: Critical) -> Self {
        let mut effects = Self::plain();
        effects.decal = spec.decal;
        effects.penetration = spec.penetration;
        effects.critical = critical;
        let status = spec.effect.and_then(|effect| effect.affliction());
        effects.inflict(status, spec.effect_chance, spec.effect_power);
        effects
    }

    fn new(stats: &Vitals) -> Self {
        let b = &stats.bonuses;
        Self {
            weapon: Some(PlayerWeapon::Projectile),
            critical: Critical {
                chance: 0.1 + b.value("critCh", 0.),
                multiplier: b.value("critDamMult", 2.),
            },
            armor: 1.,
            sneak: b.value("critInvis", 0.),
            disintegrate: b.value("desintegr", 0.),
            stun_chance: 1.,
            ..default()
        }
    }
}

#[test]
#[ignore = "requires compiled projectiles and biomes"]
fn rival_stings_use_the_targets_resistances_and_keep_their_source() {
    use crate::creature::ProjectileEffect;
    let game = crate::content::test_game();
    let data: crate::pip_data::PipData = game.decode("pip").unwrap();
    let units: CreatureData = game.decode("creatures").unwrap();
    let shot = |unit: &str, effect| {
        let spec = units.entries[unit]
            .projectiles
            .iter()
            .find(|s| s.effect == Some(effect))
            .unwrap();
        HitEffects::secretion(spec, default()).rival()
    };
    let cut = shot("scorp2", ProjectileEffect::Cut);
    let pink = shot("scorp3", ProjectileEffect::Pink);
    let blade = shot("bossalicorn", ProjectileEffect::Cut)
        .affliction
        .unwrap();
    assert!(matches!(blade.kind, Affliction::Cut));
    assert_eq!((blade.chance, blade.power), (0.5, 5.));
    assert!(
        shot("bossalicorn", ProjectileEffect::Psy)
            .affliction
            .is_none()
    );
    let rat = Some((&units.entries["rat"].stats, 0));
    let mut status = Ailments::default();
    for _ in 0..2 {
        assert_eq!(cut.apply_status(&mut status, rat, &data, false), None);
        assert_eq!(
            pink.apply_status(&mut status, rat, &data, false),
            Some("eff/pinkcloud")
        );
    }
    let mut hits = Vec::new();
    status.tick_damage(false, &data, |origin, damage, kind| {
        assert!(matches!(origin, Periodic::Affliction { rival: true }));
        hits.push((kind, damage));
    });
    assert_eq!(hits, [(19, 20.), (13, 6_f32.sqrt())]);
    let mut immune = Ailments::default();
    let robot = Some((&units.entries["roller"].stats, 0));
    let mut room = crate::creature::tests::arena();
    room.region = "random_canter".to_owned();
    assert!(pink.for_unit(&room, &data).affliction.is_none());
    assert!(cut.for_unit(&room, &data).affliction.is_some());
    for effect in [pink, cut] {
        assert_eq!(effect.apply_status(&mut immune, robot, &data, false), None);
    }
    assert!(!immune.needs_tick());
}

#[test]
#[ignore = "requires compiled inventory and creature targeting tables"]
fn alicorn_book_bonus_only_applies_to_player_hits_on_alicorns() {
    let pip: crate::pip_data::PipData = crate::content::test_game().decode("pip").unwrap();
    let book = &pip.entries[&crate::catalog::Kind::Item]["book_alicorn"];
    let reward = pip.progression.book(&book.id, &book.perk).unwrap();
    let mut player = Vitals::new(pip.physiology);
    assert!(reward.reward_only && !player.progress.eligible(reward));
    player.progress.perks.insert(reward.id.clone(), 1);
    player.recalculate(&pip);

    let hit = HitEffects::new(&player);
    let target = &pip.targets["alicorn1"].traits;
    assert_eq!(hit.species_multiplier(&player, target), 1.15);
    assert_eq!(
        hit.species_multiplier(&player, &pip.targets["ant1"].traits),
        1.
    );
    assert_eq!(HitEffects::plain().species_multiplier(&player, target), 1.);
}

#[derive(Message, Clone, Copy)]
pub(super) struct Blow {
    pub target: Impact,
    pub force: f32,
    pub damage: f32,
    pub impulse: Vec2,
    pub kind: u8,
    pub audible: bool,
    pub effects: HitEffects,
}

/// Kinetic decals use the material's sound. Energy hits carry their own cue.
pub(super) const AUDIBLE_DECALS: std::ops::RangeInclusive<u8> = 1..=6;

/// Bullet.sound uses a single listener cooldown across room boundaries.
#[derive(Default)]
pub(super) struct MaterialSounds(f32);

impl MaterialSounds {
    fn advance(&mut self, frames: f32) {
        self.0 = (self.0 - frames).max(0.);
    }

    pub(super) fn contact(
        &mut self,
        blow: &Blow,
        material: u8,
    ) -> Option<(&'static str, f32, bool)> {
        if self.0 > 0. || !blow.effects.material_impact() {
            return None;
        }
        let (sample, mut gain, scenery) =
            scenery_contact(blow.target, material, blow.kind, blow.audible)?;
        if scenery || matches!(blow.target, Impact::Surface(..) | Impact::Switch(..)) {
            gain *= impact_gain(blow.force.max(blow.damage));
        }
        if gain <= 0. {
            return None;
        }
        self.0 = 3. + fastrand::f32() * 3.;
        Some((sample, gain, scenery))
    }
}

/// Enemy bullets and player shots share one material sound cooldown.
/// Only terrain contacts can break a tile or alert nearby observers.
pub(crate) fn projectile_contact(
    commands: &mut Commands,
    at: Vec2,
    material: u8,
    kind: u8,
    decal: u8,
    damage: f32,
    wall_force: Option<f32>,
) {
    let audible = AUDIBLE_DECALS.contains(&decal);
    if !audible && wall_force.is_none() {
        return;
    }
    commands.write_message(Blow {
        target: if wall_force.is_some() {
            Impact::Wall(at.floor().as_ivec2(), at)
        } else {
            Impact::Surface(at, material)
        },
        force: wall_force.unwrap_or_default(),
        damage,
        impulse: Vec2::ZERO,
        kind,
        audible,
        effects: HitEffects {
            decal,
            ..HitEffects::plain()
        },
    });
}

/// Friendly fire support participates in the normal damage, armor and death pipeline.
pub(crate) fn support_hit(
    commands: &mut Commands,
    entity: Entity,
    contact: Vec2,
    damage: f32,
    kind: u8,
) {
    support_impact(
        commands,
        entity,
        contact,
        Vec2::ZERO,
        (damage, kind),
        0.,
        HitEffects::plain(),
    );
}

pub(crate) fn support_impact(
    commands: &mut Commands,
    entity: Entity,
    contact: Vec2,
    direction: Vec2,
    (damage, kind): (f32, u8),
    knock: f32,
    effects: HitEffects,
) {
    crate::creature::ResidentRound {
        damage,
        kind,
        effects,
        direction,
        knock,
        wound: None,
    }
    .deliver(commands, entity, contact);
}

impl crate::creature::ResidentRound {
    pub(crate) fn deliver(self, commands: &mut Commands, entity: Entity, contact: Vec2) {
        let direction = self.direction;
        commands.write_message(Blow {
            target: Impact::Creature {
                entity,
                contact,
                direction,
                wound: self.wound,
            },
            damage: self.damage,
            force: 0.,
            impulse: direction * (self.knock * SPEED_UNIT),
            kind: self.kind,
            audible: true,
            effects: self.effects,
        });
    }
}

impl Experience {
    /// Only a final enemy death pays. Its cause still matters to aggro and
    /// weapon objectives, but never changes the XP or its recipient.
    pub(crate) fn defeat(obj: &Object, center: Option<Vec2>) -> Option<Self> {
        if obj.xp == 0
            || obj.turret_xp_claimed()
            || !Group::of(obj).is_some_and(|group| group.rival(Group::Player))
        {
            return None;
        }
        Some(Self {
            amount: obj.defeat_xp(),
            center,
        })
    }
}

/// Settle a permanent defeat in either a live or a background room.
/// Weapon objectives count units with base XP independently of XP eligibility.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Defeats<'w> {
    xp: MessageWriter<'w, Experience>,
    quests: MessageWriter<'w, quests::Change>,
}

impl Defeats<'_> {
    pub(super) fn award(
        &mut self,
        obj: &Object,
        center: Option<Vec2>,
        gear: Option<crate::catalog::Id>,
    ) {
        if let Some(id) = gear
            && obj.xp > 0
            && !obj.is_turret()
        {
            self.quests.write(quests::Change::Defeat(id));
        }
        if let Some(record) = quests::Change::bestiary(obj) {
            self.quests.write(record);
        }
        if let Some(reward) = Experience::defeat(obj, center) {
            self.xp.write(reward);
        }
    }
}

/// All sources use the ordinary death and loot pipeline.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Periodic {
    /// A combatant struck another resident. Resolve armor, never player bonuses.
    Rival,
    RivalContact(Offender),
    SlimeContact(Offender),
    SlimeBurn(Offender),
    Affliction {
        rival: bool,
    },
    Environment,
    #[cfg(feature = "client")]
    Execute,
    /// Direct damage from unowned traps, mines and electrical emitters.
    Discharge,
    /// Only weapon-fired blasts carry a faction for Bullet.explBlast's
    /// friendly-fire reduction. Self-destruction and mounted charges use Rival.
    CreatureBlast(i32),
    CreatureCloud(i32),
    UnownedCloud,
    // Bullet.explGas keeps credit but no longer has a projectile owner.
    PlayerCloud,
}

impl Periodic {
    pub(crate) fn damage(
        self,
        commands: &mut Commands,
        entity: Entity,
        contact: Vec2,
        damage: f32,
        kind: u8,
    ) {
        commands.write_message(Blow {
            target: Impact::creature(entity, contact, Vec2::ZERO),
            damage,
            force: 0.,
            impulse: Vec2::ZERO,
            kind,
            audible: false,
            effects: HitEffects {
                periodic: Some(self),
                ..HitEffects::plain()
            },
        });
    }
}

type TrainingMotion = (
    &'static Falling,
    &'static mut LinearVelocity,
    &'static mut AngularVelocity,
    &'static Rotation,
    &'static ComputedCenterOfMass,
    &'static ComputedAngularInertia,
);

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Targets<'w, 's> {
    props: Contacts<'w, 's, ContactTarget>,
    bodies: toss::Bodies<'w, 's, &'static mut Health>,
    defenses: summon::Defenses<'w, 's>,
    avoidance: Avoidance<'w, 's>,
    mounts: Query<'w, 's, &'static mut crate::creature::Turret>,
    training: Query<'w, 's, AnyOf<(&'static mut Ailments, TrainingMotion)>>,
    catalog: Res<'w, Catalog>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Impacts<'w, 's> {
    motion: MessageReader<'w, 's, MotionEvent>,
    blows: MessageReader<'w, 's, Blow>,
    flights: ResMut<'w, ranged::Flights>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Feedback<'w> {
    journey: ResMut<'w, Journey>,
    loot: loot::LootContext<'w>,
    alarms: MessageWriter<'w, Alarm>,
    walls: MessageWriter<'w, WallHit>,
    fx: MessageWriter<'w, crate::pulse::PulseFx>,
    defeats: Defeats<'w>,
    #[cfg(feature = "client")]
    bursts: MessageWriter<'w, crate::creature::Burst>,
}

impl Feedback<'_> {
    fn contact(&mut self, blow: &Blow, material: u8, point: Vec2) {
        if let Some((direction, flare)) = blow.effects.sweep
            && let Some(effect) = crate::pulse::PulseFx::strike(
                blow.effects.decal,
                material,
                point,
                direction,
                blow.damage,
                flare,
            )
        {
            self.fx.write(effect);
        }
        if let Some((sample, volume, scenery)) =
            self.journey.material_sounds.contact(blow, material)
        {
            sound_at(&mut self.loot.spatial, point, sample, volume);
            if scenery {
                self.alarms.write(Alarm::impact(point, volume));
            }
        }
    }

    /// Emit the reward and the room event together, only on final defeat.
    fn defeat(&mut self, index: usize, obj: &Object, feet: Vec2, effects: HitEffects) {
        self.defeats.award(obj, Some(feet), effects.source_gear);
        self.loot.triggers.write(Trigger::Destroy(index));
    }
}

pub(super) fn hit(
    mut commands: Commands,
    mut room: ResMut<Room>,
    mut targets: Targets,
    player: Single<(Entity, &Player, &mut Vitals, &mut Inventory)>,
    mut events: Impacts,
    mut out: Feedback,
) {
    let (owner, actor, mut vitals, mut bag) = player.into_inner();
    let now = targets.avoidance.clock.elapsed_secs_f64();
    let frames = targets.avoidance.clock.delta_secs() * REFERENCE_HZ;
    let kick = events.motion.read().find_map(|event| {
        let MotionEvent::Strike(strike) = event else {
            return None;
        };
        // WKick.actions uses its own multiplier, even with a tool equipped.
        let power = vitals.bonuses.value("punchDamMult", 1.);
        let mut effects = HitEffects::new(&vitals);
        effects.weapon = Some(PlayerWeapon::Hoof);
        effects.decal = 4;
        effects.sweep = Some((
            if strike.low() {
                strike.direction()
            } else {
                Vec2::X * strike.direction().x
            },
            None,
        ));
        if power > 1. {
            effects.stun_chance = power - 1.;
            effects.stun = if strike.rear() { 60 } else { 30 };
        }
        let strike = *strike;
        let impulse = strike.impulse(power);
        let force = if strike.rear() {
            vitals.bonuses.value("kickDestroy", 30.)
        } else {
            4.
        };
        Some(
            contact(
                actor,
                strike,
                &room,
                &targets.props.as_readonly(),
                &targets.bodies.as_readonly(),
            )
            .into_iter()
            .map(move |target| Blow {
                kind: 2,
                audible: true,
                target,
                damage: power * if strike.rear() { 50. } else { 25. },
                force,
                impulse,
                effects,
            }),
        )
    });
    out.journey.material_sounds.advance(frames);
    let player_center = actor.feet + Vec2::Y * actor.height(&room) * 0.5;
    let mut queued = kick
        .into_iter()
        .flatten()
        .chain(events.blows.read().copied());
    let mut sweep = ranged::Sweep::new(&mut events.flights, frames);
    while let Some(blow) = queued.next().or_else(|| {
        sweep.next(
            &room,
            Some(&out.journey),
            &targets.props.as_readonly(),
            &targets.bodies.as_readonly(),
            &targets.mounts.as_readonly(),
            &mut targets.avoidance,
            &mut out.fx,
        )
    }) {
        match blow.target {
            Impact::Surface(at, material) => out.contact(&blow, material, at),
            Impact::Switch(index, at) => {
                out.contact(&blow, room.objects[index].mat, at);
                out.loot.triggers.write(Trigger::Use(index));
            }
            Impact::Wall(cell, point) => {
                out.contact(&blow, room.tile(cell.x, cell.y).mat, point);
                out.walls.write(WallHit {
                    impulse: blow.impulse,
                    decal: blow.effects.decal,
                    audible: blow.audible,
                    cell,
                    damage: blow.force,
                    point: Some(point),
                });
            }
            Impact::Container(entity, contact) => {
                if room.camp_base() {
                    continue;
                }
                let Ok(ContactTargetItem {
                    prop,
                    position,
                    health: Some(mut health),
                    ..
                }) = targets.props.get_mut(entity)
                else {
                    continue;
                };
                let index = prop.0;
                let obj = &mut room.objects[index];
                let result = obj.damage_container(&mut health, blow.force);
                if matches!(result, ContainerHit::Ignored) {
                    continue;
                }
                out.contact(&blow, obj.mat, contact);
                let ContainerHit::Broken = result else {
                    continue;
                };
                if let Some(event) = TrapTriggered::breach(index, obj, position.0) {
                    out.loot.focus.notify("info/remineZhopa").at = Some(position.0);
                    commands.write_message(event);
                }
                loot::empty(
                    &mut room,
                    index,
                    position.0,
                    &mut commands,
                    loot::Opener {
                        stats: &vitals,
                        bag: &bag,
                        catalog: &targets.catalog,
                    },
                    &mut out.loot,
                    &mut out.journey,
                );
                out.loot.triggers.write(Trigger::Use(index));
                out.loot.triggers.write(Trigger::Destroy(index));
            }
            Impact::Creature {
                entity,
                contact,
                direction,
                wound,
            } => {
                let data = &*targets.avoidance.data;
                if room.unit_immunity(data, blow.kind) {
                    continue;
                }
                // Bullet.run charges a single WClub.crash per contact, after
                // damage. A still-live mine costs only the ordinary point.
                let training_room = room.practice();
                let mut wear = |points| {
                    if blow.effects.weapon == Some(PlayerWeapon::Melee)
                        && let Some(id) = blow.effects.source_gear
                    {
                        bag.wear(&targets.catalog, data, id, points, training_room);
                    }
                };
                let explosive_wear = |hp: &Health| if hp.alive() { 1 } else { 15 };
                if let Ok((_, mut hp, (charge, bird))) = targets.bodies.get_mut(entity) {
                    if let Some(charge) = charge {
                        if charge.hit_charge(&mut hp, blow.kind, || {
                            out.contact(&blow, 1, contact);
                            blow.damage
                        }) {
                            sweep.resolve(
                                0.,
                                blow.damage,
                                charge.charge_hp(data, &targets.catalog),
                            );
                        }
                    } else if bird.is_some() && blow.damage > 0. {
                        // UnitPhoenix.damage always flees. Its owner emits the
                        // sparks and retires the perch without a kill reward.
                        hp.0 = 0.;
                    }
                    wear(if charge.is_some_and(|c| !c.is_grenade()) {
                        explosive_wear(&hp)
                    } else {
                        1
                    });
                    continue;
                }
                // A companion uses a shield body rather than a room prop.
                // Resolve a traced enemy swing through the same defense as a bullet.
                if matches!(blow.effects.periodic, Some(Periodic::Rival))
                    && !targets.props.contains(entity)
                {
                    targets.defenses.absorb(
                        &room,
                        &mut vitals,
                        (entity, contact),
                        health::DirectHit::projectile(blow.damage, blow.kind, blow.effects),
                        blow.impulse / SPEED_UNIT,
                    );
                    continue;
                }
                let source =
                    blow.effects
                        .source(entity, contact, &room, &targets.props.as_readonly());
                let Ok(ContactTargetItem {
                    prop,
                    mut position,
                    low,
                    health: Some(mut health),
                    remains,
                    ..
                }) = targets.props.get_mut(entity)
                else {
                    continue;
                };
                let obj = &room.objects[prop.0];
                let Some((center, size)) =
                    obj.impact_bounds((&position, low), Some(&health), remains.as_deref())
                else {
                    continue;
                };
                let postmortem = !health.alive();
                let effects = blow.effects.for_unit(&room, data);
                let direct = effects.direct();
                if postmortem && !effects.hits_remains(blow.kind) {
                    continue;
                }
                let attack =
                    Attack::new(obj, blow.kind, effects, data, &targets.avoidance.creatures);
                let species = attack.species;
                let spider = species.is_some_and(|s| s.stats.rig == crate::creature::Rig::Msp);
                if !spider && obj.kind != Kind::Mine {
                    wear(if species.is_some_and(|s| s.stats.contact == 10) {
                        3
                    } else {
                        1
                    });
                }
                let mut brain = targets.avoidance.actors.get_mut(entity).ok();
                let Some(mut amount) = attack.strength(health.0, blow.damage, brain.as_deref_mut())
                else {
                    continue;
                };
                let collapsing = brain.as_ref().is_some_and(|brain| brain.collapsing());
                if collapsing && !direct {
                    continue;
                }
                // UnitAlicorn.damage reacts before armor and hit-point loss.
                // Only a weapon can draw a counter. Environmental ticks cannot.
                if !postmortem
                    && let Some(weapon) = effects.weapon
                    && let Some(s) = species
                    && s.stats.rig == crate::creature::Rig::Alicorn
                    && let Some(response) = brain.as_mut().and_then(|b| {
                        b.respond_to_ambush(
                            &room,
                            actor,
                            center,
                            size,
                            weapon == PlayerWeapon::Melee,
                        )
                    })
                {
                    use crate::creature::AmbushResponse;
                    match response {
                        AmbushResponse::Blast => {
                            let feet = center - Vec2::Y * size.y * 0.5;
                            let spec = &data.spells["sp_blast"];
                            // UnitAlicorn sets spellPower to two.
                            commands.trigger(spell::Repulsion::new(
                                feet,
                                s.stats.faction_for(obj),
                                spec,
                                2.,
                            ));
                            if !spec.sound.is_empty() {
                                commands
                                    .write_message(SpatialCue(Cue(spec.sound.clone(), 1.), feet));
                            }
                        }
                        AmbushResponse::Blink(destination) => {
                            if let Some(destination) = destination {
                                position.0 = destination;
                                if out.loot.focus.carried == Some(entity) {
                                    out.loot.focus.drop_carried();
                                }
                                #[cfg(feature = "client")]
                                crate::creature::warp_effects(
                                    &mut commands,
                                    entity,
                                    center,
                                    destination,
                                );
                            }
                            sweep.resolve(0., 0., obj.full_health());
                            continue;
                        }
                    }
                }
                let (status, motion) = targets.training.get_mut(entity).unwrap_or_default();
                if let Some(status) = &status {
                    amount = status.damage_taken(None, amount, blow.kind);
                }
                let mut mount = attack
                    .fixture
                    .and_then(|_| targets.mounts.get_mut(entity).ok());
                let wound = wound.or_else(|| {
                    attack.roll(
                        health.0,
                        (amount, direction),
                        // The collapse owns the live defenses and death timer.
                        // Use the ordinary passive target roll for follow-up hits.
                        brain.as_deref_mut().filter(|_| !collapsing),
                        mount.as_deref_mut(),
                        &vitals,
                    )
                });
                let trap = obj.mechanical_trap();
                if trap && wound.is_some() {
                    if obj.device.is_some() && !obj.enabled {
                        continue;
                    }
                    out.contact(&blow, obj.mat, contact);
                }
                let (armor, amount) = Wound::penetration(wound);
                sweep.resolve(armor, amount, obj.full_health());
                let Some(wound) = wound else { continue };
                // Mechanical traps do not bleed or leave corpses. A dead mine
                // goes through Mine.dropLoot in the hazard step, even unarmed.
                if trap {
                    health.hurt(amount);
                    if obj.kind == Kind::Mine {
                        wear(explosive_wear(&health));
                    }
                    if !health.alive() {
                        if obj.kind == Kind::Snare {
                            hazards::destroy(
                                &mut commands,
                                entity,
                                &mut room.objects[prop.0],
                                center,
                                &mut out.loot.focus,
                            );
                        } else if obj.device.is_some() {
                            out.loot.focus.forget(entity);
                        }
                    }
                    continue;
                }
                let incident = Provocation::new(prop.0, obj, center, source);
                let offender = incident.map(|hit| hit.who);
                let provoked =
                    !postmortem && !collapsing && wound.alerts(effects, offender, brain.as_deref());
                if provoked {
                    if let Some(hit) = incident {
                        commands.trigger(hit);
                    }
                    if effects.credits_player() && room.encounter_boss(prop.0) {
                        out.journey.spotted(None);
                    }
                }
                if !postmortem
                    && wound.before_armor > 0.
                    && CombatNumber::show_damage(blow.kind, amount)
                {
                    targets
                        .avoidance
                        .numbers
                        .write(wound.number(entity, contact, now));
                }
                // Count the hit for penetration and floating numbers only.
                // No reflection, status refresh, second phase or extra XP.
                if collapsing {
                    continue;
                }
                // Unit.damage reflects the final hit, including criticals, at
                // contact time. Internal damage cannot trigger another hit.
                let reflect = if !postmortem
                    && amount > 0.
                    && effects.weapon.is_some()
                    && !room.protects_player()
                {
                    vitals.bonuses.value("relat", 0.)
                } else {
                    0.
                };
                if reflect > 0. {
                    let reflected = amount * reflect;
                    let center = player_center;
                    commands.queue(move |world: &mut World| {
                        if world.resource::<StoryState>().control_locked() {
                            return;
                        }
                        let Some(mut stats) = world.get_mut::<Vitals>(owner) else {
                            return;
                        };
                        if stats.health > 0. {
                            let hit = stats.internal_hit(reflected);
                            hit.report(world, owner, center, now);
                        }
                    });
                }
                let mut status_label = |key| {
                    targets
                        .avoidance
                        .numbers
                        .write(CombatNumber::status(entity, key, center, now));
                };
                // UnitTrain.die restores lethal hits immediately. Control
                // restores other wounds on the next unit tick without
                // removing status effects or issuing a death and XP.
                if obj.kind == Kind::Training {
                    out.contact(&blow, hit_material(obj.mat, amount <= 0.), contact);
                    health.hurt(amount);
                    if !health.alive() {
                        health.0 = obj.full_health();
                    }
                    if amount > 0.
                        && let Some(mut status) = status
                        && let Some(key) = effects.apply_status(&mut status, None, data, false)
                    {
                        status_label(key);
                    }
                    if direct
                        && blow.impulse != Vec2::ZERO
                        && let Some((_, mut velocity, mut spin, rotation, com, inertia)) = motion
                    {
                        let delta =
                            blow.impulse * ((0.8 + fastrand::f32() * 0.4) / obj.mass).min(3.);
                        velocity.0 += delta;
                        spin.0 += boxes::spin_impulse(
                            contact - center,
                            *rotation,
                            com,
                            inertia,
                            delta * obj.mass,
                        );
                    }
                    continue;
                }
                if obj.is_turret() {
                    if amount > 0. {
                        out.contact(&blow, 1, contact);
                    }
                    let (shorted, death) = attack.hit_turret(
                        &mut health,
                        wound,
                        mount.as_deref_mut(),
                        offender,
                        blow.impulse,
                    );
                    if shorted {
                        status_label("gui/kz");
                    }
                    if let Some(death) = death {
                        for sample in death.cause.sounds(None, false) {
                            sound_at(&mut out.loot.spatial, center, sample, 1.);
                        }
                        let obj = &mut room.objects[prop.0];
                        obj.hp = 0.;
                        let feet = center - Vec2::Y * obj.size[1] * 0.5;
                        out.defeat(prop.0, obj, feet, effects);
                        if !obj.severed() {
                            out.journey.enemy_died();
                        }
                        out.loot.rolls.actor(
                            &mut commands,
                            (&room, data),
                            prop.0,
                            feet,
                            &vitals,
                            &mut out.journey,
                        );
                    }
                    continue;
                }
                let warded = brain.as_ref().is_some_and(|b| b.warded());
                if let Some(Periodic::SlimeContact(_)) = effects.periodic {
                    sound_at(
                        &mut out.loot.spatial,
                        contact,
                        crate::creature::SLIME_SIZZLE,
                        1.,
                    );
                } else {
                    out.contact(
                        &blow,
                        hit_material(obj.mat, warded || amount <= 0.),
                        contact,
                    );
                }
                if !postmortem && let Some(brain) = brain.as_mut() {
                    // Some bosses commit the death on a later frame.
                    if amount >= health.0 {
                        brain.killed_by_rival = effects.by_rival();
                    }
                    if brain.defer_collapse(&mut commands, *health, amount, center) {
                        continue;
                    }
                }
                let feet = center - Vec2::Y * size.y * 0.5;
                let pending = remains.as_deref().is_some_and(Remains::reforming);
                let (death, label) = attack.hit_creature(
                    &mut health,
                    wound,
                    remains.map(Mut::into_inner),
                    brain.as_deref_mut(),
                    blow.impulse,
                );
                if spider {
                    wear(explosive_wear(&health));
                }
                #[cfg(feature = "client")]
                out.bursts
                    .write(wound.burst((entity, center, size), (contact, direction), death));
                if provoked
                    && health.alive()
                    && let Some(brain) = brain.as_deref_mut()
                {
                    wound.register_threat(brain, offender, center, direction);
                }
                if let Some(key) = label {
                    status_label(key);
                }
                if let Some(death) = death {
                    for sound in death.cause.sounds(species, postmortem) {
                        sound_at(&mut out.loot.spatial, feet, sound, 1.);
                    }
                    if postmortem {
                        commands.entity(entity).remove::<Remains>();
                        if !pending {
                            continue;
                        }
                    } else if let (Some(species), Some(brain)) = (species, brain.as_deref_mut()) {
                        if death.finish(
                            &mut commands,
                            entity,
                            (center, feet),
                            (obj, species),
                            brain,
                            (data, &targets.catalog),
                        ) {
                            continue;
                        }
                    }
                    // Unit.die sends the unit's foot position to Location.takeXP.
                    // The last hit may have landed anywhere on its body.
                    out.defeat(prop.0, obj, feet, effects);
                }
            }
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled turret data"]
fn detached_hits_follow_the_swiveling_barrel_and_clear_the_disk_corners() {
    let mut gun = LIBRARIES["random_plant"].encounters["turret0"].clone();
    gun.detach_turret();
    let rot = Rotation::radians(0.63);
    gun.set_barrel_angle(-rot.as_radians());
    for id in ["turret0", "turret4", "turret2"] {
        gun.id = id.into();
        let pivot = rot * gun.barrel_pivot();
        for variant in [1, 2, 3, 4, 5, 6, 7, 10] {
            gun.actor.as_mut().unwrap().mount.as_mut().unwrap().variant = Some(variant);
            let shape = gun.hit_shape(gun.size.into());
            let far = pivot + Vec2::X * (75. / TILE);
            let at = shape.contact(Vec2::ZERO, Some(&rot), far, pivot).unwrap();
            assert!((at.x - pivot.x) * TILE > 40., "{id} {variant}");
            assert!(
                shape
                    .horizontal_hit(far, Some(&rot), -1., 0., 40. / TILE)
                    .is_some()
            );
        }
        let above = pivot + vec2(35., 40.) / TILE;
        assert!(stomp::crossed_mount(
            &gun,
            rot,
            above,
            above - Vec2::Y * (60. / TILE),
            6. / TILE
        ));
    }
    let corner = rot * (vec2(-18., -13.) / TILE);
    assert!(
        gun.hit_shape(gun.size.into())
            .contact(Vec2::ZERO, Some(&rot), corner, corner)
            .is_none()
    );
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled turret data"]
fn severed_turret_takes_fire_without_regaining_hostility() {
    let (mut world, mut step, entity, at) = mortal_target();
    let mut obj = LIBRARIES["random_plant"].encounters["turret0"].clone();
    obj.enabled = true;
    obj.actor.as_mut().unwrap().ai = "ally".into();
    obj.power_down_turret();
    assert!(!super::ranged::IncomingShot::targetable(&obj));
    obj.detach_turret();
    assert!(super::ranged::IncomingShot::targetable(&obj));
    assert!(crate::creature::Group::of(&obj).is_none());
    let spec = &world.resource::<CreatureData>().turrets[&obj.id];
    let turret = crate::creature::Turret::mounted(&obj, spec, "", obj.hp);
    world.resource_mut::<Room>().objects[0] = obj;
    world
        .entity_mut(entity)
        .remove::<Brain>()
        .insert((turret, Health(100.)));
    support_hit(&mut world.commands(), entity, at, 50., 2);
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Health>(entity).unwrap().0 < 100.);
    let mount = world.get::<crate::creature::Turret>(entity).unwrap();
    assert!(!mount.in_combat() && !mount.hostility.player());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled turret data"]
fn thrown_ground_turret_wall_hit_reaches_health() {
    let (mut world, mut step, entity, at) = mortal_target();
    let mut obj = LIBRARIES["random_plant"].encounters["turret1"].clone();
    obj.enabled = true;
    obj.actor.as_mut().unwrap().difficulty = 0.;
    let spec = &world.resource::<CreatureData>().turrets["turret1"];
    let turret = crate::creature::Turret::mounted(&obj, spec, "", obj.hp);
    let amount = crate::motor::wall_impact_scale(Vec2::X * 25. * SPEED_UNIT, 25. * SPEED_UNIT)
        .unwrap()
        * spec.damwall
        * 0.5;
    world.resource_mut::<Room>().objects[0] = obj;
    world
        .entity_mut(entity)
        .remove::<Brain>()
        .insert((turret, Health(100.)));
    support_hit(&mut world.commands(), entity, at, amount, 2);
    resolve_hits(&mut world, &mut step);
    assert!(world.get::<Health>(entity).unwrap().0 < 100.);
    support_hit(&mut world.commands(), entity, at, 5000., 6);
    resolve_hits(&mut world, &mut step);
    assert_eq!(
        world.get::<crate::creature::Turret>(entity).unwrap().death,
        Some(crate::creature::Death::Liquid)
    );
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled creature data"]
fn allied_fire_provokes_against_the_shooter_instead_of_the_player() {
    let (mut world, mut step, victim, point) = mortal_target();
    let intro: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let mut ally = intro
        .rooms
        .values()
        .flat_map(|room| &room.objects)
        .find(|o| o.is_turret())
        .unwrap()
        .clone();
    ally.actor.as_mut().unwrap().ai = "ally".into();
    assert!(ally.reprogrammed());
    ally.actor.as_mut().unwrap().generation = 4;
    let source = ally.offender(1);
    world.resource_mut::<Room>().objects.push(ally);
    let shooter = world
        .spawn((Prop(1), Position(point + Vec2::X), Health(20.)))
        .id();
    let mut effects = HitEffects::plain();
    effects.resident_attacker = Some(source);
    for (live, generation) in [(true, 4), (true, 5), (false, 4)] {
        world.get_mut::<Health>(victim).unwrap().0 = 100.;
        world.entity_mut(victim).insert(Brain::default());
        support_impact(
            &mut world.commands(),
            victim,
            point,
            Vec2::NEG_X,
            (10., 100),
            0.,
            effects,
        );
        world.flush();
        // A replacement between launch and impact is alive at the same
        // index. The damage still lands but the replacement did not fire.
        world.resource_mut::<Room>().objects[1]
            .actor
            .as_mut()
            .unwrap()
            .generation = generation;
        if !live {
            world.despawn(shooter);
        }
        world.clear_trackers();
        step.run(&mut world);
        assert!(world.get::<Health>(victim).unwrap().0 < 100.);
        let memory = &world.get::<Brain>(victim).unwrap().hostility;
        assert_eq!(memory.hostile_to(source), live && generation == 4);
        assert!(!memory.hostile_to(Offender::Resident(1, 5)));
        assert!(!memory.player());
        assert!(
            !world
                .query::<Ref<Vitals>>()
                .single(&world)
                .unwrap()
                .is_changed()
        );
    }
}
