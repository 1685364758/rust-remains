//! UnitRaider requests attacks. WClub then keeps moving on every reference
//! frame, including recovery and the frames after losing sight.
use super::*;
use crate::{
    pip_data::{SwingMotion, SwingSpec},
    play::swing,
};

#[derive(Clone, Default)]
pub(super) struct Club {
    grip: Vec2,
    offset: Vec2,
    angle: f32,
    side: f32,
    trail: f32,
    #[cfg(feature = "client")]
    action: Option<(bool, u16)>,
    #[cfg(feature = "client")]
    previous_pose: Option<(Vec2, f32)>,
    combo: swing::Combo,
    trigger: u8,
    cycle: Option<Cycle>,
}

#[derive(Clone)]
struct Cycle {
    duration: f32,
    left: u16,
    power: f32,
    previous: (Vec2, Vec2),
    aim: IVec2,
    sounded: bool,
    wall_hit: bool,
    player_checked: bool,
    checked: Vec<Entity>,
}

pub(super) struct Hit {
    impulse: Vec2,
    direction: Vec2,
    decal: u8,
    flare: Option<crate::pip_data::Flare>,
    bleed: f32,
    effect: Option<(Affliction, f32)>,
}

fn sweep_contact(
    commands: &mut Commands,
    at: Vec2,
    direction: Vec2,
    material: u8,
    kind: u8,
    (decal, flare): (u8, Option<crate::pip_data::Flare>),
    damage: f32,
    wall: Option<f32>,
) {
    if let Some(effect) =
        crate::pulse::PulseFx::strike(decal, material, at, direction, damage, flare)
    {
        commands.write_message(effect);
    }
    crate::play::projectile_contact(commands, at, material, kind, decal, damage, wall);
}

impl Hit {
    pub(super) fn apply(
        &self,
        attack: &Attack,
        (_hit, wound): (DirectHit, Wound),
        player: &mut Player,
        stats: &mut Vitals,
        (data, protection): (&PipData, Protection),
        out: &mut Output,
    ) {
        // Unit.udarBullet uses its own dodge and damage roll. A blade
        // does not consume the immunity window for body collisions.
        ballistics::push(&protection, player, self.impulse, 1.);
        let amount = wound.amount();
        sweep_contact(
            &mut out.commands,
            attack.origin,
            self.direction,
            if amount > 0. { 10 } else { 1 },
            attack.kind,
            (self.decal, self.flare),
            amount,
            None,
        );
        #[cfg(feature = "client")]
        HitFx::projectile(
            &mut out.commands,
            attack.origin,
            self.direction,
            _hit,
            amount,
        );
        if !wound.allows_effects(stats) {
            return;
        }
        if self.bleed > 0. && stats.bonuses.vulnerability(13) > 0.1 {
            if stats.bleeding <= 0. {
                out.focus.notify("info/cut");
            }
            stats.bleeding += self.bleed;
        }
        if let Some((effect, power)) = self.effect
            && let Some(message) = stats.ranged_effect(data, &protection, effect, power)
        {
            out.focus.notify(message);
        }
    }
}

#[test]
fn crossing_keeps_weapon_offsets_and_discards_the_old_sweep() {
    let mut brain = Brain::default();
    let from = vec2(47., 3.);
    let to = vec2(1., 8.);
    brain.combat.floating_grip = Some(from + Vec2::Y);
    brain.combat.club = Some(Box::new(Club {
        grip: from + Vec2::X,
        trail: 1.,
        ..default()
    }));
    brain.move_with_weapon(from, to);
    assert_eq!(brain.combat.floating_grip, Some(to + Vec2::Y));
    let club = brain.combat.club.as_ref().unwrap();
    assert_eq!(club.grip, to + Vec2::X);
    assert_eq!(club.trail, 0.);
}

impl Brain {
    pub(crate) fn move_with_weapon(&mut self, from: Vec2, to: Vec2) {
        self.teleport(to);
        if let Some(grip) = &mut self.combat.floating_grip {
            *grip = to + (*grip - from);
        }
        if let Some(club) = &mut self.combat.club {
            club.grip = to + (club.grip - from);
            // Contacts and previous blade poses belong to the departed room.
            club.cycle = None;
            club.offset = Vec2::ZERO;
            club.trail = 0.;
            #[cfg(feature = "client")]
            {
                club.previous_pose = None;
                club.action = None;
            }
        }
    }

    #[cfg(feature = "client")]
    pub(in crate::creature) fn club_pose(
        &self,
        origin: Vec2,
        facing: f32,
        phase: f32,
    ) -> (Vec2, f32, f32) {
        let Some(club) = &self.combat.club else {
            return (origin, facing, 0.);
        };
        // Enemy item sprites flip X. WClub's original art flips Y.
        let flip = if club.side < 0. {
            std::f32::consts::PI
        } else {
            0.
        };
        let grip = club.grip + club.offset;
        let angle = club.angle + flip;
        if let Some((last, previous)) = club.previous_pose {
            let delta = angle - previous;
            let turn = delta.sin().atan2(delta.cos());
            return (last.lerp(grip, phase), club.side, previous + turn * phase);
        }
        (grip, club.side, angle)
    }

    #[cfg(feature = "client")]
    pub(in crate::creature) fn club_trail(&self) -> (f32, bool) {
        self.combat.club.as_ref().map_or((0., false), |club| {
            (
                club.trail,
                club.cycle.as_ref().is_some_and(|cycle| cycle.power > 1.5),
            )
        })
    }

    #[cfg(feature = "client")]
    pub(in crate::creature) fn club_action(&self) -> Option<(bool, usize)> {
        let (contact, age) = self.combat.club.as_ref()?.action?;
        Some((contact, usize::from(age)))
    }

    pub(super) fn swing_club(
        &mut self,
        stats: &Stats,
        spec: &SwingSpec,
        mount: Vec2,
        body: &Body,
        ctx: &mut Context,
    ) {
        let side = self.look_direction();
        let club = self.combat.club.get_or_insert_with(|| {
            Box::new(Club {
                grip: mount,
                ..default()
            })
        });
        #[cfg(feature = "client")]
        {
            club.previous_pose = (club.side == side && stats.floating_weapon).then(|| {
                let flip = if side < 0. { std::f32::consts::PI } else { 0. };
                (club.grip + club.offset, club.angle + flip)
            });
        }
        // Unlike the player's weapon, an enemy's floating grip approaches
        // a point one tile ahead of its owner, independently of the target.
        let anchor = vec2(body.feet.x + side * 40. / TILE, mount.y);
        let movement = (anchor - club.grip) * 0.5;
        club.grip += movement;
        club.side = side;
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        let contact_grip = body.room.melee_grip(center, club.grip);
        let aim = if self.memory == 0 {
            body.feet + vec2(side * body.size.x * 2., body.size.y)
        } else {
            self.target
        };
        let dir = (aim - center).try_normalize().unwrap_or(Vec2::X * side);
        let delta = self.target - body.feet - Vec2::Y * body.size.y;
        let press = self.shock == 0
            && matches!(self.combat.order, Order::Advance | Order::Hold)
            && delta.x.abs() < 120. / TILE
            && delta.y.abs() < spec.rapid * 8. / TILE
            && fastrand::f32() < 0.3;
        if club.trigger(
            press,
            spec,
            dir,
            aim,
            contact_grip,
            body.room,
            self.ailments.modifiers.melee_rate,
        ) {
            self.veil.exposure(100.);
            if !spec.prepare.is_empty() {
                ctx.commands
                    .write_message(SpatialCue(Cue(spec.prepare.clone(), 1.), club.grip));
            }
        }
        let left = club
            .cycle
            .as_ref()
            .map_or(0., |cycle| f32::from(cycle.left));
        let p = club
            .cycle
            .as_ref()
            .map_or(0., |cycle| swing::progress(left, cycle.duration, 1.));
        let (offset, blade_dir) = swing::pose(spec.motion, side, dir, p);
        club.trail = 0.;
        let contact = club
            .cycle
            .as_ref()
            .is_some_and(|cycle| swing::active(spec.motion, left, cycle.duration));
        club.offset =
            swing::display_grip(body.room, spec, contact_grip, offset, blade_dir) - club.grip;
        club.angle = blade_dir.to_angle();
        if !contact {
            club.angle -= ((movement.x * side - movement.y) * TILE * 0.5).to_radians();
        }
        // Capture the displayed frame before the clock advances. Continuous
        // tools make contact on their final frame, which retires the cycle.
        #[cfg(feature = "client")]
        {
            club.action = club
                .cycle
                .as_ref()
                .map(|cycle| (contact, cycle.duration as u16 - cycle.left));
        }
        let Some(cycle) = &mut club.cycle else {
            return;
        };
        if contact {
            if spec.motion == SwingMotion::Arc {
                club.trail = if cycle.power > 1.5 {
                    1.
                } else {
                    (10. / cycle.duration).min(1.)
                };
            }
            if !cycle.sounded && !spec.sound.is_empty() {
                ctx.commands.write_message(SpatialCue(
                    Cue(spec.sound.clone(), 0.5 + fastrand::f32() * 0.5),
                    club.grip,
                ));
                cycle.sounded = true;
            }
            let pose = (contact_grip + offset, blade_dir);
            if let Some((entity, point, direction)) =
                cycle.contact_box(spec, pose, contact_grip, body.room, ctx.guard, ctx.carried)
            {
                if !spec.hit_sound.is_empty() {
                    ctx.commands
                        .write_message(SpatialCue(Cue(spec.hit_sound.clone(), 1.), point));
                }
                if let Some(mat) = ctx.guard.block(
                    body.room,
                    entity,
                    vec2(side, 0.2),
                    spec.knock * cycle.power,
                    ctx.vitals,
                ) {
                    sweep_contact(
                        ctx.commands,
                        point,
                        direction,
                        mat,
                        spec.kind,
                        (spec.decal, spec.flare),
                        spec.damage * cycle.power,
                        None,
                    );
                }
            }
            let group = stats.current_group(self.allegiance);
            let player = if group.rival(Group::Player) {
                let size = vec2(body.room.player.width, ctx.actor.height(body.room));
                Rect::from_center_size(ctx.actor.feet + Vec2::Y * size.y * 0.5, size)
            } else {
                Rect::EMPTY
            };
            let rivals = ctx.senses.population.melee_targets(group, self.rival);
            let damage_scale = stats.skill * self.level.skill() * self.level.weapon();
            let power = cycle.power;
            cycle.trace(
                spec,
                pose,
                contact_grip,
                body.room,
                player,
                rivals,
                |contact| {
                    contact.resolve(
                        self.shooter_id,
                        spec,
                        side,
                        damage_scale,
                        power,
                        self.level.value,
                        ctx.commands,
                    );
                },
            );
        }
        cycle.left -= 1;
        if cycle.left == 0 {
            club.cycle = None;
        }
    }
}

impl Club {
    fn trigger(
        &mut self,
        press: bool,
        spec: &SwingSpec,
        dir: Vec2,
        target: Vec2,
        contact_grip: Vec2,
        room: &Room,
        melee_rate: f32,
    ) -> bool {
        self.combo.tick(1.);
        let locked = self.trigger > 0 && !spec.repeat;
        self.trigger = self.trigger.saturating_sub(1);
        if !press {
            return false;
        }
        if locked {
            self.trigger = 3;
            return false;
        }
        if let Some(cycle) = &self.cycle {
            self.combo.interrupt(f32::from(cycle.left));
            return false;
        }
        // WClub.resultRapid uses skillConf. Enemy weaponSkill scales
        // damage, not speed. Water doubles the entire animation.
        // WClub.resultRapid excludes continuous weapons from rapidMultCont.
        let rate = if spec.motion == SwingMotion::Continuous {
            1.
        } else {
            melee_rate
        };
        let duration = (spec.rapid / rate * if room.wet(self.grip) { 2. } else { 1. }).max(1.);
        let finisher = spec.combo && self.combo.start(duration);
        self.trigger = 3;
        self.cycle = Some(Cycle {
            duration,
            left: duration as u16,
            power: if finisher { 2. } else { 1. },
            previous: swing::initial(spec.motion, self.side, dir, contact_grip),
            aim: target.floor().as_ivec2(),
            sounded: false,
            wall_hit: false,
            player_checked: false,
            checked: Vec::new(),
        });
        true
    }
}

enum Strike {
    Wall(Vec2, u8, Vec2),
    Player(Vec2, Vec2),
    Rival(Entity, Vec2, Vec2),
}

impl Cycle {
    // Bullet.run checks the held box even after a unit or wall contact.
    // A failed block still consumes the one roll for this box and stroke.
    fn contact_box(
        &mut self,
        spec: &SwingSpec,
        pose: (Vec2, Vec2),
        grip: Vec2,
        room: &Room,
        guard: &crate::play::TeleGuard,
        carried: Option<Entity>,
    ) -> Option<(Entity, Vec2, Vec2)> {
        let entity = carried?;
        if self.checked.contains(&entity) {
            return None;
        }
        let (point, direction) =
            swing::segments(spec, self.previous, pose).find_map(|(a, b)| {
                let (t, _) = guard.contact(room, Some(entity), a, b)?;
                let point = a.lerp(b, t);
                (room.ray_blocker(point).is_none() && room.line_open(grip, point))
                    .then(|| (point, (b - a).normalize_or_zero()))
            })?;
        self.checked.push(entity);
        Some((entity, point, direction))
    }

    fn trace(
        &mut self,
        spec: &SwingSpec,
        pose: (Vec2, Vec2),
        grip: Vec2,
        room: &Room,
        player: Rect,
        targets: impl IntoIterator<Item = (Entity, opponents::MeleeTarget)>,
        mut contact: impl FnMut(Strike),
    ) {
        // WClub reuses one bullet for the whole stroke. Its tilehit and
        // unit list are independent, even when the same segment hits both.
        let previous = std::mem::replace(&mut self.previous, pose);
        let reach = swing::segments(spec, previous, pose)
            .fold(Rect::EMPTY, |r, (a, b)| r.union(Rect::from_corners(a, b)));
        let mut targets = targets
            .into_iter()
            .filter(|(id, target)| {
                let bounds = target.bounds(room);
                bounds.min.cmple(reach.max).all()
                    && bounds.max.cmpge(reach.min).all()
                    && !self.checked.contains(id)
            })
            .collect::<Vec<_>>();
        if self.wall_hit && self.player_checked && targets.is_empty() {
            return;
        }
        for (a, b) in swing::segments(spec, previous, pose) {
            let dir = (b - a).normalize_or_zero();
            for mut step in swing::sweep_steps(room, grip, a, b) {
                let point = step.point;
                if let Some(tile) = room.ray_blocker(point) {
                    let cell = point.floor().as_ivec2();
                    if !self.wall_hit
                        && (spec.motion != SwingMotion::Arc || cell == self.aim)
                        && step.visible()
                    {
                        self.wall_hit = true;
                        contact(Strike::Wall(point, tile.mat, dir));
                    }
                } else {
                    // Bullet.udar records each reachable body once per stroke.
                    if !self.player_checked && player.contains(point) && step.visible() {
                        self.player_checked = true;
                        contact(Strike::Player(point, dir));
                    }
                    targets.retain(|&(entity, target)| {
                        let Some(at) = step.contact(|from, to| target.contact(room, from, to))
                        else {
                            return true;
                        };
                        self.checked.push(entity);
                        contact(Strike::Rival(entity, at, dir));
                        false
                    });
                }
                if self.wall_hit && self.player_checked && targets.is_empty() {
                    return;
                }
            }
        }
    }
}

impl Strike {
    fn resolve(
        self,
        source: Option<Offender>,
        spec: &SwingSpec,
        side: f32,
        damage_scale: f32,
        power: f32,
        level: f32,
        commands: &mut Commands,
    ) {
        let damage = spec.damage * damage_scale * power;
        // Player contact is resolved by Attack after checking dodge and armor.
        if let Self::Wall(point, ..) | Self::Rival(_, point, _) = self
            && !spec.hit_sound.is_empty()
        {
            commands.write_message(SpatialCue(
                Cue(spec.hit_sound.clone(), crate::play::impact_gain(damage)),
                point,
            ));
        }
        match self {
            Self::Wall(point, mat, direction) => {
                sweep_contact(
                    commands,
                    point,
                    direction,
                    mat,
                    spec.kind,
                    (spec.decal, spec.flare),
                    damage,
                    Some(spec.destroy),
                );
            }
            Self::Rival(entity, point, direction) => {
                let mut effects = crate::play::HitEffects::plain().rival();
                effects.resident_attacker = source;
                effects.sweep = Some((direction, spec.flare));
                effects.decal = spec.decal;
                effects.penetration = spec.penetration;
                effects.critical = Critical::weapon(spec.crit, spec.crit_damage, level);
                effects.affliction = spec.status.map(|kind| crate::play::Infliction {
                    kind,
                    chance: spec.chance,
                    power: spec.power,
                });
                if spec.bleed_chance > 0. && fastrand::f32() < spec.bleed_chance {
                    effects.bleed = spec.bleed;
                }
                crate::play::support_impact(
                    commands,
                    entity,
                    point,
                    vec2(side, 0.2),
                    (ballistics::damage_roll(damage), spec.kind),
                    spec.knock * power,
                    effects,
                );
            }
            Self::Player(point, direction) => {
                let bleed = if spec.bleed_chance > 0. && fastrand::f32() < spec.bleed_chance {
                    spec.bleed
                } else {
                    0.
                };
                let effect = spec
                    .status
                    .filter(|_| fastrand::f32() < spec.chance)
                    .map(|e| (e, spec.power));
                commands.write_message(Attack {
                    origin: point,
                    source: Source::Club(Hit {
                        direction,
                        impulse: vec2(side, 0.2) * spec.knock * power,
                        decal: spec.decal,
                        flare: spec.flare,
                        bleed,
                        effect,
                    }),
                    damage: ballistics::damage_roll(damage),
                    penetration: spec.penetration,
                    critical: Critical::weapon(spec.crit, spec.crit_damage, level),
                    kind: spec.kind,
                    sound: spec.hit_sound.clone(),
                });
            }
        }
    }
}

#[test]
#[ignore = "requires the compiled creature and melee definitions"]
fn a_stroke_hits_overlapping_opponents_and_a_fallen_ally_but_spares_living_allies() {
    use crate::room::expedition::Library;
    let game = crate::content::test_game();
    let books: std::collections::BTreeMap<String, Library> = game.decode("libraries").unwrap();
    let data: CreatureData = game.decode("creatures").unwrap();
    let pip: PipData = game.decode("pip").unwrap();
    let spec = &pip.swings["spear"][0];
    let mut room = crate::creature::tests::arena();
    let mut world = World::new();
    let center = vec2(5., 2.5);
    let (body, _, resistance) = Death::Physical
        .body_parts(center, &data.entries["molerat"], &mut Brain::default(), 0.)
        .unwrap();
    let [ally, corpse, first, second, neutral] =
        ["molerat", "molerat", "scorp1", "scorp1", "tarakan"].map(|id| {
            let slot = room.objects.len();
            let mut obj = books["random_plant"].encounters["molerat"].clone();
            obj.id = id.into();
            obj.enabled = true;
            obj.size = [1., 1.];
            room.objects.push(obj);
            world
                .spawn((
                    Prop(slot),
                    Position(center),
                    Health(10.),
                    Brain::default(),
                    resistance.clone(),
                ))
                .id()
        });
    world.entity_mut(corpse).insert((Health(0.), body));
    let mut state =
        bevy::ecs::system::SystemState::<(opponents::Units, opponents::Mounts)>::new(&mut world);
    let (units, mounts) = state.get(&world).unwrap();
    let mut population = opponents::Population::default();
    population.collect(&room, &data, &units, &mounts);
    assert!(population.get(corpse).is_none());
    assert!(population.get(ally).is_some() && population.get(neutral).is_some());
    let mut club = Club {
        grip: vec2(2.5, 2.5),
        side: 1.,
        ..default()
    };
    assert!(club.trigger(true, spec, Vec2::X, center, club.grip, &room, 1.));
    let cycle = club.cycle.as_mut().unwrap();
    let (offset, dir) = swing::pose(spec.motion, 1., Vec2::X, 0.5);
    let mut hits = Vec::new();
    for pose in [(club.grip + offset, dir), cycle.previous] {
        cycle.trace(
            spec,
            pose,
            club.grip,
            &room,
            Rect::EMPTY,
            population.melee_targets(Group::Rodents, Some(first)),
            |contact| match contact {
                Strike::Rival(id, ..) => hits.push(id),
                _ => panic!("unexpected contact"),
            },
        );
    }
    assert_eq!(hits.len(), 3);
    assert!([first, second, corpse].iter().all(|id| hits.contains(id)));

    let mut gun = books["random_plant"].encounters["turret0"].clone();
    gun.detach_turret();
    gun.set_barrel_angle(0.);
    gun.actor.as_mut().unwrap().mount.as_mut().unwrap().variant = Some(1);
    let pivot = vec2(5.4, 3.);
    let muzzle = pivot + Vec2::X * (42. / TILE);
    let barrel = opponents::MeleeTarget::Detached {
        index: room.objects.len(),
        center: pivot - gun.barrel_pivot(),
        rotation: default(),
    };
    room.objects.push(gun);
    let thrust = |room: &Room, grip, from, to| {
        let mut cycle = cycle.clone();
        let pose = |tip| (tip - Vec2::X * (spec.inset / TILE), Vec2::X);
        cycle.previous = pose(from);
        let mut at = None;
        cycle.trace(
            spec,
            pose(to),
            grip,
            room,
            Rect::EMPTY,
            [(Entity::PLACEHOLDER, barrel)],
            |hit| {
                if let Strike::Rival(_, point, _) = hit {
                    at = Some(point);
                }
            },
        );
        at
    };
    // Both samples miss the muzzle, but the thrust crosses it.
    let above = muzzle + Vec2::Y * (4. / TILE);
    let below = muzzle - Vec2::Y * (4. / TILE);
    assert!(thrust(&room, above, above, below).is_some_and(|p| p.y < above.y && p.y > below.y));

    // The last segment starts inside the barrel, just behind a wall corner.
    room.tiles[2 * 8 + 4].solid = true;
    let grip = vec2(3.325, 3.01);
    let tip = muzzle + Vec2::Y * 0.01;
    assert_eq!(thrust(&room, grip, vec2(5.5125, 2.71), tip), Some(tip));
}

#[test]
#[ignore = "requires the compiled melee definitions"]
fn a_raider_thrust_traces_the_tip_and_stops_at_a_wall() {
    let game = crate::content::test_game();
    let data: PipData = game.decode("pip").unwrap();
    let spec = &data.swings["spear"][0];
    let mut room = crate::creature::tests::arena();
    let mut club = Club {
        grip: vec2(2.5, 2.5),
        side: 1.,
        ..default()
    };
    let target = vec2(5., 2.5);
    assert!(club.trigger(true, spec, Vec2::X, target, club.grip, &room, 1.));
    let cycle = club.cycle.as_ref().unwrap();
    assert_eq!(cycle.duration, spec.rapid);
    let (offset, dir) = swing::pose(spec.motion, 1., Vec2::X, 0.5);
    let pose = (club.grip + offset, dir);
    let trace = |room: &Room, center, rival| {
        let mut cycle = cycle.clone();
        let mut hits = Vec::new();
        let player = Rect::from_center_size(center, Vec2::ONE);
        // Sweep back through the same points in the same attack.
        for sample in [pose, cycle.previous] {
            cycle.trace(spec, sample, club.grip, room, player, rival, |hit| {
                hits.push(hit)
            });
        }
        hits
    };
    assert!(matches!(
        trace(&room, target, None).as_slice(),
        [Strike::Player(_, dir)] if dir.x > 0.
    ));
    assert!(trace(&room, vec2(1.5, 2.5), None).is_empty());
    let rival = Some((
        Entity::PLACEHOLDER,
        opponents::MeleeTarget::Body(Rect::from_center_size(target, Vec2::ONE)),
    ));
    assert!(matches!(
        trace(&room, target, rival).as_slice(),
        [Strike::Player(_, _), Strike::Rival(..)]
    ));
    assert!(matches!(
        trace(&room, vec2(1.5, 2.5), rival).as_slice(),
        [Strike::Rival(..)]
    ));
    room.tiles[2 * 8 + 4].solid = true;
    assert!(matches!(
        trace(&room, vec2(3.5, 2.5), rival).as_slice(),
        [Strike::Player(_, _), Strike::Wall(..)]
    ));
    assert!(matches!(
        trace(&room, target, None).as_slice(),
        [Strike::Wall(..)]
    ));
    assert!(matches!(
        trace(&room, vec2(3.5, 2.5), None).as_slice(),
        [Strike::Player(_, _), Strike::Wall(..)]
    ));

    use avian2d::prelude::{LinearVelocity, Rotation};
    use bevy::ecs::system::RunSystemOnce;
    let mut region: crate::room::Region = game.decode("region").unwrap();
    let mut room = region.rooms.remove(&[1, 2, 0]).unwrap();
    let index = room.objects.iter().position(|o| o.id == "woodbox").unwrap();
    room.objects[index].size = [1., 1.];
    room.tiles.fill(default());
    let wall = (2 * room.columns + 3) as usize;
    room.tiles[wall].solid = true;
    let grip = club.grip;
    let mut world = World::new();
    let entity = world
        .spawn((
            Prop(index),
            Position(target),
            Rotation::radians(0.45),
            LinearVelocity::default(),
            crate::play::Falling::default(),
        ))
        .id();
    let mut cycle = cycle.clone();
    world.insert_resource(data);
    world
        .run_system_once(move |guard: crate::play::TeleGuard, data: Res<PipData>| {
            let spec = &data.swings["spear"][0];
            let mut check =
                |room: &Room, carried| cycle.contact_box(spec, pose, grip, room, &guard, carried);
            assert!(check(&room, Some(entity)).is_none());
            room.tiles[wall].solid = false;
            assert!(check(&room, None).is_none());
            assert!(check(&room, Some(entity)).is_some());
            assert!(check(&room, Some(entity)).is_none());
        })
        .unwrap();
}
