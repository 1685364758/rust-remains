use super::*;
use crate::{
    creature::view::Picture,
    input::{Bindings, InputButton},
    pip_data::{RangedSpec, TossSpec},
};

// Sats.trass used the unmodified XML radius. Match the actual player
// projectile and throw, including a blast with a secondary damage effect.
fn area_radius(stats: &Vitals, shot: Option<&RangedSpec>, toss: Option<&TossSpec>) -> f32 {
    let radius = toss
        .map(|s| s.radius)
        .or_else(|| shot.filter(|s| s.splash > 0.).map(|s| s.radius))
        .unwrap_or_default();
    radius * stats.bonuses.value("explRadMult", 1.) / TILE
}

#[derive(Default)]
pub(super) struct Analysis {
    pub level: f32,
    pub hp: f32,
    pub skin: f32,
    pub armor: f32,
    pub magic: f32,
    pub chance: f32,
}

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
    pub origin: Vec2,
    pub cursor: Option<Vec2>,
    pub speed: f32,
    pub acceleration: f32,
    pub gravity: f32,
    pub arc: Option<toss::ArcSpec>,
    pub melee: bool,
    pub radius: f32,
    hover: Option<usize>,
    spec: Option<SatsSpec>,
    proficiency: f32,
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

impl Sats {
    pub(crate) fn highlight(&self, entity: Entity) -> Option<bool> {
        (self.planning && self.screen.candidates.iter().any(|c| c.entity == entity))
            .then_some(self.screen.locked().is_some_and(|c| c.entity == entity))
    }
}

// The same First-stage event pass owns inventory and S.A.T.S. so a click is
// attributed to the mode and pointer position that were current at that edge.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct Planner<'w, 's> {
    state: crate::LocalActor<'w, 's, &'static mut Sats>,
    pub(crate) focus: crate::LocalActor<'w, 's, &'static mut Focus>,
    keys: Res<'w, Bindings>,
    room: Res<'w, Room>,
    vision: crate::LocalActor<'w, 's, &'static vision::Vision>,
    catalog: Res<'w, Catalog>,
    data: Res<'w, PipData>,
    creatures: Res<'w, crate::creature::CreatureData>,
    aim: crate::LocalActor<'w, 's, &'static ranged::Aim>,
    origins: Res<'w, CastOrigins>,
    swing: crate::LocalActor<'w, 's, &'static swing::Swing>,
    camera: Query<'w, 's, (&'static Camera, &'static GlobalTransform), crate::client::MainCamera>,
    objects: Query<'w, 's, (Entity, Subject<'static>, Option<&'static Rotation>)>,
    actors: Query<'w, 's, &'static crate::creature::Brain>,
    mounts: Query<'w, 's, &'static crate::creature::Turret>,
    pictures: Query<'w, 's, (&'static Picture, &'static Transform, &'static Sprite)>,
}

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

    fn notice(&mut self, key: &'static str, item: Option<Id>) {
        self.focus.notify(key).item = item;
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
            if action != Some(Action::Sats) || !stats.can_attack() || stats.pip_off() {
                return false;
            }
            self.open(player, bag, stats);
            self.cursor(cursor);
            return self.active();
        }
        self.cursor(cursor);
        match action {
            Some(Action::Attack) => {
                let screen = &self.state.screen;
                if let (Some(cursor), Some(spec)) = (screen.cursor, screen.spec) {
                    let target = screen.locked();
                    let unit = target.map(|c| c.entity);
                    let point = target.map_or(cursor, |c| c.center);
                    let proficiency = screen.proficiency;
                    if !self.state.select(unit, point, &spec, proficiency) {
                        self.notice("info/noOd", None);
                    }
                }
            }
            Some(Action::Telekinesis) => self.state.undo(),
            Some(Action::Interact | Action::Sats) => self.state.confirm(),
            _ => {}
        }
        true
    }

    fn open(&mut self, player: &Player, bag: &Inventory, stats: &Vitals) {
        // S.A.T.S. receives window events before the fixed-step controls.
        if !permitted(&self.room, stats) {
            return;
        }
        let Some((id, mut spec)) = bag
            .selected()
            .and_then(|id| Some((id, *self.data.sats_for(self.catalog.get(id))?)))
        else {
            self.notice("info/noSats", None);
            return;
        };
        if let Some((msg, item)) = unavailable(bag, stats, id, &self.catalog, &self.data) {
            self.notice(msg, item);
            return;
        }
        let def = self.catalog.get(id);
        let entry = self.data.entry(def);
        let toss = self.data.toss.get(def.name.as_ref());
        if let Some(reason) = entry.weapon_restriction(&stats.progress, toss) {
            self.notice(reason, None);
            return;
        }
        let bonus = strike::WeaponStats::new(stats, entry, toss);
        spec.cost *= bonus.cost;
        spec.precision *= bonus.precision;
        let shot = self.data.ranged_emitter(def).map(|(s, _)| s);
        let origin = if self.aim.primary().id == Some(id) {
            self.aim.primary().origin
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
                self.notice("info/noSats", None);
                return;
            };
            Some(swing::MeleeAim::new(&self.room, player, stats, weapon))
        } else {
            None
        };
        let chance_origin = melee.as_ref().map_or(origin, |aim| {
            if self.swing.id == Some(id) {
                self.swing.origin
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
            origin: melee.as_ref().map_or(origin, |aim| aim.origin),
            speed: shot.map_or(0., |s| s.speed * bonus.speed / TILE),
            acceleration: shot.map_or(0., |s| s.acceleration / TILE),
            gravity: shot.map_or(0., |s| s.gravity / TILE),
            arc: toss.map(|s| toss::ArcSpec::new(s, &bonus)),
            melee: spec.melee,
            radius: melee
                .as_ref()
                .map_or_else(|| area_radius(stats, shot, toss), |aim| aim.radius),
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
            if !spec.melee && !self.vision.sees_unit(center) {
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
            let bounds = self
                .pictures
                .iter()
                .find(|(pic, _, _)| pic.0 == entity)
                .and_then(|(_, tr, sprite)| Picture::bounds(tr, sprite))
                .unwrap_or_else(|| Rect::from_center_size(center, size));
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
        self.state.begin(id);
        self.state.screen = screen;
        self.focus.selected = None;
        self.focus.working = None;
    }
}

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
