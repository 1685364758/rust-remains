//! Action and telekinesis share the hovered object, but have separate rules.
use super::*;
mod lock;
use crate::{
    creature::{LowProfile, Remains, Resistance},
    room::{Lock, Object, picking::Silhouettes},
};
pub(crate) use lock::LockAccess;
use lock::{Bypass, unlock};

mod trap;
mod work;
pub(super) use work::WorkAction;
#[cfg(feature = "client")]
pub(crate) use work::WorkLayer;

impl Prop {
    /// Keep a released box above its neighbors within the authored layer.
    pub(crate) fn draw_order(self, room: &Room, raised: Option<&Depth>) -> (u8, usize) {
        let rank = raised.map_or(self.0, |d| room.objects.len() + d.0);
        (room.objects[self.0].box_layer, rank)
    }

    fn pick_order(
        self,
        room: &Room,
        raised: Option<&Depth>,
        falling: Option<&Falling>,
    ) -> (u8, u64) {
        let (mut layer, rank) = self.draw_order(room, raised);
        // Zero-point throws share one foreground plane until the first impact.
        if falling.is_some_and(|body| body.launched) {
            layer = u8::MAX;
        }
        (layer, rank as u64)
    }
}

impl Object {
    fn activates_after_unlock(&self) -> bool {
        self.unlock_activates && !matches!(self.kind, Kind::Terminal | Kind::Checkpoint)
    }
    fn cursor_priority(&self, remains: bool, journey: &Journey) -> Priority {
        match self.kind {
            Kind::Snare | Kind::Mine => Priority::Device,
            Kind::Creature if !remains => Priority::Creature,
            _ if !self.offers_action(journey) => Priority::Scenery,
            _ if self.box_priority == 3 => Priority::Device,
            _ => Priority::Action,
        }
    }

    pub(super) fn toggle(&mut self, center: Vec2, spatial: &mut MessageWriter<SpatialCue>) {
        self.opened = !self.opened;
        self.sign = false;
        sound_at(
            spatial,
            center,
            if self.opened {
                &self.open_sound
            } else {
                &self.close_sound
            },
            1.,
        );
    }

    pub(super) fn remote_unlock(&mut self, entity: Option<Entity>, commands: &mut Commands) {
        if self.broken {
            return;
        }
        self.clear_security();
        self.interactive = true;
        if let Some(entity) = entity {
            commands.write_message(RemoteUnlock(entity));
        }
    }

    /// CheckPoint.hide removes the name and manual interaction, including
    /// reactivation. The automatic area and stored return point stay live.
    pub(crate) fn visible_checkpoint(&self) -> bool {
        self.kind == Kind::Checkpoint && !self.label.is_empty()
    }

    pub(crate) fn checkpoint_feet(&self) -> Vec2 {
        Vec2::from(self.center) - Vec2::Y * self.size[1] * 0.5
    }

    pub(crate) fn checkpoint_is_old(&self, journey: &Journey) -> bool {
        // A powered base terminal away from the entrance must be registered
        // once before it can act as the return point for the next visit.
        if self.kind != Kind::Checkpoint
            || !self.opened
            || self.main && journey.at == journey.region.start
        {
            return false;
        }
        journey.checkpoint != Some((journey.at, self.checkpoint_feet()))
    }

    pub(crate) fn checkpoint_destination<'a>(&self, journey: &'a Journey) -> Option<&'a str> {
        if !self.visible_checkpoint()
            || self.triggered
            || !self.opened
            || !self.enabled
            || self.broken
            || self.lock.level > 0
            || self.active_trap().is_some()
            || self.checkpoint_is_old(journey)
            || !self.teleporter && !journey.current_land_cleared()
        {
            return None;
        }
        if self.main {
            journey.expedition.as_deref()
        } else if journey.triggers.contains("noreturn") {
            None
        } else {
            journey.base.as_deref()
        }
    }

    pub(crate) fn offers_action(&self, journey: &Journey) -> bool {
        match self.kind {
            Kind::Creature | Kind::Training => false,
            Kind::Checkpoint if !self.visible_checkpoint() => false,
            // Saved checkpoints can retain interactive=false after another
            // room replaces them. Older points must be reactivated first.
            Kind::Checkpoint if self.opened => {
                self.checkpoint_is_old(journey) || self.checkpoint_destination(journey).is_some()
            }
            _ if self.opened && self.is_loot_container() => false,
            _ => self.interactive,
        }
    }

    // A visible caption does not grant an action, a grip, or priority over loot.
    fn caption_only(&self) -> bool {
        !self.interactive
            && (self.kind == Kind::Npc
                || self.kind == Kind::Fixture
                    && !self.body
                    && !self.is_turret()
                    && self.device.is_none())
    }

    pub(crate) fn target_size(
        &self,
        health: Option<&Health>,
        remains: Option<&Remains>,
    ) -> Option<Vec2> {
        if !self.enabled || self.absent_body() || self.broken && !self.has_body() {
            return None;
        }
        // Zero HP alone says nothing about the presence of a physical body.
        // An ordinary corpse has a seated collision box. A dissolved one
        // has no target even when its last particles are still visible.
        if self.kind == Kind::Creature && !health.is_some_and(Health::alive) {
            return remains.map(|body| body.size);
        }
        let enabled = match self.kind {
            Kind::Training => health.is_some_and(Health::alive),
            Kind::Fixture if self.is_turret() => health.is_some_and(Health::alive),
            // Mine.activate disables disarming but keeps the live body
            // selectable for telekinesis. offers_action still gates E.
            Kind::Mine => self.revealed && health.is_some_and(Health::alive),
            Kind::Checkpoint => self.visible_checkpoint(),
            Kind::Snare => self.revealed && self.interactive,
            Kind::Fixture if self.device.is_some() => self.revealed && self.interactive,
            Kind::Door => self.interactive || !self.label.is_empty(),
            Kind::Fixture => self.box_priority > 0 && !self.label.is_empty(),
            Kind::Spikes | Kind::Platform | Kind::Bonus => false,
            Kind::Npc => self.interactive || !self.label.is_empty(),
            _ => true,
        };
        enabled.then(|| self.size.into())
    }

    pub(crate) fn target_feet(
        &self,
        center: Vec2,
        size: Vec2,
        rotation: Option<&Rotation>,
    ) -> Vec2 {
        let bottom = if self.has_body() || self.kind == Kind::Training {
            self.body_bounds(rotation.copied().unwrap_or_default())
                .min
                .y
        } else {
            -crate::physics::rotated_size(size, rotation).y * 0.5
        };
        center + Vec2::Y * bottom
    }

    pub(crate) fn hold_duration(&self, journey: &Journey) -> f32 {
        match self.kind {
            Kind::Checkpoint if self.checkpoint_destination(journey).is_some() => {
                30. / REFERENCE_HZ
            }
            Kind::Checkpoint if self.opened => 0.,
            Kind::Npc => journey
                .clinic_work(&self.all_action)
                .map_or(self.action_time, |(_, duration)| duration),
            // UnitTrap switches t_action with its animation state.
            Kind::Snare if self.opened => 60. / REFERENCE_HZ,
            Kind::Snare | Kind::Mine => 30. / REFERENCE_HZ,
            _ => self.action_time,
        }
    }
}

#[derive(QueryData)]
pub(crate) struct TargetBody {
    pub(crate) prop: &'static Prop,
    pub(super) position: &'static Position,
    pub(crate) health: Option<&'static Health>,
    pub(crate) turret: Option<&'static crate::creature::Turret>,
    remains: Option<&'static Remains>,
    rotation: Option<&'static Rotation>,
    low: Option<&'static LowProfile>,
}

pub(crate) struct TargetPose {
    pub(crate) center: Vec2,
    pub(crate) feet: Vec2,
    size: Vec2,
}

impl TargetBodyItem<'_, '_> {
    // Unit.sit changes the aim point without moving the feet used for reach.
    pub(crate) fn pose(&self, obj: &Object) -> Option<TargetPose> {
        if self.turret.is_some_and(|gun| gun.retracted(obj)) {
            return None;
        }
        let size = obj.target_size(self.health, self.remains)?;
        let (center, size) = if self.remains.is_some() {
            (self.position.0, size)
        } else {
            obj.stance_bounds(self.position.0, self.low)
        };
        Some(TargetPose {
            center,
            feet: obj.target_feet(center, size, self.rotation),
            size,
        })
    }
}

type ActorBody = (&'static Resistance, Option<&'static crate::creature::Brain>);
pub(super) type Props<'w, 's> = Query<'w, 's, (Entity, TargetBody, Option<ActorBody>)>;

impl Vitals {
    // Pers.teleDist is stored in squared stage pixels, including perk bonuses.
    fn tele_range_squared(&self) -> f32 {
        self.bonuses.value("teleDist", 600. * 600.) / (TILE * TILE)
    }

    /// UnitPlayer's current mana drain per reference frame, before strain.
    pub(crate) fn lift_drain(&self, mass: f32, hover: Option<bool>) -> f32 {
        let mut cost = 0.;
        if mass > self.free_lift {
            cost += mass.sqrt() * self.lift_cost;
        }
        if let Some(rising) = hover {
            cost += self.bonuses.value("levitDMana", 5.);
            if rising {
                cost += self.bonuses.value("levitDManaUp", 20.);
            }
        }
        cost * self.mana_cost()
    }
}

#[test]
#[ignore = "requires compiled base encounters"]
fn a_living_hound_covers_the_entrance_but_its_body_does_not() {
    let land = crate::content::test_land("stable_pi_surf");
    let object = |name: &str| {
        land.rooms
            .values()
            .flat_map(|r| &r.objects)
            .find(|o| o.id == name)
            .unwrap()
    };
    let hound = object("hellhound1");
    let journey = Journey::default();
    let door = object("instdoor").cursor_priority(false, &journey);
    assert!(
        hound.cursor_priority(false, &journey) > door
            && hound.cursor_priority(true, &journey) < door
    );
}

#[test]
#[ignore = "requires compiled room objects"]
fn box_layers_keep_wooden_doors_behind_ammo_crates_for_drawing_and_picking() {
    let region: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let room = &region.rooms[&[1, 3, 0]];
    let ammo = room.objects.iter().position(|o| o.id == "ammobox").unwrap();
    let door = room.objects.iter().rposition(|o| o.id == "door1").unwrap();
    assert!(door > ammo);
    assert!(Prop(door).draw_order(room, None) < Prop(ammo).draw_order(room, None));
    let journey = Journey::default();
    let target = |index: usize| {
        let obj = &room.objects[index];
        Target {
            entity: Entity::PLACEHOLDER,
            center: obj.center.into(),
            feet: Vec2::ZERO,
            selection: Rect::from_center_size(Vec2::ZERO, obj.size.into()),
            rotation: Rotation::IDENTITY,
            prop: Some(index),
            order: Prop(index).pick_order(room, None, None),
            priority: obj.cursor_priority(false, &journey),
            lift_mass: None,
        }
    };
    let mut front = target(ammo);
    let back = target(door);
    assert!(front.rank(false) > back.rank(false));
    let mut opened = room.objects[ammo].clone();
    opened.opened = true;
    front.priority = opened.cursor_priority(false, &journey);
    assert!(front.rank(false) < back.rank(false));
    front.lift_mass = Some(opened.mass);
    assert!(front.rank(false) > back.rank(false));
    let next = room
        .objects
        .iter()
        .rposition(|o| o.id == "ammobox")
        .unwrap();
    // A smaller box under a recently released crate must not steal its hover.
    let mut small = target(next);
    small.selection = Rect::from_center_size(Vec2::ZERO, front.selection.size() * 0.5);
    front.order = Prop(ammo).pick_order(room, Some(&Depth(0)), None);
    assert!(front.rank(false) > small.rank(false));
    front.lift_mass = None;
    assert!(front.rank(false) < small.rank(false));
    let other = Prop(next).pick_order(room, Some(&Depth(0)), None);
    let mut flight = Falling {
        launched: true,
        ..default()
    };
    assert!(Prop(ammo).pick_order(room, None, Some(&flight)) > other);
    flight.finish_impact();
    assert!(Prop(ammo).pick_order(room, None, Some(&flight)) < other);
    let mut prop = room.objects[ammo].clone();
    prop.interactive = false;
    prop.body = false;
    for kind in [Kind::Npc, Kind::Fixture] {
        prop.kind = kind;
        assert!(prop.caption_only() && prop.target_size(None, None).is_some());
        assert!(!prop.offers_action(&Journey::default()));
    }
    prop.body = true;
    assert!(
        !prop.caption_only(),
        "a liftable cabinet still responds to Q"
    );
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires the compiled camp"]
fn camp_restock_is_reachable_behind_the_crate_and_shuts_off_in_place() {
    use bevy::ecs::system::RunSystemOnce;
    let game = crate::content::test_game();
    let mut camp = crate::content::test_land("rbl");
    let room = camp.rooms.remove(&camp.start).unwrap();
    let (index, panel) = room
        .objects
        .iter()
        .enumerate()
        .find(|(_, obj)| obj.kind == Kind::Terminal && obj.consumes == "empbomb")
        .unwrap();
    let center = Vec2::from(panel.center);
    let cover = room
        .objects
        .iter()
        .find(|obj| {
            obj.body
                && (Vec2::from(obj.center) - center)
                    .abs()
                    .cmplt(Vec2::from(obj.size) * 0.5)
                    .all()
        })
        .unwrap();
    let journey = Journey::default();
    assert!(panel.cursor_priority(false, &journey) > cover.cursor_priority(false, &journey));
    assert!(panel.interactive && !panel.script.is_empty());
    let disable = StoryCommand::SetActive(panel.code.clone(), false);
    let mut world = events::switch_world(game, room, center);
    world.init_resource::<Time<Real>>();
    world.init_resource::<Messages<Cue>>();
    world.write_message(StoryCommand::Refill);
    world.write_message(disable);
    world.run_system_once(events::commands).unwrap();
    let journey = world.resource::<Journey>();
    assert!(journey.triggers.contains("refill/rbl"));
    let panel = &world.resource::<Room>().objects[index];
    assert!(panel.enabled && !panel.offers_action(journey));
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum Priority {
    Scenery,
    Action,
    Creature,
    Device,
    Pickup,
}

#[derive(Clone, Copy)]
struct Target {
    entity: Entity,
    center: Vec2,
    // Range uses the body's own anchor, independently of the hit rectangle.
    feet: Vec2,
    selection: Rect,
    rotation: Rotation,
    prop: Option<usize>,
    lift_mass: Option<f32>,
    priority: Priority,
    order: (u8, u64),
}

impl Target {
    // Within an interaction priority, follow draw order even on the same layer.
    fn rank(&self, lift: bool) -> (bool, Priority, bool, (u8, u64)) {
        let can_lift = self.lift_mass.is_some();
        let priority = if can_lift {
            self.priority.max(Priority::Action)
        } else {
            self.priority
        };
        (lift && can_lift, priority, self.prop.is_some(), self.order)
    }

    fn contains(self, room: &Room, loose: &LooseItems, point: Vec2) -> bool {
        let local = self.rotation.inverse() * (point - self.center);
        let in_box = local.cmpgt(self.selection.min).all() && local.cmplt(self.selection.max).all();
        if let Some(i) = self.prop {
            let obj = &room.objects[i];
            // Never crop a backrest or an open lid to the supporting box.
            if let Some(mask) = loose.masks.prop(obj) {
                return mask.contains(if obj.mirrored_prop() {
                    vec2(-local.x, local.y)
                } else {
                    local
                });
            }
            if !obj.has_body() && obj.kind != Kind::Training {
                return in_box;
            }
        } else if let Ok((_, drop)) = loose.drops.get(self.entity) {
            if !in_box {
                return false;
            }
            if let Some(mask) = loose.masks.loot.get(&drop.art_name()) {
                return mask.contains(local);
            }
        } else if let Ok((_, item, _)) = loose.flying.get(self.entity) {
            return item.contains_pointer(point);
        }
        loose
            .shapes
            .contains_point(self.entity, point)
            .unwrap_or(in_box)
    }
}

#[test]
fn picking_uses_the_rotated_outline_including_parts_beyond_the_hull() {
    use bevy::ecs::system::RunSystemOnce;
    let mut world = World::new();
    let center = vec2(2., 3.);
    let rotation = Rotation::radians(std::f32::consts::FRAC_PI_2);
    let shape = Collider::triangle(vec2(-1., -0.5), vec2(1., -0.5), vec2(0., 0.5));
    let entity = world.spawn((Position(center), rotation, shape)).id();
    let target = Target {
        entity,
        center,
        rotation,
        selection: Rect::from_center_size(Vec2::ZERO, vec2(2., 1.)),
        feet: center - Vec2::Y,
        prop: None,
        lift_mass: None,
        priority: Priority::Pickup,
        order: (3, 0),
    };
    world.spawn((
        BarrelOf(entity),
        Position(center + Vec2::Y * 1.5),
        rotation,
        Collider::circle(0.1),
    ));
    world.init_resource::<Silhouettes>();
    world
        .run_system_once(move |loose: LooseItems| {
            let room = crate::creature::tests::arena();
            let hit = |x, y| target.contains(&room, &loose, center + vec2(x, y));
            assert!(hit(0.35, 0.7));
            assert!(!hit(-0.35, 0.7));
            assert!(hit(0., 1.5));
        })
        .unwrap();
}

impl crate::room::Object {
    pub(super) fn blocks_door(
        &self,
        door: &Self,
        position: Vec2,
        rotation: Option<&Rotation>,
        alive: bool,
    ) -> bool {
        (self.has_body() || self.kind == Kind::Creature && alive)
            && crate::physics::overlaps_rect(
                position,
                self.size.into(),
                rotation,
                door.center.into(),
                door.size.into(),
            )
    }
}

pub(super) fn overlaps_door(
    room: &Room,
    index: usize,
    mut players: impl Iterator<Item = Rect>,
    props: &Props<'_, '_>,
) -> bool {
    let door = &room.objects[index];
    let bounds = Rect::from_center_size(door.center.into(), door.size.into());
    players.any(|body| !bounds.intersect(body).is_empty())
        || props.iter().any(|(_, body, _)| {
            let obj = &room.objects[body.prop.0];
            obj.blocks_door(
                door,
                body.position.0,
                body.rotation,
                body.health.is_some_and(Health::alive),
            )
        })
}

impl Focus {
    pub(super) fn interrupt(&mut self) {
        self.drop_carried();
        self.working = None;
        self.selected = None;
        self.can_use = false;
        self.can_lift = false;
    }
}

fn update_focus(focus: &mut Focus, input: &Controls, walking: bool, dt: f32) {
    if walking
        || input.held(Action::Jump)
        || input.pressed(Action::Jump)
        || focus.carried.is_some() && focus.pickup_time < 10. / REFERENCE_HZ
    {
        focus.pickup_time = 40. / REFERENCE_HZ;
    } else {
        focus.pickup_time = (focus.pickup_time - dt).max(0.);
    }
    focus.selected = None;
    focus.can_use = false;
    focus.can_lift = false;
    // UnitPlayer.control skips the buttons when turning behind cover,
    // but actions still advances the existing interaction. The first
    // controllable step observes whether E is still down.
    if !input.suppressed() && (!input.held(Action::Interact) || input.pressed(Action::Interact)) {
        focus.used = false;
        focus.working = None;
    }
    if let Some(work) = &mut focus.working {
        work.remaining -= dt;
    }
}

#[test]
fn cover_turn_preserves_timed_actions_until_controls_resume() {
    let mut focus = Focus {
        used: true,
        working: Some(Work {
            entity: Entity::PLACEHOLDER,
            started: default(),
            remaining: 1.,
            duration: 1.,
            sound: Some("lock_act"),
            action: WorkAction::Lock(LockAccess::Attempt(Some(1))),
        }),
        ..default()
    };
    let held = Controls::holding(&[Action::Interact]);
    let mut turning = Controls::holding(&[Action::Interact, Action::Left]);
    turning.suppress_step();
    update_focus(&mut focus, &turning, false, 0.25);
    assert_eq!(focus.working.unwrap().remaining, 0.75);
    update_focus(&mut focus, &held, false, 0.25);
    assert_eq!(focus.working.unwrap().remaining, 0.5);
    let mut released = Controls::default();
    released.suppress_step();
    update_focus(&mut focus, &released, false, 0.25);
    assert!(focus.used);
    assert_eq!(focus.working.unwrap().remaining, 0.25);
    update_focus(&mut focus, &Controls::default(), false, 0.25);
    assert!(!focus.used && focus.working.is_none());
}

// A direct hit blocks the fallback even if that object cannot be lifted.
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct LooseItems<'w, 's> {
    masks: Res<'w, Silhouettes>,
    shapes: overlap::Shapes<'w, 's>,
    layers: Query<'w, 's, (Option<&'static Depth>, Option<&'static Falling>), With<Prop>>,
    birds: Query<'w, 's, (Entity, &'static summon::wild::Wild, &'static Health)>,
    turnable: Query<'w, 's, (), (With<Falling>, Without<LockedAxes>)>,
    drops: Query<'w, 's, (Entity, &'static mut Drop)>,
    flying: Query<'w, 's, (Entity, &'static mut toss::Toss, Option<&'static Health>)>,
}

fn pick(
    cursor: Vec2,
    lift: bool,
    vision: &vision::Vision,
    (room, journey): (&Room, &Journey),
    stats: &Vitals,
    props: &Props<'_, '_>,
    loose: &LooseItems,
) -> Option<(Target, bool)> {
    let LooseItems {
        drops,
        flying,
        layers,
        ..
    } = loose;
    let visible = vision.can_point(cursor);
    let door = if visible {
        None
    } else {
        vision.visible_door(room, cursor)
    };
    if !visible && door.is_none() && !lift && flying.is_empty() {
        return None;
    }
    let reach = if lift { 50. / TILE } else { 0. };
    let lift_mass = |mass: f32| (!room.base && mass <= stats.lift_limit).then_some(mass);
    let candidates = drops
        .iter()
        .filter(|(_, drop)| drop.selectable() && drop.near(cursor, reach))
        .map(|(entity, drop)| Target {
            entity,
            center: drop.center(),
            feet: drop.feet,
            selection: Rect::from_center_size(Vec2::ZERO, drop.size),
            rotation: drop.rotation,
            prop: None,
            lift_mass: lift_mass(drop.mass).filter(|_| drop.available_for_lift()),
            priority: Priority::Pickup,
            order: (2, drop.stack),
        })
        .chain(
            flying
                .iter()
                .filter(|(_, item, hp)| item.selectable() && hp.is_none_or(Health::alive))
                .map(|(entity, item, _)| {
                    let size = item.bounds().size();
                    Target {
                        entity,
                        center: item.center(),
                        feet: item.foot(),
                        selection: Rect::from_center_size(Vec2::ZERO, size),
                        rotation: Rotation::IDENTITY,
                        prop: None,
                        lift_mass: lift_mass(item.mass()),
                        // A charge stuck to a safe must win over the safe
                        // or a loose pickup under its small footprint.
                        priority: if item.deployed() {
                            Priority::Pickup
                        } else {
                            Priority::Device
                        },
                        order: (4, entity.to_bits()),
                    }
                }),
        )
        .chain(
            loose
                .birds
                .iter()
                .filter(|(_, _, hp)| hp.alive())
                .map(|(entity, bird, _)| {
                    let bounds = bird.bounds();
                    Target {
                        entity,
                        center: bounds.center(),
                        feet: Vec2::new(bounds.center().x, bounds.min.y),
                        selection: Rect::from_center_size(Vec2::ZERO, bounds.size()),
                        rotation: Rotation::IDENTITY,
                        prop: None,
                        lift_mass: None,
                        priority: Priority::Device,
                        order: (3, entity.to_bits()),
                    }
                }),
        )
        .chain(props.iter().filter_map(|(entity, body, actor)| {
            let obj = &room.objects[body.prop.0];
            let TargetPose { center, feet, size } = body.pose(obj)?;
            if body.health.is_some_and(Health::alive)
                && actor.is_some_and(|(_, brain)| brain.is_some_and(|b| !b.can_point()))
            {
                return None;
            }
            // Anchoring resists impacts, not the first telekinetic
            // grab. Use the same moving mass as a player-laid mine.
            let (available, mass) = if obj.kind == Kind::Mine {
                (obj.body, toss::Toss::MINE_MASS)
            } else {
                actor.map_or((obj.body, obj.mass), |(unit, _)| {
                    (unit.available_for_lift(), unit.mass)
                })
            };
            let (depth, falling) = layers.get(entity).unwrap();
            Some(Target {
                entity,
                center,
                feet,
                selection: body.remains.map_or_else(
                    || Rect::from_center_size(Vec2::ZERO, size),
                    |body| body.selection,
                ),
                rotation: body.rotation.copied().unwrap_or_default(),
                prop: Some(body.prop.0),
                order: body.prop.pick_order(room, depth, falling),
                priority: obj.cursor_priority(body.remains.is_some(), journey),
                lift_mass: lift_mass(mass).filter(|_| available && !obj.caption_only()),
            })
        }));
    let mut caption: Option<Target> = None;
    let mut direct: Option<Target> = None;
    let mut near: Option<Target> = None;
    let mut best = reach * reach;
    for target in candidates {
        // A pointer rounded onto the floor or safe can land in shadow
        // even though the attached device itself is in a visible cell.
        if target.contains(room, loose, cursor)
            && (visible
                || door.is_some() && target.prop == door
                || flying
                    .get(target.entity)
                    .is_ok_and(|(_, item, _)| item.deployed() && vision.sees_unit(item.center())))
        {
            let slot = if target.prop.is_some_and(|i| room.objects[i].caption_only()) {
                &mut caption
            } else {
                &mut direct
            };
            if slot.is_none_or(|prev| target.rank(lift) > prev.rank(lift)) {
                *slot = Some(target);
            }
        } else if lift && target.lift_mass.is_some() {
            let dist = cursor.distance_squared(target.center);
            if dist < best || dist == best && near.is_some_and(|prev| target.order > prev.order) {
                best = dist;
                near = Some(target);
            }
        }
    }
    direct
        .map(|hit| (hit, false))
        .or_else(|| near.map(|hit| (hit, true)))
        .or_else(|| caption.map(|hit| (hit, false)))
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct InteractionContext<'w, 's> {
    commands: Commands<'w, 's>,
    room: ResMut<'w, Room>,
    time: Res<'w, Time<Fixed>>,
    catalog: Res<'w, Catalog>,
    journey: ResMut<'w, Journey>,
    tick: loot::LootContext<'w>,
    props: Props<'w, 's>,
    loose: LooseItems<'w, 's>,
}

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct Interactor {
    entity: Entity,
    id: &'static PlayerId,
    actor: &'static mut Player,
    vitals: &'static mut Vitals,
    bag: &'static mut Inventory,
    focus: &'static mut Focus,
    input: &'static Controls,
    pointer: &'static Pointer,
    sats: &'static mut sats::Sats,
    vision: &'static vision::Vision,
}

pub(super) struct Occupant {
    entity: Entity,
    id: PlayerId,
    bounds: Rect,
    subject: Option<Entity>,
}

impl Occupant {
    fn busy(occupants: &[Self], owner: PlayerId, target: Entity) -> bool {
        occupants
            .iter()
            .any(|p| p.id != owner && p.subject == Some(target))
    }
}

pub(super) fn interact(
    mut ctx: InteractionContext,
    mut players: Query<Interactor>,
    mut occupants: Local<Vec<Occupant>>,
) {
    // Held objects and work stay reserved through the last tick, including
    // deferred throw and disarm commands. Only new requests compete by ID.
    occupants.clear();
    for mut p in &mut players {
        // Suppressed input alone keeps a timed action alive under cover.
        // A downed player must release both the object and the reservation.
        if p.vitals.health <= 0. {
            p.focus.interrupt();
            continue;
        }
        occupants.push(Occupant {
            entity: p.entity,
            id: *p.id,
            bounds: p.actor.rect(&ctx.room),
            subject: p.focus.carried.or(p.focus.working.map(|w| w.entity)),
        });
    }
    occupants.sort_unstable_by_key(|p| p.id);
    for i in 0..occupants.len() {
        let player = players.get_mut(occupants[i].entity).unwrap();
        interact_one(&mut ctx, player, &mut occupants, i);
    }
}

#[test]
#[ignore = "requires the compiled research department and inventory"]
fn a_failed_use_does_not_block_the_keyholder_in_the_same_step() {
    use bevy::ecs::system::RunSystemOnce;

    let (_, mut room) = Journey::enter(crate::content::test_land("nio"), None).unwrap();
    room.sight.clear = true;
    let (index, door) = room
        .objects
        .iter()
        .enumerate()
        .find(|(_, o)| o.lock_key == "key_sewer" && o.lock.level > 0)
        .unwrap();
    let center = Vec2::from(door.center);
    let feet = door.target_feet(center, door.size.into(), None) - Vec2::X;
    let mut world = World::new();
    events::init_switch_world(&mut world, crate::content::test_game(), room, feet);
    world.init_resource::<Silhouettes>();
    world.spawn((Prop(index), Position(center)));
    let mut bag = Inventory::default();
    let key = world.resource::<Catalog>().grant_id("key_sewer").unwrap();
    bag.add_stack(key, 1);
    let guest = world
        .spawn((PlayerId(1), Player::new(feet), Vitals::new(default()), bag))
        .id();
    let mut actors = world.query::<(&Player, &mut vision::Vision, &mut Controls, &mut Pointer)>();
    world.resource_scope(|world, room: Mut<Room>| {
        for (actor, mut sight, mut controls, mut pointer) in actors.iter_mut(world) {
            sight.enter(&room, [0; 3], actor);
            *controls = Controls::holding(&[Action::Interact]);
            pointer.0 = Some(center);
        }
    });
    world.run_system_once(interact).unwrap();
    let mut focus = world.get_mut::<Focus>(guest).unwrap();
    focus.working.as_mut().unwrap().remaining = 0.;
    world.run_system_once(interact).unwrap();
    assert_eq!(world.resource::<Room>().objects[index].lock.level, 0);
}

fn interact_one(
    ctx: &mut InteractionContext,
    player: InteractorItem<'_, '_>,
    occupants: &mut [Occupant],
    current: usize,
) {
    let InteractionContext {
        commands,
        room,
        time,
        catalog,
        journey,
        tick,
        props,
        loose,
    } = ctx;
    let InteractorItem {
        entity: player_entity,
        id,
        mut actor,
        mut vitals,
        mut bag,
        focus,
        input,
        pointer,
        mut sats,
        vision,
    } = player;
    let focus = focus.into_inner();
    let dt = time.delta_secs();
    // UnitPlayer uses the current attack target, including queued shots.
    let gaze = if sats.queued() > 0 {
        if !bag.is_switching() && sats.ready() {
            sats.aiming_at()
        } else {
            None
        }
    } else {
        input.compulsion.map(|attack| attack.aim).or(pointer.0)
    };
    actor.look_at(gaze, dt);
    let stats = &*vitals;
    let eye = actor.feet + Vec2::Y * actor.height(room) * 0.75;
    update_focus(focus, input, actor.walking, dt);
    let press = |action| {
        input
            .edges()
            .iter()
            .rfind(|e| e.action == action && e.state.is_pressed())
    };
    let action = press(Action::Interact);
    let using = action.is_some() || input.held(Action::Interact);
    let tele = press(Action::Telekinesis).filter(|e| !e.held(Action::Interact));
    let carrying = focus.carried.is_some();
    let lift = focus.tele_key.sample(input, carrying, using);
    let request = using && !focus.used;
    if sats.queued() > 0 && (lift || request && focus.carried.is_none()) {
        sats.clear();
    }
    let pick_at = |room: &Room, cursor, lift| {
        pick(cursor, lift, vision, (room, journey), stats, props, loose)
    };
    // Crack is a single direct hit at the key edge. E takes precedence, and
    // the nearest-object fallback for telekinesis must never spend an item.
    if !using
        && let Some(edge) = press(Action::Crack).filter(|e| !e.held(Action::Interact))
        && let Some(cursor) = edge.cursor.or(pointer.0)
        && let Some((hit, _)) = pick_at(room, cursor, false)
        && let Some(i) = hit.prop
        && !Occupant::busy(occupants, *id, hit.entity)
        && let Some(shortcut) =
            room.objects[i].bypass(hit.feet.distance(actor.feet), journey, stats, &bag, catalog)
    {
        occupants[current].subject.get_or_insert(hit.entity);
        match shortcut {
            Bypass::Alarm => {
                if let Some(trap) = &mut room.objects[i].trap {
                    trap.trigger(i, hit.center, commands);
                }
                if room.objects[i].activates_after_unlock() && !room.objects[i].alarm_panel() {
                    activate(
                        (i, hit.center),
                        (
                            *id,
                            &actor,
                            loot::Opener {
                                stats,
                                bag: &bag,
                                catalog,
                            },
                        ),
                        room,
                        journey,
                        (props, occupants.iter().map(|p| p.bounds)),
                        commands,
                        (tick, focus),
                    );
                    return;
                }
            }
            Bypass::Item { id, notice, .. } => {
                if bag.consume_one(id) {
                    room.objects[i].remote_unlock(Some(hit.entity), commands);
                    focus.notify(notice).at = Some(hit.feet);
                }
            }
        }
    }
    if let Some(entity) = focus.carried {
        use telekinesis::Grip;
        let mine = props.get(entity).ok().and_then(|(_, body, _)| {
            (room.objects[body.prop.0].kind == Kind::Mine).then_some(body.prop.0)
        });
        let can_turn = mine.is_some()
            || loose.turnable.contains(entity)
            || loose.drops.contains(entity)
            || loose.flying.contains(entity);
        let command = focus.grip_input(entity, can_turn, input, dt);
        if let Some(i) = mine
            && focus.turn_rate(entity) != 0.
            && !room.objects[i].opened
            && !room.objects[i].broken
        {
            room.objects[i].arm_countdown();
            focus.end_interaction(entity);
        }
        if command == Some(Grip::Throw) {
            commands.write_message(telekinesis::Release {
                actor: player_entity,
                target: entity,
            });
        }
        if command.is_some() || stats.mana <= 0. {
            focus.drop_carried();
        }
        return;
    }

    // GUI.setCelObj advertises the available action on a direct hit. Only
    // pressing the button needs the additional line check to the center.
    let hover = |focus: &mut Focus, hit: Target| {
        let distance = hit.feet.distance_squared(actor.feet);
        let reachable = distance <= REACH * REACH;
        focus.selected = Some(hit.entity);
        focus.can_lift = hit.lift_mass.is_some() && distance <= stats.tele_range_squared();
        focus.can_use = reachable
            && !bag.rat_form()
            && loose
                .flying
                .get(hit.entity)
                .ok()
                .is_none_or(|(_, item, hp)| item.mechanism(hp).is_some())
            && hit
                .prop
                .is_none_or(|i| room.objects[i].offers_action(journey));
        reachable
    };
    let (entity, index, operation, center, foot) = if let Some(work) = focus.working.take() {
        // UnitPlayer.actAction rechecks distance only on a control step.
        // The target itself can still disappear during a cover transition.
        let check_from = (!input.suppressed()).then_some(actor.feet);
        let target = work.target(props, loose, room, journey, stats, check_from);
        if target.is_some() && work.remaining > 0. {
            focus.selected = Some(work.entity);
            focus.working = Some(work);
            return;
        }
        // Return to the current pointer on this tick, even if E is still
        // held. The original subject alone can receive the completed action.
        if let Some(cursor) = pointer.0
            && let Some((hit, _)) = pick_at(room, cursor, false)
        {
            hover(focus, hit);
        }
        match target {
            Some(work::Subject::Object(index, center, foot)) => {
                (work.entity, index, work.action, center, foot)
            }
            Some(work::Subject::Feed(bird)) => {
                bird.feed(commands, room, journey, &tick.data, catalog, &mut bag);
                return;
            }
            Some(work::Subject::Placed { foot, skill }) => {
                if let Ok((_, mut item, health)) = loose.flying.get_mut(work.entity)
                    && let Some(mut trap) = item.mechanism(health)
                {
                    match trap.disarm(skill, foot, (tick, focus)) {
                        trap::Outcome::Triggered => {
                            item.trigger();
                            focus.end_interaction(work.entity);
                        }
                        trap::Outcome::Retry => item.disarm_failures = trap.failures,
                        trap::Outcome::Cleared => {
                            let def = catalog.get(item.gear);
                            if let Some(reward) =
                                work::Recovery::mine(&def.name, room.practice(), &tick.data)
                            {
                                focus.forget(work.entity);
                                commands.entity(work.entity).despawn();
                                reward.spill(foot, commands, (tick, focus));
                            }
                        }
                    }
                }
                return;
            }
            None => return,
        }
    } else {
        let Some(cursor) = action.or(tele).and_then(|e| e.cursor).or(pointer.0) else {
            return;
        };
        // Location.getDist removes the direct hover in darkness. actTele
        // can still search near the cursor, subject to both line checks.
        // A second press can always put an object down. The mana threshold
        // applies only to starting a new lift, including the nearby search.
        let attempt = lift && !room.base && stats.mana >= 200.;
        let Some((hit, near)) = pick_at(room, cursor, attempt) else {
            return;
        };
        let range_squared = stats.tele_range_squared();
        if near {
            let middle = actor.center(room);
            if cursor.distance_squared(middle) > range_squared || !room.line_open(eye, cursor) {
                return;
            }
        }
        // The nearby search yields only liftable bodies, never a hover.
        let reachable = !near && hover(focus, hit);
        if hit.prop.is_some_and(|i| room.objects[i].caption_only()) {
            return;
        }
        if request && reachable {
            focus.used = true;
        }
        if Occupant::busy(occupants, *id, hit.entity) {
            focus.can_lift = false;
            focus.can_use = false;
            return;
        }
        let grabbing = attempt && (near || focus.can_lift);
        if !(grabbing || request && reachable) {
            return;
        }
        // UnitPlayer.actAction always checks sight for loot and entrances.
        // actTele can lift loot through cover when the room allows mastery.
        let through_cover = !room.port_off
            && stats.bonuses.value("telemaster", 0.) > 0.
            && (grabbing
                || hit
                    .prop
                    .is_some_and(|i| room.objects[i].all_action != "comein"));
        let target = if grabbing { None } else { hit.prop };
        if !through_cover && !room.line_open_to(eye, hit.center, target) {
            focus.notify("info/noVisible");
            return;
        }
        if let Some(i) = hit.prop
            && electrical::touch(commands, room, i, hit.center, *id)
        {
            return;
        }
        if let Some(mass) = hit.lift_mass.filter(|_| grabbing) {
            occupants[current].subject = Some(hit.entity);
            focus.grip_mass = mass;
            focus.carried_mass = mass;
            if let Some(i) = hit.prop {
                let obj = &mut room.objects[i];
                obj.sign = false;
                if obj.kind == Kind::Mine {
                    obj.mass = toss::Toss::MINE_MASS;
                }
            }
            actor.lifted(hit.entity);
            focus.tele_key = telekinesis::TeleKey::Grip;
            focus.carried = Some(hit.entity);
            vitals.spells.take_port_charge();
            return;
        }
        if !focus.can_use {
            return;
        }
        let Some(index) = hit.prop else {
            if loose.birds.contains(hit.entity) && input.held(Action::Interact) {
                let duration = 30. / REFERENCE_HZ;
                focus.working = Some(Work {
                    entity: hit.entity,
                    started: time.elapsed(),
                    remaining: duration,
                    duration,
                    action: WorkAction::Use,
                    sound: None,
                });
            } else if let Ok((_, mut drop)) = loose.drops.get_mut(hit.entity) {
                // E on a loose pickup competes by reach in loot::collect.
                drop.take(*id);
            } else if input.held(Action::Interact)
                && let Ok((_, item, hp)) = loose.flying.get(hit.entity)
                && let Some(trap) = item.mechanism(hp)
            {
                focus.working = Some(Work::disarm(hit.entity, time.elapsed(), trap, stats, 0.));
            }
            if focus.working.is_some() {
                occupants[current].subject = Some(hit.entity);
            }
            return;
        };
        // Interact.act consumes scrTouch before any trap, lock or use.
        // A held key cannot immediately open the moving reward as well.
        let obj = &room.objects[index];
        if obj.script_on_touch && journey.triggers.insert(format!("touch/{}", obj.script)) {
            occupants[current].subject = Some(hit.entity);
            commands.write_message(StoryRequest::Script {
                id: obj.script.clone(),
                owner: obj.code.clone(),
            });
            return;
        }
        // Reserve only a real action. A teammate may hold the missing key.
        let Some(work) = Work::begin(
            hit.entity,
            time.elapsed(),
            obj,
            journey,
            stats,
            &bag,
            catalog,
        ) else {
            return;
        };
        if work.duration > 0. {
            if input.held(Action::Interact) {
                // Interact.beginAct starts Box.setVisState("comein") now.
                // Travel remains conditional on completing the hold.
                if matches!(work.action, WorkAction::Use) && obj.all_action == "comein" {
                    sound_at(&mut tick.spatial, hit.feet, &obj.open_sound, 1.);
                    #[cfg(feature = "client")]
                    commands.entity(work.entity).insert(Entering(work.started));
                }
                focus.working = Some(work);
                occupants[current].subject = Some(work.entity);
            }
            return;
        }
        (work.entity, index, work.action, hit.center, hit.feet)
    };

    let activate_now = match operation {
        WorkAction::Use => true,
        WorkAction::Trap(skill) => {
            let training = room.practice();
            let obj = &mut room.objects[index];
            let Some(trap) = &mut obj.trap else { return };
            match trap.disarm(skill, foot, (tick, focus)) {
                trap::Outcome::Triggered if obj.kind == Kind::Mine => {
                    obj.arm_countdown();
                    focus.end_interaction(entity);
                    false
                }
                trap::Outcome::Triggered => {
                    commands.write_message(TrapTriggered { index, center });
                    !obj.alarm_panel() && obj.activates_after_unlock()
                }
                trap::Outcome::Retry => false,
                trap::Outcome::Cleared => {
                    if obj.kind == Kind::Checkpoint
                        && !trap.alarm
                        && let Some(reward) = work::Recovery::charge(training, &tick.data)
                    {
                        reward.spill(foot, commands, (tick, focus));
                    }
                    obj.kind == Kind::Mine || obj.activates_after_unlock()
                }
            }
        }
        WorkAction::Lock(LockAccess::Requires(name)) => {
            let mastery = room.objects[index].lock.mastery;
            focus.reward("info/needSkill", name.into(), u32::from(mastery));
            false
        }
        WorkAction::Lock(LockAccess::Key) => {
            // A key releases only the lock. Activation and any @cons cost
            // belong to a subsequent action, not to this reusable key.
            let obj = &mut room.objects[index];
            if obj.unlock_with_key(&bag, catalog) {
                lock::Outcome::Key.report(obj.lock.kind, foot, focus);
            }
            false
        }
        WorkAction::Lock(LockAccess::Attempt(skill)) => {
            let lock = &mut room.objects[index].lock;
            let outcome = unlock(lock, skill, stats, &mut bag, catalog, &mut tick.rolls.0);
            outcome.report(lock.kind, foot, focus);
            if outcome == lock::Outcome::Discharged {
                let difficulty = journey.room_difficulty(room, &tick.data);
                let power = room.objects[index].lock.discharge_power(difficulty);
                let voltage = power * (0.8 + tick.rolls.0.f32() * 0.4);
                let gear = health::Protection::equipped(&bag, catalog, &tick.data);
                electrical::discharge(
                    commands,
                    (room, time),
                    (&mut actor, &mut vitals, &mut bag),
                    &gear,
                    focus,
                    voltage,
                    Some(center),
                );
            } else if outcome == lock::Outcome::Jammed
                && room.objects[index].all_action == "robocell"
            {
                super::traps::activate_cells(room, journey, commands, &mut tick.rolls.0);
            }
            outcome == lock::Outcome::Opened && room.objects[index].activates_after_unlock()
        }
        WorkAction::Snare { opened, rank } => {
            // Interact.act checks needSkill only after the full hold.
            let required = if opened { 3 } else { 1 };
            if rank < required {
                focus.reward("info/needSkill", "eff/repair".into(), u32::from(required));
            } else {
                hazards::operate(entity, &mut room.objects[index], foot, commands);
            }
            false
        }
    };
    if !activate_now {
        return;
    }
    // Interact.actOsn pays once, after any required hold or security step.
    // The charge on the terminal is a local emitter, not an EMP explosion.
    if !room.objects[index].consumes.is_empty() {
        let name = &room.objects[index].consumes;
        let Some(item) = catalog.find(GoodKind::Item, name, 0) else {
            focus.notify("info/noPoss");
            return;
        };
        let paid = bag.consume_one(item);
        focus
            .notify(if paid {
                "info/usedCons"
            } else {
                "info/needCons"
            })
            .item = Some(item);
        if !paid {
            return;
        }
        if name == "empbomb" {
            commands.write_message(TrapEffect {
                center,
                visual: TrapVisual::Emp,
                radius: 0.,
                shake: 0.,
            });
        }
    }
    occupants[current].subject = Some(entity);
    activate(
        (index, center),
        (
            *id,
            &actor,
            loot::Opener {
                stats: &vitals,
                bag: &bag,
                catalog,
            },
        ),
        room,
        journey,
        (props, occupants.iter().map(|p| p.bounds)),
        commands,
        (tick, focus),
    );
}

// Keep the distance check tied to the carried body when the cursor passes
// over unrelated objects. The release margin applies to squared distance.
pub(super) fn sustain(
    time: Res<Time<Fixed>>,
    room: Res<Room>,
    props: Props<'_, '_>,
    (drops, flying): (Query<&Drop>, Query<&toss::Toss>),
    mut players: Query<(&Player, &mut Vitals, &Controls, &mut Focus)>,
    journey: Res<Journey>,
) {
    let frames = time.delta_secs() * REFERENCE_HZ;
    for (actor, mut stats, input, mut focus) in &mut players {
        let mut strain = 0.;
        let target = focus.carried.and_then(|entity| {
            if let Ok((_, body, unit)) = props.get(entity) {
                let obj = &room.objects[body.prop.0];
                let feet = body.pose(obj)?.feet;
                let mass = unit.map_or(obj.mass, |(unit, _)| unit.mass);
                Some((feet, mass, false))
            } else if let Ok(item) = flying.get(entity) {
                Some((item.foot(), item.mass(), true))
            } else {
                drops
                    .get(entity)
                    .ok()
                    .map(|drop| (drop.feet, drop.mass, true))
            }
        });
        if let Some((_, mass, item)) = target.filter(|(feet, _, _)| {
            stats.mana > 0.
                && actor.feet.distance_squared(*feet) <= stats.tele_range_squared() * 1.2
        }) {
            focus.carried_mass = mass;
            let guide = telekinesis::Guidance::new(actor, &stats, input, time.delta_secs());
            focus.guide = if item { guide } else { guide.world_space() };
        } else {
            focus.drop_carried();
        }
        let hover = actor.hovering();
        if focus.carried.is_some() || hover.is_some() || stats.spells.crystal > 0. {
            stats.mana_recovery = 0.;
            let drain = stats.lift_drain(focus.grip_mass, hover) * frames;
            stats.mana = (stats.mana - drain).max(0.);
            // UnitPlayer combines both costs before applying magic strain.
            // The 3x factor applies only while carrying without self-levitation.
            if !room.practice() {
                let tele_mana = stats.telekinetic_strain();
                strain = drain * tele_mana * 0.04 * if hover.is_some() { 1. } else { 3. };
            }
        } else if actor.boosting_flight() {
            stats.mana_recovery = -stats.bonuses.value("alicornRunMana", 2.);
            stats.mana = (stats.mana + stats.mana_recovery * frames).max(0.);
        } else {
            let rate = stats.mana_recovery_factor();
            let minimum = stats.bonuses.value("recManaMin", 0.) * rate;
            stats.mana_recovery = stats.mana_recovery.max(minimum) + 0.025 * rate * frames;
            stats.mana = (stats.mana + stats.mana_recovery * frames).min(Vitals::MAX_MANA);
        }
        stats.strain(strain, time.delta_secs(), journey.in_battle());
    }
}

// UnitTurret.hack(0) cuts power. An expert can bring the same gun back
// online later. Only the first transfer pays XP.
fn claim_turret(
    ai: &mut String,
    mount: &mut crate::room::TurretMount,
    health: Option<&Health>,
    security: bool,
    xp: u32,
) -> Option<u32> {
    if !health.is_some_and(Health::alive) {
        return None;
    }
    if !security {
        mount.powered_down = true;
        return None;
    }
    let waking = std::mem::take(&mut mount.powered_down);
    if ai == "ally" {
        return waking.then_some(0);
    }
    *ai = "ally".into();
    Some(xp)
}

#[test]
fn security_takeover_wakes_shutdown_mounts_and_pays_only_once() {
    let mut ai = String::new();
    let mut mount = crate::room::TurretMount::default();
    let mut claim = |health, security| claim_turret(&mut ai, &mut mount, health, security, 20);
    let living = Some(&Health(10.));
    assert_eq!(claim(Some(&Health(0.)), true), None);
    assert_eq!(claim(None, true), None);
    assert_eq!(claim(living, false), None);
    assert_eq!(claim(living, true), Some(20));
    assert_eq!(claim(living, true), None);
    assert_eq!(claim(living, false), None);
    assert_eq!(claim(living, true), Some(0));
    assert!(!mount.powered_down);
    assert_eq!(ai, "ally");
}

fn activate(
    (index, center): (usize, Vec2),
    (owner, actor, opener): (PlayerId, &Player, loot::Opener),
    room: &mut Room,
    journey: &mut Journey,
    (props, players): (&Props<'_, '_>, impl Iterator<Item = Rect>),
    commands: &mut Commands,
    (tick, focus): (&mut loot::LootContext, &mut Focus),
) {
    let stats = opener.stats;
    let spatial = &mut tick.spatial;
    let practice = room.practice();
    let obj = &mut room.objects[index];
    let foot = center - Vec2::Y * obj.size[1] * 0.5;
    let entity_at = |slot| {
        props
            .iter()
            .find_map(|(entity, body, _)| (body.prop.0 == slot).then_some(entity))
    };
    obj.sign = false;
    if obj.alarm_panel() {
        obj.interactive = false;
        obj.opened = true;
        focus.can_use = false;
        focus.notify("info/alarmOff");
        return;
    }
    if obj.restores_power() {
        // Box.initFun checks the skill after the uninterrupted hold, before
        // either the opening sensor script or the power-up sequence can run.
        if stats.progress.rank("repair") < 4 {
            focus.reward("info/needSkill", "eff/repair".into(), 4);
            return;
        }
        obj.interactive = false;
        focus.can_use = false;
        focus.notify("info/unFixLock");
    }
    if let Some(device) = &obj.device {
        let charge = device.kind == crate::room::DeviceKind::Charge;
        if devices::disarm(obj, stats, focus, &tick.data) {
            if charge {
                if let Some(reward) = work::Recovery::charge(practice, &tick.data) {
                    reward.spill(center, commands, (tick, focus));
                }
            } else {
                loot::empty(
                    room,
                    index,
                    center,
                    commands,
                    opener,
                    (tick, focus),
                    journey,
                );
            }
        }
        return;
    }
    if obj.kind == Kind::Mine {
        if let Some(reward) = obj.finish_recovery(practice, &tick.data) {
            reward.spill(foot, commands, (tick, focus));
        }
        return;
    }
    if obj.kind == Kind::Captive {
        if !obj.opened
            && let Some(person) = obj.actor.as_ref().and_then(|a| a.captive.as_ref())
        {
            // UnitCaptive.free is the interaction *after* opening the lock.
            obj.opened = true;
            obj.interactive = false;
            focus.can_use = false;
            sound_at(spatial, center, "metal_door_open", 1.);
            if let Some(entity) = entity_at(index) {
                commands.write_message(Freed(entity));
            }
            commands.write_message(Experience {
                amount: 500,
                center: Some(actor.feet + Vec2::Y * (100. / TILE)),
            });
            if !person.quest_id.is_empty() {
                tick.triggers
                    .write(Trigger::Take(person.quest_id.clone(), owner));
                commands.write_message(quests::Change::Count(person.quest_id.clone()));
            }
        }
        return;
    }
    if matches!(
        obj.kind,
        Kind::Passage | Kind::Backtrack | Kind::StageGate | Kind::Trial
    ) {
        if obj.kind == Kind::Passage && (actor.fetter.is_some() || focus.busy_at_passage(actor)) {
            return;
        }
        if !journey.use_door(room, index, owner, actor.size(room)) {
            focus.notify("info/noOutLoc");
        }
        return;
    }
    match (obj.kind, obj.all_action.as_str()) {
        (Kind::Map, _) => {
            #[cfg(feature = "client")]
            commands.write_message(crate::pip::OpenMap);
            return;
        }
        (Kind::Station, _) => {
            #[cfg(feature = "client")]
            {
                use crate::pip_data::CraftStation;
                let station = match obj.all_action.as_str() {
                    "stove" => CraftStation::Stove,
                    "lab" => CraftStation::Lab,
                    "work" => CraftStation::Workbench,
                    _ => return,
                };
                commands.write_message(crate::pip::OpenStation(station));
            }
            return;
        }
        (Kind::Checkpoint, _) => {
            focus.can_use = false;
            if obj.checkpoint_destination(journey).is_some() {
                tick.triggers.write(Trigger::Teleport(index, owner));
                return;
            }
            if obj.opened {
                // Reactivation updates the destination without re-running the
                // point's first-visit actions or rewards.
                tick.triggers.write(Trigger::ReopenCheckpoint(index, owner));
                return;
            }
        }
        (_, action) if obj.is_loot_container() => {
            if action == "robocell" && !obj.triggered {
                focus.notify("info/robocellOff");
            }
            obj.toggle(center, spatial);
            obj.interactive = false;
            focus.can_use = false;
        }
        (Kind::Terminal, "prob_help") => {
            commands.write_message(crate::story::StoryRequest::TrialHelp);
            return;
        }
        (Kind::Terminal, "app" | "vault") => {
            #[cfg(feature = "client")]
            commands.write_message(crate::story::StoryCommand::Pip(
                if obj.all_action == "app" { 8 } else { 9 },
                0,
            ));
            return;
        }
        (Kind::Terminal, "stand") => {
            #[cfg(feature = "client")]
            commands.write_message(crate::pip::OpenStand);
            return;
        }
        (Kind::Terminal, "hack_robot") => {
            let security = stats.bonuses.value("security", 0.) > 0.;
            for (entity, body, _) in props.iter() {
                let other = &mut room.objects[body.prop.0];
                if !other.is_turret() || other.broken || !other.enabled || other.severed() {
                    continue;
                }
                let xp = other.defeat_xp();
                let Some(crate::room::ActorSpec {
                    ai,
                    mount: Some(mount),
                    ..
                }) = &mut other.actor
                else {
                    continue;
                };
                if let Some(amount) = claim_turret(ai, mount, body.health, security, xp) {
                    commands
                        .entity(entity)
                        .entry::<crate::creature::Turret>()
                        .and_modify(|mut turret| turret.reprogram());
                    if amount > 0 {
                        commands.write_message(Experience {
                            amount,
                            center: Some(body.position.0),
                        });
                    }
                }
            }
            let message = if security {
                "info/term1Control"
            } else {
                "info/term1Act"
            };
            focus.notify(message).at = Some(foot);
        }
        (Kind::Terminal, "hack_lock") => {
            for index in 0..room.objects.len() {
                let other = &mut room.objects[index];
                if other.hack != 0 && !other.broken && !(other.unlock_activates && other.opened) {
                    let target = entity_at(index);
                    other.remote_unlock(target, commands);
                    if other.unlock_activates && other.kind == Kind::Door {
                        set_door(room, index, true, target, commands, spatial);
                    }
                }
            }
            focus.notify("info/term2Act").at = Some(foot);
        }
        _ => {}
    }
    loot::empty(
        room,
        index,
        center,
        commands,
        opener,
        (tick, focus),
        journey,
    );
    let spatial = &mut tick.spatial;
    if room.objects[index].kind == Kind::Door {
        let open = !room.objects[index].opened;
        if !open && overlaps_door(room, index, players, props) {
            focus.notify("info/noClose");
            return;
        }
        set_door(room, index, open, entity_at(index), commands, spatial);
        // Interact.door makes player noise only for manual operation.
        commands.write_message(crate::creature::Disturbance {
            owner,
            noise: stats.bonuses.value("noiseDoorOpen", 300.),
            shine: 0.,
        });
    }
    tick.triggers.write(Trigger::Interact(index, owner));
}

#[cfg(test)]
pub(super) fn activate_trial_object(world: &mut World, index: usize) {
    use bevy::ecs::system::RunSystemOnce;
    world
        .run_system_once(
            move |mut room: ResMut<Room>,
                  mut journey: ResMut<Journey>,
                  mut commands: Commands,
                  mut tick: loot::LootContext,
                  props: Props,
                  catalog: Res<Catalog>,
                  player: Single<(&Player, &Vitals, &Inventory, &mut Focus)>| {
                let (actor, stats, bag, mut focus) = player.into_inner();
                assert!(room.objects[index].offers_action(&journey));
                let bounds = actor.rect(&room);
                activate(
                    (index, room.objects[index].center.into()),
                    (
                        PlayerId::HOST,
                        actor,
                        loot::Opener {
                            stats,
                            bag,
                            catalog: &catalog,
                        },
                    ),
                    &mut room,
                    &mut journey,
                    (&props, std::iter::once(bounds)),
                    &mut commands,
                    (&mut tick, &mut focus),
                );
            },
        )
        .unwrap();
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires the compiled workshop"]
fn searchable_prop_spends_its_action_without_losing_its_body() {
    let game = crate::content::test_game();
    let mut workshop = crate::content::test_land("workshop");
    let room = workshop.rooms.remove(&[2, 2, 1]).unwrap();
    let index = room
        .objects
        .iter()
        .position(|o| o.kind == Kind::Movable && o.has_loot())
        .unwrap();
    let mut world = events::switch_world(game, room, Vec2::ZERO);
    activate_trial_object(&mut world, index);
    let prop = &world.resource::<Room>().objects[index];
    assert!(prop.opened && !prop.has_loot() && prop.has_body());
    assert!(!prop.interactive && !prop.offers_action(world.resource::<Journey>()));
    assert!(
        world
            .query::<&Drop>()
            .iter(&world)
            .any(|d| d.id == "hcrystal")
    );
}

#[cfg(test)]
pub(super) fn take_trial_drop(world: &mut World, id: &str) {
    use bevy::ecs::system::RunSystemOnce;

    let mut drop = world
        .query::<&mut Drop>()
        .iter_mut(world)
        .find(|d| d.id == id)
        .unwrap();
    assert!(drop.prize);
    drop.take(PlayerId::HOST);
    let center = drop.center();
    let mut actors = world.query::<&mut Player>();
    let height = actors
        .single(world)
        .unwrap()
        .height(world.resource::<Room>());
    actors.single_mut(world).unwrap().feet = center - Vec2::Y * height * 0.5;
    world.run_system_once(loot::collect).unwrap();
}

#[test]
#[ignore = "requires compiled expedition libraries and inventory"]
fn trial_goal_safe_drops_loot_and_leaves_the_second_box_for_manual_pickup() {
    use bevy::ecs::system::RunSystemOnce;
    use std::collections::BTreeMap;

    let game = crate::content::test_game();
    let book = &crate::content::LIBRARIES["random_stable"];
    let mut run = book.start(12, 2);
    run.seed = 17;
    let plan = BTreeMap::from([([1, 0], "doors".into())]);
    let base = book.build_with_trials(&run, &plan).unwrap();
    let (journey, room) = Journey::enter(base, Some([1, 0, 3])).unwrap();
    let goal = room.trial.as_ref().unwrap().goals[0];
    let case = room
        .objects
        .iter()
        .position(|o| o.contents.iter().any(|item| item.id == "cryo"))
        .unwrap();
    let mut replay = room.clone();
    let mut world = trials::trial_world(game, room, journey);
    let use_object = |world: &mut World, index: usize| {
        activate_trial_object(world, index);
        world.run_system_once(events::resolve).unwrap();
    };
    use_object(&mut world, goal);
    let journey = world.resource::<Journey>();
    assert!(journey.triggers.contains("prob_doors"));
    assert!(world.resource::<Room>().objects[case].has_loot());
    let objects = &world.resource::<Room>().objects;
    assert!(objects[goal].opened && !objects[goal].has_loot());
    assert!(!objects[case].opened && objects[case].offers_action(journey));
    assert!(world.query::<&Drop>().iter(&world).any(|d| d.prize));
    use_object(&mut world, case);
    assert!(!world.resource::<Room>().objects[case].has_loot());
    let mut bags = world.query::<&Inventory>();
    let cryo = world
        .resource::<Catalog>()
        .find(GoodKind::Weapon, "cryo", 0)
        .unwrap();
    assert_eq!(bags.single(&world).unwrap().durability(cryo), None);
    take_trial_drop(&mut world, "cryo");
    assert_eq!(bags.single(&world).unwrap().durability(cryo), Some(1.));
    trials::prepare(&mut replay, &world.resource::<Journey>().triggers);
    assert!(!replay.objects[goal].opened && !replay.objects[goal].has_loot());
    assert!(replay.objects[case].opened && !replay.objects[case].has_loot());
    assert!(replay.port_off && replay.pet_off);
    world.insert_resource(replay);
    use_object(&mut world, goal);
    let cleared = world.resource::<Room>();
    assert!(cleared.cleared_trial() && !cleared.port_off && !cleared.pet_off);
}

pub(super) fn push_door(
    room: &mut Room,
    index: usize,
    entity: Entity,
    commands: &mut Commands,
    spatial: &mut MessageWriter<SpatialCue>,
) {
    let door = &room.objects[index];
    if door.kind != Kind::Door
        || door.opened
        || door.broken
        || !door.enabled
        || !door.interactive
        || door.lock.level > 0
    {
        return;
    }
    sound_at(spatial, door.center.into(), &door.open_sound, 1.);
    room.push_door(index);
    commands.entity(entity).insert(ColliderDisabled);
}

/// A direct action, a switch and a terminal all change the same physical door.
pub(super) fn set_door(
    room: &mut Room,
    index: usize,
    open: bool,
    entity: Option<Entity>,
    commands: &mut Commands,
    spatial: &mut MessageWriter<SpatialCue>,
) {
    let door = &mut room.objects[index];
    if door.broken {
        return;
    }
    if open
        && door.auto_close > 0.
        && let Some(entity) = entity
    {
        // A second command on an already open door renews its full time.
        commands
            .entity(entity)
            .insert(events::AutoClose(door.auto_close));
    }
    if door.opened == open {
        if door.pushed_open {
            room.set_door(index, open);
        }
        return;
    }
    sound_at(
        spatial,
        door.center.into(),
        if open {
            &door.open_sound
        } else {
            &door.close_sound
        },
        1.,
    );
    room.set_door(index, open);
    if let Some(entity) = entity {
        if open {
            commands.entity(entity).insert(ColliderDisabled);
        } else {
            commands.entity(entity).remove::<ColliderDisabled>();
        }
    }
}
