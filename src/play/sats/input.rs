use super::*;
#[cfg(any(feature = "client", test))]
use crate::pip_data::{RangedSpec, TossSpec};
#[cfg(feature = "client")]
use crate::{
    creature::view::Picture,
    input::{Bindings, InputButton},
};

// Sats.trass used the unmodified XML radius. Match the actual player
// projectile and throw, including a blast with a secondary damage effect.
#[cfg(any(feature = "client", test))]
fn area_radius(stats: &Vitals, shot: Option<&RangedSpec>, toss: Option<&TossSpec>) -> f32 {
    let radius = toss
        .map(|s| s.radius)
        .or_else(|| shot.filter(|s| s.splash > 0.).map(|s| s.radius))
        .unwrap_or_default();
    radius * stats.bonuses.value("explRadMult", 1.) / TILE
}

#[derive(Default, PartialEq)]
pub(super) struct Analysis {
    pub level: f32,
    pub hp: f32,
    pub skin: f32,
    pub armor: f32,
    pub magic: f32,
    pub chance: f32,
}

#[derive(PartialEq)]
pub(super) struct Candidate {
    pub analysis: Option<Analysis>,
    pub entity: Entity,
    pub index: usize,
    pub center: Vec2,
    pub size: Vec2,
    pub chance: Option<f32>,
    pub(super) bounds: Rect,
}

#[derive(Default)]
pub(super) struct Screen {
    pub candidates: Vec<Candidate>,
    pub cursor: Option<Vec2>,
    hover: Option<usize>,
    spec: Option<SatsSpec>,
    proficiency: f32,
    #[cfg(feature = "client")]
    pub preview: Preview,
}

#[cfg(feature = "client")]
#[derive(Default)]
pub(super) struct Preview {
    pub origin: Vec2,
    pub speed: f32,
    pub acceleration: f32,
    pub gravity: f32,
    pub arc: Option<toss::ArcSpec>,
    pub melee: bool,
    pub radius: f32,
}

impl Screen {
    fn point_at(&mut self, point: Option<Vec2>) {
        self.cursor = point;
        self.hover = point.and_then(|p| self.candidates.iter().rposition(|u| u.bounds.contains(p)));
    }

    pub(super) fn hovered(&self) -> Option<&Candidate> {
        self.candidates.get(self.hover?)
    }

    // Sats.mOver shows the analysis even for a weapon that can only
    // mark a point. Only the red glow grants a lock in Sats.setCel.
    fn locked(&self) -> Option<&Candidate> {
        self.hovered().filter(|c| c.chance.is_some())
    }
}

#[cfg(feature = "client")]
impl Sats {
    pub(crate) fn highlight(&self, entity: Entity) -> Option<bool> {
        (self.planning && self.screen.candidates.iter().any(|c| c.entity == entity))
            .then_some(self.screen.locked().is_some_and(|c| c.entity == entity))
    }
}

// The same First-stage event pass owns inventory and S.A.T.S. so a click is
// attributed to the mode and pointer position that were current at that edge.
#[cfg(feature = "client")]
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct Planner<'w, 's> {
    state: crate::pip::Operator<'w, 's, &'static mut Sats>,
    pub(crate) focus: crate::pip::Operator<'w, 's, &'static mut Focus>,
    keys: Res<'w, Bindings>,
    vision: crate::pip::Operator<'w, 's, &'static vision::Vision>,
    aim: crate::pip::Operator<'w, 's, &'static ranged::Aim>,
    swing: crate::pip::Operator<'w, 's, &'static swing::Swing>,
    camera: Query<'w, 's, (&'static Camera, &'static GlobalTransform), crate::client::MainCamera>,
    targets: Targets<'w, 's>,
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Targets<'w, 's> {
    room: Res<'w, Room>,
    catalog: Res<'w, Catalog>,
    data: Res<'w, PipData>,
    creatures: Res<'w, crate::creature::CreatureData>,
    origins: Res<'w, CastOrigins>,
    objects: Query<'w, 's, (Entity, Subject<'static>, Option<&'static Rotation>)>,
    actors: Query<'w, 's, &'static crate::creature::Brain>,
    mounts: Query<'w, 's, &'static crate::creature::Turret>,
    #[cfg(feature = "client")]
    pictures: Query<'w, 's, (&'static Picture, &'static Transform, &'static Sprite)>,
}

#[cfg(feature = "client")]
impl Planner<'_, '_> {
    pub(crate) fn inventory_controls(&mut self) -> (&mut Focus, &mut Sats) {
        (&mut self.focus, &mut self.state)
    }

    pub(crate) fn active(&self) -> bool {
        self.state.planning
    }

    pub(crate) fn cursor(&mut self, pos: Option<Vec2>) {
        if self.active() {
            let point = pos.and_then(|pos| {
                let (camera, tr) = self.camera.single().ok()?;
                camera.viewport_to_world_2d(tr, pos).ok()
            });
            self.state.screen.point_at(point);
        }
    }

    pub(crate) fn press(
        &mut self,
        button: InputButton,
        cursor: Option<Vec2>,
        player: &Player,
        bag: &Inventory,
        stats: &Vitals,
    ) -> bool {
        let action = self.keys.0.get(&button).copied();
        if !self.active() {
            if action != Some(Action::Sats) {
                return false;
            }
            if let Some((id, screen)) = self.targets.scan(
                (player, bag, stats),
                (&self.vision, &self.aim, &self.swing),
                &mut self.focus,
            ) {
                self.state.open(id, screen, &mut self.focus);
            }
            self.cursor(cursor);
            return self.active();
        }
        self.cursor(cursor);
        self.state.command(action, &mut self.focus);
        true
    }
}

impl Sats {
    fn open(&mut self, id: Id, screen: Screen, focus: &mut Focus) {
        self.begin(id);
        self.screen = screen;
        focus.selected = None;
        focus.working = None;
    }

    fn command(&mut self, action: Option<Action>, focus: &mut Focus) {
        match action {
            Some(Action::Attack) => {
                let screen = &self.screen;
                if let (Some(cursor), Some(spec)) = (screen.cursor, screen.spec) {
                    let target = screen.locked();
                    let unit = target.map(|c| c.entity);
                    let point = target.map_or(cursor, |c| c.center);
                    let proficiency = screen.proficiency;
                    if !self.select(unit, point, &spec, proficiency) {
                        focus.notify("info/noOd");
                    }
                }
            }
            Some(Action::Telekinesis) => self.undo(),
            Some(Action::Interact | Action::Sats) => self.confirm(),
            _ => {}
        }
    }

    fn refresh(&mut self, screen: Screen, cap: f32) {
        // A moving target can leave sight, die or be replaced while the plan is open.
        // Keep point shots intact. Only live locks and affordable orders survive.
        let len = self.orders.len();
        let cost = screen.spec.and_then(|s| s.reservation(screen.proficiency));
        let mut available = self.points().min(cap);
        self.orders.retain_mut(|order| {
            let Some(cost) = cost.filter(|&n| n <= available) else {
                return false;
            };
            if let Some(entity) = order.target {
                let Some(unit) = screen.candidates.iter().find(|c| c.entity == entity) else {
                    return false;
                };
                order.point = unit.center;
            }
            order.reserved = cost;
            available -= cost;
            true
        });
        if self.orders.len() != len || self.screen.candidates != screen.candidates {
            self.revision = self.revision.wrapping_add(1);
        }
        self.available = available;
        self.screen = screen;
    }
}

impl Targets<'_, '_> {
    fn scan(
        &self,
        (player, bag, stats): (&Player, &Inventory, &Vitals),
        (vision, aim, swing): (&vision::Vision, &ranged::Aim, &swing::Swing),
        focus: &mut Focus,
    ) -> Option<(Id, Screen)> {
        if !permitted(&self.room, stats)
            || !stats.can_attack()
            || stats.pip_off()
            || stats.health <= 0.
        {
            return None;
        }
        let Some((id, mut spec)) = bag
            .selected()
            .and_then(|id| Some((id, *self.data.sats_for(self.catalog.get(id))?)))
        else {
            focus.notify("info/noSats");
            return None;
        };
        if let Some((msg, item)) = unavailable(bag, stats, id, &self.catalog, &self.data) {
            focus.notify(msg).item = item;
            return None;
        }
        let def = self.catalog.get(id);
        let entry = self.data.entry(def);
        let toss = self.data.toss.get(def.name.as_ref());
        if let Some(reason) = entry.weapon_restriction(&stats.progress, toss) {
            focus.notify(reason);
            return None;
        }
        let bonus = strike::WeaponStats::new(stats, entry, toss);
        spec.cost *= bonus.cost;
        spec.precision *= bonus.precision;
        let shot = self.data.ranged_emitter(def).map(|(s, _)| s);
        let origin = if aim.primary().id == Some(id) {
            aim.primary().origin
        } else {
            // The destination weapon may not have a pose yet. Never draw
            // its preview from the outgoing weapon's last world position.
            if shot.is_some_and(|s| !s.cast.is_empty()) {
                self.origins.position(player, &self.room)
            } else {
                let ahead = player.feet + Vec2::X * f32::from(player.facing);
                ranged::anchor(player, &self.room, ahead, false, false)
            }
        };
        let melee = if spec.melee {
            let Some(weapon) = swing::weapon(&self.data, def) else {
                focus.notify("info/noSats");
                return None;
            };
            Some(swing::MeleeAim::new(&self.room, player, stats, weapon))
        } else {
            None
        };
        let chance_origin = melee.as_ref().map_or(origin, |aim| {
            if swing.id == Some(id) {
                swing.origin
            } else {
                aim.origin
            }
        });
        // UnitPlayer.detecting is also the rear reach of a melee scan.
        // Ranged S.A.T.S. uses the all-around variant of Unit.look.
        let rear = if player.in_cover() || stats.bonuses.value("stealthMult", 1.) < 0.5 {
            0.
        } else {
            crate::creature::REACH
        };
        let mut screen = Screen {
            #[cfg(feature = "client")]
            preview: Preview {
                origin: melee.as_ref().map_or(origin, |aim| aim.origin),
                speed: shot.map_or(0., |s| s.speed * bonus.speed / TILE),
                acceleration: shot.map_or(0., |s| s.acceleration / TILE),
                gravity: shot.map_or(0., |s| s.gravity / TILE),
                arc: toss.map(|s| toss::ArcSpec::new(s, &bonus)),
                melee: spec.melee,
                radius: melee
                    .as_ref()
                    .map_or_else(|| area_radius(stats, shot, toss), |aim| aim.radius),
            },
            spec: Some(spec),
            proficiency: bonus.sats_proficiency,
            ..default()
        };
        for (entity, (prop, pose, hp), rotation) in &self.objects {
            let object = &self.room.objects[prop.0];
            // Sats.getUnits checks invis, not isVis. An undiscovered mine
            // can be selected here without revealing it for normal interaction.
            if !(object.is_turret()
                || matches!(
                    object.kind,
                    Kind::Creature | Kind::Training | Kind::Snare | Kind::Mine
                ))
                || !object.direct_player_target()
            {
                continue;
            }
            let Some((center, size)) = object.impact_bounds(pose, Some(hp), None) else {
                continue;
            };
            if !spec.melee && !vision.sees_unit(center) {
                continue;
            }
            let Some(target) = self.data.targets.get(object.combat_profile()) else {
                continue;
            };
            let brain = self.actors.get(entity).ok();
            let mount = self.mounts.get(entity).ok();
            if brain.is_some_and(|b| !b.visible_for_targeting())
                || mount.is_some_and(|t| t.retracted(object))
            {
                continue;
            }
            let species = brain.and_then(|_| self.creatures.entries.get(&object.id));
            let dexter = brain
                .zip(species)
                .map_or(target.dexterity, |(brain, species)| {
                    brain.target_dexterity(&species.stats, target.dexterity)
                });
            let size = crate::physics::rotated_size(size, rotation);
            let target = center + Vec2::Y * size.y * 0.1;
            let visible = if let Some(aim) = &melee {
                // Unit.look is a visibility test, not a limit on the swing.
                let range = aim.radius * 1.2 + 100. / TILE;
                look(&self.room, player, target, range, Some(rear))
            } else {
                let visibility = if matches!(object.kind, Kind::Mine | Kind::Snare) {
                    trap_visibility(object)
                } else if species.is_some_and(|s| s.stats.slime) {
                    TRAP_VISIBILITY
                } else {
                    1000.
                };
                ranged_look(
                    &self.room,
                    player,
                    target,
                    spec.vision,
                    visibility,
                    brain.map_or_else(
                        || mount.map_or(0., |turret| turret.demask()),
                        |b| b.demask(),
                    ),
                )
            };
            if !visible {
                continue;
            }
            let feet = center - Vec2::Y * size.y * 0.5;
            let bounds = Rect::from_center_size(center, size);
            #[cfg(feature = "client")]
            let bounds = self
                .pictures
                .iter()
                .find(|(pic, _, _)| pic.0 == entity)
                .and_then(|(_, tr, sprite)| Picture::bounds(tr, sprite))
                .unwrap_or(bounds);
            let training = object.kind == Kind::Training;
            let analysis = (training || stats.bonuses.value("modAnalis", 0.) > 0.).then(|| {
                let mut result = Analysis {
                    hp: hp.0,
                    skin: if training { object.passive_skin() } else { 0. },
                    ..default()
                };
                if let (Some(brain), Some(species)) = (brain, species) {
                    let spec = &species.stats;
                    result.level = brain.combat_level();
                    let scale = spec.armor_scale(result.level);
                    result.skin = spec.scaled_skin(result.level, object.hero_type());
                    if brain.armor_health().is_some() {
                        result.armor = spec.armor * scale;
                        result.magic = spec.magic_armor * scale;
                        result.chance = spec.armor_chance;
                    }
                } else if let Some(turret) = mount
                    && let Some(spec) = self.creatures.turrets.get(&object.id)
                {
                    let (level, intact) = turret.armor_state();
                    result.level = level;
                    if intact {
                        let scale = 1. + level * 0.1;
                        result.armor = spec.armor * scale;
                        result.magic = spec.magic_armor * scale;
                        result.chance = spec.armor_chance;
                    }
                }
                result
            });
            screen.candidates.push(Candidate {
                analysis,
                entity,
                index: prop.0,
                center,
                size,
                bounds,
                chance: (!spec.hide_chance).then(|| {
                    spec.chance(
                        chance_origin.distance(feet),
                        size.y,
                        dexter,
                        bonus.sats_proficiency,
                        bonus.skill,
                        bonus.mazil,
                    )
                }),
            });
        }
        Some((id, screen))
    }
}

/// Live planning receives each seat's world-space edges, never another
/// window's mouse. Rescan at the simulation's reference rate and before clicks.
pub(super) fn streamed(
    time: Res<Time<Fixed>>,
    targets: Targets,
    mut players: Query<
        (
            (&Player, &Inventory, &Vitals),
            (&vision::Vision, &ranged::Aim, &swing::Swing),
            &Pointer,
            &mut Controls,
            &mut Sats,
            &mut Focus,
        ),
        With<crate::input::Streamed>,
    >,
) {
    let frame = (time.elapsed_secs_f64() * f64::from(REFERENCE_HZ)).fract()
        < f64::from(time.delta_secs() * REFERENCE_HZ);
    for (actor, senses, pointer, mut controls, mut sats, mut focus) in &mut players {
        let mut presses = controls.edges().iter().filter(|e| e.state.is_pressed());
        let opening = !sats.planning();
        if opening && !presses.any(|e| e.action == Action::Sats) {
            continue;
        }
        if controls.suppressed() || (!opening && actor.1.selected() != sats.gear) {
            sats.clear();
            continue;
        }
        if opening || frame || !controls.edges().is_empty() {
            let Some((id, screen)) = targets.scan(actor, senses, &mut focus) else {
                if !opening {
                    sats.clear();
                    controls.suppress_step();
                }
                continue;
            };
            if opening {
                sats.open(id, screen, &mut focus);
            } else {
                sats.refresh(screen, actor.2.bonuses.value("maxOd", SATS_MAX_OD));
            }
        }
        for edge in presses {
            sats.screen.point_at(edge.cursor.or(pointer.0));
            sats.command(Some(edge.action), &mut focus);
            if !sats.planning() {
                break;
            }
        }
        sats.screen.point_at(pointer.0);
        controls.consume(&[
            Action::Attack,
            Action::Telekinesis,
            Action::Interact,
            Action::Sats,
        ]);
        controls.suppress_step();
    }
}

#[test]
fn live_plan_follows_a_lock_then_refunds_it_without_discarding_aimed_shots() {
    let spec = SatsSpec {
        cost: 18.,
        shots: 1,
        precision: 1.,
        anti_precision: 0.,
        deviation: 0.,
        vision: 1.,
        melee: false,
        hide_chance: false,
    };
    let mut state = Sats {
        planning: true,
        ..default()
    };
    let enemy = Entity::PLACEHOLDER;
    assert!(state.select(Some(enemy), Vec2::ZERO, &spec, 1.));
    assert!(state.select(None, Vec2::Y, &spec, 1.));
    let mut screen = Screen {
        spec: Some(spec),
        proficiency: 1.,
        ..default()
    };
    screen.candidates.push(Candidate {
        entity: enemy,
        center: Vec2::X,
        index: 0,
        size: Vec2::ONE,
        bounds: Rect::from_center_size(Vec2::X, Vec2::ONE),
        analysis: None,
        chance: Some(1.),
    });
    state.refresh(screen, SATS_MAX_OD);
    assert_eq!(state.aiming_at(), Some(Vec2::X));
    state.rebind(|_| None);
    state.refresh(
        Screen {
            spec: Some(spec),
            proficiency: 0.5,
            ..default()
        },
        SATS_MAX_OD,
    );
    assert_eq!(state.aiming_at(), Some(Vec2::Y));
    assert_eq!(state.available(), SATS_MAX_OD - spec.cost * 2.);
    state.cross_room(Vec2::X, None);
    assert!(!state.planning());
    assert_eq!(state.available(), SATS_MAX_OD);
}

#[test]
#[ignore = "requires the compiled starting inventory"]
fn live_sats_consumes_only_its_seats_controls_and_confirms_the_click_position() {
    use crate::input::{Bindings, InputButton, Pending, Streamed};
    use bevy::{ecs::system::RunSystemOnce, input::ButtonState};
    let (mut world, ..) = strike::mortal_target();
    world.init_resource::<CastOrigins>();
    let [planner, other] = [KeyCode::KeyV, KeyCode::KeyD].map(|key| {
        let mut bag = Inventory::new_game(world.resource::<Catalog>(), true);
        bag.finish_switch();
        world
            .spawn((
                Player::new(Vec2::ONE),
                Vitals::new(default()),
                bag,
                Streamed,
                vision::Vision::default(),
                ranged::Aim::default(),
                swing::Swing::default(),
                Pointer(Some(Vec2::Y)),
                Controls::pressing(&[key]),
                Focus::default(),
                Sats::default(),
            ))
            .id()
    });
    world.run_system_once(streamed).unwrap();
    assert!(world.get::<Sats>(planner).unwrap().planning());
    assert!(world.get::<Controls>(planner).unwrap().suppressed());
    assert!(!world.get::<Controls>(other).unwrap().suppressed());
    let mut pending = Pending::default();
    for button in [
        InputButton::Mouse(MouseButton::Left),
        InputButton::Key(KeyCode::KeyE),
    ] {
        pending.button(
            button,
            ButtonState::Pressed,
            &Bindings::default(),
            default(),
            Some(Vec2::X),
        );
    }
    pending
        .take_step(None, false, default())
        .apply(&mut world.get_mut::<Controls>(planner).unwrap());
    world.run_system_once(streamed).unwrap();
    let plan = world.get::<Sats>(planner).unwrap();
    assert!(!plan.planning());
    assert_eq!(plan.aiming_at(), Some(Vec2::X));
    assert!(
        !world
            .get::<Controls>(planner)
            .unwrap()
            .pressed(Action::Interact)
    );
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires the compiled equipment and perk tables"]
fn pistol_range_and_sats_estimate_distinguish_proficiency_from_perks() {
    let data = &crate::content::PIP;
    let mut stats = Vitals::new(data.physiology);
    stats.progress.skills.insert("smallguns".into(), 20);
    stats.progress.perks.insert("pistol".into(), 1);
    stats.progress.perks.insert("mathlogic".into(), 2);
    stats.recalculate(data);
    let bonus = strike::WeaponStats::new(&stats, &data.entries[&GoodKind::Weapon]["r32"], None);
    let mut spec = data.sats["r32"][0];
    assert_eq!(
        data.ranged["r32"][0].precision * bonus.nominal_precision,
        10.
    );
    spec.precision *= bonus.precision;
    assert_eq!(
        spec.chance(30., 2., 0.9, bonus.sats_proficiency, bonus.skill, 0.),
        0.5
    );
    assert_eq!(spec.cost * bonus.cost / bonus.sats_proficiency, 18.);
}

#[test]
#[ignore = "requires the compiled equipment and perk tables"]
fn sats_previews_explosive_and_secondary_effect_radii_with_and_without_zona() {
    let data = &crate::content::PIP;
    let mut stats = Vitals::new(data.physiology);
    for (learned, scale) in [(false, 1.), (true, 1.25)] {
        if learned {
            stats.progress.perks.insert("zona".into(), 1);
            stats.recalculate(data);
        }
        assert_eq!(area_radius(&stats, Some(&data.ranged["r32"][0]), None), 0.);
        for id in ["mlau", "incin", "fireball"] {
            let shot = &data.ranged[id][0];
            assert_eq!(
                area_radius(&stats, Some(shot), None),
                shot.radius * scale / TILE
            );
        }
        for id in ["grenade", "gasgr", "acidgr", "molotov"] {
            let toss = &data.toss[id];
            assert_eq!(
                area_radius(&stats, None, Some(toss)),
                toss.radius / TILE * scale
            );
        }
    }
}
