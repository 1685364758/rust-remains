//! Target selection shares a read-only snapshot per decision pulse. An
//! observer still uses its own scan frequency, facing, range and line of sight.
use super::*;

use avian2d::prelude::Rotation;
use bevy::ecs::entity::EntityIndexMap;

impl Observer {
    /// An attacker and an existing lock each identify at most one actor.
    /// Only a fresh search needs to compare distances across the whole room.
    pub(super) fn select<K>(
        self,
        room: &Room,
        preferred: Option<Offender>,
        current: Option<Offender>,
        player_distance: Option<f32>,
        lookup: impl Fn(Offender) -> Option<(K, ResidentMark)>,
        candidates: impl IntoIterator<Item = (K, ResidentMark)>,
    ) -> Option<(K, ResidentMark)> {
        if self.delay != 0 || self.vision <= 0. {
            return None;
        }
        for (who, facing) in [(preferred, None), (current, self.facing)] {
            let Some(who) = who else { continue };
            if matches!(who, Offender::Player(_)) {
                if player_distance.is_some() {
                    return None;
                }
            } else if let Some((id, mark)) = lookup(who)
                && visible(room, self.eye, mark.center, facing, self.vision)
            {
                return Some((id, mark));
            }
        }
        let mut best = None;
        let mut limit = player_distance.map(|d| (d, usize::MAX));
        for (id, target) in candidates {
            let rank = (self.eye.distance_squared(target.center), target.index);
            if limit.is_none_or(|key| rank < key)
                && visible(room, self.eye, target.center, self.facing, self.vision)
            {
                best = Some((id, target));
                limit = Some(rank);
            }
        }
        best
    }
}

#[derive(Clone, Copy)]
pub(super) enum MeleeTarget {
    Body(Rect),
    Player(Rect),
    Detached {
        index: usize,
        center: Vec2,
        rotation: Rotation,
    },
}

impl MeleeTarget {
    pub(super) fn bounds(self, room: &Room) -> Rect {
        match self {
            Self::Body(rect) | Self::Player(rect) => rect,
            Self::Detached {
                index,
                center,
                rotation,
            } => {
                let bounds = room.objects[index].body_bounds(rotation);
                Rect::from_corners(center + bounds.min, center + bounds.max)
            }
        }
    }

    pub(super) fn contact(self, room: &Room, from: Vec2, to: Vec2) -> Option<Vec2> {
        match self {
            Self::Body(rect) | Self::Player(rect) => rect.contains(to).then_some(to),
            Self::Detached {
                index,
                center,
                rotation,
            } => room.objects[index].outline_contact(center, rotation, from, to),
        }
    }
}

#[derive(Resource, Default)]
pub(super) struct Population {
    pub(super) phase: f32,
    pub(super) grenades: Vec<Vec2>,
    pub(super) players: Vec<(Entity, MeleeTarget)>,
    members: EntityIndexMap<ResidentMark>,
    groups: Vec<Group>,
    fallen: Vec<(Entity, MeleeTarget)>,
    residents: Vec<Option<(Entity, u32, Group)>>,
    pub(super) surfaces: Vec<SlimeSurface>,
    pub(super) rotors: Vec<(usize, Vec2, f32)>,
    observer: Option<Entity>,
    pub(super) boss: bool,
    preferred: Option<Offender>,
    current: Option<Offender>,
}

impl ResidentMark {
    fn offender(self, entity: Entity) -> Offender {
        if self.index == usize::MAX {
            Offender::Companion(entity)
        } else {
            self.resident()
        }
    }
}

// UnitSlime.control treats the body as a hazard, without acquiring a
// target. The surface and every recipient share one position snapshot.
#[derive(Clone, Copy)]
pub(crate) struct SlimeSurface {
    source: Offender,
    center: Vec2,
    half: Vec2,
    damage: f32,
    kind: u8,
}

impl SlimeSurface {
    pub(crate) fn of(mark: ResidentMark, brain: &Brain, stats: &Stats) -> Option<Self> {
        (stats.slime && brain.can_make_contact(stats)).then(|| Self {
            source: mark.resident(),
            center: mark.center,
            half: mark.half,
            damage: stats.damage * brain.level.contact(),
            kind: stats.contact,
        })
    }

    pub(crate) fn touch(
        surfaces: &[Self],
        brain: &Brain,
        stats: &Stats,
        group: Group,
        center: Vec2,
        half: Vec2,
    ) -> Option<Self> {
        // Small animals that ignore ordinary pressure plates still touch
        // the surface. A fully resisted element must not claim immunity.
        if surfaces.is_empty()
            || stats.slime
            || stats.acttrap == 0
            || group == Group::Residents
            || !brain.accepts_box()
        {
            return None;
        }
        surfaces.iter().copied().find(|s| {
            (center - s.center).abs().cmple(half + s.half).all()
                && brain.damage_taken(stats, 1., s.kind) > 0.
        })
    }

    fn effects(self) -> crate::play::HitEffects {
        let mut effects = crate::play::HitEffects::plain().slime_contact(self.source);
        let (kind, power) = match self.kind {
            10 => (Affliction::Chemburn, self.damage / 5.),
            11 => (Affliction::Freezing, 0.),
            _ => return effects, // Pink slime deals direct damage only.
        };
        effects.affliction = Some(crate::play::Infliction {
            kind,
            chance: 1.,
            power,
        });
        effects
    }

    pub(crate) fn round(self, center: Vec2) -> ResidentRound {
        ResidentRound {
            wound: None,
            damage: self.damage * (0.8 + fastrand::f32() * 0.4),
            kind: self.kind,
            effects: self.effects(),
            direction: (center - self.center).normalize_or_zero(),
            knock: 0.,
        }
    }

    pub(super) fn hit(self, commands: &mut Commands, entity: Entity, center: Vec2, half: Vec2) {
        let round = self.round(center);
        crate::play::support_impact(
            commands,
            entity,
            self.center.clamp(center - half, center + half),
            round.direction,
            (round.damage, round.kind),
            round.knock,
            round.effects,
        );
    }
}

#[derive(bevy::ecs::query::QueryData)]
pub(super) struct SeenUnit {
    entity: Entity,
    prop: &'static Prop,
    pos: &'static Position,
    pub(super) health: &'static Health,
    brain: &'static Brain,
    remains: Option<&'static Remains>,
    emerging: Has<Emergence>,
}

pub(super) type Units<'w, 's> = Query<'w, 's, SeenUnit, With<Resistance>>;

pub(super) type Mounts<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Prop,
        &'static Position,
        &'static Health,
        Option<&'static Rotation>,
    ),
    (With<Turret>, Without<Brain>),
>;

impl Population {
    pub(super) fn tick(&mut self, dt: f32) -> bool {
        self.phase += dt * REFERENCE_HZ;
        if self.phase < 1. {
            return false;
        }
        self.phase -= 1.;
        true
    }

    pub fn collect(&mut self, room: &Room, data: &CreatureData, units: &Units, mounts: &Mounts) {
        self.members.clear();
        self.groups.clear();
        self.fallen.clear();
        self.residents.clear();
        self.surfaces.clear();
        self.rotors.clear();
        for unit in units {
            let obj = &room.objects[unit.prop.0];
            if !obj.combat_target() || unit.emerging {
                continue;
            }
            // Unit.die clears the faction. A body can intercept a swing
            // from either side but never becomes an AI target.
            if !unit.health.alive() {
                if let Some(body) = unit.remains.filter(|r| r.intact()) {
                    self.fallen
                        .push((unit.entity, MeleeTarget::Body(body.shot_bounds(unit.pos.0))));
                }
                continue;
            }
            let Some(group) = Group::of(obj) else {
                continue;
            };
            if !unit.brain.opponent_visible() {
                self.index_resident(unit.prop.0, unit.entity, obj.generation(), group);
                continue;
            }
            let stats = &data.entries[&obj.id].stats;
            let feet = Brain::feet_at(unit.pos.0, obj.size.into());
            let size = unit.brain.stance_size(stats, obj.size.into());
            if stats.rig == Rig::Vortex {
                self.rotors.push((unit.prop.0, unit.pos.0, size.x));
            }
            let mark = ResidentMark {
                generation: obj.generation(),
                index: unit.prop.0,
                group,
                center: feet + Vec2::Y * size.y * 0.5,
                half: size * 0.5,
                vx: unit.brain.velocity.x,
            };
            if let Some(surface) = SlimeSurface::of(mark, unit.brain, stats) {
                self.surfaces.push(surface);
            }
            self.add_resident(unit.entity, mark);
        }
        for (entity, prop, pos, hp, rotation) in mounts {
            let obj = &room.objects[prop.0];
            if !obj.combat_target() || !hp.alive() {
                continue;
            }
            if let Some(group) = Group::of(obj) {
                self.add_resident(
                    entity,
                    ResidentMark {
                        generation: obj.generation(),
                        index: prop.0,
                        group,
                        center: pos.0,
                        half: Vec2::from(obj.size) * 0.5,
                        vx: 0.,
                    },
                );
            } else if obj.severed() {
                self.fallen.push((
                    entity,
                    MeleeTarget::Detached {
                        index: prop.0,
                        center: pos.0,
                        rotation: rotation.copied().unwrap_or_default(),
                    },
                ));
            }
        }
    }

    // Hiding removes a target from sight, not from the room. Keep the slot
    // and generation even while it has no visible aim point.
    fn index_resident(&mut self, slot: usize, id: Entity, generation: u32, group: Group) {
        if self.residents.len() <= slot {
            self.residents.resize(slot + 1, None);
        }
        self.residents[slot] = Some((id, generation, group));
    }

    fn add_resident(&mut self, entity: Entity, mark: ResidentMark) {
        self.index_resident(mark.index, entity, mark.generation, mark.group);
        if mark.group != Group::Companions && !self.groups.contains(&mark.group) {
            self.groups.push(mark.group);
        }
        self.members.insert(entity, mark);
    }

    fn identify(&self, who: Offender) -> Option<(Entity, Group)> {
        match who {
            Offender::Player(_) => None,
            Offender::Companion(id) => Some((id, self.get(id)?.group)),
            Offender::Resident(slot, generation) => {
                let &(entity, current, group) = self.residents.get(slot)?.as_ref()?;
                (current == generation).then_some((entity, group))
            }
        }
    }

    pub(super) fn visible_actor(&self, who: Offender) -> Option<(Entity, ResidentMark)> {
        let id = match who {
            Offender::Companion(id) => id,
            _ => self.identify(who)?.0,
        };
        Some((id, self.get(id)?))
    }

    pub(super) fn add_companion(&mut self, (entity, center, half): (Entity, Vec2, Vec2)) {
        self.members.insert(
            entity,
            ResidentMark {
                center,
                half,
                index: usize::MAX,
                generation: 0,
                group: Group::Companions,
                vx: 0.,
            },
        );
    }

    pub fn get(&self, entity: Entity) -> Option<ResidentMark> {
        self.members.get(&entity).copied()
    }

    pub(super) fn melee_targets(
        &self,
        group: Group,
        locked: Option<Entity>,
    ) -> impl Iterator<Item = (Entity, MeleeTarget)> + '_ {
        self.players
            .iter()
            .copied()
            .filter(move |_| group.rival(Group::Player))
            .chain(
                self.members
                    .iter()
                    .filter_map(move |(&id, mark)| {
                        let selected = Some(id) == locked;
                        ((mark.group != Group::Companions || selected)
                            && group.can_attack(mark.group, selected))
                        .then(|| {
                            (
                                id,
                                MeleeTarget::Body(Rect::from_center_half_size(
                                    mark.center,
                                    mark.half,
                                )),
                            )
                        })
                    })
                    .chain(self.fallen.iter().copied()),
            )
    }

    pub fn observe(&mut self, entity: Entity, group: Group, brain: &mut Brain) {
        self.observer = Some(entity);
        // On a revisit only the room slot survives. Recheck sight on the
        // next decision instead of treating the old aim as a player lock.
        brain.inactive.closing = false;
        let current = if let Some(who) = brain.inactive.local_target.take() {
            brain.decision = 2;
            brain.rival = self.visible_actor(who).and_then(|(id, mark)| {
                group
                    .can_attack(mark.group, brain.hostility.hostile_to(who))
                    .then_some(id)
            });
            brain.rival.map(|_| who)
        } else {
            brain.rival.and_then(|id| match self.get(id) {
                Some(mark) if group.can_attack(mark.group, true) => Some(mark.offender(id)),
                _ => {
                    brain.clear_rival();
                    None
                }
            })
        };
        brain.hostility.actors.retain(|&who| {
            matches!(who, Offender::Player(_))
                || self
                    .identify(who)
                    .is_some_and(|(_, side)| !group.allied(side))
        });
        if brain
            .retaliation
            .is_some_and(|(who, _)| !brain.hostility.hostile_to(who))
        {
            brain.retaliation = None;
        }
        self.current = current.or_else(|| brain.tracked_player().map(Offender::Player));
        self.preferred = brain.retaliation_step();
    }

    pub(super) fn pacified(&self, brain: &Brain, id: PlayerId, senses: &Senses) -> bool {
        !self.boss && senses.pacifies(brain.hostility.player(id))
    }

    // A creature can turn to check its attacker even when facing away.
    fn player_observer(&self, mut observer: Observer, id: PlayerId) -> Observer {
        if self.preferred == Some(Offender::Player(id)) {
            observer.facing = None;
        }
        observer
    }

    // A visible attacker wins over a visible lock, followed by other
    // sights, noises and old tracks. No lock is granted by ranking alone.
    pub(super) fn choose(
        &self,
        brain: &mut Brain,
        room: &Room,
        observer: Observer,
        players: &[AvatarItem],
        companion_owner: impl Fn(Entity) -> Option<PlayerId>,
    ) -> usize {
        let rank = |p: &AvatarItem| {
            let id = *p.id;
            let scan = p.senses.preview_scan(
                room,
                &p.player,
                &p.vitals.bonuses,
                self.player_observer(observer, id),
                self.observer,
            );
            let priority = match scan.signal {
                Detection::Seen if self.preferred == Some(Offender::Player(id)) => 0,
                Detection::Seen if brain.tracked_player() == Some(id) => 1,
                Detection::Seen => 2,
                Detection::Heard => 3,
                Detection::None if brain.quarry == id && brain.remembers_player() => 4,
                Detection::None => 5,
            };
            let suspicion = std::cmp::Reverse(scan.strength.to_bits());
            let distance = observer
                .eye
                .distance_squared(player_target(room, &p.player));
            (
                p.vitals.health <= 0.,
                self.pacified(brain, id, &p.senses),
                priority,
                suspicion,
                distance.to_bits(),
                id,
            )
        };
        let index = if players.len() == 1 {
            0
        } else if let Some(power) = &brain.power
            && let Some(held) = players
                .iter()
                .position(|p| p.vitals.health > 0. && power.pulling(p.entity))
        {
            // A ghoul pulls the same body throughout an active cast.
            held
        } else if let Some(Offender::Companion(id)) = self.preferred.or(self.current)
            && let Some(owner) = companion_owner(id)
            && let Some(index) = players
                .iter()
                .position(|p| *p.id == owner && p.vitals.health > 0.)
        {
            index
        } else {
            players
                .iter()
                .enumerate()
                .min_by_key(|(_, p)| rank(p))
                .unwrap()
                .0
        };
        let chosen = *players[index].id;
        if brain.quarry != chosen || players[index].vitals.health <= 0. {
            if brain.remembers_player() {
                brain.lose_departed_player();
            }
            brain.quarry = chosen;
        }
        index
    }

    // A neutral player need not suspend the normal controller when this
    // room contains a rival. Only the species' own scan can grant a lock.
    pub(super) fn has_rival(&self, group: Group, brain: &Brain) -> bool {
        brain.rival.is_some()
            || brain
                .hostility
                .actors
                .iter()
                .any(|who| !matches!(who, Offender::Player(_)))
            || self.groups.iter().any(|&other| group.rival(other))
    }

    fn nearest(
        &self,
        room: &Room,
        group: Group,
        observer: Observer,
        brain: &Brain,
        player_distance: Option<f32>,
    ) -> Option<(Entity, ResidentMark)> {
        // A pack hunting the player need not scan all of its own members.
        // Personal grudges and locked targets still use the full sight test.
        if !self.has_rival(group, brain) {
            return None;
        }
        let eligible = |&(id, target): &(Entity, ResidentMark)| {
            let personal =
                Some(id) == brain.rival || brain.hostility.hostile_to(target.offender(id));
            // Followers enter ordinary targeting only after provoking this observer.
            Some(id) != self.observer
                && (target.group != Group::Companions || personal)
                && group.can_attack(target.group, personal)
        };
        let available =
            |who: &Offender| !matches!(who, Offender::Player(id) if *id != brain.quarry);
        observer.select(
            room,
            self.preferred.filter(available),
            self.current.filter(available),
            player_distance,
            |who| self.visible_actor(who).filter(eligible),
            self.members
                .iter()
                .map(|(&id, &mark)| (id, mark))
                .filter(eligible),
        )
    }
}

pub(super) fn visible(
    room: &Room,
    eye: Vec2,
    point: Vec2,
    facing: Option<f32>,
    vision: f32,
) -> bool {
    let d = point - eye;
    let distance = d.length_squared();
    let range = (1500. / TILE) * room.sight.range * vision;
    vision > 0.
        && distance <= range * range
        && (distance <= REACH * REACH || facing.is_none_or(|f| d.x * f >= 0.))
        && room.line_open(eye, point)
}

pub(super) struct Sighting {
    pub(super) center: Option<Vec2>,
    pub(super) contact: Detection,
    pub(super) alert: bool,
}

impl Brain {
    /// Swarms and walkers use the centre directly. Nests need only the signal.
    pub(super) fn locate(&mut self, stats: &Stats, body: &Body, view: &mut Perception) -> Sighting {
        let observer = body.observer(stats, self.facing, self.level, self.notice_delay);
        self.scan(stats, body, observer, view)
    }

    fn scan(
        &mut self,
        stats: &Stats,
        body: &Body,
        observer: Observer,
        view: &mut Perception,
    ) -> Sighting {
        let group = stats.current_group(self.allegiance);
        view.acquire(
            self,
            body.room,
            observer,
            group,
            stats.combat_track.as_ref(),
        )
    }

    /// Unit.setCel aims ahead of the player but at the centre of another unit.
    pub(super) fn scan_target(
        &mut self,
        stats: &Stats,
        body: &Body,
        observer: Observer,
        view: &mut Perception,
    ) -> (Detection, bool) {
        let sight = self.scan(stats, body, observer, view);
        if let Some(center) = sight.center {
            self.target = if self.rival.is_some() {
                center
            } else {
                player_target(body.room, view.player)
            };
        }
        (sight.contact, sight.alert)
    }
}

#[test]
fn a_second_players_attack_breaks_only_their_own_truce() {
    use bevy::ecs::system::RunSystemOnce;

    let mut world = World::new();
    for (id, x) in [(PlayerId::HOST, 2.25), (PlayerId(1), 3.5)] {
        world.spawn((
            id,
            Player::new(vec2(x, 1.)),
            Vitals::new(default()),
            Inventory::default(),
        ));
    }
    world
        .run_system_once(|mut query: Query<Avatar>| {
            let mut players = query.iter_mut().collect::<Vec<_>>();
            players.sort_unstable_by_key(|p| *p.id);
            let mut brain = Brain::default();
            let mut population = Population::default();
            let room = super::tests::arena();
            let observer = Observer::test_at(vec2(2.5, 1.5), Some(-1.));
            let choose =
                |brain: &mut Brain, population: &mut Population, players: &[AvatarItem]| {
                    population.observe(Entity::PLACEHOLDER, Group::Rodents, brain);
                    population.choose(brain, &room, observer, players, |_| None)
                };
            players[0].senses.signature.field = 0.2;
            assert_eq!(choose(&mut brain, &mut population, &players), 1);
            players[0].senses.signature.field = 1.;
            assert_eq!(choose(&mut brain, &mut population, &players), 0);
            // A visible attacker can displace the closer lock. Ranking
            // candidates alone grants neither a sighting nor suspicion.
            brain.tracking = true;
            brain.provoke_player(PlayerId(1));
            assert_eq!(choose(&mut brain, &mut population, &players), 1);
            assert!(!brain.tracks_player());
            assert!(players.iter().all(|p| p.senses.suspicion.is_empty()));
            for player in &mut players {
                *player.senses = Senses::with_socks();
            }
            assert_eq!(choose(&mut brain, &mut population, &players), 1);
            players[1].senses.observer = population.observer;
            let mut journey = crate::play::Journey::default();
            let sight = players[1]
                .perception(&mut journey, &mut population)
                .acquire(&mut brain, &room, observer, Group::Rodents, None);
            assert_eq!(sight.contact, Detection::Seen);
            assert_eq!(players[1].senses.observed(), SPOTTED);
            assert_eq!(brain.tracked_player(), Some(PlayerId(1)));
            assert!(!brain.hostility.player(PlayerId::HOST));
            assert!(players[0].senses.suspicion.is_empty());
            players[1].vitals.health = 0.;
            assert_eq!(choose(&mut brain, &mut population, &players), 0);
            assert!(!brain.tracks_player());
        })
        .unwrap();
}

#[cfg(test)]
fn test_mark(index: usize, group: Group, center: Vec2) -> ResidentMark {
    ResidentMark {
        generation: 0,
        index,
        group,
        center,
        half: Vec2::splat(0.5),
        vx: 0.,
    }
}

#[test]
fn target_priority_then_distance_then_room_slot_is_stable() {
    let room = super::tests::arena();
    let eye = vec2(4., 1.5);
    let observer = Observer {
        hearing: 0.,
        ..Observer::test_at(eye, Some(1.))
    };
    let candidate = |index, x| (index, test_mark(index, Group::Roaches, vec2(x, eye.y)));
    let pair = [candidate(2, 6.), candidate(1, 6.)];
    let select = |pair| {
        observer
            .select(&room, None, None, None, |_| None, pair)
            .map(|(id, _)| id)
    };
    assert_eq!(select(pair), Some(1));
    assert_eq!(select([pair[1], pair[0]]), Some(1));
    assert_eq!(select([pair[1], candidate(3, 5.)]), Some(3));
    let attacker = candidate(3, 1.);
    let scan = |observer: Observer, who| {
        observer.select(
            &room,
            who,
            Some(Offender::Player(PlayerId::HOST)),
            Some(1.),
            |_| Some(attacker),
            pair,
        )
    };
    assert!(scan(observer, None).is_none());
    let hit = Some(attacker.1.resident());
    assert_eq!(scan(observer, hit).unwrap().0, 3);
    assert!(
        scan(
            Observer {
                delay: 1,
                ..observer
            },
            hit
        )
        .is_none()
    );
}

#[test]
fn crossfire_prefers_a_visible_attacker_then_keeps_the_confirmed_target() {
    let mut room = super::tests::arena();
    let mut senses = Senses::default();
    let mut brain = Brain::default();
    let mut world = World::new();
    let me = world.spawn_empty().id();
    let rival = world.spawn_empty().id();
    let point = vec2(6., 1.5);
    let player = Player::new(vec2(2., 1.));
    let eye = vec2(3., 1.5);
    let observer = Observer {
        hearing: 0.,
        ..Observer::test_at(eye, None)
    };
    let mut population = Population::default();
    population.add_resident(rival, test_mark(1, Group::Roaches, point));
    let player_center = player.center(&room);
    let mut view = Perception {
        player: &player,
        bonuses: &default(),
        senses: &mut senses,
        population: &mut population,
        journey: &mut default(),
    };
    let mut scan = |room: &Room, brain: &mut Brain| {
        view.population.observe(me, Group::Rodents, brain);
        view.acquire(brain, room, observer, Group::Rodents, None)
            .center
    };
    assert_eq!(scan(&room, &mut brain), Some(player_center));
    brain.register_hit(Some(Offender::Resident(1, 0)), eye, Vec2::NEG_X);
    assert!(brain.tracks_player());
    assert_eq!(scan(&room, &mut brain), Some(point));
    brain.register_hit(Some(Offender::Player(PlayerId::HOST)), eye, Vec2::X);
    assert_eq!(scan(&room, &mut brain), Some(point));
    for _ in 0..MEMORY {
        assert_eq!(scan(&room, &mut brain), Some(point));
    }
    brain.register_hit(Some(Offender::Player(PlayerId::HOST)), eye, Vec2::X);
    assert_eq!(scan(&room, &mut brain), Some(player_center));
    for row in room.tiles.chunks_exact_mut(room.columns as usize) {
        row[4].solid = true;
        row[4].opacity = 1.;
    }
    for _ in 0..MEMORY {
        scan(&room, &mut brain);
    }
    brain.register_hit(Some(Offender::Resident(1, 0)), eye, Vec2::NEG_X);
    assert_eq!(scan(&room, &mut brain), Some(player_center));
}

#[test]
fn neutral_retaliation_survives_entity_recreation_but_not_a_different_room() {
    let mut world = World::new();
    let old = world.spawn_empty().id();
    let mut brain = Brain::default();
    let mut population = Population::default();
    let mark = test_mark(3, Group::Slimes, Vec2::X);
    let who = mark.resident();
    brain.register_hit(Some(who), Vec2::ZERO, Vec2::X);
    brain.rival = Some(old);
    brain.forget_lift();
    world.despawn(old);
    let new = world.spawn_empty().id();
    population.add_resident(new, mark);
    brain.inactive.local_target = Some(who);
    population.observe(Entity::PLACEHOLDER, Group::Rodents, &mut brain);
    assert_eq!(brain.rival, Some(new));
    assert_eq!(population.preferred, Some(who));
    assert!(brain.hostility.hostile_to(who));
    // A concealed attacker keeps its live slot, but offers no aim point.
    population.members.swap_remove(&new);
    population.observe(Entity::PLACEHOLDER, Group::Rodents, &mut brain);
    assert!(brain.rival.is_none() && brain.hostility.hostile_to(who));
    assert_eq!(population.preferred, Some(who));
    let mut staying = brain.clone();
    let next = world.spawn_empty().id();
    population.add_resident(
        next,
        ResidentMark {
            generation: 1,
            ..mark
        },
    );
    staying.inactive.local_target = Some(who);
    population.observe(Entity::PLACEHOLDER, Group::Rodents, &mut staying);
    assert!(staying.rival.is_none() && staying.hostility.actors.is_empty());
    brain
        .hostility
        .remember(Offender::Player(PlayerId::HOST), true);
    brain.displaced([0; 3], [1, 0, 0]);
    assert!(!brain.hostility.hostile_to(who));
    assert!(brain.hostility.player(PlayerId::HOST));
    assert!(brain.retaliation.is_none() && brain.hostility.reports.is_empty());
}

#[test]
fn companion_only_draws_return_fire_after_an_attack() {
    let room = super::tests::arena();
    let mut population = Population::default();
    let mut world = World::new();
    let me = world.spawn_empty().id();
    let pet = world.spawn_empty().id();
    let eye = vec2(3., 1.5);
    let observer = Observer {
        hearing: 0.,
        ..Observer::test_at(eye, None)
    };
    population.add_companion((pet, vec2(4., 1.5), Vec2::splat(0.3)));
    let mut brain = Brain::default();
    brain.tracking = true;
    population.observe(me, Group::Rodents, &mut brain);
    assert!(
        population
            .nearest(&room, Group::Rodents, observer, &brain, Some(4.))
            .is_none()
    );
    brain.register_hit(Some(Offender::Companion(pet)), eye, Vec2::NEG_X);
    population.observe(me, Group::Rodents, &mut brain);
    assert_eq!(
        population
            .nearest(&room, Group::Rodents, observer, &brain, Some(0.5))
            .unwrap()
            .0,
        pet
    );
    assert!(!brain.hostility.player(PlayerId::HOST));
}

#[test]
fn incoming_damage_redirects_an_investigation_without_granting_sight() {
    let mut brain = Brain {
        mode: Mode::Search,
        target: Vec2::X,
        ..default()
    };
    let center = vec2(4., 1.);
    brain.register_hit(None, center, Vec2::NEG_X);
    assert!(brain.target.x > center.x && !brain.tracking && brain.rival.is_none());
    assert!(!brain.hostility.player(PlayerId::HOST));
    let search = brain.target;
    brain.mode = Mode::Strike;
    brain.register_hit(Some(Offender::Player(PlayerId::HOST)), center, Vec2::X);
    assert_eq!(brain.target, search);
    assert!(brain.hostility.player(PlayerId::HOST));
}

#[test]
fn a_vanished_attacker_no_longer_blocks_a_counterattack() {
    let mut brain = Brain::default();
    let guest = PlayerId(1);
    let host = PlayerId::HOST;
    brain.register_hit(Some(Offender::Player(guest)), Vec2::ZERO, Vec2::NEG_X);
    brain.player_vanished(guest);
    brain.register_hit(Some(Offender::Player(host)), Vec2::ZERO, Vec2::X);
    assert!(brain.target.x < 0.);
    assert!(brain.hostility.player(guest));
}

#[test]
fn witnessing_a_duel_does_not_start_player_combat() {
    let mut journey = crate::play::Journey::default();
    let point = vec2(3., 2.);
    let track = CombatTrack {
        name: "combat".into(),
        priority: 1,
        boss: false,
    };
    let room = super::tests::arena();
    let player = Player::new(vec2(3., 1.));
    let mut view = Perception {
        player: &player,
        bonuses: &default(),
        senses: &mut Senses::with_socks(),
        population: &mut default(),
        journey: &mut journey,
    };
    let mut brain = Brain::default();
    let mut world = World::new();
    let observer_id = world.spawn_empty().id();
    let rival = world.spawn_empty().id();
    view.population
        .add_resident(rival, test_mark(0, Group::Scorpions, point));
    let observer = Observer::test_at(point, None);
    view.population
        .observe(observer_id, Group::Rodents, &mut brain);
    let sighting = view.acquire(&mut brain, &room, observer, Group::Rodents, Some(&track));
    assert_eq!(sighting.center, Some(point));
    assert!(sighting.alert && sighting.contact == Detection::Seen);
    assert!(brain.tracking && brain.rival == Some(rival));
    assert!(!view.journey.in_battle());
    assert!(view.journey.score.track(false).is_none());
    brain.provoke_player(PlayerId::HOST);
    view.population
        .observe(observer_id, Group::Rodents, &mut brain);
    view.acquire(&mut brain, &room, observer, Group::Rodents, Some(&track));
    assert!(brain.tracks_player());
    assert!(journey.in_battle());
    assert_eq!(journey.score.track(false), Some("combat"));
}

impl Perception<'_> {
    /// Only a confirmed player lock affects the room, score and stealth.
    /// A loud noise can alert the controller without giving it a target.
    fn acquire(
        &mut self,
        brain: &mut Brain,
        room: &Room,
        observer: Observer,
        group: Group,
        track: Option<&CombatTrack>,
    ) -> Sighting {
        let (contact, alert) = if group.rival(Group::Player)
            && !self.population.pacified(brain, brain.quarry, self.senses)
        {
            self.senses.find_target(
                room,
                self.player,
                self.bonuses,
                self.population.player_observer(observer, brain.quarry),
            )
        } else {
            (Detection::None, false)
        };
        let center = (contact == Detection::Seen).then(|| self.player.center(room));
        let other = self.population.nearest(
            room,
            group,
            observer,
            brain,
            center.map(|point| observer.eye.distance_squared(point)),
        );
        brain.rival = other.map(|(entity, _)| entity);
        brain.tracking = other.is_some() || center.is_some();
        if let Some((_, other)) = other {
            return Sighting {
                center: Some(other.center),
                contact: Detection::Seen,
                alert: true,
            };
        }
        if center.is_some() {
            self.journey.spotted(track);
        }
        Sighting {
            center,
            contact,
            alert,
        }
    }
}

impl Brain {
    pub(crate) fn opponent_visible(&self) -> bool {
        self.visible_for_targeting() && self.field.is_none() && !self.veil.slime()
    }

    // An impact is a reason to look, never a confirmed sighting. Keep the
    // first attacker for one normal memory interval during crossfire.
    pub(crate) fn register_hit(&mut self, who: Option<Offender>, center: Vec2, incoming: Vec2) {
        self.notice_delay = 0;
        if let Some(who) = who {
            self.hostility.remember(who, true);
            if self.retaliation.is_some_and(|(current, _)| current != who) {
                return;
            }
            if self.retaliation.is_none() {
                self.retaliation = Some((who, MEMORY));
            }
        }
        if self.tracking
            || self.guard.attacking()
            || matches!(self.mode, Mode::Strike | Mode::Spray)
        {
            return;
        }
        if let Some(direction) = incoming.try_normalize() {
            self.target = center - direction * REACH;
            if direction.x != 0. {
                self.facing = -direction.x.signum();
            }
        }
        self.decision = 2;
    }

    pub(crate) fn provoke_player(&mut self, owner: PlayerId) {
        self.register_hit(Some(Offender::Player(owner)), Vec2::ZERO, Vec2::ZERO);
    }

    pub(super) fn retaliation_step(&mut self) -> Option<Offender> {
        let (who, left) = self.retaliation?;
        self.retaliation = (left > 1).then(|| (who, left - 1));
        Some(who)
    }

    pub(crate) fn clear_rival(&mut self) {
        if self.rival.take().is_some() {
            self.tracking = false;
            self.memory = 0;
            self.decision = 0;
            self.combat.interrupt_search();
        }
    }

    pub(super) fn hit_rival(
        &mut self,
        source: Offender,
        (victim, target): (Entity, ResidentMark),
        stats: &Stats,
        obj: &crate::room::Object,
        body: &Body,
        pip: &PipData,
        commands: &mut Commands,
    ) -> bool {
        let center = body.feet + Vec2::Y * body.size.y * 0.5;
        let d = target.center - center;
        if !d.abs().cmple(target.half + body.size * 0.5).all()
            || !body.room.line_open(center, target.center)
        {
            return false;
        }
        let (damage, kind) = self.body_attack(stats, obj.actor.as_ref(), pip);
        let factor = self.contact_force(stats, Contact::Body, target.vx);
        let dir = d.normalize_or_zero();
        let point = center.clamp(target.center - target.half, target.center + target.half);
        crate::play::support_impact(
            commands,
            victim,
            point,
            dir,
            (damage * factor, kind),
            0.,
            crate::play::HitEffects::plain().rival_contact(source),
        );
        self.after_body_contact(stats.rig);
        true
    }
}

#[test]
#[ignore = "requires the compiled creature definitions"]
fn slime_surface_reaches_neutral_animals_without_targeting_or_stacking_hits() {
    let data = &crate::content::CREATURES;
    let rat = &data.entries["rat"].stats;
    assert_eq!(rat.group().relation(Group::Slimes), Relation::Neutral);
    let mut brain = Brain::default();
    let half = Vec2::splat(0.5);
    for id in ["slime", "cryoslime", "pinkslime"] {
        let source = &data.entries[id].stats;
        let surfaces = [SlimeSurface {
            source: Offender::Resident(1, 0),
            center: Vec2::ZERO,
            half,
            damage: source.damage,
            kind: source.contact,
        }];
        let touch = |brain: &Brain, stats: &Stats, group, x: f32| {
            SlimeSurface::touch(&surfaces, brain, stats, group, Vec2::X * x, half)
        };
        assert!(touch(&brain, rat, rat.group(), 1.01).is_none());
        assert!(touch(&brain, rat, Group::Residents, 0.).is_none());
        assert!(touch(&brain, source, source.group(), 0.).is_none());
        if id == "slime" {
            let immune = &data.entries["bloat1"].stats;
            assert!(touch(&brain, immune, immune.group(), 0.).is_none());
        }
        let hit = touch(&brain, rat, rat.group(), 1.).unwrap();
        let proc = hit.effects().affliction;
        match id {
            "slime" => {
                let burn = proc.unwrap();
                assert!(matches!(burn.kind, Affliction::Chemburn));
                assert_eq!(burn.power, source.damage / 5.);
            }
            "cryoslime" => assert!(matches!(proc.unwrap().kind, Affliction::Freezing)),
            _ => assert!(proc.is_none()),
        }
        assert!(brain.try_ram());
        assert!(touch(&brain, rat, rat.group(), 1.).is_none());
        assert!(brain.rival.is_none() && !brain.tracking);
        brain.contact_immunity = 0;
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature definitions"]
fn rat_ignores_a_nearer_roach_and_targets_a_visible_scorpion() {
    let data = &crate::content::CREATURES;
    let rat = &data.entries["rat"].stats;
    let mut room = super::tests::arena();
    let wall = |room: &mut Room, x: usize| {
        for row in room.tiles.chunks_mut(room.columns as usize) {
            row[x].solid = true;
        }
    };
    wall(&mut room, 2);
    let observer = Body::dry(&room, vec2(3.25, 1.), Vec2::ONE).observer(rat, 1., default(), 0);
    let mut world = World::new();
    let mut senses = Senses::default();
    let mut population = Population::default();
    let mut add = |slot, group, x| {
        let entity = world.spawn_empty().id();
        population.add_resident(entity, test_mark(slot, group, vec2(x, 1.5)));
        entity
    };
    add(0, data.entries["molerat"].stats.group(), 4.);
    add(1, Group::Residents, 4.5);
    add(2, data.entries["tarakan"].stats.group(), 4.25);
    let scorpion = add(5, data.entries["scorp1"].stats.group(), 6.);
    add(3, Group::Slimes, 3.5);
    let attacker = add(4, Group::Slimes, 4.);
    let mut rat_brain = Brain::default();
    assert!(population.has_rival(rat.group(), &Brain::default()));
    let mut scan = |senses: &mut Senses, room: &Room, brain: &mut Brain, x| {
        population.observe(Entity::PLACEHOLDER, rat.group(), brain);
        Perception {
            player: &Player::new(vec2(x, 1.)),
            bonuses: &default(),
            senses,
            population: &mut population,
            journey: &mut default(),
        }
        .acquire(brain, room, observer, rat.group(), None)
        .center
    };
    assert_eq!(
        scan(&mut senses, &room, &mut rat_brain, 1.),
        Some(vec2(6., 1.5))
    );
    assert_eq!(rat_brain.rival, Some(scorpion));
    // The player is in the open, closer than the scorpion and loud.
    // Wearing the garment must not create a lock or increment suspicion.
    senses.signature.socks = true;
    senses.noise = 1000.;
    assert_eq!(
        scan(&mut senses, &room, &mut Brain::default(), 3.75),
        Some(vec2(6., 1.5))
    );
    let mut brain = Brain::default();
    brain.register_hit(Some(Offender::Resident(4, 0)), vec2(3., 1.5), Vec2::NEG_X);
    assert!(!brain.tracking && brain.rival.is_none());
    assert_eq!(
        scan(&mut senses, &room, &mut brain, 3.75),
        Some(vec2(4., 1.5))
    );
    assert_eq!(brain.rival, Some(attacker));
    wall(&mut room, 5);
    assert_eq!(scan(&mut senses, &room, &mut rat_brain, 3.75), None);
    assert_eq!(rat_brain.rival, None);
    assert_eq!(senses.observed(), 0.);
}
