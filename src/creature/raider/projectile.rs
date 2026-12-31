//! Hostile gunfire. A volley samples aim once, then each pellet follows
//! its own path and resolves against the current world at contact.
use super::*;
use crate::{
    creature::ballistics::{self, Contact, Obstacles, Shot, Travel},
    play::ranged::{Trajectory, fan},
    room::RoomKey,
};

pub(super) struct Volley {
    pub mount: WeaponMount,
    pub gunner: crate::pulse::Gunner,
    pub rival: Option<Offender>,
    pub id: String,
    pub variant: u8,
    pub aim: Vec2,
    pub spread: f32,
    pub skill: f32,
    pub precision: f32,
    pub faction: i32,
}

use crate::play::Infliction as Effect;

#[derive(Component)]
#[cfg_attr(feature = "client", require(crate::play::Transient))]
pub(crate) struct Projectile {
    room: RoomKey,
    evacuated: bool,
    // Trail graphics detach when the room becomes hidden. Attribution
    // survives until the projectile itself leaves the shooter's room.
    source: Option<Offender>,
    path: Trajectory,
    faction: i32,
    group: Option<Group>,
    travel: Travel,
    kind: u8,
    damage: f32,
    penetration: f32,
    pierce: f32,
    critical: Critical,
    knock: f32,
    destroy: f32,
    decal: u8,
    precision: f32,
    anti_precision: f32,
    effect: Option<Effect>,
}

impl WeaponMount {
    fn muzzle(self, origin: Vec2, aim: Vec2, marker: Vec2) -> Vec2 {
        match self {
            Self::Integrated => origin,
            Self::Separate => {
                origin + Vec2::from_angle(aim.to_angle()).rotate(marker * vec2(1., aim.x.signum()))
            }
        }
    }
}

impl Volley {
    pub(super) fn launch(
        &self,
        attack: &Attack,
        catalog: &Catalog,
        data: &PipData,
        (room, at, scene): (&Room, RoomKey, ShotScene),
        art: Option<&PulseData>,
        commands: &mut Commands,
    ) {
        // A projectile keeps its allegiance even if a script changes or
        // removes the shooter before impact. Fixed traps have no resident.
        let (group, source) = match self.gunner {
            crate::pulse::Gunner::Resident(i) => room
                .objects
                .get(i)
                .map_or((None, None), |obj| (Group::of(obj), Some(obj.offender(i)))),
            crate::pulse::Gunner::Player => (Some(Group::Player), None),
            crate::pulse::Gunner::Companion => (Some(Group::Companions), None),
            crate::pulse::Gunner::Fixed => (None, None),
        };
        let variant = usize::from(self.variant);
        let Some(spec) = data
            .ranged
            .get(&self.id)
            .and_then(|rows| rows.get(variant).or_else(|| rows.first()))
        else {
            return;
        };
        let symbol = catalog
            .find(Good::Weapon, &self.id, self.variant)
            .or_else(|| catalog.find(Good::Weapon, &self.id, 0))
            .and_then(|id| match &catalog.get(id).detail {
                Detail::Image { symbol, .. } => Some(symbol.as_ref()),
                _ => None,
            })
            .unwrap_or_default();
        let symbol = art.map_or(symbol, |art| art.variant(symbol, self.variant));
        let marker = art.and_then(|art| art.emit(symbol));
        let symbol = if marker.is_some() { symbol } else { "" };
        let aim = self.aim - attack.origin;
        let angle = aim.to_angle();
        let muzzle = self
            .mount
            .muzzle(attack.origin, aim, marker.unwrap_or_default());
        // Weapon.shoot ejects one case per shot, not per pellet.
        // Integrated arms animate their own muzzle flash. The weapon profile still
        // supplies the projectile and impact visuals.
        if scene == ShotScene::Visible
            && let Some(visual) = art.and_then(|art| art.visuals.get(symbol))
        {
            if visual.shell {
                commands.write_message(PulseFx::shell(attack.origin, aim.x));
            }
            if self.mount == WeaponMount::Separate && visual.flash.is_some() {
                commands.write_message(PulseFx::Cast {
                    gunner: self.gunner,
                    symbol: symbol.into(),
                    at: attack.origin,
                    angle,
                });
            }
        }
        let anti_precision = spec.anti_precision;
        let precision = spec.precision * (1. + (self.skill - 1.) * 0.5) * self.precision;
        let damage = attack.damage * self.skill * if anti_precision > 0. { 0.8 } else { 1. };
        let drift = (fastrand::f32() - 0.5) * self.spread;
        for index in 0..spec.count {
            let offset = drift + fan(index, spec.count) * spec.deviation;
            let dir = Vec2::from_angle(angle + offset.to_radians());
            let mut path = Trajectory::launch(symbol, spec, muzzle, dir, 1., index);
            path.gunner = self.gunner;
            commands.spawn(Projectile {
                room: at,
                evacuated: scene == ShotScene::Evacuated,
                source,
                path,
                faction: self.faction,
                group,
                travel: Travel::launched(false, self.rival),
                kind: attack.kind,
                damage,
                penetration: attack.penetration,
                pierce: spec.pierce,
                critical: attack.critical,
                knock: spec.knock,
                destroy: spec.destroy,
                decal: spec.decal,
                precision,
                anti_precision,
                effect: spec.status.map(|kind| Effect {
                    kind,
                    chance: spec.chance,
                    power: spec.power,
                }),
            });
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::creature) struct WorldContacts<'w, 's> {
    obstacles: Obstacles<'w, 's>,
    out: Output<'w, 's>,
    catalog: Res<'w, Catalog>,
    data: Res<'w, PipData>,
    story: Res<'w, crate::story::StoryState>,
    fx: MessageWriter<'w, PulseFx>,
}

struct Victim<'a> {
    center: Vec2,
    half: Vec2,
    time: f64,
    player: &'a mut Player,
    bag: &'a mut Inventory,
    vitals: &'a mut Vitals,
}

pub(in crate::creature) fn advance_projectiles(
    mut rounds: Query<(Entity, &mut Projectile)>,
    (room, mut journey, time): (Res<Room>, ResMut<Journey>, Res<Time<Fixed>>),
    mut actor: Single<(&mut Player, &mut Vitals, &mut Inventory)>,
    mut world: WorldContacts,
) {
    if rounds.is_empty() {
        return;
    }
    let dt = time.delta_secs() * REFERENCE_HZ;
    let (player, vitals, bag) = &mut *actor;
    let half = vec2(room.player.width, player.height(&room)) * 0.5;
    let mut victim = Victim {
        center: player.feet + Vec2::Y * half.y,
        half,
        time: time.elapsed_secs_f64(),
        bag,
        player,
        vitals,
    };
    for (entity, mut round) in &mut rounds {
        if !round.travel(dt, &room, &mut journey, &mut victim, &mut world) {
            world.out.commands.entity(entity).despawn();
        }
    }
}

impl Projectile {
    #[cfg(feature = "client")]
    pub(crate) fn visible_path(&self, room: RoomKey) -> Option<&Trajectory> {
        (!self.evacuated && self.room == room).then_some(&self.path)
    }

    fn travel(
        &mut self,
        mut dt: f32,
        room: &Room,
        journey: &mut Journey,
        victim: &mut Victim,
        world: &mut WorldContacts,
    ) -> bool {
        let (journey, active) = if self.evacuated {
            #[cfg(feature = "client")]
            {
                let Some(old) = journey.evacuated_room(self.room) else {
                    return false;
                };
                (old, None)
            }
            #[cfg(not(feature = "client"))]
            return false;
        } else if journey.simulating(self.room) {
            (journey, Some(room))
        } else {
            return false;
        };
        let from = self.path.pos;
        let to = self.path.destination(dt);
        let mut shot = Shot {
            from,
            to,
            faction: self.faction,
            group: self.group,
            precision: self.precision,
            anti_precision: self.anti_precision,
            pierce: self.pierce,
            distance: self.path.distance_at(0.),
            damage: self.damage,
            knock: self.knock,
            kind: self.kind,
            effects: crate::play::HitEffects::projectile(
                self.decal,
                self.penetration,
                self.effect,
                self.critical,
            ),
        };
        shot.effects.resident_attacker = self.source;
        if self.room != journey.at || active.is_none() {
            let approach = shot.approach(
                &mut self.room,
                journey,
                active,
                &mut self.travel,
                self.destroy,
                (&world.obstacles, victim.vitals),
            );
            self.damage = shot.damage;
            self.source = shot.effects.resident_attacker;
            match approach {
                ballistics::Approach::Stopped => return false,
                ballistics::Approach::Flying => return self.path.advance_hidden(shot.to, dt),
                ballistics::Approach::Entered(t) => {
                    if !self.path.advance_hidden(shot.from, dt * t) {
                        return false;
                    }
                    dt *= 1. - t;
                }
            }
        }
        let target = Rect::from_center_half_size(victim.center, victim.half);
        let stopped = loop {
            let hit = world.obstacles.trace(
                room,
                &mut shot,
                &mut self.travel,
                target,
                (world.out.focus.carried, victim.vitals),
                &mut world.out.commands,
            );
            self.damage = shot.damage;
            self.path.pos = hit.at;
            match hit.contact {
                Contact::Clear => break false,
                Contact::Wall(mat) => self.impact(mat, Some(self.destroy), world),
                Contact::Surface(mat) => self.impact(mat, None, world),
                Contact::Player => {
                    let distance = self.path.distance_at(dt * hit.fraction);
                    if !room.protects_player() && victim.vitals.health > 0. {
                        self.strike(victim, world, distance);
                    }
                    if self.damage > 0. {
                        // Bullet.udar tests each unit once, including a dodge.
                        // A surviving shot can still reach a shield or wall
                        // in the unused part of this same fixed step.
                        self.travel.passed_player = true;
                        shot.damage = self.damage;
                        continue;
                    }
                }
                // The trace already delivered the damage or switch activation.
                // Only the terminal projectile visual belongs here.
                Contact::Body(_, mat) => self.contact_fx(mat, self.damage, world),
                Contact::Switch(index) => {
                    self.contact_fx(room.objects[index].mat, self.damage, world)
                }
                Contact::Outside
                    if shot.cross(&mut self.room, journey, active, &mut self.travel, hit) =>
                {
                    // Finish the visible trail even when an obstacle in the
                    // next room absorbs the rest of this very same sweep.
                    let elapsed = dt * hit.fraction;
                    self.path.cross(hit.at, shot.from, elapsed, &mut world.fx);
                    dt -= elapsed;
                    self.source = None;
                    if matches!(
                        shot.approach(
                            &mut self.room,
                            journey,
                            active,
                            &mut self.travel,
                            self.destroy,
                            (&world.obstacles, victim.vitals)
                        ),
                        ballistics::Approach::Stopped
                    ) {
                        return false;
                    }
                    self.damage = shot.damage;
                    return self.path.advance_hidden(shot.to, dt);
                }
                Contact::Outside | Contact::Steam => {}
            }
            break true;
        };
        self.path.finish(shot.from, dt, stopped, &mut world.fx)
    }

    fn impact(&self, material: u8, force: Option<f32>, world: &mut WorldContacts) {
        crate::play::projectile_contact(
            &mut world.out.commands,
            self.path.pos,
            material,
            self.kind,
            self.decal,
            self.damage,
            force,
        );
        self.contact_fx(material, self.damage, world);
    }

    fn contact_fx(&self, material: u8, power: f32, world: &mut WorldContacts) {
        world.fx.write(PulseFx::Impact {
            art: crate::pulse::ImpactArt::Projectile(self.path.symbol.clone()),
            decal: self.decal,
            at: self.path.pos,
            direction: self.path.dir,
            material,
            power,
        });
    }

    fn strike(&mut self, victim: &mut Victim, world: &mut WorldContacts, distance: f32) {
        let gear =
            Protection::equipped(victim.bag, &world.catalog, &world.data).during(&world.story);
        let out = &mut world.out;
        if ballistics::misses(
            victim.player,
            self.precision,
            self.anti_precision,
            distance,
            ballistics::dexterity(victim.vitals, &gear),
        ) {
            if !self.path.streaming() {
                out.numbers.write(CombatNumber {
                    center: victim.center,
                    kind: NumberKind::Miss,
                    amount: 0.,
                    time: victim.time,
                });
            }
            return;
        }
        let hit = DirectHit {
            penetration: self.penetration,
            critical: self.critical.roll(),
            ..DirectHit::new(ballistics::damage_roll(self.damage), self.kind)
        };
        let crate::play::health::ResolvedHit { wound, armor } = gear.resolve_hit(
            victim.player,
            victim.vitals,
            hit,
            victim.bag,
            &mut out.focus,
        );
        let amount = wound.amount();
        let at = self.path.pos;
        let gear = gear.after_hit(victim.bag);
        ballistics::push(&gear, victim.player, self.path.dir, self.knock);
        #[cfg(feature = "client")]
        HitFx::projectile(&mut out.commands, at, self.path.dir, hit, amount);
        out.numbers.write(CombatNumber {
            center: at,
            kind: hit.number(),
            amount,
            time: victim.time,
        });
        let mat = if amount > 0. { 10 } else { 1 };
        crate::play::projectile_contact(
            &mut out.commands,
            at,
            mat,
            self.kind,
            self.decal,
            self.damage,
            None,
        );
        if wound.allows_effects(victim.vitals)
            && let Some(effect) = self.effect
            && effect.triggered()
            && let Some(message) =
                victim
                    .vitals
                    .ranged_effect(&world.data, &gear, effect.kind, effect.power)
        {
            out.focus.notify(message);
        }
        self.damage = crate::play::ranged::remaining(
            self.damage,
            self.pierce,
            armor,
            amount,
            victim.vitals.max_health,
        );
        if self.damage <= 0. {
            self.contact_fx(mat, hit.raw, world);
        }
    }
}

#[test]
#[ignore = "requires the compiled weapon definitions"]
fn shots_follow_the_segment_and_only_a_nearer_shield_intercepts() {
    use crate::play::summon::Shield;
    use bevy::ecs::system::SystemState;
    let game = crate::content::test_game();
    let (catalog, data) = game.test_inventory();
    let mut world = World::new();
    world.insert_resource(data);
    world.insert_resource(catalog);
    world.init_resource::<CreatureData>();
    world.init_resource::<crate::story::StoryState>();
    world.init_resource::<Messages<SpatialCue>>();
    world.init_resource::<Messages<CombatNumber>>();
    world.init_resource::<Messages<PulseFx>>();
    world.init_resource::<Focus>();
    let room = crate::creature::tests::arena();
    let mut journey = Journey::default();
    let mut contacts = SystemState::<WorldContacts>::new(&mut world);
    let shoot = |world: &World| {
        let spec = &world.resource::<PipData>().ranged["rail"][0];
        Projectile {
            room: [0; 3],
            evacuated: false,
            source: None,
            path: Trajectory::launch("", spec, vec2(1., 2.), Vec2::X, 1., 0),
            faction: 2,
            group: Some(Group::Raiders),
            travel: default(),
            kind: spec.kind,
            damage: spec.damage,
            penetration: spec.penetration,
            pierce: spec.pierce,
            critical: Critical::weapon(spec.crit, spec.crit_damage, 5.),
            knock: spec.knock,
            destroy: spec.destroy,
            decal: 0,
            precision: 0.,
            anti_precision: 0.,
            effect: None,
        }
    };
    let mut stats = Vitals::new(default());
    let mut bag = Inventory::default();
    let mut player = Player::new(vec2(3., 1.));
    let mut victim = Victim {
        center: vec2(3., 2.),
        player: &mut player,
        bag: &mut bag,
        vitals: &mut stats,
        half: Vec2::splat(0.5),
        time: 0.,
    };
    let mut advance =
        |round: &mut Projectile, world: &mut World, victim: &mut Victim, length: f32| {
            round.travel(
                length / round.path.span,
                &room,
                &mut journey,
                victim,
                &mut contacts.get_mut(world).unwrap(),
            )
        };
    let mut round = shoot(&world);
    assert!(advance(&mut round, &mut world, &mut victim, 1.));
    assert!(world.resource::<Messages<CombatNumber>>().is_empty());
    victim.center.y = 3.;
    assert!(advance(&mut round, &mut world, &mut victim, 2.));
    assert!(world.resource::<Messages<CombatNumber>>().is_empty());
    victim.center.y = 2.;
    world.spawn(Shield::wall(vec2(4.5, 2.), 100.));
    let mut round = shoot(&world);
    round.critical.chance = 0.;
    // The rail round crosses the player before the rear shield. Trace
    // part of the way to make sure staying inside is not a second hit.
    assert!(advance(&mut round, &mut world, &mut victim, 2.));
    assert!(victim.vitals.health < 100.);
    assert!((round.damage - 66. * 0.4).abs() < 1e-4);
    assert!(!advance(&mut round, &mut world, &mut victim, 3.));
    assert_eq!(
        world
            .resource_mut::<Messages<CombatNumber>>()
            .drain()
            .count(),
        1
    );
    assert_eq!(round.path.pos, vec2(4., 2.));
    let mut round = shoot(&world);
    round.pierce = 0.;
    assert!(!advance(&mut round, &mut world, &mut victim, 5.));
    assert_eq!(round.path.pos, vec2(2.5, 2.));
    assert_eq!(
        world
            .resource_mut::<Messages<CombatNumber>>()
            .drain()
            .count(),
        1
    );
    world.spawn(Shield::wall(vec2(2., 2.), 100.));
    let mut round = shoot(&world);
    assert!(!advance(&mut round, &mut world, &mut victim, 5.));
    assert!(world.resource::<Messages<CombatNumber>>().is_empty());
    assert_eq!(round.path.pos, vec2(1.5, 2.));
}

#[test]
#[ignore = "requires compiled creature mounts"]
fn firearm_mount_applies_the_barrel_once() {
    let data = &crate::content::CREATURES;
    let marker = vec2(28., 2.) / TILE;
    for (id, integrated) in [
        ("encl1", false),
        ("encl2", true),
        ("encl3", true),
        ("encl4", true),
        ("merc3", false),
        ("raider1", false),
    ] {
        let species = &data.entries[id];
        let mount = species.stats.weapon_mount();
        assert_eq!(mount == WeaponMount::Integrated, integrated, "{id}");
        for facing in [-1., 1.] {
            let brain = Brain {
                clip: Clip::Stay,
                facing,
                target: vec2(facing * 10., 4.),
                tracking: true,
                ..default()
            };
            let origin = brain.mount_pose(species, Vec2::ZERO).grip;
            let aim = vec2(facing, 0.);
            let shot = mount.muzzle(origin, aim, marker);
            let offset = if integrated {
                Vec2::ZERO
            } else {
                vec2(marker.x * facing, marker.y)
            };
            assert!(shot.distance(origin + offset) < 1e-5, "{id}");
            if integrated {
                assert_eq!(mount.muzzle(origin, brain.target - origin, marker), origin);
            }
        }
    }
}
