//! Advance the triggered rooms in priority order, then commit all crossings.
//! A local object index or trigger must never leak into another room.
use super::*;
#[cfg(all(test, feature = "client"))]
use crate::creature::Death;
use crate::creature::support::{Board, ShelfSource};
use crate::{
    creature::{CreatureData, Passed, Penetration, SlimeSurface, WallContact},
    pip_data::PipData,
};
use burst::{Burst, Tail};

mod impacts;
mod targets;

struct Blast {
    hit: Burst,
    entrance: Option<Pursuit>,
}

#[derive(Default)]
pub(in crate::play) struct Window {
    pub(super) shots: Vec<ranged::IncomingShot>,
    impacts: Vec<RemoteHit>,
    marks: Vec<crate::creature::ResidentMark>,
    surfaces: Vec<SlimeSurface>,
    scanned_objects: usize,
    reports: Vec<(Pursuit, f32)>,
    tails: Vec<Tail>,
    next: Vec<Blast>,
    pub(super) alert: encounters::Alert,
    bells: Vec<traps::Ringing>,
}

impl Window {
    pub(super) fn depart(residents: &mut Residents) -> Self {
        let tails = residents
            .tails
            .iter()
            .cloned()
            .map(|mut tail| {
                tail.burst.attached = None;
                tail
            })
            .collect();
        Self {
            tails,
            bells: residents.bells.iter().copied().collect(),
            // The active resolver drains its queue. Any remaining blasts
            // came from later hits and still belong to this room.
            next: residents.bursts.drain().map(Blast::local).collect(),
            ..default()
        }
    }

    pub(super) fn report_shot(&mut self, route: Pursuit, noise: f32) {
        if let Some((_, peak)) = self
            .reports
            .iter_mut()
            .find(|(prev, _)| prev.to == route.to && prev.exit.distance_squared(route.exit) < 1.)
        {
            *peak = peak.max(noise);
        } else if noise > 0. {
            self.reports.push((route, noise));
        }
    }

    // Keep flight and damage, but never revive an expired pursuit on a later visit.
    pub(super) fn forget_entrances(&mut self) {
        self.reports.clear();
        for shot in &mut self.shots {
            shot.set_entrance(None);
        }
        for blast in &mut self.next {
            blast.entrance = None;
        }
    }

    fn cross_projectiles(
        &mut self,
        motion: &mut RoomMotion,
        journey: &mut Journey,
        active: Option<&Room>,
        key: RoomKey,
    ) {
        for mut shot in self.shots.extract_if(.., |s| s.pending_edge().is_some()) {
            let (edge, dir) = shot.pending_edge().unwrap();
            if let Some((to, entry)) = journey.projectile_passage(active, key, edge, dir) {
                shot.arrive(entry);
                journey.move_shot(to, shot);
            } else if let Some(hit) = shot.detonate_here() {
                self.next.push(Blast::local(hit));
            }
        }
        motion
            .projectiles
            .retain_mut(|ParkedToss { item, hp, .. }| {
                let Some(dir) = item.outward() else {
                    return true;
                };
                if let Some((to, _)) = item.resolve_exit(journey, active, key, dir) {
                    journey.move_toss(to, item.clone(), *hp, None);
                    return false;
                }
                !item.spent()
            });
    }

    fn has_impacts(&self) -> bool {
        !self.impacts.is_empty()
            || !self.reports.is_empty()
            || !self.shots.is_empty()
            || !self.next.is_empty()
    }

    fn advance(
        &mut self,
        room: &mut Room,
        motion: &mut RoomMotion,
        frames: f32,
        mines: &mut MineSamples,
        opponent: impl Fn(&Room, Vec2, i32) -> bool,
        data: &PipData,
        catalog: &Catalog,
        sound: &mut impl FnMut(Vec2, &str, f32),
    ) {
        self.tails.retain_mut(|tail| {
            if tail.tick(frames) {
                self.next.push(Blast::local(tail.burst));
            }
            tail.left > 0
        });
        let mut explode = |hit: Burst, pulses, entrance| {
            if let Some(tail) = hit.tail(pulses) {
                self.tails.push(tail);
            }
            self.next.push(Blast { hit, entrance });
        };
        let near = |room: &Room, scan: &mut hazards::proximity::Scan| {
            mines
                .targets
                .iter()
                .any(|t| scan.contains(room, t.feet) && scan.trips(t.side, t.tier, t.emp))
        };
        let mut sensors = std::mem::take(&mut motion.sensors);
        sensors.retain(|index, clock| {
            let obj = &room.objects[*index];
            if !obj.enabled || obj.broken {
                return false;
            }
            if obj.kind != Kind::Mine {
                return true;
            }
            let spec = &data.toss[&obj.id];
            if !obj.opened && obj.hp > 0. {
                if clock.mine_tripped(frames, obj, spec, |scan| near(room, scan)) {
                    room.objects[*index].arm_countdown();
                }
                return true;
            }
            let obj = &mut room.objects[*index];
            let point = obj.center.into();
            if let Some(hit) =
                clock.step_offscreen(obj, spec, frames, &mut |key, gain| sound(point, key, gain))
            {
                explode(hit, spec.pulses, None);
                motion.remove_body(*index);
                return false;
            }
            true
        });
        motion.sensors = sensors;
        let contact = |point, side| opponent(room, point, side);
        if motion.projectiles.iter().any(|p| p.item.placed()) {
            mines
                .shells
                .charges(motion.projectiles.iter().map(|p| (&p.item, p.hp.as_ref())));
            sample_boards(
                &mut mines.boards,
                room,
                &motion.tracks,
                Some(&mut mines.shells),
            );
        }
        let mut shelves = ParkedShelves {
            boards: &mines.boards,
            boxes: &mut motion.boxes,
        };
        motion
            .projectiles
            .retain_mut(|ParkedToss { item, hp, entrance }| {
                let spec = &data.toss[catalog.get(item.gear).name.as_ref()];
                let point = item.bounds().center();
                if let Some(hit) = item.step_offscreen(
                    *hp,
                    room,
                    spec,
                    frames,
                    Some((&mut shelves, &mines.shells)),
                    contact,
                    |scan| near(room, scan),
                    &mut |key, gain| sound(point, key, gain),
                ) {
                    explode(hit, spec.pulses, *entrance);
                } else if hp.is_none() && item.deployed() {
                    *hp = Some(Health(item.charge_hp(data, catalog)));
                }
                !item.spent()
            });
    }

    /// A return can precede the next background tick, including when
    /// another explosion just destroyed a parked mine. Resume its blast
    /// after clearing the outgoing queue, without respawning the mine.
    pub(super) fn finish_charges(
        &mut self,
        motion: &mut RoomMotion,
        data: &PipData,
        catalog: &Catalog,
    ) {
        for ParkedToss { item, .. } in motion
            .projectiles
            .extract_if(.., |p| p.hp.is_some_and(|hp| !hp.alive()))
        {
            if !item.spent() {
                let spec = &data.toss[catalog.get(item.gear).name.as_ref()];
                let hit = item.burst(spec);
                self.tails.extend(hit.tail(spec.pulses));
                self.next.push(Blast::local(hit));
            }
        }
    }

    pub(in crate::play) fn resume(&mut self, commands: &mut Commands) {
        commands.spawn_batch(
            std::mem::take(&mut self.bells)
                .into_iter()
                .map(|bell| (Terrain, bell)),
        );
        commands.spawn_batch(
            std::mem::take(&mut self.tails)
                .into_iter()
                .map(|t| (Terrain, t)),
        );
        if !self.shots.is_empty() {
            let shots = std::mem::take(&mut self.shots);
            commands.queue(move |world: &mut World| {
                let mut flights = world.resource_mut::<ranged::Flights>();
                for shot in shots {
                    flights.resume(shot);
                }
            });
        }
        for blast in self.next.drain(..) {
            commands.write_message(blast.hit);
        }
    }
}

// A piercing round needs the actual armor before the first scheduled AI
// step. Build the same controller once, without advancing it on a hit.
fn wake_resident(
    room: &Room,
    index: usize,
    data: &CreatureData,
    hardcore: bool,
    units: &mut BTreeMap<usize, SleepingCreature>,
    guns: &mut BTreeMap<usize, SleepingTurret>,
) {
    use std::collections::btree_map::Entry;
    let obj = &room.objects[index];
    if obj.kind == Kind::Creature
        && let Entry::Vacant(slot) = units.entry(index)
        && data.entries.contains_key(&obj.id)
    {
        slot.insert(SleepingCreature::new(room, obj, data, hardcore));
    } else if obj.is_turret()
        && let Entry::Vacant(slot) = guns.entry(index)
        && let Some(spec) = data.turrets.get(&obj.id)
    {
        slot.insert(SleepingTurret {
            position: Position(obj.center.into()),
            mount: Turret::mounted(obj, spec, &room.name, obj.hp),
            resistance: spec.resistance(obj),
            travel: None,
        });
    }
}

fn broadcast(
    room: &Room,
    data: &CreatureData,
    ear: f32,
    units: &mut BTreeMap<usize, SleepingCreature>,
    turrets: &mut BTreeMap<usize, SleepingTurret>,
    signal: (crate::creature::Alarm, Option<crate::creature::Offender>),
) {
    for (&i, unit) in units {
        let obj = &room.objects[i];
        if obj.enabled && unit.health.alive() {
            let stats = &data.entries[&obj.id].stats;
            let feet = unit.position.0 - Vec2::Y * obj.size[1] * 0.5;
            unit.brain.hear(signal, (i, obj), stats, feet, ear);
        }
    }
    for (&i, unit) in turrets {
        let obj = &room.objects[i];
        if obj.hp > 0. {
            unit.mount.hear(signal, obj, data, unit.position.0);
        }
    }
}

impl SleepingCreature {
    /// Match the LowProfile component of the live actor. Defeated units
    /// have a different body and use Remains instead.
    fn stance(&self, obj: &Object, stats: &crate::creature::Stats) -> (Vec2, Vec2) {
        obj.stance_bounds(self.position.0, self.brain.low_profile(stats).as_ref())
    }

    fn bounds(
        &self,
        obj: &Object,
        data: &CreatureData,
        area: strike::HitArea,
        body: Option<&Remains>,
    ) -> Option<(Vec2, Vec2)> {
        let low = self.brain.low_profile(&data.entries[&obj.id].stats);
        area.bounds(
            obj,
            (&self.position, low.as_ref()),
            Some(&self.health),
            body,
        )
    }

    fn exposed(&self) -> bool {
        self.health.alive() && !self.brain.intangible() && !self.brain.collapsing()
    }
}

impl ResidentsAtRest {
    fn advance_devices(
        &mut self,
        room: &mut Room,
        ScheduledRoom { key, earshot }: ScheduledRoom,
        frame: &mut dynamics::Step,
        mut salvage: impl FnMut(Drop),
    ) {
        let effects = &frame.effects;
        let frames = frame.dt * REFERENCE_HZ;
        for (&index, clock) in &mut self.motion.devices {
            let obj = &mut room.objects[index];
            if !obj.enabled || obj.broken {
                continue;
            }
            let origin = obj.center.into();
            if !obj.is_trap_weapon() {
                if clock.press(room, index, origin, frames, |room, area, device| {
                    let data = &effects.species;
                    self.creatures
                        .iter()
                        .map(|(&i, u)| (i, u, None))
                        .chain(
                            self.motion
                                .corpses
                                .iter()
                                .map(|(p, u, b)| (p.0, u, Some(b))),
                        )
                        .any(|(i, unit, body)| {
                            if unit.brain.intangible() {
                                return false;
                            }
                            let obj = &room.objects[i];
                            let bounds = unit.bounds(obj, data, strike::HitArea::Body, body);
                            device.detects(
                                area,
                                obj,
                                bounds,
                                Some(&unit.brain),
                                body.is_some(),
                                data,
                            )
                        })
                        || self.turrets.iter().any(|(&i, gun)| {
                            let obj = &room.objects[i];
                            let bounds = obj.impact_bounds(
                                (&gun.position, None),
                                Some(&Health(obj.hp)),
                                None,
                            );
                            device.detects(area, obj, bounds, None, false, data)
                        })
                }) {
                    self.after.impacts.push(RemoteHit::Signal(index));
                }
                continue;
            }
            let mut play = |sample: &str| {
                if let Some(ear) = earshot {
                    ear.play(frame.sounds, origin, sample, 1.);
                }
            };
            match clock.discharge(
                obj,
                frames,
                true,
                &effects.data,
                &effects.catalog,
                &mut salvage,
            ) {
                Some(devices::Discharge::Grenade(item, sample)) => {
                    self.motion.projectiles.push(ParkedToss {
                        item,
                        hp: None,
                        entrance: None,
                    });
                    play(sample);
                }
                Some(devices::Discharge::Shot(attack, noise)) => {
                    let scene = if frame.active.is_some() {
                        crate::creature::ShotScene::Scheduled
                    } else {
                        crate::creature::ShotScene::Evacuated
                    };
                    attack.launch_hidden(
                        frame.commands,
                        &effects.catalog,
                        &effects.data,
                        (room, key, scene),
                        effects.art.as_deref(),
                        play,
                    );
                    broadcast(
                        room,
                        &effects.species,
                        frame.stats.ear_mult(),
                        &mut self.creatures,
                        &mut self.turrets,
                        (crate::creature::Alarm::at(origin, noise), None),
                    );
                }
                None => {}
            }
        }
    }

    // Witnesses must exist before the first hit, even between AI ticks.
    fn wake_new_residents(&mut self, room: &Room, data: &CreatureData, hardcore: bool) {
        for index in self.after.scanned_objects..room.objects.len() {
            let obj = &room.objects[index];
            if !obj.spawns_entity()
                || obj.starts_dead()
                || obj.hp <= 0.
                || !obj.combat_target()
                || obj.in_wave()
                || obj.is_boss()
            {
                continue;
            }
            wake_resident(
                room,
                index,
                data,
                hardcore,
                &mut self.creatures,
                &mut self.turrets,
            );
        }
        self.after.scanned_objects = room.objects.len();
    }

    fn combat(
        &mut self,
        key: RoomKey,
        room: &Room,
        frame: &mut dynamics::Step,
        listener: Option<Earshot>,
    ) {
        let data = &frame.effects.species;
        let window = &mut self.after;
        window.marks.clear();
        window.surfaces.clear();
        let mark = |index: usize, (center, size): (Vec2, Vec2), vx| {
            let obj = &room.objects[index];
            if !obj.combat_target() || obj.hp <= 0. {
                return None;
            }
            Some(crate::creature::ResidentMark {
                generation: obj.generation(),
                index,
                center,
                half: size * 0.5,
                group: Group::of(obj)?,
                vx,
            })
        };
        let mut radio = crate::creature::Radio::default();
        for (&i, unit) in &mut self.creatures {
            radio.report(&mut unit.brain.hostility, room, data, i, unit.position.0);
            if unit.health.alive()
                && unit.brain.opponent_visible()
                && !self.arrivals.contains_key(&i)
            {
                let obj = &room.objects[i];
                let stats = &data.entries[&obj.id].stats;
                if let Some(actor) = mark(i, unit.stance(obj, stats), unit.brain.velocity().x) {
                    if let Some(surface) = SlimeSurface::of(actor, &unit.brain, stats) {
                        window.surfaces.push(surface);
                    }
                    window.marks.push(actor);
                }
            }
        }
        // Passive contact is independent of faction, facing and AI locks.
        if !window.surfaces.is_empty() {
            for actor in &window.marks {
                let i = actor.index;
                if let Some(surface) = SlimeSurface::touch(
                    &window.surfaces,
                    &self.creatures[&i].brain,
                    &data.entries[&room.objects[i].id].stats,
                    actor.group,
                    actor.center,
                    actor.half,
                ) {
                    window
                        .impacts
                        .push(RemoteHit::Body(i, surface.round(actor.center)));
                }
            }
        }
        for (&i, unit) in &mut self.turrets {
            radio.report(&mut unit.mount.hostility, room, data, i, unit.position.0);
            window
                .marks
                .extend(mark(i, (unit.position.0, room.objects[i].size.into()), 0.));
        }
        // Reports name an attacker, not the player's current room or
        // position. Resolve them locally before a body can cross an exit.
        while let Some(signal) = radio.next_call() {
            broadcast(
                room,
                data,
                frame.stats.ear_mult(),
                &mut self.creatures,
                &mut self.turrets,
                signal,
            );
        }
        let mut field = crate::creature::ResidentField {
            room,
            key,
            species: data,
            marks: &window.marks,
            pip: &frame.effects.data,
            catalog: &frame.effects.catalog,
            art: frame.effects.art.as_deref(),
            commands: frame.commands,
            toss: &mut |item| self.motion.add_projectile(item, None, None),
            sound: &mut |point, sample| {
                if let Some(ear) = listener {
                    ear.play(frame.sounds, point, sample, 1.);
                }
            },
        };
        for (&i, unit) in &mut self.creatures {
            let obj = &room.objects[i];
            if unit.health.alive()
                && !self.arrivals.contains_key(&i)
                && !obj.is_boss()
                && !obj.in_wave()
                && obj.combat_target()
                && let Some((index, round)) =
                    unit.brain.resident_action(i, unit.position.0, &mut field)
            {
                window.impacts.push(RemoteHit::Body(index, round));
            }
        }
        for (&i, unit) in &mut self.turrets {
            let obj = &room.objects[i];
            if obj.hp > 0. && obj.combat_target() && !self.arrivals.contains_key(&i) {
                unit.mount.resident_action(i, unit.position.0, &mut field);
            }
        }
    }

    fn environment(&mut self, room: &Room, data: &CreatureData, field: &mut health::ExposureField) {
        // A clinic evacuation stops new attacks, not a burst already in progress.
        let mut exposed = false;
        for unit in self.creatures.values_mut() {
            unit.brain.expire_offscreen_power();
            exposed |= unit.exposure.is_some();
        }
        if !exposed {
            return;
        }
        let emitters = room.objects.iter().enumerate().filter_map(|(i, obj)| {
            if obj.kind == Kind::Creature {
                let source = self.creatures.get(&i)?;
                Some((i, source.position.0, Some((&source.brain, source.health))))
            } else {
                (obj.radiation > 0. && obj.spawns_entity()).then(|| (i, obj.center.into(), None))
            }
        });
        field.refresh(room, emitters);
        for (&i, unit) in &mut self.creatures {
            let obj = &room.objects[i];
            if !obj.enabled || obj.broken || !unit.health.alive() || unit.brain.intangible() {
                continue;
            }
            let bounds = unit.stance(obj, &data.entries[&obj.id].stats);
            if let Some(subject) = &mut unit.exposure {
                subject.expose(
                    room,
                    field,
                    bounds,
                    (unit.health.0, obj.full_health()),
                    |kind, raw| {
                        self.after
                            .impacts
                            .push(RemoteHit::Environment(i, raw, kind));
                    },
                );
            }
        }
    }

    fn commit_breaches(
        &mut self,
        first_event: usize,
        journey: &mut Journey,
        source: ScheduledRoom,
        frame: &mut dynamics::Step,
    ) {
        // Scripts wait for a visit. Security acts now, including doors
        // broken by an enemy or a moving body in the late motion pass.
        for event in &self.motion.pending[first_event..] {
            if let Trigger::Destroy(index) = *event {
                self.after
                    .breach(journey, source, index, frame, &mut self.arrivals);
            }
        }
    }

    fn finish_revivals(&mut self, room: &mut Room, data: &CreatureData) {
        let mut walls = Vec::new();
        let corpses = &mut self.motion.corpses;
        let mut slot = 0;
        while slot < corpses.len() {
            let (prop, unit, body) = &mut corpses[slot];
            let obj = &room.objects[prop.0];
            if body.try_rise(
                room,
                obj,
                &data.entries[&obj.id].stats,
                (&mut unit.position, &mut unit.health, &mut unit.brain),
                |hit| walls.push(hit),
            ) {
                let (prop, unit, _) = corpses.swap_remove(slot);
                room.objects[prop.0].remember_health(unit.health.0);
                self.creatures.insert(prop.0, unit);
            } else {
                slot += 1;
            }
        }
        for hit in walls {
            self.motion.hit_wall(room, &hit);
        }
    }

    // Like the active controller, pause actor-local clocks until arrival.
    // External contacts (traps, bullets, spikes) can still hit these bodies.
    fn bodies_mut(
        &mut self,
        include_arrivals: bool,
    ) -> impl Iterator<Item = (usize, &mut SleepingCreature, Option<&mut Remains>)> {
        let arrivals = &self.arrivals;
        let living = self
            .creatures
            .iter_mut()
            .filter(move |(i, _)| include_arrivals || !arrivals.contains_key(i))
            .map(|(&i, u)| (i, u, None));
        let corpses = self
            .motion
            .corpses
            .iter_mut()
            .map(|(p, u, b)| (p.0, u, Some(b)));
        living.chain(corpses)
    }

    // Finish the previous action before new impacts set timers. Quiet
    // residents and remains share the room clock without waking the solver.
    fn prepare_step(
        &mut self,
        room: &Room,
        drops: &[Drop],
        pulse: Option<(&CreatureData, &PipData)>,
    ) -> bool {
        let motion = &self.motion;
        let mut active = self.after.has_impacts()
            || motion
                .projectiles
                .iter()
                .any(|p| p.item.outward().is_some())
            || motion.needs_step(room, drops)
            || (!self.creatures.is_empty()
                && motion.sensors.keys().any(|&i| {
                    let obj = &room.objects[i];
                    obj.kind == Kind::Snare && !obj.opened
                }));
        for (i, unit, body) in self.bodies_mut(false) {
            if let Some((species, data)) = pulse {
                let obj = &room.objects[i];
                if obj.enabled && !obj.broken && !unit.brain.intangible() {
                    if !obj.is_boss() && !obj.in_wave() {
                        unit.brain.finish_resident_action();
                    }
                    let wet = unit.brain.resident_water(
                        room,
                        unit.position.0,
                        obj,
                        body.as_ref().map(|b| b.size),
                        species,
                    );
                    unit.brain.ailments.soak(wet, data);
                }
            } else if active {
                break;
            }
            active |= body.is_some_and(|b| b.reforming())
                || unit.brain.needs_offscreen_step(false)
                || unit.brain.ailments.needs_tick();
        }
        active
    }
}

pub(in crate::play) fn active(journey: Res<Journey>) -> bool {
    #[cfg(feature = "client")]
    if journey.evacuation.is_some() {
        return true;
    }
    journey.schedule.active() || journey.traffic.pending()
}

#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::play) struct Effects<'w> {
    pub(super) data: Res<'w, PipData>,
    pub(super) catalog: Res<'w, Catalog>,
    art: Option<Res<'w, crate::pulse::PulseData>>,
    pub(super) species: Res<'w, CreatureData>,
    pub(super) rolls: ResMut<'w, LootRolls>,
    pub(super) sounds: MessageWriter<'w, SpatialCue>,
    pub(super) camera: MessageWriter<'w, CameraImpulse>,
    pub(super) defeats: strike::Defeats<'w>,
    pub(super) receipts: loot::Receipts<'w>,
}

pub(in crate::play) fn step(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    mut journey: ResMut<Journey>,
    mut room: ResMut<Room>,
    mut player: Single<(&Vitals, &mut Inventory, &Player)>,
    live: Query<(&Brain, &Health)>,
    mut effects: Effects,
    mut sounds: Local<Vec<SpatialCue>>,
    mut mines: Local<MineSamples>,
    mut field: Local<health::ExposureField>,
) {
    let journey = &mut *journey;
    let (stats, bag, actor) = &mut *player;
    let dt = time.delta_secs();
    let batch = journey.schedule.begin(journey.at);
    let mut simulate = |land: &mut Journey, active: Option<&mut Room>, batch: &scheduler::Batch| {
        let frame = dynamics::Step {
            dt,
            active,
            stats,
            bag,
            feet: actor.feet,
            effects: &mut effects,
            sounds: &mut sounds,
            mines: &mut mines,
            commands: &mut commands,
        };
        simulate_rooms(land, batch, frame, &live, &mut field);
    };
    simulate(journey, Some(&mut room), &batch);
    #[cfg(feature = "client")]
    journey.step_evacuation(scheduler::OTHER_ROOMS - batch.keys().len(), |old, batch| {
        simulate(old, None, batch);
    });
    if !sounds.is_empty() {
        effects.sounds.write_batch(sounds.drain(..));
    }
}

impl RoomMotion {
    // All background damage, including shots and moving bodies, must
    // commit the same one-shot door transition as the active damage pass.
    pub(super) fn hit_wall(&mut self, room: &mut Room, hit: &crate::breakable::WallHit) -> bool {
        let door = room.tile(hit.cell.x, hit.cell.y).door_index();
        let destroyed = crate::breakable::apply_hit(room, hit);
        if destroyed && let Some(index) = door {
            self.pending.push(Trigger::Destroy(index));
        }
        destroyed
    }

    // A projectile can reach a restored room before its first visit.
    fn start_unvisited(&mut self, room: &Room) {
        self.revision = Some(room.sight.revision);
        for (i, obj) in room.objects.iter().enumerate() {
            if matches!(obj.kind, Kind::Mine | Kind::Snare)
                && obj.spawns_entity()
                && obj.enabled
                && !obj.broken
            {
                self.sensors.entry(i).or_default();
            } else if obj.timed_device() {
                self.devices.entry(i).or_default();
            } else if obj.severed()
                && obj.has_body()
                && obj.spawns_entity()
                && matches!(obj.placement, BodyPlacement::Moved { .. })
            {
                // A saved pose has no solver island yet. Its old support may
                // have gone away, even if nothing else in the room is moving.
                self.boxes.entry(i).or_insert_with(Falling::placed);
            }
        }
    }
}

fn simulate_rooms(
    journey: &mut Journey,
    batch: &scheduler::Batch,
    mut frame: dynamics::Step,
    live: &Query<(&Brain, &Health)>,
    field: &mut health::ExposureField,
) {
    // Enemy rounds commit contact in FixedPostUpdate, before this tick's
    // room selection. Settle those hits without advancing the sleeping room.
    for &key in &batch.suspended {
        let Some(entry) = journey.rooms.get_mut(&key) else {
            continue;
        };
        entry.stop_pursuits();
        if entry.after.impacts.is_empty() {
            continue;
        }
        let mut residents = std::mem::take(entry);
        let first_event = residents.motion.pending.len();
        let mut impacts = std::mem::take(&mut residents.after.impacts);
        let earshot = Earshot::between(journey, frame.active.as_deref(), key, frame.feet);
        let source = ScheduledRoom { key, earshot };
        with_targets(
            journey,
            source,
            &mut residents,
            &mut frame,
            |bodies, out, _| {
                bodies.commit_contacts(&mut impacts, out);
                bodies.check_supports(out);
            },
        );
        residents.commit_breaches(first_event, journey, source, &mut frame);
        *journey.rooms.get_mut(&key).unwrap() = residents;
    }
    let mut pursuers = dynamics::Pursuers::default();
    for &key in batch.keys() {
        let earshot = Earshot::between(journey, frame.active.as_deref(), key, frame.feet);
        let Some(room) = journey.region.rooms.get_mut(&key) else {
            continue;
        };
        let Some(entry) = journey.rooms.get_mut(&key) else {
            continue;
        };
        if entry.motion.revision.is_none() {
            entry.motion.start_unvisited(room);
        }
        let frames = frame.dt * REFERENCE_HZ;
        // As in the live room, the last fade tick consumes the unit's turn.
        // A fresh reserve or breach guard starts counting on the next step.
        let existing = room.objects.len();
        let dt = frame.dt;
        let finish_arrivals = |r: &mut ResidentsAtRest| {
            r.arrivals.retain(|&i, t| i >= existing || !t.finished(dt));
        };
        if entry.after.alert.due(frames)
            && encounters::call_reserve(
                room,
                &journey.region.encounters,
                &mut entry.after.alert,
                &mut frame.effects.rolls.0,
                ReserveCall::Alarm,
            )
        {
            entry
                .arrivals
                .insert(room.objects.len() - 1, Emergence::unalerted());
        }
        entry.after.bells.retain_mut(|bell| {
            if bell.pulse(frames)
                && let Some(listener) = earshot
            {
                listener.siren(&mut frame, bell.origin);
            }
            bell.active()
        });
        let pulse = entry.motion.status_clock.sample(frames, 1.);
        let active = frame.active.is_some();
        let scan = active && entry.after.scanned_objects < room.objects.len();
        let occupied = !entry.creatures.is_empty() || !entry.turrets.is_empty();
        if (scan || pulse && occupied) && !room.protects_player() && !room.has_live_boss() {
            if scan {
                entry.wake_new_residents(room, &frame.effects.species, frame.stats.difficulty == 4);
            }
            if pulse {
                if active {
                    entry.combat(key, room, &mut frame, earshot);
                }
                entry.environment(room, &frame.effects.species, field);
            }
        }
        advance_timers(room, entry, earshot, &mut frame);
        let source = ScheduledRoom { key, earshot };
        if !entry.motion.devices.is_empty() {
            entry.advance_devices(room, source, &mut frame, |drop| {
                journey.drops.entry(key).or_default().push(drop);
            });
        }
        let drops = journey
            .drops
            .get(&key)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !entry.prepare_step(
            room,
            drops,
            pulse.then_some((&frame.effects.species, &frame.effects.data)),
        ) {
            finish_arrivals(entry);
            continue;
        }
        // A quiet room retains its ECS snapshot in place. Only a room that
        // actually changes needs to be detached for cross-room dispatch.
        let mut residents = std::mem::take(entry);
        let first_event = residents.motion.pending.len();
        resolve_impacts(journey, source, &mut residents, &mut frame);
        residents.after.cross_projectiles(
            &mut residents.motion,
            journey,
            frame.active.as_deref(),
            key,
        );
        let reforming = contact_hazards(journey, source, &mut residents, &mut frame, pulse);
        frame.advance(journey, source, &mut residents, &mut pursuers, live);
        finish_arrivals(&mut residents);
        if reforming {
            residents.finish_revivals(
                journey.region.rooms.get_mut(&key).unwrap(),
                &frame.effects.species,
            );
        }
        residents.commit_breaches(first_event, journey, source, &mut frame);
        if residents.motion.scene.is_some()
            && !residents.motion.needs_solver(
                &journey.region.rooms[&key],
                journey.drops.get(&key).map_or(&[], Vec::as_slice),
                frame.dt,
            )
        {
            residents.motion.recycle(journey);
        }
        *journey.rooms.get_mut(&key).unwrap() = residents;
    }
    if journey.traffic.pending() {
        journey.deliver(frame.active, frame.commands);
    }
}

impl Window {
    fn breach(
        &mut self,
        journey: &mut Journey,
        ScheduledRoom { key, earshot }: ScheduledRoom,
        index: usize,
        frame: &mut dynamics::Step,
        arrivals: &mut BTreeMap<usize, Emergence>,
    ) {
        let room = journey.region.rooms.get_mut(&key).unwrap();
        let obj = &mut room.objects[index];
        if !matches!(obj.kind, Kind::Door | Kind::Container) {
            return;
        }
        let center = obj.center.into();
        let Some(event) = TrapTriggered::breach(index, obj, center) else {
            return;
        };
        let bell = match event.response(obj) {
            traps::Response::Charge(hit) => {
                self.next.push(Blast::local(hit));
                return;
            }
            traps::Response::Alarm(bell) => bell,
        };
        self.alert.signal();
        self.bells.push(bell);
        let difficulty = journey
            .runs
            .get(&room.region)
            .map(|run| run.room_difficulty(room, key, journey.region.difficulty_per_row));
        traps::release_cells(
            room,
            &journey.region.encounters,
            difficulty,
            &mut frame.effects.rolls.0,
            |index, _, timer| {
                arrivals.insert(index, timer);
            },
        );
        if let Some(listener) = earshot {
            listener.siren(frame, bell.origin);
        }
        if let Some(active) = frame.active.as_deref() {
            let effects = &frame.effects;
            journey.rally_neighbours(
                active,
                key,
                bell.origin,
                &effects.species,
                frame.stats.difficulty == 4,
                health::Protection::equipped(frame.bag, &effects.catalog, &effects.data)
                    .wears_socks(),
            );
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ScheduledRoom {
    pub(super) key: RoomKey,
    pub(super) earshot: Option<Earshot>,
}

/// A neighbour shares one edge with the current room. Project its local
/// sounds through that edge into camera coordinates. A different map
/// (e.g. a rescue) has no shared space.
#[derive(Clone, Copy)]
pub(super) struct Earshot {
    room: RoomKey,
    offset: Vec2,
    listener: Vec2,
    scale: f32,
}

impl Earshot {
    fn siren(self, frame: &mut dynamics::Step, origin: Vec2) {
        let (sample, reach) = TrapVisual::Alarm.feedback();
        self.play(frame.sounds, origin, sample, 1.);
        // The occupied neighbour hears a sound across the edge. It must
        // not inherit the other room's alarm clock or reinforcement gates.
        if frame.active.as_deref().is_some_and(|room| {
            !room.base && !room.player_only_exits() && room.trial.is_none() && !room.has_live_boss()
        }) {
            frame
                .commands
                .write_message(crate::creature::Alarm::at(origin + self.offset, reach));
        }
    }

    pub(super) fn between(
        journey: &Journey,
        active: Option<&Room>,
        key: RoomKey,
        feet: Vec2,
    ) -> Option<Self> {
        let current = active?;
        let [x, y, z] = journey.at;
        let [nx, ny, nz] = key;
        if nz != z || x.abs_diff(nx) + y.abs_diff(ny) != 1 {
            return None;
        }
        let source = journey.region.rooms.get(&key)?;
        let offset = vec2(
            if nx < x {
                -source.columns
            } else if nx > x {
                current.columns
            } else {
                0
            } as f32,
            if ny < y {
                current.rows
            } else if ny > y {
                -source.rows
            } else {
                0
            } as f32,
        );
        Some(Self {
            room: journey.at,
            offset,
            listener: feet,
            scale: current.columns.max(current.rows) as f32,
        })
    }

    pub(super) fn play(self, out: &mut Vec<SpatialCue>, point: Vec2, key: &str, gain: f32) {
        if key.is_empty() || gain <= 0. {
            return;
        }
        let point = point + self.offset;
        let gain = gain * self.scale / (self.scale + self.listener.distance(point));
        // Two moving bodies can report the same impact from opposite sides.
        // Merge only co-located copies in this tick, never future strikes.
        if let Some(SpatialCue(Cue(_, level), _)) =
            out.iter_mut().find(|SpatialCue(Cue(sample, _), at)| {
                sample == key && point.distance_squared(*at) < 1.
            })
        {
            *level = level.max(gain);
        } else {
            out.push(SpatialCue(Cue(key.into(), gain), point));
        }
    }
}

#[derive(Default)]
pub(in crate::play) struct MineSamples {
    targets: Vec<MineTarget>,
    pub(super) boards: Vec<Board>,
    shells: toss::MineSupports,
}

// Sample placed charges before the solve and riders after it. Reuse
// scratch storage but never the previous room's or tick's poses.
pub(super) fn sample_boards(
    boards: &mut Vec<Board>,
    room: &Room,
    tracks: &BTreeMap<usize, (Vec2, platforms::Travel)>,
    mut charges: Option<&mut toss::MineSupports>,
) {
    boards.clear();
    for (index, obj) in room.objects.iter().enumerate() {
        if !obj.enabled || !obj.spawns_entity() {
            continue;
        }
        let (center, previous_y) = platforms::parked_pose(obj, tracks.get(&index));
        let rotation = (obj.angle != 0.).then(|| Rotation::radians(obj.angle));
        if let Some(charges) = &mut charges {
            charges.prop(obj, center, rotation);
        }
        boards.extend(Board::sample(
            obj, index, center, rotation, previous_y, None,
        ));
    }
}
pub(super) struct ParkedShelves<'a> {
    pub(super) boards: &'a [Board],
    pub(super) boxes: &'a mut BTreeMap<usize, (LinearVelocity, AngularVelocity, Falling)>,
}

impl ShelfSource for ParkedShelves<'_> {
    fn boards(&self) -> &[Board] {
        self.boards
    }

    fn load(&mut self, index: usize, _: Option<Entity>, mass: f32, speed: f32) {
        if let Some((_, _, body)) = self.boxes.get_mut(&index) {
            body.load(mass, speed);
        }
    }
}

struct MineTarget {
    feet: Vec2,
    side: i32,
    tier: u8,
    emp: f32,
}

// Sample before the displacement solver clears vertical speed on landing.
// A pending revival still has to survive the impact and remain in this room.
fn contact_hazards(
    journey: &mut Journey,
    source: ScheduledRoom,
    residents: &mut ResidentsAtRest,
    frame: &mut dynamics::Step,
    pulse: bool,
) -> bool {
    if residents.creatures.is_empty() && residents.motion.corpses.is_empty() {
        return false;
    }
    let data = &frame.effects.species;
    let mut hits = Vec::new();
    let ScheduledRoom { key, earshot } = source;
    let room = journey.region.rooms.get_mut(&key).unwrap();
    let motion = &mut residents.motion;
    let mut sensors = std::mem::take(&mut motion.sensors);
    for (&index, clock) in &mut sensors {
        let trap = &room.objects[index];
        if trap.kind != Kind::Snare
            || !trap.enabled
            || trap.broken
            || trap.opened
            || !clock.snare_due(frame.dt * REFERENCE_HZ)
        {
            continue;
        }
        let center = Vec2::from(trap.center);
        let velocity = motion.boxes.get(&index).map_or(Vec2::ZERO, |b| b.0.0);
        let mut jaws = hazards::Jaws::new(trap, center, velocity);
        for (&i, unit) in &mut residents.creatures {
            let obj = &room.objects[i];
            // The live ImpactBodies query excludes intangible residents.
            if unit.brain.intangible() {
                continue;
            }
            let stats = &data.entries[&obj.id].stats;
            let bounds = unit.stance(obj, stats);
            if !jaws.catches_resident(obj, unit.health, &unit.brain, stats, bounds) {
                continue;
            }
            let raw = unit.brain.snap_jaws(&mut jaws, stats);
            hits.push((
                i,
                Contact::Hazard {
                    raw,
                    kind: jaws.kind,
                },
            ));
            let trap = &mut room.objects[index];
            let mut health = Health(trap.hp);
            let velocity = jaws.close(trap, &mut health);
            trap.hp = health.0;
            if trap.broken {
                motion.remove_body(index);
            } else if trap.has_body() {
                // A resting snare also changes shape and takes the recoil.
                motion.resting.remove(&index);
                motion.boxes.entry(index).or_insert_with(Falling::placed).0 =
                    LinearVelocity(velocity);
            }
            if let Some(listener) = earshot {
                listener.play(frame.sounds, center, "trap_a", 1.);
            }
            break;
        }
    }
    motion.sensors = sensors;
    let room = &journey.region.rooms[&key];
    let mut reforming = false;
    if pulse {
        for (index, unit, body) in residents.bodies_mut(false) {
            let obj = &room.objects[index];
            if !obj.enabled || obj.broken || unit.brain.intangible() {
                continue;
            }
            let corpse = body.map(|body| {
                let feet = unit.position.0 - Vec2::Y * body.size.y * 0.5;
                reforming |= body.step_revival(|cue| {
                    if let Some(listener) = earshot {
                        listener.play(frame.sounds, feet, cue, 1.);
                    }
                });
                body.size
            });
            // A lethal hit earlier in this step may have lowered the body.
            let wet = unit.brain.ailments.burning()
                && unit
                    .brain
                    .resident_water(room, unit.position.0, obj, corpse, data);
            let burned =
                unit.brain
                    .ailments
                    .tick_damage(wet, &frame.effects.data, |origin, raw, kind| {
                        hits.push((index, Contact::Status { raw, kind, origin }));
                    });
            if unit.health.alive() {
                unit.brain.finish_shock(false, burned);
            }
        }
    }
    if room
        .objects
        .iter()
        .any(|o| o.kind == Kind::Spikes && o.enabled)
    {
        let level = journey.difficulty_at(room, key, &frame.effects.data);
        for (index, unit, body) in residents.bodies_mut(true) {
            let obj = &room.objects[index];
            if !obj.enabled || unit.brain.intangible() {
                continue;
            }
            let stats = &data.entries[&obj.id].stats;
            let bounds =
                body.map_or_else(|| unit.stance(obj, stats), |b| (unit.position.0, b.size));
            if let Some((raw, kind)) =
                unit.brain
                    .spike_contact(room, stats, unit.position.0, bounds, level)
            {
                hits.push((index, Contact::Hazard { raw, kind }));
            }
        }
    }
    if !hits.is_empty() {
        with_targets(journey, source, residents, frame, |bodies, out, _| {
            for (index, hit) in hits {
                bodies.resolve_hit(index, hit, out);
            }
        });
    }
    reforming
}

// Fuses, periodic effects and proximity scans run in place. Only an actual
// detonation needs the room's target list and cross-room dispatch.
fn advance_timers(
    room: &mut Room,
    residents: &mut ResidentsAtRest,
    earshot: Option<Earshot>,
    frame: &mut dynamics::Step,
) {
    let after = &mut residents.after;
    let motion = &mut residents.motion;
    if motion.sensors.is_empty() && motion.projectiles.is_empty() && after.tails.is_empty() {
        return;
    }
    let effects = &mut *frame.effects;
    let candidates = &mut frame.mines.targets;
    candidates.clear();
    if !motion.sensors.is_empty() || motion.projectiles.iter().any(|p| p.item.placed()) {
        let creatures = residents
            .creatures
            .iter()
            .filter_map(|(&i, unit)| unit.exposed().then_some((i, unit.position.0)));
        let guns = residents
            .turrets
            .iter()
            .filter_map(|(&i, gun)| (room.objects[i].hp > 0.).then_some((i, gun.position.0)));
        for (i, center) in creatures.chain(guns) {
            let obj = &room.objects[i];
            if !obj.combat_target() {
                continue;
            }
            let Some((side, tier, emp)) = obj.fuse_profile(&effects.species) else {
                continue;
            };
            // Crouching lowers the top only. A detached gun can also tilt.
            let rotation = (obj.angle != 0.).then(|| Rotation::radians(obj.angle));
            let height = crate::physics::rotated_size(obj.size.into(), rotation.as_ref()).y;
            candidates.push(MineTarget {
                feet: center - Vec2::Y * height * 0.5,
                side,
                tier,
                emp,
            });
        }
    }
    // Sample only when a flying fuse requests it. Stationary mines test
    // feet, but a thrown grenade can also hit a head or a wall turret.
    let contact = |room: &Room, point: Vec2, side: i32| {
        room.objects.iter().enumerate().any(|(i, obj)| {
            if !obj.combat_target() || !obj.spawns_entity() {
                return false;
            }
            let (center, size) = if let Some(unit) = residents.creatures.get(&i) {
                if !unit.exposed() {
                    return false;
                }
                let stats = &effects.species.entries[&obj.id].stats;
                unit.stance(obj, stats)
            } else {
                if obj.hp <= 0. {
                    return false;
                }
                let center = residents
                    .turrets
                    .get(&i)
                    .map_or(obj.center.into(), |gun| gun.position.0);
                (center, obj.size.into())
            };
            let rotation = (obj.angle != 0.).then(|| Rotation::radians(obj.angle));
            crate::physics::inside_rect(point - center, size, rotation.as_ref())
                && obj
                    .fuse_profile(&effects.species)
                    .is_some_and(|(target, _, _)| target != side)
        })
    };
    after.advance(
        room,
        motion,
        frame.dt * REFERENCE_HZ,
        frame.mines,
        contact,
        &effects.data,
        &effects.catalog,
        &mut |point, name, volume| {
            if let Some(listener) = earshot {
                listener.play(frame.sounds, point, name, volume)
            }
        },
    );
}

fn resolve_impacts(
    journey: &mut Journey,
    source: ScheduledRoom,
    residents: &mut ResidentsAtRest,
    frame: &mut dynamics::Step,
) {
    let ScheduledRoom { key, earshot } = source;
    let frames = frame.dt * REFERENCE_HZ;
    let after = &mut residents.after;
    let boxes = residents.motion.boxes.values().any(|(velocity, _, fall)| {
        !fall.launch_overlaps.is_empty()
            || velocity.length_squared() / SPEED_UNIT.powi(2) >= crate::creature::BOX_DAMAGE_SPEED2
    });
    if after.has_impacts() || boxes {
        let mut impacts = std::mem::take(&mut after.impacts);
        let mut blasts = std::mem::take(&mut after.next);
        let mut reports = std::mem::take(&mut after.reports);
        with_targets(journey, source, residents, frame, |bodies, out, shots| {
            for (route, volume) in reports.drain(..) {
                bodies.investigate(route.exit, volume, Some(route), out);
            }
            if boxes && !bodies.protected {
                for (index, raw, impulse, player) in bodies.box_hits(&out.effects.species) {
                    bodies.resolve_hit(
                        index,
                        Contact::Box {
                            raw,
                            impulse,
                            player,
                        },
                        out,
                    );
                }
            }
            bodies.commit_contacts(&mut impacts, out);
            shots.retain_mut(|shot| bodies.step_shot(shot, frames, &mut blasts, out));
            for blast in blasts.drain(..) {
                if let Some(listener) = earshot {
                    let shake = blast
                        .hit
                        .offscreen_feedback(bodies.room, &mut |sample, volume| {
                            listener.play(out.sounds, blast.hit.center, sample, volume)
                        });
                    if shake > 0. {
                        out.effects
                            .camera
                            .write(CameraImpulse(vec2(fastrand::f32() * 8. - 4., 0.8) * shake));
                    }
                }
                if !blast.hit.repeat && blast.hit.effects.credits_player() {
                    let reach = blast.hit.feedback(bodies.room, &mut |_, _| {}).1;
                    bodies.investigate(blast.hit.center, reach, blast.entrance, out);
                }
                bodies.apply(blast, out);
            }
            bodies.check_supports(out);
        });
        residents.after.reports = reports;
        residents.after.impacts = impacts;
    }
    journey
        .region
        .rooms
        .get_mut(&key)
        .unwrap()
        .advance_water(frames);
}

pub(super) fn wall_hits(
    journey: &mut Journey,
    source: ScheduledRoom,
    residents: &mut ResidentsAtRest,
    frame: &mut dynamics::Step,
    hits: Vec<(usize, WallContact)>,
) {
    with_targets(journey, source, residents, frame, |bodies, out, _| {
        for (index, wall) in hits {
            bodies.resolve_hit(index, Contact::Wall(wall), out);
        }
    });
}

// Motion and projectiles resolve at different points of the same tick.
// Both must retire victims and commit drops before the room can sleep.
fn with_targets(
    journey: &mut Journey,
    source: ScheduledRoom,
    residents: &mut ResidentsAtRest,
    frame: &mut dynamics::Step,
    resolve: impl FnOnce(&mut Targets, &mut Outcome, &mut Vec<ranged::IncomingShot>),
) {
    let ScheduledRoom { key, earshot } = source;
    let effects = &mut *frame.effects;
    let stats = frame.stats;
    let bag = &**frame.bag;
    let room = journey.region.rooms.get_mut(&key).unwrap();
    let after = &mut residents.after;
    let motion = &mut residents.motion;
    let mut floor = Vec::new();
    let mut defeated = Vec::new();
    let mut bodies = Targets {
        socks: crate::play::health::Protection::equipped(bag, &effects.catalog, &effects.data)
            .wears_socks(),
        earshot,
        protected: room.has_live_boss(),
        drops: journey
            .drops
            .get_mut(&key)
            .map_or(&mut [], Vec::as_mut_slice),
        room,
        motion,
        units: &mut residents.creatures,
        guns: &mut residents.turrets,
        bosses: journey.bosses.get_mut(&key),
    };
    let mut out = Outcome {
        triggers: &mut journey.triggers,
        material_sounds: &mut journey.material_sounds,
        effects,
        sounds: frame.sounds,
        stats,
        defeated: &mut defeated,
        chain: &mut after.next,
        tails: &mut after.tails,
        floor: &mut floor,
    };
    resolve(&mut bodies, &mut out, &mut after.shots);
    if !defeated.is_empty() {
        let limit = journey.loot_limit();
        let difficulty = journey.difficulty_at(&journey.region.rooms[&key], key, &effects.data);
        let room = journey.region.rooms.get_mut(&key).unwrap();
        for (index, center) in defeated {
            if let Some(request) = loot::offscreen_loot(
                room,
                index,
                center,
                (difficulty, limit),
                &mut journey.book_drops,
                &mut effects.rolls,
                &effects.data,
                loot::Opener {
                    stats,
                    bag,
                    catalog: &effects.catalog,
                },
                &mut floor,
            ) {
                encounters::release(
                    room,
                    &journey.region.encounters,
                    &request,
                    &effects.data,
                    &mut effects.rolls,
                );
            }
        }
    }
    if !floor.is_empty() {
        journey.drops.entry(key).or_default().extend(floor);
    }
}

struct Targets<'a> {
    drops: &'a mut [Drop],
    socks: bool,
    protected: bool,
    earshot: Option<Earshot>,
    room: &'a mut Room,
    motion: &'a mut RoomMotion,
    units: &'a mut BTreeMap<usize, SleepingCreature>,
    guns: &'a mut BTreeMap<usize, SleepingTurret>,
    bosses: Option<&'a mut BTreeMap<usize, SleepingCreature>>,
}

struct Outcome<'a, 'w> {
    triggers: &'a mut BTreeSet<String>,
    material_sounds: &'a mut strike::MaterialSounds,
    sounds: &'a mut Vec<SpatialCue>,
    effects: &'a mut Effects<'w>,
    stats: &'a Vitals,
    defeated: &'a mut Vec<(usize, Vec2)>,
    chain: &'a mut Vec<Blast>,
    tails: &'a mut Vec<Tail>,
    floor: &'a mut Vec<Drop>,
}

impl Targets<'_> {
    fn commit_contacts(&mut self, impacts: &mut Vec<RemoteHit>, out: &mut Outcome) {
        for impact in impacts.drain(..) {
            match impact {
                RemoteHit::Signal(index) => {
                    let at = self.room.objects[index].center.into();
                    self.signal_device(index, at, None, out);
                }
                RemoteHit::Body(index, hit) => {
                    self.resolve_hit(index, Contact::Resident(hit), out);
                }
                RemoteHit::Environment(index, raw, kind) => {
                    let hit = Contact::Status {
                        raw,
                        kind,
                        origin: Periodic::Environment,
                    };
                    self.resolve_hit(index, hit, out);
                }
                RemoteHit::Wall(hit) => {
                    self.motion.hit_wall(self.room, &hit);
                }
            }
        }
    }
}

enum RemoteHit {
    Signal(usize),
    Body(usize, crate::creature::ResidentRound),
    Environment(usize, f32, u8),
    Wall(crate::breakable::WallHit),
}

#[derive(Clone, Copy)]
pub(crate) enum ResidentDevice {
    Switch(usize),
    Charge(usize, toss::TossId),
}

impl ParkedToss {
    // Both shot traces select a live casing. Resolve it in place before
    // the next fuse step can compact the projectile list.
    fn hit_round(&mut self, room: &Room, data: &PipData, kind: u8, damage: f32) -> bool {
        !room.unit_immunity(data, kind)
            && self
                .item
                .hit_charge(self.hp.as_mut().unwrap(), kind, || damage)
    }
}

impl ResidentDevice {
    pub(crate) fn passed(self) -> Passed {
        match self {
            Self::Switch(i) => Passed::Prop(i, 0),
            Self::Charge(_, id) => Passed::Body(toss::Body::Charge(id)),
        }
    }

    pub(crate) fn order(self) -> usize {
        match self {
            Self::Switch(i) => i,
            Self::Charge(..) => usize::MAX,
        }
    }
}

impl Journey {
    pub(crate) fn resident_devices(
        &self,
        key: RoomKey,
        faction: i32,
        kind: u8,
    ) -> impl Iterator<Item = (ResidentDevice, Rect)> + '_ {
        let props = self.region.rooms[&key]
            .objects
            .iter()
            .enumerate()
            .filter_map(move |(index, obj)| {
                if obj.absent_body() || !obj.impact?.accepts(obj, kind) {
                    return None;
                }
                Some((
                    ResidentDevice::Switch(index),
                    Rect::from_center_size(obj.center.into(), obj.size.into()),
                ))
            });
        let charges = self
            .rooms
            .get(&key)
            .filter(move |_| faction != toss::Body::CHARGE_FACTION)
            .into_iter()
            .flat_map(|cache| cache.motion.projectiles.iter().enumerate())
            .filter(|(_, p)| p.hp.as_ref().is_some_and(Health::alive))
            .map(|(i, p)| (ResidentDevice::Charge(i, p.item.id), p.item.bounds()));
        props.chain(charges)
    }

    pub(crate) fn hit_resident_device(
        &mut self,
        key: RoomKey,
        target: ResidentDevice,
        hit: crate::creature::ResidentRound,
        data: &PipData,
        penetration: Option<Penetration>,
    ) -> f32 {
        let Some(cache) = self.rooms.get_mut(&key) else {
            return 0.;
        };
        match target {
            ResidentDevice::Switch(i) => cache.motion.pending.push(Trigger::Use(i)),
            ResidentDevice::Charge(i, _) => {
                let charge = &mut cache.motion.projectiles[i];
                if !charge.hit_round(&self.region.rooms[&key], data, hit.kind, hit.damage) {
                    return 0.;
                }
                return penetration
                    .map_or(0., |pen| pen.charge_remainder(&charge.item, hit.damage));
            }
        }
        0.
    }

    pub(crate) fn resident_targets<'a>(
        &'a self,
        key: RoomKey,
        species: &'a CreatureData,
        eligible: impl Fn(usize, &Object) -> bool + 'a,
    ) -> impl Iterator<Item = (usize, Rect, Option<&'a Brain>, Option<&'a Turret>)> + 'a {
        let cache = self.rooms.get(&key);
        let room = &self.region.rooms[&key];
        let protected = room.has_live_boss();
        let living = room.objects.iter().enumerate().filter_map(move |(i, obj)| {
            if !obj.combat_target()
                || obj.hp <= 0.
                || !obj.mechanical_trap()
                    && (protected || obj.kind != Kind::Creature && !obj.is_turret())
                || !obj.spawns_entity()
                || obj.starts_dead()
                || !eligible(i, obj)
            {
                return None;
            }
            if let Some(unit) = cache.and_then(|c| c.creatures.get(&i)) {
                if !unit.exposed() {
                    return None;
                }
                let (center, size) = unit.stance(obj, &species.entries[&obj.id].stats);
                return Some((
                    i,
                    Rect::from_center_size(center, size),
                    Some(&unit.brain),
                    None,
                ));
            }
            let turret = cache.and_then(|c| c.turrets.get(&i));
            let center = turret.map_or(obj.center.into(), |t| t.position.0);
            Some((
                i,
                Rect::from_center_size(center, obj.size.into()),
                None,
                turret.map(|t| &t.mount),
            ))
        });
        // Unit.die removes the former allegiance. Use the body's current
        // pose, not the spawn point, and never add it to the AI's marks.
        let bodies = cache
            .into_iter()
            .flat_map(|c| &c.motion.corpses)
            .filter_map(move |(prop, unit, body)| {
                let obj = room.objects.get(prop.0)?;
                (!protected && obj.combat_target() && obj.hp <= 0. && body.intact())
                    .then(|| (prop.0, body.shot_bounds(unit.position.0), None, None))
            });
        living.chain(bodies)
    }

    pub(crate) fn resident_impact(
        &mut self,
        key: RoomKey,
        index: usize,
        mut round: crate::creature::ResidentRound,
        penetration: Option<Penetration>,
    ) -> f32 {
        let Some(cache) = self.rooms.get_mut(&key) else {
            return 0.;
        };
        let mut left = 0.;
        if let Some(pen) = penetration {
            let room = &self.region.rooms[&key];
            let obj = &room.objects[index];
            let unit = if obj.hp <= 0. {
                cache
                    .motion
                    .corpses
                    .iter_mut()
                    .find(|(prop, _, body)| prop.0 == index && body.intact())
                    .map(|(_, unit, _)| unit)
            } else if let Some(boss) = self.bosses.get_mut(&key).and_then(|b| b.get_mut(&index)) {
                Some(boss)
            } else {
                wake_resident(
                    room,
                    index,
                    pen.actors,
                    pen.stats.difficulty == 4,
                    &mut cache.creatures,
                    &mut cache.turrets,
                );
                cache.creatures.get_mut(&index)
            };
            let hp = unit.as_ref().map_or(obj.hp, |u| u.health.0);
            let mount = cache.turrets.get_mut(&index).map(|t| &mut t.mount);
            left = pen.through(
                room,
                (index, hp),
                unit.map(|u| &mut u.brain),
                mount,
                &mut round,
            );
            if round.wound.is_none() {
                return left;
            }
        }
        cache.after.impacts.push(RemoteHit::Body(index, round));
        left
    }

    pub(crate) fn resident_wall(&mut self, key: RoomKey, hit: crate::breakable::WallHit) {
        if let Some(cache) = self.rooms.get_mut(&key) {
            cache.after.impacts.push(RemoteHit::Wall(hit));
        }
    }

    pub(crate) fn resident_explosion(
        &mut self,
        key: RoomKey,
        at: Vec2,
        spec: &crate::creature::Secretion,
        splash: f32,
        faction: i32,
        effects: HitEffects,
    ) {
        if let Some(cache) = self.rooms.get_mut(&key) {
            let hit = burst::resident_blast(at, spec, splash, faction, effects);
            if let Some(tail) = hit.tail(spec.pulses) {
                cache.after.tails.push(tail);
            }
            cache.after.next.push(Blast::local(hit));
        }
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled creature projectiles"]
fn resident_gas_and_acid_keep_their_source_and_only_acid_residue_requires_ground() {
    let game = crate::content::test_game();
    let data: CreatureData = game.decode("creatures").unwrap();
    let room = crate::creature::tests::arena();
    let at = vec2(3.5, 1.5);
    let key = [1, 0, 0];
    for (id, model, acid) in [
        ("zombie3", "zombivenom", false),
        ("zombie6", "zombiacid", true),
        ("zombie8", "zombipink", false),
    ] {
        let species = &data.entries[id];
        let spec = species
            .projectiles
            .iter()
            .find(|p| p.model == model)
            .unwrap();
        let faction = species.stats.faction;
        let mut effects = HitEffects::secretion(spec, default());
        let shooter = crate::creature::Offender::Resident(7, 12);
        effects.resident_attacker = Some(shooter);
        let mut journey = Journey::default();
        journey.rooms.entry(key).or_default();
        journey.resident_explosion(key, at, spec, spec.splash, faction, effects);
        let after = &journey.rooms[&key].after;
        let ([onset], [tail]) = (after.next.as_slice(), after.tails.as_slice()) else {
            panic!("expected one onset and one pulse train for {model}");
        };
        assert_eq!(onset.hit.cloud(), !acid);
        assert!(tail.burst.cloud());
        assert_eq!(tail.burst.force, spec.destroy);
        assert_eq!(tail.burst.strength(&room, at, Vec2::ONE, false) == 0., acid);
        assert_eq!(tail.burst.strength(&room, at, Vec2::ONE, true), 1.);
        let residue = tail.burst.hit_effects();
        assert!(residue.periodic == Some(Periodic::CreatureCloud(faction)));
        assert_eq!(residue.resident_attacker, Some(shooter));
        assert!(!residue.credits_player());
    }
}

enum Contact<'a> {
    Resident(crate::creature::ResidentRound),
    Hazard {
        raw: f32,
        kind: u8,
    },
    Status {
        raw: f32,
        kind: u8,
        origin: Periodic,
    },
    Wall(WallContact),
    Burst {
        hit: Burst,
        exposure: burst::Exposure,
        entrance: Option<Pursuit>,
    },
    Box {
        raw: f32,
        impulse: Vec2,
        player: bool,
    },
    Shot(&'a mut ranged::IncomingShot),
}

impl Blast {
    fn local(hit: Burst) -> Self {
        Self::from_shot(hit, None)
    }

    fn from_shot(hit: Burst, entrance: Option<Pursuit>) -> Self {
        Self { hit, entrance }
    }
}

#[cfg(test)]
pub(super) fn arena_schedule(world: &mut World, journey: Journey) -> Schedule {
    world.insert_resource(journey);
    world.insert_resource(crate::creature::tests::arena());
    test_schedule(world)
}

#[cfg(test)]
pub(super) fn test_schedule(world: &mut World) -> Schedule {
    world.init_resource::<Messages<Cue>>();
    world.init_resource::<Messages<ItemTaken>>();
    world.init_resource::<Messages<CameraImpulse>>();
    world.init_resource::<Messages<SpatialCue>>();
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_secs(1) / crate::SIMULATION_HZ);
    let mut schedule = Schedule::default();
    schedule.add_systems(step.run_if(active));
    schedule
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled workshop and turret profiles"]
fn the_first_piercing_hit_in_an_unvisited_room_wears_turret_armor_once() {
    let (mut world, ..) = strike::mortal_target();
    let lands: BTreeMap<String, Vec<u8>> = crate::content::test_game().decode("lands").unwrap();
    let workshop: Region = postcard::from_bytes(&lands["workshop"]).unwrap();
    let mut gun = workshop
        .rooms
        .values()
        .flat_map(|r| &r.objects)
        .find(|o| o.id == "turret3")
        .unwrap()
        .clone();
    gun.enabled = true;
    gun.center = [3.5, 2.];
    gun.actor.as_mut().unwrap().facing = 1;
    let mut room = crate::creature::tests::arena();
    let actors = world.resource::<CreatureData>();
    let spec = &actors.turrets[&gun.id];
    let hp = gun.hp;
    let mut mounted = Turret::mounted(&gun, spec, &room.name, hp);
    let front = mounted.defend(spec, 100., 0, Vec2::NEG_X, 1., 0.);
    let armor = mounted.armor_health(spec);
    room.objects.push(gun);
    let key = [-1, 0, 0];
    let mut journey = Journey::default();
    journey.region.rooms.insert(key, room);
    journey.accept_round(key);
    let round = crate::creature::ResidentRound {
        wound: None,
        damage: 100.,
        kind: 0,
        direction: Vec2::NEG_X,
        knock: 0.,
        effects: HitEffects::plain().rival(),
    };
    let pen = Penetration {
        power: round.damage,
        pierce: 1.,
        stats: &Vitals::new(default()),
        data: world.resource(),
        catalog: world.resource(),
        actors,
    };
    let left = journey.resident_impact(key, 0, round, Some(pen));
    assert_eq!(left, round.damage - front.armor);
    world.insert_resource(journey);
    test_schedule(&mut world).run(&mut world);
    let journey = world.resource::<Journey>();
    let gun = &journey.region.rooms[&key].objects[0];
    let spec = &world.resource::<CreatureData>().turrets[&gun.id];
    let mount = &journey.rooms[&key].turrets[&0].mount;
    assert_eq!(mount.armor_health(spec), armor);
    assert_eq!(gun.hp, hp - front.amount);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled sensor and turret profiles"]
fn a_scheduled_beam_rearms_on_exit_and_alerts_only_powered_mounts() {
    let (mut world, _, _, _) = adjoining_rooms();
    let region: Region = crate::content::test_game().decode("region").unwrap();
    let key = [-1, 0, 0];
    let mut room = crate::creature::tests::arena();
    let mut beam = region.encounters["triglaser"].clone();
    beam.center = [3.5, 1. + beam.size[1] * 0.5];
    room.tiles[3 * 8 + 3].solid = true;
    room.objects.push(beam);
    room.prepare_fixed_placements(key, &region.encounters);
    let mut offline = room.objects[1].clone();
    offline.power_down_turret();
    offline.center[0] += 1.;
    room.objects.push(offline);
    let mut ally = region.encounters["turret0"].clone();
    ally.actor.as_mut().unwrap().ai = "ally".into();
    ally.center = [3.5, 1. + 25. / TILE];
    room.objects.push(ally);
    let mut journey = Journey::default();
    journey.region.rooms.insert(key, room);
    journey.wake_room(key);
    world.insert_resource(journey);
    let mut schedule = test_schedule(&mut world);
    let sample = (crate::SIMULATION_HZ as f32 * 5. / REFERENCE_HZ).ceil() as usize;
    for _ in 0..sample - 1 {
        schedule.run(&mut world);
    }
    let state = |world: &World| {
        let journey = world.resource::<Journey>();
        let objects = &journey.region.rooms[&key].objects;
        let guns = &journey.rooms[&key].turrets;
        let hidden = |i: usize| guns[&i].mount.retracted(&objects[i]);
        (objects[0].interactive, hidden(1), hidden(2))
    };
    assert_eq!(state(&world), (true, true, true));
    world.resource_mut::<Journey>().schedule.sleep(key);
    for _ in 0..sample {
        schedule.run(&mut world);
    }
    assert_eq!(state(&world), (true, true, true));
    world.resource_mut::<Journey>().wake_room(key);
    schedule.run(&mut world);
    assert_eq!(state(&world), (false, false, true));
    let mut journey = world.resource_mut::<Journey>();
    let cache = journey.rooms.get_mut(&key).unwrap();
    cache.turrets.get_mut(&3).unwrap().position.0.x += 2.;
    for _ in 0..sample {
        schedule.run(&mut world);
    }
    assert!(state(&world).0);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled headquarters and weapon profiles"]
fn scheduled_racks_pause_between_rounds_and_linked_charges_fire_once() {
    let (mut world, _, _, _) = strike::mortal_target();
    let lands: BTreeMap<String, Vec<u8>> = crate::content::test_game().decode("lands").unwrap();
    let mut region: Region = postcard::from_bytes(&lands["hql"]).unwrap();
    let mut room = region.rooms.remove(&[3, 0, 0]).unwrap();
    let mut journey = Journey::default();
    let key = [-1, 0, 0];
    let mut targets = Vec::new();
    for (i, obj) in room.objects.iter_mut().enumerate() {
        // Keep authored indices: the demolition also reaches a door.
        if obj.kind == Kind::Creature {
            obj.enabled = false;
        }
        if obj.id == "trigplate" || obj.id == "trigridge" {
            targets.push(RemoteHit::Environment(i, 1000., 0));
        }
        if obj.id == "damshot" {
            let actor = obj.actor.as_mut().unwrap();
            actor.equipped = Some(
                actor
                    .gear
                    .iter()
                    .find(|g| g.item.id == "assr")
                    .unwrap()
                    .item
                    .clone(),
            );
        }
    }
    assert_eq!(targets.len(), 3);
    journey.region.encounters = region.encounters;
    journey.region.rooms.insert(key, room);
    journey.wake_room(key).1.after.impacts = targets;
    let mut schedule = arena_schedule(&mut world, journey);
    schedule.run(&mut world);
    let cache = |world: &World| {
        let journey = world.resource::<Journey>();
        let obj = &journey.region.rooms[&key].objects;
        let gun = obj.iter().find(|o| o.id == "damshot").unwrap();
        let remaining: usize = obj
            .iter()
            .filter(|o| o.id == "damgren")
            .map(|o| o.contents.len())
            .sum();
        (gun.device.as_ref().unwrap().fired, remaining)
    };
    assert_eq!(world.resource::<Journey>().rooms[&key].after.next.len(), 2);
    assert_eq!(cache(&world), (0, 6));
    schedule.run(&mut world);
    assert_eq!(cache(&world), (1, 4));
    world.resource_mut::<Journey>().schedule.sleep(key);
    for _ in 0..crate::SIMULATION_HZ {
        schedule.run(&mut world);
    }
    assert_eq!(cache(&world), (1, 4));
    world.resource_mut::<Journey>().wake_room(key);
    schedule.run(&mut world);
    assert_eq!(cache(&world), (1, 4));
    for _ in 0..crate::SIMULATION_HZ * 2 {
        schedule.run(&mut world);
    }
    assert_eq!(cache(&world), (6, 0));
    let journey = world.resource::<Journey>();
    let room = &journey.region.rooms[&key];
    assert!(
        journey.rooms[&key].motion.pending.iter().all(
            |event| !matches!(event, Trigger::Destroy(i) if room.objects[*i].terrain.is_some())
        )
    );
    assert!(
        world
            .resource::<Messages<crate::pulse::PulseFx>>()
            .is_empty()
    );
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled mount and terrain profiles"]
fn suspended_devices_lose_their_ceiling_then_the_floor_beneath_them() {
    for (id, half) in [("msp", 15. / TILE), ("transmitter", 10. / TILE)] {
        let (mut world, _, _, _) = strike::mortal_target();
        let mut room = crate::creature::tests::arena();
        let ceiling = 4 * 8 + 3;
        let floor = 8 + 3;
        room.tiles[ceiling].solid = true;
        room.tiles[floor].solid = true;
        // An immersed mount has no velocity, but the water is not a support.
        room.tiles[3 * 8 + 3].water = id == "msp";
        let mut obj = world.resource::<Room>().objects[0].clone();
        obj.id = id.into();
        obj.enabled = true;
        obj.size = [30. / TILE, half * 2.];
        obj.center = [3.5, 3. + half + 1. / TILE];
        let device = SleepingCreature::new(&room, &obj, world.resource::<CreatureData>(), false);
        if id == "transmitter" {
            assert!(!device.resistance.available_for_lift());
        }
        let start = device.position.0.y;
        let key = [-1, 0, 0];
        room.objects.push(obj);
        let mut old = ResidentsAtRest::default();
        old.creatures.insert(0, device);
        let mut journey = Journey::default();
        journey.rooms.insert(key, old);
        journey.region.rooms.insert(key, room);
        journey.schedule.touch(key);
        let mut schedule = arena_schedule(&mut world, journey);
        let height = |world: &World| {
            world.resource::<Journey>().rooms[&key].creatures[&0]
                .position
                .0
                .y
        };
        for _ in 0..10 {
            schedule.run(&mut world);
        }
        assert_eq!(height(&world), start);
        for (support, landing) in [(ceiling, 2.), (floor, 1.)] {
            world
                .resource_mut::<Journey>()
                .region
                .rooms
                .get_mut(&key)
                .unwrap()
                .open_breach(support);
            for _ in 0..crate::SIMULATION_HZ {
                schedule.run(&mut world);
            }
            assert_eq!(height(&world), landing + half, "{id}");
        }
        assert!(
            world.resource::<Journey>().rooms[&key].creatures[&0]
                .resistance
                .available_for_lift()
        );
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled mines and shot profiles"]
fn missed_shot_brings_a_listener_to_the_exit_without_spotting_the_player() {
    let (mut world, _, _, _) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    let mut listener = world.resource::<Room>().objects[0].clone();
    listener.center = [4.5, 1.5];
    listener.size = [1., 1.];
    listener.hp = 50.;
    listener.enabled = true;
    let mut guard = listener.clone();
    guard.actor.as_mut().unwrap().player_guard = true;
    let actors = world.resource::<CreatureData>();
    let noise = 5. * TILE / actors.entries[&listener.id].stats.hearing;
    room.objects = vec![listener, guard];
    let key = [-1, 0, 0];
    let mut journey = Journey::default();
    journey.at = [0; 3];
    journey.region.rooms.insert(key, room);
    let route = Pursuit::through([0; 3], vec2(7.99, 1.5));
    let mut schedule = arena_schedule(&mut world, journey);
    // Three and a half tiles away, between the easy and normal hearing ranges.
    let mut player = world.query::<&mut Vitals>();
    for (difficulty, audible) in [(1, false), (2, true)] {
        player.single_mut(&mut world).unwrap().difficulty = difficulty;
        let mut j = world.resource_mut::<Journey>();
        j.wake_room(key).1.after.report_shot(route, noise);
        schedule.run(&mut world);
        let j = world.resource::<Journey>();
        let cache = &j.rooms[&key];
        assert!(cache.after.reports.is_empty());
        assert!(cache.creatures[&1].brain.following().is_none());
        let heard = &cache.creatures[&0];
        assert_eq!(heard.brain.following().is_some(), audible);
        assert_eq!(heard.health.0, 50.);
        assert!(!j.in_battle());
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature tables"]
fn exposure_reaches_its_next_tick_across_a_live_to_scheduled_crossing() {
    use bevy::ecs::system::RunSystemOnce;

    let (mut world, _, target, _) = strike::mortal_target();
    world.despawn(target);
    let mut obj = world.resource::<Room>().objects[0].clone();
    obj.id = "raider1".into();
    obj.enabled = true;
    obj.hp = 100.;
    obj.center = [3.5, 1.5];
    obj.size = [1., 1.];
    let mut room = crate::creature::tests::arena();
    room.radiation.air = REFERENCE_HZ;
    let mut unit = SleepingCreature::new(&room, &obj, world.resource::<CreatureData>(), false);
    let mut field = health::ExposureField::default();
    field.refresh(&room, std::iter::empty());
    let at = unit.position.0;
    let subject = unit.exposure.as_mut().unwrap();
    for _ in 0..15 {
        subject.expose(
            &room,
            &field,
            (at, Vec2::ONE),
            (100., 100.),
            |_, _| unreachable!(),
        );
    }
    let to = [-1, 0, 0];
    world
        .resource_mut::<Journey>()
        .region
        .rooms
        .insert(to, room.clone());
    room.objects.push(obj);
    world.insert_resource(room);
    unit.spawn(&mut world.commands(), Prop(0));
    world.flush();
    let entity = world
        .query_filtered::<Entity, With<health::Susceptible>>()
        .single(&world)
        .unwrap();
    depart_creature(
        &mut world.commands(),
        crate::creature::Departing {
            entity,
            to,
            center: at,
            corpse: false,
        },
    );
    world.flush();
    world.run_system_once(transfer::creatures).unwrap();
    let mut schedule = test_schedule(&mut world);
    // Neither side reached the 31-frame dose interval on its own.
    for _ in 0..crate::SIMULATION_HZ * 3 / 5 {
        schedule.run(&mut world);
    }
    let journey = world.resource::<Journey>();
    assert_eq!(journey.rooms[&to].creatures[&0].health.0, 70.);
    assert!(!journey.in_battle());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature tables"]
fn offscreen_slime_provokes_a_neutral_animal_on_the_first_acid_loss() {
    let (mut world, ..) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    let mut animal = world.resource::<Room>().objects[0].clone();
    animal.enabled = true;
    animal.center = [3.5, 1.5];
    animal.size = [1., 1.];
    animal.hp = 100.;
    // Armor absorbs the splash. Only its lingering wound can start a fight.
    let mut data = world.resource_mut::<CreatureData>();
    data.entries.get_mut(&animal.id).unwrap().stats.skin = 100.;
    let mut slime = animal.clone();
    slime.id = "slime".into();
    let source = slime.offender(1);
    room.objects = vec![animal, slime];
    let key = [-1, 0, 0];
    let mut journey = Journey::default();
    journey.region.rooms.insert(key, room);
    journey.wake_room(key);
    let mut schedule = arena_schedule(&mut world, journey);
    for _ in 0..crate::SIMULATION_HZ * 2 {
        schedule.run(&mut world);
        let journey = world.resource::<Journey>();
        let animal = &journey.rooms[&key].creatures[&0];
        assert!(!journey.in_battle() && !animal.brain.hostility.player());
        let injured = animal.health.0 < 100.;
        assert_eq!(animal.brain.hostility.hostile_to(source), injured);
        if injured {
            return;
        }
    }
    panic!("slime never damaged the animal");
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled creature tables"]
fn a_remote_hit_provokes_witnesses_but_only_survivors_relay_the_attacker() {
    let (mut world, ..) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    room.region = "random_plant".into();
    let mut rat = world.resource::<Room>().objects[0].clone();
    rat.enabled = true;
    rat.hp = 1.;
    rat.size = [1., 1.];
    let mut data = world.resource_mut::<CreatureData>();
    let stats = &mut data.entries.get_mut(&rat.id).unwrap().stats;
    stats.overlook = true;
    stats.vision = 1.;
    stats.hearing = 1.;
    for x in [3.5, 5.5, 1.5] {
        rat.center = [x, 1.5];
        room.objects.push(rat.clone());
    }
    for row in room.tiles.chunks_exact_mut(room.columns as usize) {
        row[2].solid = true;
        row[2].opacity = 1.;
    }
    let key = [-1, 0, 0];
    let nearby = [-2, 0, 0];
    let mut journey = Journey::default();
    journey.region.rooms.insert(key, room.clone());
    room.objects[0].hp = 500.;
    let actor = room.objects[0].actor.as_mut().unwrap();
    actor.spawn_hp = Some(500.);
    actor.alarm = "first_sighting".into();
    journey.region.rooms.insert(nearby, room);
    let mut hit = traps::explosion(vec2(3.5, 1.5), 1., 100., 0., Periodic::Discharge);
    hit.effects = HitEffects::plain();
    for at in [key, nearby] {
        journey.wake_room(at).1.after.next.push(Blast::local(hit));
    }
    let mut schedule = arena_schedule(&mut world, journey);
    for _ in 0..6 {
        schedule.run(&mut world);
    }
    let journey = world.resource::<Journey>();
    let residents = &journey.rooms[&key].creatures;
    assert!(!residents.contains_key(&0));
    assert!(residents[&1].brain.hostility.player());
    assert!(!residents[&2].brain.hostility.player());
    assert!(!residents[&1].brain.tracks_player() && !journey.in_battle());
    let survivors = &journey.rooms[&nearby].creatures;
    assert!(journey.triggers.contains("first_sighting"));
    assert!(survivors[&0].brain.hostility.player());
    assert!(survivors[&2].brain.hostility.player());
    assert!(!survivors[&2].brain.tracks_player());
}

#[cfg(all(test, feature = "client"))]
pub(super) fn gunfire_world(journey: Journey) -> (App, Entity, f32) {
    use crate::creature::{CreaturePlugin, CreatureStep, tests::arena};
    let pack = crate::content::test_game();
    let (catalog, pip) = pack.test_inventory();
    let mut app = App::new();
    app.add_plugins(PlayPlugin)
        .add_schedule(Schedule::new(FixedPostUpdate))
        .add_plugins(CreaturePlugin)
        .init_resource::<Controls>()
        .init_resource::<Time<Fixed>>()
        .add_systems(FixedPostUpdate, step.after(CreatureStep));
    let world = app.world_mut();
    let vitals = Vitals::new(pip.physiology);
    let hp = vitals.health;
    let avatar = world
        .spawn((Player::new(vec2(3., 1.)), vitals, Inventory::default()))
        .id();
    world.insert_resource(arena());
    world.insert_resource(pip);
    world.insert_resource(pack.decode::<CreatureData>("creatures").unwrap());
    world.insert_resource(catalog);
    world.insert_resource(pack.decode::<crate::pulse::PulseData>("pulse").unwrap());
    world.insert_resource(journey);
    world.run_schedule(FixedPreUpdate);
    world
        .resource_mut::<Time<Fixed>>()
        .advance_by(std::time::Duration::from_secs(1) / crate::SIMULATION_HZ);
    (app, avatar, hp)
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires staged actor, weapon and muzzle data"]
fn scheduled_gunfire_is_audible_and_hits_only_the_local_target() {
    use crate::creature::tests::arena;
    let pack = crate::content::test_game();
    let region: Region = pack.decode("region").unwrap();
    let mut room = arena();
    room.region = "random_plant".into();
    let mut rat = region.encounters["molerat"].clone();
    rat.enabled = true;
    rat.hp = 1.;
    rat.size = [2., 2.];
    rat.center = [5.5, 2.];
    let mut shooter = rat.clone();
    rat.actor.as_mut().unwrap().no_agro = true;
    shooter.id = "raider1".into();
    shooter.hp = 100.;
    shooter.size = [1., 2.];
    shooter.center = [1.5, 2.];
    shooter.summoned = true;
    let actor = shooter.actor.as_mut().unwrap();
    actor.facing = 1;
    actor.equipped = Some(crate::room::LootSpec {
        origin: Default::default(),
        kind: GoodKind::Weapon,
        id: "rail".into(),
        variant: 0,
        quantity: crate::room::Quantity::Pristine,
        fall_sound: String::new(),
        size: [1., 1.],
    });
    room.objects = vec![shooter, rat];
    let key = [-1, 0, 0];
    let mut journey = Journey::default();
    journey.region.rooms.insert(key, room);
    let mut fade = Emergence::default();
    fade.finished(0.5);
    journey
        .rooms
        .entry(key)
        .or_default()
        .arrivals
        .insert(0, fade.for_return());
    let (mut app, avatar, hp) = gunfire_world(journey);
    let world = app.world_mut();
    // The half-second still due at departure elapses only while scheduled.
    for _ in 0..crate::SIMULATION_HZ {
        world.run_schedule(FixedPostUpdate);
    }
    world.resource_mut::<Journey>().wake_room(key);
    for _ in 1..crate::SIMULATION_HZ / 2 {
        world.run_schedule(FixedPostUpdate);
    }
    assert!(!world.resource::<Journey>().rooms[&key].arrivals.is_empty());
    assert!(world.resource::<Messages<SpatialCue>>().is_empty());
    world.run_schedule(FixedPostUpdate);
    assert!(world.resource::<Journey>().rooms[&key].arrivals.is_empty());
    for _ in 0..crate::SIMULATION_HZ * 8 {
        world.run_schedule(FixedPostUpdate);
        if world.resource::<Journey>().region.rooms[&key].objects[1].hp == 0. {
            break;
        }
    }
    let journey = world.resource::<Journey>();
    assert_eq!(journey.region.rooms[&key].objects[1].hp, 0.);
    assert!(!journey.in_battle());
    assert_eq!(world.get::<Vitals>(avatar).unwrap().health, hp);
    assert!(
        world
            .resource::<Messages<SpatialCue>>()
            .iter_current_update_messages()
            .any(|SpatialCue(Cue(_, gain), at)| at.x < 0. && (0.0..1.0).contains(gain))
    );
    assert!(
        world
            .resource::<Messages<crate::pulse::PulseFx>>()
            .is_empty()
    );
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled creature and expedition tables"]
fn broken_security_fires_once_in_the_room_of_the_breach() {
    let (mut world, _, target, _) = strike::mortal_target();
    world.despawn(target);
    let mut gate = world.resource::<Room>().objects[0].clone();
    gate.kind = Kind::Door;
    gate.actor = None;
    gate.enabled = true;
    gate.center = [2.5, 2.];
    gate.size = [1., 2.];
    gate.hp = 60.;
    gate.threshold = 10.;
    let mut alarm = crate::room::Trap::mine(5);
    alarm.alarm = true;
    gate.trap = Some(alarm);
    let mut safe = gate.clone();
    safe.kind = Kind::Container;
    safe.sticky_target = true;
    safe.center = [5.5, 2.];
    let mut charge = crate::room::Trap::mine(2);
    charge.damage = 100.;
    safe.trap = Some(charge);
    let mut room = crate::creature::tests::arena();
    room.region = "random_plant".into();
    room.objects = vec![gate, safe];
    // The middle pod was shut down by hand before the alarm.
    for (i, opened) in [false, true, false].into_iter().enumerate() {
        let mut cell = room.objects[1].clone();
        cell.code = format!("cell{i}");
        cell.all_action = "robocell".into();
        cell.center = [1. + i as f32, 2.];
        cell.trap = None;
        cell.opened = opened;
        room.objects.push(cell);
    }
    room.set_door(0, false);
    let key = [-1, 0, 0];
    let mut journey = Journey::default();
    journey.region.encounters = crate::content::LIBRARIES["random_plant"].encounters.clone();
    journey.region.rooms.insert(key, room);
    let (_, cache) = journey.wake_room(key);
    let mut blast = traps::explosion(vec2(5.5, 2.), 1., 0., 100., Periodic::Discharge);
    blast.attached = Some(1);
    cache.after.next.push(Blast::local(blast));
    // The last shots have hit the door when the room's lease expires.
    // A queued blast in the same room has not yet hit the safe.
    for _ in 0..20 * crate::SIMULATION_HZ {
        journey.schedule.begin(journey.at);
    }
    for y in 1..=2 {
        journey.resident_wall(
            key,
            crate::breakable::WallHit {
                cell: ivec2(2, y),
                damage: 60.,
                point: None,
                impulse: Vec2::ZERO,
                decal: 0,
                audible: false,
            },
        );
    }
    let mut schedule = arena_schedule(&mut world, journey);
    schedule.run(&mut world);
    {
        let mut journey = world.resource_mut::<Journey>();
        assert!(!journey.simulating(key));
        let objects = &journey.region.rooms[&key].objects;
        assert!(objects[0].broken && !objects[1].broken);
        assert_eq!(journey.rooms[&key].after.bells.len(), 1);
        assert_eq!(
            journey.rooms[&key]
                .arrivals
                .keys()
                .map(|&i| objects[i].code.as_str())
                .collect::<Vec<_>>(),
            ["cell0/robobrain", "cell2/robobrain"]
        );
        journey.wake_room(key);
    }
    schedule.run(&mut world);
    let journey = world.resource::<Journey>();
    let after = &journey.rooms[&key].after;
    assert!(after.alert.active() && !journey.alert.active());
    assert!(!journey.rooms.contains_key(&journey.at));
    assert_eq!(after.bells.len(), 1);
    assert_eq!(after.next.len(), 1);
    assert_eq!(after.next[0].hit.damage, 100.);
    assert!(
        journey.region.rooms[&key].objects[..2]
            .iter()
            .all(|o| o.broken && o.active_trap().is_none())
    );
    schedule.run(&mut world);
    let after = &world.resource::<Journey>().rooms[&key].after;
    assert!(after.next.is_empty());
    assert_eq!(after.bells.len(), 1);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires compiled creature and explosive data"]
fn late_blast_stays_in_its_room_and_runs_once_on_either_side_of_a_return() {
    use bevy::ecs::system::RunSystemOnce;
    for immediate in [false, true] {
        let (mut world, avatar, _, east) = adjoining_rooms();
        world.init_resource::<crate::breakable::WallChanges>();
        world.init_resource::<Messages<TrapEffect>>();
        world.init_resource::<Messages<ItemTaken>>();
        world.init_resource::<Messages<CameraImpulse>>();
        world
            .resource_mut::<Time<Fixed>>()
            .advance_by(std::time::Duration::from_secs(1) / crate::SIMULATION_HZ);
        let cell = 2 * 8 + 3;
        world.resource_mut::<Room>().tiles[cell] = crate::room::Tile {
            solid: true,
            hp: 100.,
            threshold: 1.,
            ..default()
        };
        let blast = traps::explosion(vec2(3.5, 2.5), 0.9, 1., 20., Periodic::Discharge);
        // The first blast was resolved. Only the second, emitted by a
        // later trap or device, belongs to the departure queue.
        world.write_message(blast);
        world.run_system_once(burst::resolve).unwrap();
        assert_eq!(world.resource::<Room>().tiles[cell].hp, 80.);
        assert!(world.resource::<Messages<Burst>>().is_empty());
        world.write_message(blast);
        let mut actor = Player::new(vec2(7., 1.));
        actor.outward = Vec2::X;
        world.entity_mut(avatar).insert(actor);
        world.run_system_once(cross).unwrap();
        assert_eq!(world.resource::<Journey>().at, east);
        assert!(world.resource::<Messages<Burst>>().is_empty());
        assert_eq!(
            world.resource::<Journey>().rooms[&[0; 3]].after.next.len(),
            1
        );
        if !immediate {
            let hp = world.get::<Vitals>(avatar).unwrap().health;
            world.run_system_once(step).unwrap();
            assert_eq!(world.get::<Vitals>(avatar).unwrap().health, hp);
            assert!(world.resource::<Messages<Burst>>().is_empty());
        }
        let mut back = Player::new(vec2(1., 1.));
        back.outward = Vec2::NEG_X;
        world.entity_mut(avatar).insert(back);
        world.run_system_once(cross).unwrap();
        assert_eq!(world.resource::<Journey>().at, [0; 3]);
        assert_eq!(
            world.resource::<Messages<Burst>>().len(),
            usize::from(immediate)
        );
        world.run_system_once(burst::resolve).unwrap();
        assert_eq!(world.resource::<Room>().tiles[cell].hp, 60.);
        assert!(world.resource::<Messages<Burst>>().is_empty());
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled turret and explosive data"]
fn offscreen_player_mines_trigger_on_hostile_but_not_reprogrammed_turrets() {
    let (mut world, avatar, _, _) = adjoining_rooms();
    let tutorial: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let gun = tutorial
        .rooms
        .values()
        .flat_map(|r| &r.objects)
        .find(|o| o.is_turret() && o.id == "turret0")
        .unwrap();
    let spec = &world.resource::<PipData>().toss["mine"];
    let at = vec2(3.5, 1.5);
    let mine = toss::Toss::new(
        world
            .resource::<Catalog>()
            .find(GoodKind::Weapon, &spec.id, 0)
            .unwrap(),
        spec,
        world.get::<Vitals>(avatar).unwrap(),
        &strike::WeaponStats::support(1.),
        at,
        at,
        false,
    );
    let mut journey = Journey::default();
    for x in [-1, 1] {
        let mut room = crate::creature::tests::arena();
        let mut gun = gun.clone();
        gun.center = [4.5, 2.];
        if x == 1 {
            gun.actor.as_mut().unwrap().ai = "ally".into();
        }
        room.objects.push(gun);
        let key = [x, 0, 0];
        journey.region.rooms.insert(key, room);
        let (_, cache) = journey.wake_room(key);
        cache
            .motion
            .add_projectile(mine.clone(), Some(Health(10.)), None);
    }
    world.insert_resource(journey);
    let mut schedule = test_schedule(&mut world);
    for _ in 0..4 * crate::SIMULATION_HZ {
        schedule.run(&mut world);
    }
    let rooms = &world.resource::<Journey>().rooms;
    assert!(rooms[&[-1, 0, 0]].motion.projectiles.is_empty());
    assert_eq!(rooms[&[1, 0, 0]].motion.projectiles.len(), 1);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled throw and inventory tables"]
fn falling_charges_remain_targets_and_attached_c4_joins_them_offscreen() {
    let (mut world, avatar, _, upper) = adjoining_rooms();
    let lower = [upper[0], upper[1] + 1, upper[2]];
    let mut journey = Journey::default();
    let mut source = crate::creature::tests::arena();
    source.tiles[6] = default();
    journey.region.rooms.insert(upper, source);
    journey
        .region
        .rooms
        .insert(lower, crate::creature::tests::arena());
    let (_, cache) = journey.wake_room(upper);
    let catalog = world.resource::<Catalog>();
    let data = world.resource::<PipData>();
    for (id, at) in [
        ("mine", vec2(1.5, 1.5)),
        ("mine", vec2(1.5, 2.8)),
        ("x37", vec2(4.5, 1.5)),
        ("exc4", vec2(6.5, 1.5)),
    ] {
        let mut item = toss::Toss::new(
            catalog.find(GoodKind::Weapon, id, 0).unwrap(),
            &data.toss[id],
            world.get::<Vitals>(avatar).unwrap(),
            &strike::WeaponStats::support(1.),
            at,
            at,
            false,
        );
        if id == "x37" {
            item.trigger();
        }
        let health = item.placed().then_some(Health(3.));
        cache.motion.add_projectile(item, health, None);
    }
    world.insert_resource(journey);
    let mut schedule = test_schedule(&mut world);
    for _ in 0..crate::SIMULATION_HZ / 2 {
        schedule.run(&mut world);
    }
    // Remove the terrain under already settled mines. C4 is sticky, so it
    // starts above an open shaft instead.
    {
        let mut journey = world.resource_mut::<Journey>();
        let charges = &journey.rooms[&upper].motion.projectiles;
        assert_eq!(charges.len(), 3);
        assert!(charges[1].item.foot().y > charges[0].item.foot().y);
        let source = journey.region.rooms.get_mut(&upper).unwrap();
        for tile in &mut source.tiles[..6] {
            tile.solid = false;
            tile.broken = true;
        }
    }
    for _ in 0..crate::SIMULATION_HZ {
        schedule.run(&mut world);
    }
    let journey = world.resource::<Journey>();
    assert!(journey.rooms[&upper].motion.projectiles.is_empty());
    let landed = &journey.rooms[&lower].motion.projectiles;
    assert_eq!(landed.len(), 4);
    let mut stack = landed.iter().filter(|p| p.item.center().x < 2.);
    let bottom = stack.next().unwrap().item.foot().y;
    let top = stack.next().unwrap().item.foot().y;
    assert!(top > bottom);
    for p in landed {
        let hp = p.hp.expect("each casing can be shot after landing");
        let armed = p.item.mechanism(Some(&hp)).is_none();
        let name = &world.resource::<Catalog>().get(p.item.gear).name;
        assert_eq!(armed, name.as_ref() == "x37");
        assert_eq!(hp.0, if p.item.placed() { 3. } else { 10. });
    }
    assert_eq!(journey.resident_devices(lower, 100, 1).count(), 0);
    assert_eq!(journey.resident_devices(lower, 2, 1).count(), 4);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled explosive data"]
fn return_before_the_next_fuse_tick_releases_only_the_destroyed_charge() {
    let (mut world, avatar, _, _) = adjoining_rooms();
    let data = world.resource::<PipData>();
    let catalog = world.resource::<Catalog>();
    let spec = &data.toss["x37"];
    let at = vec2(3.5, 2.);
    let mine = toss::Toss::new(
        catalog.find(GoodKind::Weapon, &spec.id, 0).unwrap(),
        spec,
        world.get::<Vitals>(avatar).unwrap(),
        &strike::WeaponStats::support(1.),
        at,
        at,
        false,
    );
    let mut motion = RoomMotion::default();
    for hp in [0., 1.] {
        motion.add_projectile(mine.for_departure().unwrap(), Some(Health(hp)), None);
    }
    let mut window = Window::default();
    window.finish_charges(&mut motion, data, catalog);
    window.finish_charges(&mut motion, data, catalog);
    assert_eq!(motion.projectiles.len(), 1);
    assert!(motion.projectiles[0].hp.unwrap().alive());
    assert_eq!(window.next.len(), 1);
    window.resume(&mut world.commands());
    window.resume(&mut world.commands());
    world.flush();
    assert_eq!(world.resource::<Messages<Burst>>().len(), 1);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled grenade and creature tables"]
fn a_grenade_left_in_the_departure_room_hits_residents_and_switches_once() {
    let (mut world, _, _, _) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    room.region = "random_plant".into();
    let mut enemy = world.resource::<Room>().objects[0].clone();
    let center = vec2(3.5, 1.5);
    enemy.enabled = true;
    enemy.center = center.into();
    enemy.hp = 1.;
    let stats = world.query::<&Vitals>().single(&world).unwrap();
    let frag = &world.resource::<PipData>().toss["grenade"];
    let ticks = frag.ticks;
    let gear = world
        .resource::<Catalog>()
        .find(GoodKind::Weapon, &frag.id, 0)
        .unwrap();
    let grenade = toss::Toss::new(
        gear,
        frag,
        stats,
        &strike::WeaponStats::support(1.),
        center,
        center,
        false,
    );
    let mut switch = enemy.clone();
    switch.kind = Kind::Button;
    switch.actor = None;
    switch.hp = 0.;
    switch.impact = Some(crate::room::ImpactSwitch {
        damage_type: Some(frag.kind),
    });
    room.objects = vec![enemy, switch];
    let key = [-1, 0, 0];
    let mut journey = Journey::default();
    journey.region.rooms.insert(key, room);
    let (_, cache) = journey.wake_room(key);
    cache
        .motion
        .add_projectile(grenade.for_departure().unwrap(), None, None);
    let mut schedule = arena_schedule(&mut world, journey);
    for _ in 0..u32::from(ticks) * crate::SIMULATION_HZ / REFERENCE_HZ as u32 {
        schedule.run(&mut world);
    }
    let journey = world.resource::<Journey>();
    let cache = &journey.rooms[&key];
    assert!(cache.motion.projectiles.is_empty());
    assert_eq!(journey.region.rooms[&key].objects[0].hp, 0.);
    let kills = world.resource::<Messages<quests::Change>>();
    assert_eq!(
        kills
            .iter_current_update_messages()
            .filter(|change| { matches!(change, quests::Change::Defeat(id) if *id == gear) })
            .count(),
        1
    );
    assert_eq!(
        cache
            .motion
            .pending
            .iter()
            .filter(|t| matches!(t, Trigger::Use(1)))
            .count(),
        1
    );
    assert!(world.resource::<Messages<Trigger>>().is_empty());
    // No return trip or room-local script should be needed for the journal.
    let guide = journey.region.rooms[&key].objects[0]
        .actor
        .as_ref()
        .unwrap()
        .guide
        .unwrap();
    let id = world.resource::<PipData>().bestiary[guide].id.clone();
    world.init_resource::<Messages<Cue>>();
    world.init_resource::<Time<Real>>();
    let mut journal = Schedule::default();
    journal.add_systems(quests::resolve);
    journal.run(&mut world);
    assert_eq!(world.resource::<Journey>().defeats.get(&id), Some(&1));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled mines and shot profiles"]
fn previous_room_keeps_a_local_chain_and_never_hits_the_player() {
    let game = crate::content::test_game();
    let region: crate::room::Region = game.decode("region").unwrap();
    let mut mine = region
        .encounters
        .into_values()
        .find(|o| o.kind == Kind::Mine)
        .unwrap();
    let (mut world, _, _, _) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    room.region = "random_plant".into();
    mine.center = [3.5, 1.5];
    mine.enabled = true;
    mine.opened = false;
    mine.hp = 1.;
    let charge = mine.hazard.as_mut().unwrap();
    charge.damage_type = 4;
    charge.damage = 1000.;
    charge.delay = 1.;
    let mut first = mine.clone();
    first.arm_countdown();
    mine.center[0] += 1.;
    let mut enemy = world.resource::<Room>().objects[0].clone();
    enemy.enabled = true;
    enemy.hp = 1.;
    enemy.center = first.center;
    let xp = enemy.defeat_xp();
    let mut guard = enemy.clone();
    guard.actor.as_mut().unwrap().player_guard = true;
    room.objects = vec![first, mine, enemy, guard];
    let at = [-1, 0, 0];
    {
        let mut journey = world.resource_mut::<Journey>();
        journey.region.rooms.insert(at, room);
        let (_, cache) = journey.wake_room(at);
        cache.motion.sensors.insert(0, default());
        cache.motion.sensors.insert(1, default());
    }
    let mut schedule = test_schedule(&mut world);
    let hp = world.query::<&Vitals>().single(&world).unwrap().health;
    let current_hp = world.resource::<Room>().objects[0].hp;
    // A one-frame fuse expires on the fifth 128 Hz tick. Using 1/30 s
    // as a Duration would truncate it just short of a reference frame.
    for _ in 0..crate::SIMULATION_HZ / REFERENCE_HZ as u32 {
        schedule.run(&mut world);
        let journey = world.resource_mut::<Journey>().into_inner();
        let room = &journey.region.rooms[&at];
        assert!(!room.objects[0].broken && room.objects[1].hp > 0.);
        assert!(
            !journey
                .rooms
                .get_mut(&at)
                .unwrap()
                .prepare_step(room, &[], None)
        );
    }
    schedule.run(&mut world);
    let pair = &world.resource::<Journey>().region.rooms[&at].objects;
    assert!(pair[0].broken);
    assert!(!pair[1].broken);
    assert_eq!(pair[1].hp, 0.);
    assert_eq!((pair[2].hp, pair[3].hp), (0., 0.));
    schedule.run(&mut world);
    assert!(world.resource::<Journey>().region.rooms[&at].objects[1].broken);
    assert_eq!(world.query::<&Vitals>().single(&world).unwrap().health, hp);
    assert_eq!(world.resource::<Room>().objects[0].hp, current_hp);
    assert_eq!(world.resource::<Messages<Trigger>>().len(), 0);
    let sounds = world.resource::<Messages<SpatialCue>>();
    assert!(
        sounds
            .iter_current_update_messages()
            .any(|SpatialCue(Cue(_, gain), point)| point.x < 0. && (0.0..1.0).contains(gain))
    );
    let rewards = world.resource::<Messages<Experience>>();
    assert_eq!(rewards.len(), 1);
    let reward = rewards.iter_current_update_messages().next().unwrap();
    assert_eq!(reward.amount, xp);
    assert!(reward.center.is_none());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled creature tables"]
fn adjacent_deaths_chain_once_from_spider_to_plasma_to_pink_cloud() {
    let region: crate::room::Region = crate::content::test_game().decode("region").unwrap();
    let (mut world, ..) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    room.region = "random_plant".into();
    for (id, x) in [("msp", 1.), ("roller2", 3.5), ("zombie8", 6.75)] {
        let mut obj = region.encounters[id].clone();
        obj.enabled = true;
        obj.center = [x, 1. + 0.5 * obj.size[1]];
        obj.hp = 1.;
        room.objects.push(obj);
    }
    let key = [-1, 0, 0];
    let mut journey = world.resource_mut::<Journey>();
    journey.region.rooms.insert(key, room);
    // A local hit kills only the spider. The roller must rupture to reach
    // the ghoul, whose plasma death leaves no body that could rise again.
    let (_, cache) = journey.wake_room(key);
    cache
        .after
        .impacts
        .push(RemoteHit::Environment(0, 1000., 4));
    let mut schedule = test_schedule(&mut world);
    for kind in [4, 6, 19] {
        schedule.run(&mut world);
        let after = &world.resource::<Journey>().rooms[&key].after;
        assert_eq!(after.next.len(), 1, "expected blast type {kind}");
        assert_eq!(after.next[0].hit.kind, kind);
    }
    schedule.run(&mut world);
    let after = &world.resource::<Journey>().rooms[&key].after;
    assert!(after.next.is_empty());
    assert!(matches!(after.tails.as_slice(), [tail] if tail.left == 14));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled creature tables"]
fn sleeping_pauses_ghoul_revival_and_a_hot_room_waits_for_headroom() {
    let (mut world, _, _, _) = strike::mortal_target();
    let mut obj = world.resource::<Room>().objects[0].clone();
    let (id, species) = world
        .resource::<CreatureData>()
        .entries
        .iter()
        .find(|(_, s)| s.stats.corpse && s.stats.resurrects)
        .unwrap();
    obj.id.clone_from(id);
    obj.enabled = true;
    obj.hp = 120.;
    obj.size = [1., 3.];
    let hp = obj.full_health();
    let feet = vec2(3.5, 1.);
    let mut brain = Brain::default();
    let (mut body, pos, resistance) = Death::Physical
        .body_parts(feet, species, &mut brain, 0.)
        .unwrap();
    for _ in 0..274 {
        body.step_revival(|_| unreachable!());
    }
    let mut rest = ResidentsAtRest::default();
    obj.remember_corpse();
    rest.motion.keep_body(Prop(0), pos, brain, resistance, body);
    let mut room = crate::creature::tests::arena();
    room.objects.push(obj);
    let ceiling = 3 * room.columns as usize + 3;
    room.tiles[ceiling].solid = true;
    let key = [-1, 0, 0];
    {
        let mut journey = world.resource_mut::<Journey>();
        journey.rooms.insert(key, rest);
        journey.region.rooms.insert(key, room);
    }
    world.insert_resource(crate::creature::tests::arena());
    let mut schedule = test_schedule(&mut world);
    let mut second = |world: &mut World| {
        for _ in 0..crate::SIMULATION_HZ {
            schedule.run(world);
        }
    };
    second(&mut world);
    assert!(world.resource::<Messages<SpatialCue>>().is_empty());
    world.resource_mut::<Journey>().schedule.touch(key);
    second(&mut world);
    assert!(world.resource::<Journey>().rooms[&key].creatures.is_empty());
    assert_eq!(
        world
            .resource::<Messages<SpatialCue>>()
            .iter_current_update_messages()
            .filter(|SpatialCue(Cue(name, _), _)| name == "zombie_res")
            .count(),
        1,
    );
    world
        .resource_mut::<Journey>()
        .region
        .rooms
        .get_mut(&key)
        .unwrap()
        .tiles[ceiling]
        .hp = 10.;
    second(&mut world);
    let journey = world.resource::<Journey>();
    let cache = &journey.rooms[&key];
    assert!(!journey.region.rooms[&key].tiles[ceiling].solid);
    assert!(cache.motion.corpses.is_empty());
    assert_eq!(cache.creatures[&0].health.0, hp);
    assert_eq!(journey.region.rooms[&key].objects[0].hp, hp);
    assert_eq!(cache.creatures[&0].position.0, feet + Vec2::Y * 1.5);
    assert!(cache.motion.pending.is_empty());
    assert!(world.resource::<Messages<Experience>>().is_empty());
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled creature tables"]
fn contact_immunity_expires_after_a_body_comes_to_rest() {
    let (mut world, ..) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    let mut obj = world.resource::<Room>().objects[0].clone();
    obj.enabled = true;
    let mut brain = Brain::default();
    let species = &world.resource::<CreatureData>().entries[&obj.id];
    // Spend part of the same immunity window falling and the rest grounded.
    let (body, pos, resistance) = Death::Physical
        .body_parts(vec2(3.5, 2.), species, &mut brain, 0.)
        .unwrap();
    assert!(brain.try_ram());
    let key = [-1, 0, 0];
    let mut journey = Journey::default();
    obj.remember_corpse();
    journey
        .rooms
        .entry(key)
        .or_default()
        .motion
        .keep_body(Prop(0), pos, brain, resistance, body);
    room.objects.push(obj);
    let region: Region = crate::content::test_game().decode("region").unwrap();
    let mut chest = region
        .rooms
        .into_values()
        .flat_map(|r| r.objects)
        .find(|o| o.kind == Kind::Container && o.has_body() && !o.broken)
        .unwrap();
    chest.enabled = true;
    chest.size = [1.5, 0.75];
    chest.center = [3.5, 1.375];
    chest.angle = 0.;
    room.objects.push(chest);
    journey.region.rooms.insert(key, room);
    journey.schedule.touch(key);
    let mut schedule = arena_schedule(&mut world, journey);
    let expiry = (20 * crate::SIMULATION_HZ).div_ceil(REFERENCE_HZ as u32);
    for tick in 1..=expiry {
        schedule.run(&mut world);
        let motion = &world.resource::<Journey>().rooms[&key].motion;
        let brain = &motion.corpses[0].1.brain;
        assert!(motion.scene.is_none());
        if tick == expiry {
            assert!(brain.standing() && brain.rides(1));
        }
        assert_eq!(brain.accepts_box(), tick == expiry);
    }
    let mut journey = world.resource_mut::<Journey>();
    journey.region.rooms.get_mut(&key).unwrap().objects.pop();
    let motion = &mut journey.rooms.get_mut(&key).unwrap().motion;
    let supported = motion.corpses[0].1.position.0.y;
    motion.remove_body(1);
    schedule.run(&mut world);
    let fallen = &world.resource::<Journey>().rooms[&key].motion.corpses[0].1;
    assert!(!fallen.brain.rides(1) && fallen.position.0.y < supported);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled creature and affliction tables"]
fn quiet_residents_soak_without_waking_physics() {
    let (world, ..) = strike::mortal_target();
    let data = world.resource::<PipData>();
    let species = world.resource::<CreatureData>();
    let mut room = crate::creature::tests::arena();
    let mut obj = world.resource::<Room>().objects[0].clone();
    obj.enabled = true;
    obj.size = [1., 2.];
    obj.center = [2.5, 2.25];
    let mut residents = ResidentsAtRest::default();
    residents
        .creatures
        .insert(0, SleepingCreature::new(&room, &obj, species, false));
    room.objects.push(obj);
    room.tiles[8 + 2].water = true;
    let pulse = Some((species, data));
    let fire = |r: &ResidentsAtRest| r.creatures[&0].brain.ailments.damage_taken(None, 10., 3);
    // The feet are above the floor. Ankle contact conducts, but does not
    // suspend gravity, and drains the partial soaking clock.
    for (swimming, frames) in [(true, 80), (false, 10), (true, 29)] {
        room.tiles[16 + 2].water = swimming;
        for _ in 0..frames {
            assert_eq!(residents.prepare_step(&room, &[], pulse), !swimming);
            assert_eq!(residents.prepare_step(&room, &[], None), !swimming);
        }
        assert!(!residents.creatures[&0].brain.airborne());
        assert_eq!(fire(&residents), 10.);
    }
    assert!(!residents.prepare_step(&room, &[], pulse));
    assert_eq!(fire(&residents), 7.5);
    room.tiles[8 + 2].water = false;
    room.tiles[16 + 2].water = false;
    assert!(residents.prepare_step(&room, &[], pulse));
    assert!(residents.creatures[&0].brain.airborne());
    assert_eq!(fire(&residents), 7.5);
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "uses the compiled creature and affliction tables"]
fn previous_room_resolves_fire_on_cached_bodies_and_respects_blast_target_scope() {
    let (mut world, _, _, _) = strike::mortal_target();
    let mut room = crate::creature::tests::arena();
    let center = vec2(3.5, 1.5);
    let mut enemy = world.resource::<Room>().objects[0].clone();
    enemy.enabled = true;
    enemy.hp = 100.;
    enemy.center = vec2(6., 1.5).into();
    let data = world.resource::<CreatureData>();
    let mut old = ResidentsAtRest::default();
    let mut living = SleepingCreature::new(&room, &enemy, data, false);
    living.brain.ailments.weapon_effect(
        crate::pip_data::Affliction::Burning,
        10.,
        true,
        world.resource::<PipData>(),
    );
    old.creatures.insert(1, living);
    let mut dead = enemy.clone();
    let mut brain = Brain::default();
    let (body, _, resistance) = Death::Physical
        .body_parts(
            center,
            &data.entries[&dead.id],
            &mut brain,
            1.2 * dead.full_health(),
        )
        .unwrap();
    assert!(!body.reforming());
    // The body is no longer at the authored spawn point.
    dead.remember_corpse();
    old.motion
        .keep_body(Prop(0), Position(center), brain, resistance, body);
    let mut switch = enemy.clone();
    switch.kind = Kind::Button;
    switch.actor = None;
    switch.hp = 0.;
    switch.center = center.into();
    switch.impact = Some(crate::room::ImpactSwitch {
        damage_type: Some(3),
    });
    room.objects = vec![dead, enemy, switch];
    let mut fire = traps::explosion(center, 1., 5., 0., Periodic::Discharge);
    fire.kind = 3;
    old.after.next.push(Blast::local(Burst {
        center: vec2(0., 4.),
        ..fire
    }));
    let key = [-1, 0, 0];
    {
        let mut journey = world.resource_mut::<Journey>();
        journey.rooms.insert(key, old);
        journey.schedule.touch(key);
        journey.region.rooms.insert(key, room);
    }
    let rival = |_: usize, obj: &Object| Group::of(obj).is_some_and(|g| Group::Rodents.rival(g));
    {
        // A moved corpse is no longer allied, but a living member of the
        // same group still cannot intercept its own faction's shot.
        let targets: Vec<_> = world
            .resource::<Journey>()
            .resident_targets(key, world.resource::<CreatureData>(), rival)
            .map(|(slot, bounds, ..)| (slot, bounds))
            .collect();
        assert_eq!(targets, [(0, body.shot_bounds(center))]);
    }
    world.insert_resource(crate::creature::tests::arena());
    let mut schedule = test_schedule(&mut world);
    schedule.run(&mut world);
    {
        let mut journey = world.resource_mut::<Journey>();
        let cache = journey.rooms.get_mut(&key).unwrap();
        assert_eq!(cache.motion.corpses.len(), 1);
        assert!(cache.motion.pending.is_empty());
        cache.after.next.push(Blast::local(fire));
    }
    for _ in 0..crate::SIMULATION_HZ / REFERENCE_HZ as u32 {
        schedule.run(&mut world);
    }
    let cache = &world.resource::<Journey>().rooms[&key];
    assert!(cache.motion.corpses.is_empty());
    assert_eq!(
        world
            .resource::<Journey>()
            .resident_targets(key, world.resource::<CreatureData>(), rival)
            .count(),
        0
    );
    assert!(matches!(cache.motion.pending.as_slice(), [Trigger::Use(2)]));
    assert!(cache.creatures[&1].health.alive() && cache.creatures[&1].health.0 < 100.);
    assert!(world.resource::<Messages<Experience>>().is_empty());
    assert!(world.resource::<Messages<Trigger>>().is_empty());
}
