//! Floor pickups share a center and orientation with their rigid body.
//! The save, room and pickup logic use the projected bottom as the origin.
use super::*;
mod autotake;
mod physics;
mod pools;
#[cfg(feature = "client")]
pub(super) use pools::detected_metal;
mod shape;
use crate::catalog::Role;
use crate::pip_data::PipData;
use crate::room::{LootOrigin, LootSpec, Quantity, loot_art_name};
pub(super) use physics::{body, finish, finish_free, pit_receipts, prepare, prepare_free};
use pools::{Destination, Search};
pub(super) use shape::Profiles;
use std::collections::BTreeMap;
#[cfg(feature = "client")]
mod save;
#[cfg(feature = "client")]
pub(super) use save::DropSave;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum PickupPolicy {
    Manual,
    Automatic,
    Display,
}

enum PickupAction {
    Take,
    Attract(Vec2),
}

#[derive(Component, Clone)]
pub struct Drop {
    pub kind: GoodKind,
    pub id: String,
    pub variant: u8,
    pub count: u32,
    pub(super) origin: LootOrigin,
    pub(super) prize: bool,
    pub condition: f32,
    condition_mult: f32,
    pub feet: Vec2,
    pub(crate) size: Vec2,
    shape: Option<std::sync::Arc<shape::Profile>>,
    pub(super) mass: f32,
    pub(super) velocity: Vec2,
    pub(crate) rotation: Rotation,
    pub(crate) angular_velocity: f32,
    fall_sound: String,
    wait: f32,
    requests: Vec<PlayerId>,
    // Ejected and reloaded items need clearance against the new terrain.
    ejected: bool,
    policy: PickupPolicy,
    attraction: f32,
    pub(crate) grounded: bool,
    pub(crate) stack: u64,
}

pub(super) type FloorItems<'w, 's> = Query<'w, 's, (Entity, &'static mut Drop)>;

impl Drop {
    /// Called only at the point of no return, immediately before despawning
    /// the old room. Move the owned data once, including the collision hull.
    pub(super) fn retire(&mut self, held: bool) -> Self {
        self.cancel_pickup();
        if held {
            self.angular_velocity = 0.;
            self.grounded = false;
        }
        Self {
            id: std::mem::take(&mut self.id),
            origin: std::mem::take(&mut self.origin),
            shape: self.shape.take(),
            fall_sound: std::mem::take(&mut self.fall_sound),
            requests: Vec::new(),
            ..*self
        }
    }

    pub(super) fn rest_pose(&self) -> boxes::rest::Pose {
        boxes::rest::Pose(Position(self.center()), self.rotation)
    }
}

/// Batch consecutive pickups that need the same components. A newly
/// ejected object must not make every resting collider reattach separately.
/// Keep the authored order for both selection and rendering.
pub(super) fn restore_floor(commands: &mut Commands, floor: Vec<Drop>) {
    if floor.is_empty() {
        return;
    }
    commands.queue(move |world: &mut World| {
        let mut items = floor.into_iter();
        let state = |item: &Drop| (item.stack != 0).then(|| item.in_motion());
        while let Some(first) = items.as_slice().first() {
            let kind = state(first);
            let n = items
                .as_slice()
                .iter()
                .take_while(|d| state(d) == kind)
                .count();
            let batch = items.by_ref().take(n);
            match kind {
                None => {
                    world.spawn_batch(batch);
                }
                Some(true) => {
                    world.spawn_batch(batch.map(|item| (physics::body(&item), item)));
                }
                Some(false) => {
                    world.spawn_batch(
                        batch.map(|item| (physics::body(&item), item.rest_pose(), item)),
                    );
                }
            }
        }
    });
}

// A sprite, glow or other component can move a drop to another ECS archetype.
// Give it one stable insertion order for both picking and drawing.
pub(super) fn stack_drop(
    event: On<Add<Drop>>,
    mut next: Local<u64>,
    data: Option<Res<PipData>>,
    room: Option<Res<Room>>,
    mut profiles: Local<shape::Profiles>,
    mut drops: Query<(&mut Drop, Has<RigidBody>)>,
    mut commands: Commands,
) {
    *next += 1;
    let (mut drop, attached) = drops.get_mut(event.entity).unwrap();
    drop.stack = *next;
    if attached {
        return;
    }
    // Returning floor items already share their compiled profile. New and
    // deserialized items still resolve it on their first visit.
    drop.prepare_body(&mut profiles, data.as_deref(), room.as_deref());
    commands.entity(event.entity).insert(physics::body(&drop));
}

impl LootSpec {
    #[cfg(test)]
    pub(super) fn test_item(id: &str, size: [f32; 2]) -> Self {
        Self {
            origin: LootOrigin::Ordinary,
            kind: GoodKind::Item,
            id: id.into(),
            variant: 0,
            quantity: Quantity::Fixed(1),
            size,
            fall_sound: String::new(),
        }
    }

    pub(super) fn item(data: &PipData, id: &str, count: u32) -> Self {
        Self::try_item(data, id, count).expect("validated floor item")
    }

    pub(super) fn try_item(data: &PipData, id: &str, count: u32) -> Option<Self> {
        Some(Self {
            origin: LootOrigin::Ordinary,
            kind: GoodKind::Item,
            variant: 0,
            id: id.to_owned(),
            size: *data.floor.get(id)?,
            fall_sound: data.entries.get(&GoodKind::Item)?.get(id)?.fall.clone(),
            quantity: Quantity::Fixed(count),
        })
    }
}

impl Drop {
    pub(super) fn prepare_body(
        &mut self,
        profiles: &mut Profiles,
        data: Option<&PipData>,
        room: Option<&Room>,
    ) {
        if self.shape.is_none() {
            self.shape = profiles.bind(self, data);
        }
        self.resolve_mass(data);
        if let Some(room) = room {
            self.place_ejection(room);
        }
    }

    fn resolve_mass(&mut self, data: Option<&PipData>) {
        if self.kind == GoodKind::Weapon
            && let Some(entry) = data.and_then(|d| d.entries.get(&self.kind)?.get(&self.id))
        {
            let mass = entry.weapon_mass_for(self.variant);
            if mass > 0. {
                self.mass = mass;
            }
        }
    }

    pub fn art_name(&self) -> String {
        loot_art_name(&self.id, self.variant)
    }

    // An enemy equips a throwing weapon. On the floor it represents one
    // consumable, which also unlocks the weapon when added to the inventory.
    fn resolve_throwable(&mut self, data: &PipData) {
        if self.kind == GoodKind::Weapon
            && self.variant == 0
            && data.toss.contains_key(&self.id)
            && let Some(item) = data
                .entries
                .get(&GoodKind::Item)
                .and_then(|rows| rows.get(&self.id))
        {
            self.kind = GoodKind::Item;
            self.condition = 1.;
            self.condition_mult = 1.;
            self.fall_sound.clone_from(&item.fall);
        }
    }

    #[cfg(feature = "client")]
    pub(crate) fn translation_key(&self) -> String {
        let group = match self.kind {
            GoodKind::Item => "item",
            GoodKind::Weapon => "weapon",
            GoodKind::Armor => "armor",
        };
        format!("{group}/{}", self.art_name())
    }

    /// Authored rewards and random drops share the same generation rules.
    /// Already owned or saved items bypass fortune and breakage.
    fn reward(
        spec: LootSpec,
        feet: Vec2,
        rng: &mut fastrand::Rng,
        stats: &Vitals,
        data: &PipData,
        multiplier: f32,
        broken: bool,
    ) -> Option<Self> {
        let mut drop = Self::spill(spec, feet, rng).with_fortune(stats)?;
        drop.condition_mult = multiplier;
        drop.resolve_throwable(data);
        if broken {
            if drop.kind != GoodKind::Item {
                drop.condition_mult *= 0.4;
            } else if matches!(drop.id.as_str(), "money" | "bit") {
                drop.count /= 2;
            } else if matches!(
                data.entries[&drop.kind][&drop.id].category.as_str(),
                "a" | "e"
            ) && rng.bool()
            {
                return None;
            }
        }
        (drop.count > 0).then_some(drop)
    }

    fn with_fortune(mut self, stats: &Vitals) -> Option<Self> {
        if self.kind == GoodKind::Item {
            let key = match self.id.as_str() {
                "money" => "capsMult",
                "bit" => "bitsMult",
                _ => return Some(self),
            };
            let difficulty = if stats.difficulty == 4 { 0.5 } else { 1. };
            self.count = (self.count as f32 * stats.bonuses.value(key, 1.) * difficulty) as u32;
        }
        (self.count > 0).then_some(self)
    }

    fn rolled(spec: LootSpec, feet: Vec2, rng: &mut fastrand::Rng) -> Self {
        let (count, condition) = match spec.quantity {
            Quantity::Fixed(k) if spec.kind == GoodKind::Item => (k, 1.),
            // Item.as interprets kol as a condition tier for a single piece
            // of equipment. Accessories ignore the tier when picked up.
            Quantity::Fixed(tier) => {
                let condition = match tier {
                    0 => 0.05 + rng.f32() * 0.15,
                    1 => 0.6 + rng.f32() * 0.25,
                    _ => 1.,
                };
                (1, condition)
            }
            Quantity::Pristine => (1, 1.),
        };
        let mut drop = Self::placed(spec, feet, PickupPolicy::Automatic);
        drop.count = count;
        drop.condition = condition;
        drop
    }

    pub(super) fn spill(spec: LootSpec, feet: Vec2, rng: &mut fastrand::Rng) -> Self {
        let mut drop = Self::rolled(spec, feet, rng);
        drop.ejected = true;
        drop.velocity = vec2(rng.f32() * 10. - 5., 10. - rng.f32() * 5.) * SPEED_UNIT;
        // A sideways kick to the base spins a small object faster.
        drop.angular_velocity = -drop.velocity.x / drop.size.max_element();
        drop.wait = 30. / REFERENCE_HZ;
        drop
    }

    fn placed(spec: LootSpec, feet: Vec2, policy: PickupPolicy) -> Self {
        Self {
            kind: spec.kind,
            id: spec.id,
            variant: spec.variant,
            count: 1,
            prize: matches!(spec.origin, LootOrigin::TrialDelivery),
            origin: spec.origin,
            condition: 1.,
            condition_mult: 1.,
            feet,
            size: spec.size.into(),
            shape: None,
            mass: 0.01, // 500 g per pickup without phis.massa, regardless of count.
            velocity: Vec2::ZERO,
            rotation: Rotation::default(),
            angular_velocity: 0.,
            fall_sound: spec.fall_sound,
            wait: 0.,
            requests: Vec::new(),
            ejected: false,
            policy,
            attraction: 0.,
            grounded: false,
            stack: 0,
        }
    }

    /// Location.createSur places one loose item just above the final
    /// (possibly reflected) table. It never jumps or attracts automatically.
    pub(super) fn on_surface(
        obj: &crate::room::Object,
        procedural: bool,
        base: bool,
        rng: &mut fastrand::Rng,
    ) -> Option<Self> {
        let spec = obj.surface_pickup.as_deref()?;
        if procedural && rng.f32() >= 0.25 {
            return None;
        }
        let feet = Vec2::from(obj.center) + Vec2::Y * (obj.size[1] * 0.5);
        let policy = if base {
            PickupPolicy::Display
        } else {
            PickupPolicy::Manual
        };
        let mut item = Self::placed(spec.clone(), feet, policy);
        item.grounded = true;
        Some(item)
    }

    /// Invent.drop uses the same bounce as container loot but disables
    /// automatic attraction so the item stays where the player put it.
    pub fn discarded(spec: LootSpec, feet: Vec2, rng: &mut fastrand::Rng) -> Self {
        let mut item = Self::spill(spec, feet, rng);
        item.policy = PickupPolicy::Manual;
        item.wait = 0.;
        item
    }

    pub fn radius(&self) -> f32 {
        -self.limits().min.y
    }

    pub(crate) fn center(&self) -> Vec2 {
        self.feet + Vec2::Y * self.radius()
    }

    #[cfg(feature = "client")]
    pub(crate) fn top_offset(&self) -> f32 {
        self.limits().max.y
    }

    pub(super) fn limits(&self) -> Rect {
        self.shape.as_ref().map_or_else(
            || {
                Rect::from_center_size(
                    Vec2::ZERO,
                    crate::physics::rotated_size(self.size, Some(&self.rotation)),
                )
            },
            |s| s.project(self.rotation),
        )
    }

    // The drawing origin can be offset from the collision hull's center.
    fn center_limits(hull: Rect, room: Vec2) -> Rect {
        let min = -hull.min;
        Rect {
            min,
            max: (room - hull.max).max(min),
        }
    }

    fn place_ejection(&mut self, room: &Room) {
        if !std::mem::take(&mut self.ejected) {
            return;
        }
        let (feet, clear) = shape::clear_spawn(room, self.feet, self.limits());
        if !clear {
            // A long weapon can fit down a shaft but not across it. Try
            // its narrow side locally before handing it to the solver.
            let original = self.rotation;
            let turn = std::f32::consts::FRAC_PI_2.copysign(self.angular_velocity);
            for angle in [turn, -turn] {
                self.rotation = Rotation::radians(original.as_radians() + angle);
                if let (at, true) = shape::clear_spawn(room, self.feet, self.limits()) {
                    self.feet = at;
                    return;
                }
            }
            self.rotation = original;
        }
        self.feet = feet;
    }

    pub(crate) fn selectable(&self) -> bool {
        self.policy != PickupPolicy::Display
    }

    pub(super) fn available_for_lift(&self) -> bool {
        self.selectable() && self.attraction == 0. && self.requests.is_empty()
    }

    pub(super) fn requested(&self, player: PlayerId) -> bool {
        self.requests.contains(&player)
    }

    pub(super) fn take(&mut self, player: PlayerId) {
        if !self.requested(player) {
            self.requests.push(player);
        }
        self.wait = 0.;
    }

    // Feet are on the projected bottom. Even after rotation, the whole
    // drawing and its collision hull fit within one width + height of it.
    pub(super) fn near(&self, point: Vec2, reach: f32) -> bool {
        (point - self.feet).abs().max_element() <= reach + self.size.element_sum()
    }

    fn pickup_action(
        &self,
        torso: Vec2,
        time: f32,
        rat: bool,
        manual: bool,
        forced: bool,
    ) -> Option<PickupAction> {
        if !manual && self.policy != PickupPolicy::Automatic {
            return None;
        }
        if forced {
            return Some(PickupAction::Take);
        }
        if rat || self.wait > 0. || (!manual && time < 1. / REFERENCE_HZ) {
            return None;
        }
        let radius = if manual { 250. } else { 50. } / TILE;
        if !self.near(torso, radius) {
            return None;
        }
        let delta = self.pickup_delta(torso);
        let distance = delta.abs().max_element();
        if distance < 20. / TILE {
            return Some(PickupAction::Take);
        }
        ((manual || time >= 20. / REFERENCE_HZ)
            && distance < radius
            && self.attraction < 45. / REFERENCE_HZ)
            .then_some(PickupAction::Attract(delta))
    }

    fn cancel_pickup(&mut self) {
        self.attraction = 0.;
        self.requests.clear();
    }

    pub(super) fn needs_offscreen_step(&self) -> bool {
        self.wait > 0. || self.in_motion()
    }

    pub(super) fn advance_pickup_wait(&mut self, dt: f32) {
        if self.wait > 0. {
            self.wait = (self.wait - dt).max(0.);
        }
    }

    pub(super) fn landing_sound(&self, speed: f32) -> Option<(&str, f32)> {
        (speed > 5. && !self.fall_sound.is_empty()).then_some((&self.fall_sound, speed / 15.))
    }

    pub(super) fn land(&self, speed: f32, sounds: &mut MessageWriter<SpatialCue>) {
        if let Some((key, gain)) = self.landing_sound(speed) {
            sound_at(sounds, self.feet, key, gain);
        }
    }

    pub(super) fn splash(&self, speed: f32, sounds: &mut MessageWriter<SpatialCue>) -> MotionEvent {
        sound_at(sounds, self.feet, "fall_item_water", speed / 10.);
        MotionEvent::Splash {
            position: self.feet,
            width: 0.,
            speed,
            count: 5,
        }
    }

    // The nearest edge can reach the player even when a long item's
    // center cannot rise any further beneath a low ceiling.
    fn pickup_delta(&self, torso: Vec2) -> Vec2 {
        if let Some(shape) = &self.shape {
            let (nearest, _) =
                shape
                    .collider
                    .project_point(self.center(), self.rotation, torso, true);
            return torso - nearest;
        }
        let local = self.rotation.inverse() * (torso - self.center());
        let half = self.size * 0.5;
        self.rotation * (local - local.clamp(-half, half))
    }
}

/// The room owns the loot stream and script callbacks. Each actor receives
/// the result of their own interaction.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct LootContext<'w> {
    pub(super) data: Res<'w, crate::pip_data::PipData>,
    pub(super) rolls: ResMut<'w, LootRolls>,
    pub(super) spatial: MessageWriter<'w, SpatialCue>,
    pub(super) triggers: MessageWriter<'w, Trigger>,
}

impl Journey {
    /// Use the same row scale as the room's locks and encounters. A level-up
    /// cannot reroll the difficulty of an existing expedition.
    pub(crate) fn room_difficulty(&self, room: &Room, data: &PipData) -> f32 {
        self.difficulty_at(room, self.at, data)
    }

    pub(super) fn difficulty_at(
        &self,
        room: &Room,
        key: crate::room::RoomKey,
        data: &PipData,
    ) -> f32 {
        self.runs.get(&room.region).map_or_else(
            || {
                self.region.scaled_level.map_or_else(
                    || data.loot_pools[room.loot_region()].difficulty,
                    |level| level as f32,
                )
            },
            |run| run.room_difficulty(room, key, self.region.difficulty_per_row),
        )
    }

    pub(super) fn loot_limit(&self) -> f32 {
        self.loot_level as f32 + 3.
    }
}

impl LootRolls {
    fn search<'a, 'w, 's>(
        &'a mut self,
        (source, center): (usize, Vec2),
        (difficulty, limit): (f32, f32),
        limits: &'a mut BTreeMap<String, u32>,
        data: &'a PipData,
        stats: &'a Vitals,
        destination: Destination<'a, 'w, 's>,
    ) -> Search<'a, 'w, 's> {
        Search {
            data,
            difficulty,
            limit,
            source,
            rng: &mut self.0,
            center,
            stats,
            destination,
            prize: false,
            broken: false,
            limits,
            generated: 0,
            #[cfg(feature = "client")]
            remark: None,
        }
    }

    pub(crate) fn actor(
        &mut self,
        commands: &mut Commands,
        (room, data): (&Room, &PipData),
        source: usize,
        center: Vec2,
        stats: &Vitals,
        journey: &mut Journey,
    ) {
        self.search(
            (source, center),
            (journey.room_difficulty(room, data), journey.loot_limit()),
            &mut journey.book_drops,
            data,
            stats,
            Destination::Current(commands),
        )
        .actor(room);
    }

    /// Probation.out opens only remaining reward boxes. Read without
    /// consuming them so the same operation can project a save copy.
    pub(super) fn unopened_prizes(
        &mut self,
        room: &Room,
        scale: (f32, f32),
        limits: &mut BTreeMap<String, u32>,
        data: &PipData,
        opener: Opener,
        items: &mut Vec<Drop>,
    ) -> u32 {
        let mut xp = 0;
        for (index, obj) in room.objects.iter().enumerate() {
            if !obj.is_loot_container() || !obj.has_loot() {
                continue;
            }
            let center = obj.center.into();
            if obj.prize {
                xp += obj.opening_xp(center).map_or(0, |xp| xp.amount);
                self.search(
                    (index, center),
                    scale,
                    limits,
                    data,
                    opener.stats,
                    Destination::Previous(items, &mut None),
                )
                .contents(room, opener, obj.contents.clone(), obj.pool);
            } else {
                // Protect the unique delivery, never the rest of a side chest.
                for spec in &obj.contents {
                    if matches!(spec.origin, LootOrigin::TrialDelivery) {
                        items.push(Drop::spill(spec.clone(), center, &mut self.0));
                    }
                }
            }
        }
        xp
    }
}

impl crate::room::Object {
    pub(super) fn opening_xp(&self, center: Vec2) -> Option<Experience> {
        let difficulty = self.challenge();
        (self.pool.is_some() && !self.broken && difficulty > 0 && self.xp > 0).then(|| Experience {
            amount: self.xp * (difficulty + 1),
            center: Some(center),
        })
    }
}

impl Search<'_, '_, '_> {
    fn actor(&mut self, room: &Room) {
        let obj = &room.objects[self.source];
        self.prize = room.trial_goal(self.source);
        for item in &obj.contents {
            self.spawn(item.clone(), 1., None);
        }
        self.prize = false;
        let Some(actor) = &obj.actor else { return };
        self.resident(obj, &self.data.loot_pools[room.loot_region()]);
        if !actor.no_drop
            && let Some(item) = &actor.equipped
        {
            self.spawn(item.clone(), 1., None);
        }
    }

    fn empty(&mut self, room: &mut Room, opener: Opener, breakage: bool) -> bool {
        // Interact.loot counts explicit items even when breaking the
        // container subsequently destroys a stack of ammunition.
        let obj = &mut room.objects[self.source];
        self.broken = breakage && obj.broken;
        if let Destination::Current(commands) = &mut self.destination
            && let Some(xp) = obj.opening_xp(self.center)
        {
            commands.write_message(xp);
        }
        let (contents, pool) = obj.take_loot();
        let empty = contents.is_empty() && obj.kind == Kind::Container;
        self.contents(room, opener, contents, pool);
        empty && self.generated == 0
    }

    fn contents(
        &mut self,
        room: &Room,
        opener: Opener,
        contents: Vec<LootSpec>,
        pool: Option<crate::room::ContainerPool>,
    ) {
        let obj = &room.objects[self.source];
        self.prize = obj.prize || room.trial_goal(self.source);
        for spec in contents {
            self.spawn(spec, 1., None);
        }
        self.prize = obj.prize;
        if let Some(pool) = pool {
            self.open(
                pool,
                &self.data.loot_pools[room.loot_region()],
                obj.challenge(),
                opener,
            );
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Opener<'a> {
    pub stats: &'a Vitals,
    pub bag: &'a Inventory,
    pub catalog: &'a Catalog,
}

pub(super) fn empty(
    room: &mut Room,
    index: usize,
    center: Vec2,
    commands: &mut Commands,
    opener: Opener,
    (tick, focus): (&mut LootContext, &mut Focus),
    journey: &mut Journey,
) {
    if !room.objects[index].has_loot() {
        return;
    }
    if room.objects[index].kind == Kind::Terminal {
        focus.can_use = false;
    }
    let mut search = tick.rolls.search(
        (index, center),
        (
            journey.room_difficulty(room, &tick.data),
            journey.loot_limit(),
        ),
        &mut journey.book_drops,
        &tick.data,
        opener.stats,
        Destination::Current(commands),
    );
    if search.empty(room, opener, true) {
        focus.notify("info/itsEmpty");
    }
    #[cfg(feature = "client")]
    if let Some(line) = search.remark {
        focus.remark.get_or_insert(line);
    }
}

/// Resolve only the defeated resident or broken container in the old room.
/// An ambush also belongs to that room, so its source index stays local.
pub(super) fn offscreen_loot(
    room: &mut Room,
    index: usize,
    center: Vec2,
    scale: (f32, f32),
    limits: &mut BTreeMap<String, u32>,
    rolls: &mut LootRolls,
    data: &PipData,
    opener: Opener,
    floor: &mut Vec<Drop>,
) -> Option<Ambush> {
    let obj = &room.objects[index];
    let container = obj.kind == Kind::Container;
    if container && !obj.has_loot() {
        return None;
    }
    let start = floor.len();
    let mut ambush = None;
    let mut search = rolls.search(
        (index, center),
        scale,
        limits,
        data,
        opener.stats,
        Destination::Previous(floor, &mut ambush),
    );
    if container {
        search.empty(room, opener, true);
    } else if obj.kind == Kind::Creature || obj.is_turret() {
        search.actor(room);
    }
    let source = &room.objects[index];
    let mut profiles = shape::Profiles::default();
    for drop in &mut floor[start..] {
        // The shell of a broken container can support the items it released.
        if source.has_body() && container {
            drop.feet.y += source.size[1] * 0.5;
        }
        drop.prepare_body(&mut profiles, Some(data), Some(room));
        drop.settle_offscreen(room);
    }
    ambush
}

impl Drop {
    fn settle_offscreen(&mut self, room: &Room) {
        // Loot.as suppresses impact sound for items created in an inactive
        // location. Never replay the ejection on the player's next visit.
        self.fall_sound.clear();
        self.velocity = Vec2::ZERO;
        self.angular_velocity = 0.;
        self.wait = 0.;
        #[cfg(feature = "client")]
        if let Some(y) = boxes::pickup_support(room, self.feet, self.limits().size()) {
            self.feet.y = y;
            self.grounded = true;
        }
        #[cfg(not(feature = "client"))]
        let _ = room;
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled container tables"]
fn offscreen_loot_spends_a_broken_container_and_keeps_its_ambush_local() {
    let (catalog, pip) = crate::content::inventory_tables();
    let region = crate::content::test_land("surf");
    let mut room = crate::creature::tests::arena();
    room.region = "surf".into();
    let mut source = region
        .rooms
        .values()
        .flat_map(|r| &r.objects)
        .find(|obj| obj.kind == Kind::Container)
        .unwrap()
        .clone();
    source.body = false;
    source.broken = true;
    source.contents = vec![LootSpec {
        origin: Default::default(),
        kind: GoodKind::Item,
        id: "money".into(),
        variant: 0,
        size: pip.pickup_sizes["money"],
        quantity: Quantity::Fixed(8),
        fall_sound: pip.entries[&GoodKind::Item]["money"].fall.clone(),
    }];
    source.pool = Some(crate::room::ContainerPool::Bloat);
    room.objects.push(source);
    let opener = Opener {
        stats: &Vitals::new(pip.physiology),
        bag: &Inventory::default(),
        catalog,
    };
    let mut rolls = LootRolls(fastrand::Rng::with_seed(10));
    let mut limits = BTreeMap::new();
    let mut floor = Vec::new();
    let mut release = || {
        offscreen_loot(
            &mut room,
            0,
            vec2(2.5, 3.),
            (3., 3.),
            &mut limits,
            &mut rolls,
            pip,
            opener,
            &mut floor,
        )
    };
    let request = release().unwrap();
    assert_eq!((request.id, request.source, request.count), ("bloat", 0, 1));
    assert!(release().is_none());
    assert_eq!(floor.len(), 1);
    let item = &floor[0];
    assert_eq!((item.id.as_str(), item.count), ("money", 4));
    assert!(item.grounded && item.fall_sound.is_empty());

    // A second container goes over a real cliff. No floor entity or local
    // ambush is emitted, even if the same slot is checked again.
    use bevy::ecs::system::RunSystemOnce;
    room.objects[0].broken = false;
    room.objects[0].pool = Some(crate::room::ContainerPool::Bloat);
    room.objects[0].contents = vec![LootSpec::item(pip, "potHP", 2)];
    room.objects[0].opened = false;
    room.objects[0].lock.level = 4;
    room.objects[0].lock.initial = 4;
    room.objects[0].trap = Some(crate::room::Trap::mine(2));
    room.objects[0].interactive = false;
    let feet = vec2(4.5, 1.);
    let mut world = World::new();
    world.init_resource::<Messages<Trigger>>();
    world.init_resource::<Messages<ItemTaken>>();
    world
        .run_system_once(move |mut receipts: Receipts| {
            let mut bag = Inventory::default();
            let stats = Vitals::new(pip.physiology);
            let mut collector = Collector {
                owner: PlayerId::HOST,
                rolls: &mut rolls,
                data: pip,
                catalog,
                stats: &stats,
                feet,
            };
            for _ in 0..2 {
                receipts.lose_object(
                    &mut room,
                    0,
                    (3., 3.),
                    &mut limits,
                    &mut collector,
                    (&mut bag, &mut Focus::default()),
                );
            }
            assert_eq!(
                bag.quantity(catalog.find(GoodKind::Item, "potHP", 0).unwrap()),
                2
            );
            let recovered = &room.objects[0];
            assert!(recovered.opened && !recovered.has_loot());
            assert!(!recovered.broken && !recovered.interactive);
            assert_eq!(recovered.lock.level, 0);
            let trap = recovered.trap.unwrap();
            assert!(!trap.active());
        })
        .unwrap();
    let mut taken = world.resource_mut::<Messages<ItemTaken>>();
    assert_eq!(taken.len(), 1);
    let pickup = taken.drain().next().unwrap();
    assert_eq!((pickup.feet, pickup.count), (Some(feet), 2));
}

#[test]
#[ignore = "requires the compiled fortune perk"]
fn fortune_only_multiplies_new_currency() {
    let data = &crate::content::PIP;
    let mut stats = Vitals::new(data.physiology);
    stats.progress.perks.insert("fortune".into(), 1);
    stats.recalculate(data);
    let mut rng = fastrand::Rng::with_seed(1);
    for (id, count) in [("money", 10), ("bit", 7)] {
        let spec = LootSpec {
            origin: Default::default(),
            kind: GoodKind::Item,
            id: id.into(),
            variant: 0,
            quantity: Quantity::Fixed(5),
            fall_sound: String::new(),
            size: [1., 1.],
        };
        let drop =
            Drop::reward(spec.clone(), Vec2::ZERO, &mut rng, &stats, data, 1., false).unwrap();
        assert_eq!(drop.count, count);
        assert_eq!(Drop::discarded(spec, Vec2::ZERO, &mut rng).count, 5);
    }
}

#[cfg(test)]
fn receive_weapon(
    tables: (&Catalog, &PipData),
    recipient: (&Vitals, &mut Inventory),
    id: crate::catalog::Id,
    source: Acquisition,
) -> Focus {
    let mut focus = Focus::default();
    ItemTaken {
        owner: PlayerId::HOST,
        id,
        count: 1,
        feet: None,
    }
    .acquire(tables, recipient, default(), &mut focus, source)
    .unwrap();
    focus
}

#[test]
#[ignore = "requires the compiled weapon and skill tables"]
fn duplicate_repairs_follow_skill_and_salvage_uses_the_incoming_copy() {
    let (catalog, data) = crate::content::inventory_tables();
    let weapon = catalog.find(GoodKind::Weapon, "railway", 0).unwrap();
    let frag = catalog.find(GoodKind::Item, "frag", 0).unwrap();
    let mut stats = Vitals::new(data.physiology);
    for (skill, expected) in [(0, 220), (10, 260), (20, 300)] {
        stats.progress.skills.insert("repair".into(), skill);
        for (old, incoming, perk) in [(0.5, 0.25, 0), (0.25, 0.5, 1)] {
            stats.progress.perks.insert("sparepart".into(), perk);
            stats.recalculate(data);
            let mut bag = Inventory::default();
            bag.take_drop(catalog, weapon, 1, old, default(), default())
                .unwrap();
            receive_weapon(
                (catalog, data),
                (&stats, &mut bag),
                weapon,
                Acquisition::Drop {
                    condition: incoming,
                    reveal_hidden: false,
                    rolls: &mut LootRolls::default(),
                },
            );
            assert_eq!(
                bag.repair_condition(catalog, data, weapon),
                Some((expected, 400))
            );
            assert_eq!(bag.quantity(frag), u32::from(perk));
        }
    }
}

#[test]
#[ignore = "requires the compiled weapon and skill tables"]
fn duplicate_salvage_follows_the_copied_trial_loot_stream() {
    let (catalog, data) = crate::content::inventory_tables();
    let mut stats = Vitals::new(data.physiology);
    stats.progress.perks.insert("sparepart".into(), 1);
    stats.recalculate(data);
    // The tool chest in the tech trial can roll a worn knife. A spare
    // yields one part half the time, with no ammunition roll involved.
    let id = catalog.find(GoodKind::Weapon, "knife", 0).unwrap();
    let frag = catalog.find(GoodKind::Item, "frag", 0).unwrap();
    let settle = |rolls: &mut LootRolls| {
        let mut bag = Inventory::default();
        bag.take(catalog, id, default()).unwrap();
        receive_weapon(
            (catalog, data),
            (&stats, &mut bag),
            id,
            Acquisition::Drop {
                condition: 0.7,
                reveal_hidden: false,
                rolls,
            },
        );
        bag.quantity(frag)
    };
    let mut live = LootRolls(fastrand::Rng::with_seed(17));
    let mut copy = LootRolls(live.0.clone());
    let saved = settle(&mut copy);
    assert_ne!(live.0.get_seed(), copy.0.get_seed());
    assert_eq!(saved, settle(&mut live));
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires compiled weapon variants and ammunition"]
fn purchases_and_gifts_keep_hidden_gear_until_manual_pickup() {
    let (catalog, data) = crate::content::inventory_tables();
    let [base, upgrade] = [0, 1].map(|v| catalog.find(GoodKind::Weapon, "pp127mm", v).unwrap());
    let ammo = catalog.find(GoodKind::Item, "p127", 0).unwrap();
    let stats = Vitals::new(data.physiology);
    let tables = (catalog, data);
    let mut bag = Inventory::default();
    let focus = receive_weapon(
        tables,
        (&stats, &mut bag),
        base,
        Acquisition::Purchase(0.6345),
    );
    assert_eq!(bag.durability(base), Some(888. / 1400.));
    assert!(bag.selected().is_none() && focus.notices.is_empty());
    bag.set_hidden(catalog, base, true).unwrap();
    let focus = receive_weapon(tables, (&stats, &mut bag), upgrade, Acquisition::Gift);
    assert!(bag.hidden(upgrade));
    assert_eq!(bag.durability(base), None);
    assert_eq!(bag.quantity(ammo), 0);
    let notices: Vec<&str> = focus.notices.iter().map(|n| n.key.as_ref()).collect();
    assert_eq!(notices, ["info/takeWeapon", "info/repairWeapon"]);
    receive_weapon(
        tables,
        (&stats, &mut bag),
        base,
        Acquisition::Drop {
            condition: 0.5,
            reveal_hidden: true,
            rolls: &mut LootRolls::default(),
        },
    );
    assert_eq!(bag.owned_variant(base), Some(upgrade));
    assert!(!bag.hidden(upgrade) && bag.quantity(ammo) > 0);
}

/// Invent.take varies feedback, ammunition and selection by source. Equipment
/// always uses the incoming model's HP and the retained model's repair rate.
pub(crate) enum Acquisition<'a> {
    Drop {
        condition: f32,
        reveal_hidden: bool,
        rolls: &'a mut LootRolls,
    },
    Gift,
    Reward,
    #[cfg(feature = "client")]
    Purchase(f32),
}

impl Acquisition<'_> {
    // Trial saves settle a copy of the drop stream, including salvage.
    fn salvage_roll(&mut self) -> f32 {
        match self {
            Self::Drop { rolls, .. } => rolls.0.f32(),
            _ => fastrand::f32(),
        }
    }
}

impl Focus {
    fn stack_notice(&mut self, item: crate::catalog::Id, count: u32, category: &str) {
        let (message, value) = match category {
            "money" => return self.reward("info/takeStack", "pip/currency".into(), count),
            "a" => ("info/takeAmmo", Some(count)),
            "med" => ("info/takeMed", None),
            "book" => ("info/takeBook", None),
            "scheme" | "instr" | "art" | "impl" => ("info/take", None),
            _ if count > 1 => ("info/takeStack", Some(count)),
            _ => ("info/take", None),
        };
        let line = self.notify(message);
        line.item = Some(item);
        line.value = value;
    }
}

#[cfg(feature = "client")]
#[test]
fn pickup_notices_keep_counts_separate_from_highlighted_names() {
    let catalog = Catalog::fixture(&[("frag", Role::Stack), ("money", Role::Stack)]);
    let [item, money] = ["frag", "money"].map(|name| catalog.grant_id(name).unwrap());
    let mut focus = Focus::default();
    focus.stack_notice(item, 1, "compw");
    focus.stack_notice(item, 3, "compw");
    focus.stack_notice(money, 1, "money");
    let [single, stack, caps] = focus.notices.make_contiguous() else {
        panic!("expected one notice per pickup");
    };
    assert_eq!(single.key, "info/take");
    assert_eq!(stack.key, "info/takeStack");
    assert_eq!((stack.item, stack.value), (Some(item), Some(3)));
    assert_eq!(caps.key, stack.key);
    assert_eq!(caps.name.as_deref(), Some("pip/currency"));
    assert_eq!((caps.item, caps.value), (None, Some(1)));
}

impl ItemTaken {
    pub(crate) fn acquire(
        &self,
        (catalog, data): (&Catalog, &PipData),
        (stats, bag): (&Vitals, &mut Inventory),
        now: std::time::Duration,
        focus: &mut Focus,
        mut source: Acquisition,
    ) -> Result<(), crate::inventory::Refused> {
        let (condition, action_blocked) = match source {
            Acquisition::Drop { condition, .. } => (condition, false),
            Acquisition::Gift | Acquisition::Reward => (1., false),
            #[cfg(feature = "client")]
            Acquisition::Purchase(condition) => (condition, true),
        };
        let def = catalog.get(self.id);
        let gear = def.role.kind() != GoodKind::Item;
        let previous = if gear {
            bag.owned_variant(self.id)
        } else {
            None
        };
        bag.take_drop(
            catalog,
            self.id,
            self.count,
            condition,
            now,
            SelectionRules { action_blocked },
        )?;
        let entry = data.entry(def);
        if gear && previous.is_none() {
            bag.merge_condition(catalog, data, self.id, condition, None);
        }
        if def.role == Role::Equipment {
            let owned = bag.owned_variant(self.id).expect("accepted weapon");
            if let Acquisition::Drop {
                rolls,
                reveal_hidden,
                ..
            } = &mut source
            {
                if entry.charge_ticks == 0
                    && let Some(ammo) = catalog.find(GoodKind::Item, &entry.ammo, 0)
                {
                    let count = data.entry(catalog.get(ammo)).pickup_count;
                    if count > 0 {
                        bag.add_stack(ammo, rolls.0.u32(1..=count));
                    }
                }
                if *reveal_hidden && bag.hidden(owned) {
                    bag.set_hidden(catalog, owned, false)
                        .expect("accepted weapon");
                }
            }
            // Announce a new variant before reporting the repaired copy.
            if previous != Some(owned)
                && matches!(source, Acquisition::Drop { .. } | Acquisition::Gift)
            {
                let line = focus.notify("info/takeWeapon");
                line.item = Some(self.id);
                line.value = Some((condition * 100.).round() as u32);
            }
            if previous.is_some() {
                self.repair_duplicate(
                    (catalog, data),
                    (stats, bag),
                    owned,
                    condition,
                    focus,
                    &mut source,
                );
            }
        }
        match source {
            Acquisition::Reward => {
                let key = if self.count == 1 {
                    "info/reward2"
                } else {
                    "info/reward"
                };
                let line = focus.notify(key);
                line.item = Some(self.id);
                line.value = Some(self.count);
            }
            #[cfg(feature = "client")]
            Acquisition::Purchase(_) => {
                if matches!(entry.category.as_str(), "scheme" | "book") {
                    focus.stack_notice(self.id, self.count, &entry.category);
                }
            }
            Acquisition::Drop { .. } | Acquisition::Gift => {
                if !gear && def.role != Role::SpellItem {
                    focus.stack_notice(self.id, self.count, &entry.category);
                }
            }
        }
        Ok(())
    }

    fn repair_duplicate(
        &self,
        (catalog, data): (&Catalog, &PipData),
        (stats, bag): (&Vitals, &mut Inventory),
        owned: crate::catalog::Id,
        condition: f32,
        focus: &mut Focus,
        source: &mut Acquisition,
    ) {
        let entry = data.entry(catalog.get(owned));
        if entry.category == "w6" {
            return;
        }
        let relative = bag.merge_condition(
            catalog,
            data,
            self.id,
            condition,
            Some(stats.parameter("repairMult")),
        );
        if stats.bonuses.value("barahlo", 0.) > 0. && entry.repair_eff > 0. {
            let parts = (relative / entry.repair_eff).max(0.5);
            if parts >= 1. || source.salvage_roll() <= parts {
                let frag = catalog.find(GoodKind::Item, "frag", 0).unwrap();
                let count = parts.round() as u32;
                bag.add_stack(frag, count);
                focus.stack_notice(frag, count, &data.entry(catalog.get(frag)).category);
            }
        }
        let hp = bag.durability(owned).expect("owned equipment");
        let line = focus.notify("info/repairWeapon");
        line.item = Some(owned);
        line.value = Some((hp * 100.).round() as u32);
    }
}

/// A recovered item follows the normal acquisition path. Only the player
/// receives the notification. A remote room index never enters local events.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Receipts<'w> {
    time: Option<Res<'w, Time<Real>>>,
    pub(super) triggers: ResMut<'w, Messages<Trigger>>,
    taken: MessageWriter<'w, ItemTaken>,
}

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct Recipient {
    pub id: &'static PlayerId,
    pub actor: &'static Player,
    pub bag: &'static mut Inventory,
    pub stats: &'static Vitals,
    pub focus: &'static mut Focus,
    controls: &'static Controls,
}

pub(super) type Recipients<'w, 's> = Query<'w, 's, Recipient>;

impl RecipientItem<'_, '_> {
    fn accepts(
        &self,
        drop: &Drop,
        id: crate::catalog::Id,
        data: &PipData,
        catalog: &Catalog,
        updated: Option<&[f32; 5]>,
    ) -> bool {
        let entry = data.entry(catalog.get(id));
        let known = self.bag.owned_variant(id).is_some();
        !(known && self.stats.progress.rules.limited_weight && self.bag.hidden(id))
            && self.stats.can_collect(entry, drop.count, known, updated)
            && autotake::accepts(
                &self.controls.pickups,
                entry,
                known,
                &self.bag,
                catalog,
                data,
            )
    }
}

/// A pit pays out once. In a scheduled room no player is physically nearby.
pub(super) fn recover_at<'a>(
    players: &'a mut Recipients,
    location: Option<(&Room, Vec2)>,
    requested: impl Fn(PlayerId) -> bool,
    (rolls, data, catalog): (&'a mut LootRolls, &'a PipData, &'a Catalog),
) -> (Collector<'a>, (&'a mut Inventory, &'a mut Focus)) {
    let player = players
        .iter_mut()
        .min_by_key(|p| {
            let distance = location.map_or(0., |(room, point)| {
                let torso = p.actor.center(room);
                torso.distance_squared(point)
            });
            (
                p.stats.health <= 0.,
                !requested(*p.id),
                bevy::math::FloatOrd(distance),
                *p.id,
            )
        })
        .expect("a running room has a player");
    (
        Collector {
            owner: *player.id,
            rolls,
            data,
            catalog,
            stats: player.stats,
            feet: player.actor.feet,
        },
        (player.bag.into_inner(), player.focus.into_inner()),
    )
}

/// One recipient and one random stream for a batch of drops. Borrow the
/// inventory mutably only for a delivery, never for an attraction check.
pub(super) struct Collector<'a> {
    pub owner: PlayerId,
    pub rolls: &'a mut LootRolls,
    pub data: &'a PipData,
    pub catalog: &'a Catalog,
    pub stats: &'a Vitals,
    pub feet: Vec2,
}

impl Drop {
    pub(super) fn item(&self, catalog: &Catalog) -> crate::catalog::Id {
        catalog
            .find(self.kind, &self.id, self.variant)
            .expect("validated room loot")
    }
}

impl Collector<'_> {
    pub(super) fn credit(
        &mut self,
        drop: &Drop,
        id: crate::catalog::Id,
        bag: &mut Inventory,
        now: std::time::Duration,
        focus: &mut Focus,
        reveal_hidden: bool,
    ) -> Result<ItemTaken, crate::inventory::Refused> {
        // An accessory starts intact, but breaking its container still matters.
        let condition = if self.catalog.get(id).role == Role::Accessory {
            drop.condition_mult
        } else {
            drop.condition * drop.condition_mult
        };
        let pickup = ItemTaken {
            owner: self.owner,
            id,
            count: drop.count,
            feet: Some(self.feet),
        };
        pickup.acquire(
            (self.catalog, self.data),
            (self.stats, bag),
            now,
            focus,
            Acquisition::Drop {
                condition,
                reveal_hidden,
                rolls: self.rolls,
            },
        )?;
        Ok(pickup)
    }
}

impl Receipts<'_> {
    pub(super) fn lose_object(
        &mut self,
        room: &mut Room,
        index: usize,
        scale: (f32, f32),
        limits: &mut BTreeMap<String, u32>,
        collector: &mut Collector,
        (bag, focus): (&mut Inventory, &mut Focus),
    ) {
        let source = &room.objects[index];
        if source.is_loot_container() {
            // A falling chest spends its loot, but triggers no ambush or lock event.
            let mut contents = Vec::new();
            let mut ambush = None;
            if source.has_loot() {
                collector
                    .rolls
                    .search(
                        (index, source.center.into()),
                        scale,
                        limits,
                        collector.data,
                        collector.stats,
                        Destination::Previous(&mut contents, &mut ambush),
                    )
                    .empty(
                        room,
                        Opener {
                            stats: collector.stats,
                            bag,
                            catalog: collector.catalog,
                        },
                        false,
                    );
            }
            let source = &mut room.objects[index];
            source.opened = true;
            source.clear_security();
            for drop in contents {
                self.recover_drop(&drop, collector, (bag, focus));
            }
        }
        room.objects[index].fall_in_pit();
    }

    /// A real pit immediately delivers its contents, independent of how the
    /// item was placed, carrying limits, or the automatic-pickup settings.
    pub(super) fn recover_drop(
        &mut self,
        drop: &Drop,
        collector: &mut Collector,
        recipient: (&mut Inventory, &mut Focus),
    ) {
        let id = drop.item(collector.catalog);
        self.receive(drop, collector, recipient, id, false);
    }

    fn receive(
        &mut self,
        drop: &Drop,
        collector: &mut Collector,
        (bag, focus): (&mut Inventory, &mut Focus),
        id: crate::catalog::Id,
        reveal_hidden: bool,
    ) -> bool {
        let now = self
            .time
            .as_deref()
            .map_or(std::time::Duration::ZERO, |time| time.elapsed());
        let pickup = match collector.credit(drop, id, bag, now, focus, reveal_hidden) {
            Ok(pickup) => pickup,
            Err(reason) => {
                eprintln!("Could not pick up {}: {reason:?}", drop.art_name());
                return false;
            }
        };
        // Ownership can predate the pickup (e.g. equipment grants). The
        // land's take script records its own first successful acquisition.
        if drop.kind != GoodKind::Armor {
            self.triggers
                .write(Trigger::Take(drop.id.clone(), collector.owner));
        }
        if let LootOrigin::Limited(limit) = &drop.origin {
            self.triggers.write(Trigger::LimitPicked(limit.clone()));
        }
        self.taken.write(pickup);
        true
    }
}
pub(super) fn collect(
    mut commands: Commands,
    (room, journey): (Res<Room>, Res<Journey>),
    (data, mut rolls, mut receipts): (Res<PipData>, ResMut<LootRolls>, Receipts),
    mut drops: Query<(Entity, &mut Drop)>,
    catalog: Res<Catalog>,
    time: Res<Time<Fixed>>,
    mut players: Recipients,
) {
    let dt = time.delta_secs();
    for mut p in &mut players {
        if p.actor.grounded_jump_pressed
            && !room.base
            && let Some((id, count)) = p.stats.lose_supplies(5., &mut p.bag)
        {
            let spec = LootSpec::item(&data, &data.entry(catalog.get(id)).id, count);
            commands.spawn(Drop::discarded(spec, p.actor.center(&room), &mut rolls.0));
            let line = p.focus.notify("info/itemLose");
            line.item = Some(id);
            line.value = Some(count);
        }
    }
    if drops.is_empty() {
        return;
    }
    let sweep = journey.sweeping_prizes(&room, &players);
    let settling = journey.travel.is_some() && room.cleared_trial();
    // Sample reach once per participant; keep each updated load alongside
    // the live bag so later drops in this step include any supplied ammo.
    let mut party = players
        .iter_mut()
        .map(|p| {
            let center = p.actor.center(&room);
            (p, center, None)
        })
        .collect::<smallvec::SmallVec<[_; 2]>>();
    for (entity, mut drop) in &mut drops {
        // Displays and manually discarded items have no automatic pickup clock.
        if drop.policy != PickupPolicy::Automatic && drop.requests.is_empty() {
            continue;
        }
        drop.advance_pickup_wait(dt);
        // Resolve before moving or consuming the item. ECS iteration order must
        // never decide between two eligible players, even during attraction.
        let holder = party.iter().find_map(|(p, ..)| {
            (p.stats.health > 0. && p.focus.carried == Some(entity)).then_some(*p.id)
        });
        let winner = party
            .iter_mut()
            .filter_map(|(p, torso, mass)| {
                let owner = *p.id;
                if p.stats.health <= 0. || holder.is_some_and(|id| id != owner) {
                    return None;
                }
                let manual = drop.requested(owner);
                let action = drop.pickup_action(
                    *torso,
                    p.focus.pickup_time,
                    p.actor.rat_form(),
                    manual,
                    sweep && !drop.prize,
                )?;
                // Defer one-time scripts until the destination story clock exists.
                if settling && drop.prize
                    || (journey.travel.is_some() || p.stats.emergency())
                        && journey.region.on_take.contains_key(&drop.id)
                {
                    return None;
                }
                let id = drop.item(&catalog);
                if !manual && !p.accepts(&drop, id, &data, &catalog, mass.as_ref()) {
                    return None;
                }
                let attract = matches!(action, PickupAction::Attract(_));
                let distance = bevy::math::FloatOrd(torso.distance_squared(drop.center()));
                Some(((!manual, attract, distance, owner), p, mass, id, action))
            })
            .min_by_key(|(priority, ..)| *priority);
        let Some(((auto, .., owner), p, mass, id, action)) = winner else {
            if !drop.requests.is_empty() || drop.attraction > 0. {
                drop.cancel_pickup();
            }
            continue;
        };
        if let PickupAction::Attract(delta) = action {
            for (p, ..) in &mut party {
                if p.focus.carried == Some(entity) {
                    p.focus.forget(entity);
                }
            }
            drop.grounded = false;
            drop.attraction += dt;
            drop.velocity = delta * ((1. - 0.8_f32.powf(dt * REFERENCE_HZ)) / dt);
            continue;
        }
        let mut collector = Collector {
            owner,
            rolls: &mut rolls,
            data: &data,
            catalog: &catalog,
            stats: p.stats,
            feet: p.actor.feet,
        };
        if !receipts.receive(
            &drop,
            &mut collector,
            (&mut p.bag, &mut p.focus),
            id,
            !auto && p.stats.progress.rules.limited_weight,
        ) {
            drop.policy = PickupPolicy::Manual;
            drop.cancel_pickup();
            continue;
        }
        if p.stats.progress.rules.limited_weight {
            *mass = Some(p.bag.mass(&catalog, &data));
        }
        for (p, ..) in &mut party {
            p.focus.forget(entity);
        }
        commands.entity(entity).despawn();
    }
}

#[cfg(test)]
fn pickup_world(journey: Journey, room: Room) -> World {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut world = World::new();
    world.insert_resource(journey);
    world.insert_resource(room);
    world.insert_resource(catalog);
    world.insert_resource(data);
    world.init_resource::<LootRolls>();
    let mut time = Time::<Fixed>::from_hz(f64::from(crate::SIMULATION_HZ));
    time.advance_by(time.timestep());
    world.insert_resource(time);
    world.init_resource::<Messages<Trigger>>();
    world.init_resource::<Messages<ItemTaken>>();
    world
}

#[test]
#[ignore = "requires compiled inventory"]
fn a_pickup_has_one_recipient_by_request_then_reach_then_distance_then_id() {
    use bevy::ecs::system::RunSystemOnce;
    let room = Room::test_grid(8, 5);
    let y = room.player.height * 0.5 - 0.125;
    let mut world = pickup_world(Journey::default(), room);
    let potion = world
        .resource::<Catalog>()
        .find(GoodKind::Item, "potHP", 0)
        .unwrap();
    let physiology = world.resource::<PipData>().physiology;
    let [guest, host] = [(PlayerId(1), 0.25), (PlayerId::HOST, 0.)].map(|(id, x)| {
        world
            .spawn((
                id,
                Player::new(vec2(x, 0.)),
                Vitals::new(physiology),
                Inventory::default(),
                Focus {
                    pickup_time: 1.,
                    ..default()
                },
            ))
            .id()
    });
    world.entity_mut(guest).insert(crate::RemotePlayer);
    for (x, request, downed, recipient) in [
        (0., true, false, PlayerId(1)),
        (0.25, false, false, PlayerId(1)),
        (0.125, false, false, PlayerId::HOST),
        (0., true, true, PlayerId::HOST),
    ] {
        let mut drop = Drop::placed(
            LootSpec::test_item("potHP", [0.25, 0.25]),
            vec2(x, y),
            PickupPolicy::Automatic,
        );
        if request {
            drop.take(PlayerId(1));
        }
        let item = world.spawn(drop).id();
        if downed {
            // Damage can land after interaction, before this step's pickup.
            world.get_mut::<Vitals>(guest).unwrap().health = 0.;
            world.get_mut::<Focus>(guest).unwrap().carried = Some(item);
        }
        world.run_system_once(collect).unwrap();
        assert!(world.get::<Drop>(item).is_none());
        let mut taken = world.resource_mut::<Messages<ItemTaken>>();
        assert_eq!(taken.len(), 1);
        assert_eq!(taken.drain().next().unwrap().owner, recipient);
    }
    assert_eq!(world.get::<Inventory>(host).unwrap().quantity(potion), 2);
    assert_eq!(world.get::<Inventory>(guest).unwrap().quantity(potion), 2);

    world.get_mut::<Vitals>(guest).unwrap().health = 1.;
    // The closer player's filter only opts that player out.
    use crate::options::PickupRule::{MedAll, StuffAll};
    for rule in [MedAll, StuffAll] {
        world
            .get_mut::<Controls>(host)
            .unwrap()
            .pickups
            .toggle(rule);
    }
    world.spawn(Drop::placed(
        LootSpec::test_item("potHP", [0.25, 0.25]),
        vec2(0., y),
        PickupPolicy::Automatic,
    ));
    world.run_system_once(collect).unwrap();
    assert_eq!(world.get::<Inventory>(guest).unwrap().quantity(potion), 3);
    world.get_mut::<Controls>(host).unwrap().pickups = default();

    // The guest is nearer the center, but only the host can take the long item now.
    world.get_mut::<Player>(guest).unwrap().feet = vec2(1.25, 1.);
    world.spawn(Drop::placed(
        LootSpec::test_item("potHP", [2., 0.25]),
        vec2(1.25, y),
        PickupPolicy::Automatic,
    ));
    world.run_system_once(collect).unwrap();
    assert_eq!(world.get::<Inventory>(host).unwrap().quantity(potion), 3);
}

#[test]
#[ignore = "requires the compiled inventory and floor items"]
fn overweight_loot_stays_put_until_explicitly_requested() {
    use bevy::ecs::system::RunSystemOnce;

    let camp = crate::content::test_land("rbl");
    let at = camp
        .trial_origins
        .keys()
        .copied()
        .find(|at| !camp.rooms[at].trial.as_ref().unwrap().sealed)
        .unwrap();
    let (journey, mut room) = Journey::enter(camp, Some(at)).unwrap();
    room.trial.as_mut().unwrap().closed = true;
    let player = Player::new(vec2(3., 2.));
    let torso = player.center(&room);
    let mut drop = Drop::placed(
        LootSpec::test_item("potHP", [0.5, 0.5]),
        torso + vec2(1., -0.25),
        PickupPolicy::Automatic,
    );
    drop.count = 10000;
    drop.origin = LootOrigin::Limited("potHP".into());
    drop.grounded = true;
    let mut world = pickup_world(journey, room);
    let mut stats = Vitals::new(world.resource::<PipData>().physiology);
    stats.progress.rules.limited_weight = true;
    let bag = Inventory::new_game(world.resource::<Catalog>(), false);
    let host = world
        .spawn((
            player,
            stats,
            bag,
            Focus {
                pickup_time: 1.,
                ..default()
            },
        ))
        .id();
    let item = world.spawn(drop).id();
    world.run_system_once(collect).unwrap();
    let mut drop = world.get_mut::<Drop>(item).unwrap();
    assert!(drop.grounded && drop.velocity == Vec2::ZERO && drop.available_for_lift());
    drop.take(PlayerId::HOST);
    world.run_system_once(collect).unwrap();
    let drop = world.get::<Drop>(item).unwrap();
    assert!(!drop.grounded && drop.velocity.x < 0. && !drop.available_for_lift());

    // Leave the completed trial without explicitly requesting this stack.
    world.get_mut::<Drop>(item).unwrap().cancel_pickup();
    let door = world.resource_scope(|world, mut journey: Mut<Journey>| {
        let room = world.resource::<Room>();
        let back = room
            .objects
            .iter()
            .position(|o| o.kind == Kind::Backtrack && o.uid == "begin")
            .unwrap();
        assert!(journey.use_door(room, back, PlayerId::HOST, Vec2::ONE));
        let door = &room.objects[back];
        Vec2::from(door.center) - Vec2::Y * door.size[1] * 0.5
    });
    world.run_system_once(collect).unwrap();
    assert!(world.get::<Drop>(item).unwrap().available_for_lift());
    assert!(world.resource::<Messages<Trigger>>().is_empty());

    // Even an eligible stack stays on the floor until the team can leave.
    world.get_mut::<Player>(host).unwrap().feet = door;
    let stats = Vitals::new(world.resource::<PipData>().physiology);
    let guest = world
        .spawn((
            PlayerId(1),
            Player::new(door + Vec2::X * 6.),
            stats,
            Inventory::default(),
        ))
        .id();
    let spare = world
        .spawn(Drop::placed(
            LootSpec::test_item("potHP", [0.5, 0.5]),
            door + Vec2::X * 12.,
            PickupPolicy::Automatic,
        ))
        .id();
    world.run_system_once(collect).unwrap();
    assert!(world.get::<Drop>(spare).is_some());
    world.get_mut::<Player>(guest).unwrap().feet = door;
    world.run_system_once(collect).unwrap();
    assert!(world.get::<Drop>(spare).is_none());
}
