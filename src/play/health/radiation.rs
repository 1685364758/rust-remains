//! UnitPlayer distinguishes the instantaneous meter reading, retained
//! radiation, and three separate clouds that deal ordinary damage.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Exposure {
    first_frame: bool,
    grace: u8,
    residual: f32,
    cloud: [f32; 3],
    frames: u8,
}

impl Default for Exposure {
    fn default() -> Self {
        Self {
            first_frame: true,
            grace: 90,
            residual: 0.,
            cloud: [0.; 3],
            frames: 0,
        }
    }
}

impl Vitals {
    /// Invent.usePotion adds to any dose still fading from previous contact.
    pub(crate) fn add_contamination(&mut self, rate: f32) {
        self.sources.residual += rate;
    }

    pub(crate) fn contaminate(&mut self, rate: f32) {
        self.sources.residual = rate;
    }

    pub(crate) fn enter_room(&mut self) {
        // inLoc does not clear accumulated dose or contact contamination.
        self.sources.grace = 90;
    }
}

impl Exposure {
    pub(super) fn revive(&mut self) {
        self.grace = 250;
        self.residual = 0.;
    }

    fn ambient(&mut self, room: &crate::room::Radiation, wet: bool, sheltered: bool) -> f32 {
        let mut rate = self.residual;
        self.residual = (self.residual - 0.1).max(0.);
        if !std::mem::take(&mut self.first_frame) && !sheltered {
            rate += room.air;
            if wet {
                rate += room.water;
            }
        }
        rate
    }

    fn source(&mut self, intensity: f32, radius: f32, kind: u8, distance_squared: f32) -> f32 {
        let radius = radius / TILE;
        if radius <= 0. || distance_squared >= radius * radius {
            return 0.;
        }
        let falloff = 1. - distance_squared.sqrt() / radius;
        if kind == 0 {
            return intensity * falloff;
        }
        // raddamage: clouds have a full-strength core. Only their outer
        // quarter fades, and none of this reaches the Geiger counter.
        if let Some(dose) = self.cloud.get_mut(usize::from(kind - 1)) {
            *dose += intensity * (falloff * 4.).min(1.);
        }
        0.
    }

    fn finish_frame(&mut self) -> [f32; 3] {
        self.grace = self.grace.saturating_sub(1);
        self.frames += 1;
        if self.frames > 30 {
            self.frames = 0;
            std::mem::take(&mut self.cloud).map(|dose| dose / REFERENCE_HZ)
        } else {
            [0.; 3]
        }
    }

    pub(super) fn sample(&mut self, field: &Field, body: Rect, wet: bool) -> (f32, [f32; 3]) {
        // Area.noRad belongs to the occupant. The area event latch records
        // the player only, so it cannot be shared by the whole room.
        let sheltered = field
            .shelters
            .iter()
            .any(|zone| !zone.intersect(body).is_empty());
        let mut rate = self.ambient(&field.background, wet, sheltered);
        if self.grace == 0 {
            // Obj.getRasst2 uses the upper water probe even when wading.
            let probe = body.center() + Vec2::Y * (body.height() * 0.25);
            for source in &field.sources {
                rate += self.source(
                    source.intensity,
                    source.radius,
                    source.kind,
                    probe.distance_squared(source.center),
                );
            }
        }
        (rate, self.finish_frame())
    }
}

pub(super) fn cloud_damage(clouds: [f32; 3]) -> [(u8, f32); 3] {
    [(7, clouds[0]), (19, clouds[1]), (16, clouds[2])]
}

struct Source {
    center: Vec2,
    intensity: f32,
    radius: f32,
    kind: u8,
}

#[derive(Default)]
pub(in crate::play) struct Field {
    background: crate::room::Radiation,
    shelters: Vec<Rect>,
    sources: Vec<Source>,
}

type Emitter<'a> = (
    &'a Prop,
    &'a Position,
    Option<(&'a crate::creature::Brain, &'a Health)>,
);

type Subject<'a> = (
    Entity,
    &'a Prop,
    &'a Position,
    &'a Health,
    Option<&'a crate::creature::LowProfile>,
    &'a mut Susceptible,
);

/// Collect moving and static sources once per reference frame. Each
/// subject keeps its own dose, breath and cloud timers on the entity.
#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::play) struct Environment<'w, 's> {
    emitters: Query<'w, 's, Emitter<'static>>,
    subjects: Query<
        'w,
        's,
        Subject<'static>,
        (
            Without<crate::creature::Intangible>,
            Without<crate::creature::Remains>,
        ),
    >,
    pub(super) field: Local<'s, Field>,
}

impl Field {
    pub(in crate::play) fn refresh<'a>(
        &mut self,
        room: &Room,
        emitters: impl Iterator<Item = (usize, Vec2, Option<(&'a crate::creature::Brain, Health)>)>,
    ) {
        self.background = room.radiation;
        self.shelters.clear();
        for obj in &room.objects {
            if obj.enabled && obj.area.as_ref().is_some_and(|area| area.no_rad) {
                self.shelters
                    .push(Rect::from_center_size(obj.center.into(), obj.size.into()));
            }
        }
        self.sources.clear();
        for (index, center, creature) in emitters {
            let obj = &room.objects[index];
            if !obj.enabled || obj.broken {
                continue;
            }
            let (intensity, radius) = match creature {
                Some((brain, hp)) if hp.alive() => {
                    let Some(source) = brain.radiation() else {
                        continue;
                    };
                    source
                }
                Some(_) => continue,
                None => (obj.radiation, obj.radiation_radius),
            };
            if intensity > 0. && radius > 0. {
                self.sources.push(Source {
                    center,
                    intensity,
                    radius,
                    kind: obj.radiation_kind,
                });
            }
        }
    }
}

impl Environment<'_, '_> {
    pub(super) fn refresh(&mut self, room: &Room) {
        let emitters = self
            .emitters
            .iter()
            .map(|(prop, pos, unit)| (prop.0, pos.0, unit.map(|(brain, health)| (brain, *health))));
        self.field.refresh(room, emitters);
    }

    pub(super) fn affect_creatures(&mut self, room: &Room, commands: &mut Commands) {
        for (entity, prop, position, health, low, mut subject) in &mut self.subjects {
            let obj = &room.objects[prop.0];
            if !obj.enabled || obj.broken {
                continue;
            }
            let Some((center, size)) = obj.impact_bounds((position, low), Some(health), None)
            else {
                continue;
            };
            subject.expose(
                room,
                &self.field,
                (center, size),
                (health.0, obj.full_health()),
                |kind, raw| {
                    crate::play::Periodic::Environment.damage(commands, entity, center, raw, kind)
                },
            );
        }
    }
}

/// Follows a living creature through room changes for the current visit.
#[derive(Component, Clone, Copy)]
pub(crate) struct Susceptible {
    sources: Exposure,
    dose: f32,
    breath: f32,
    suffocation: f32,
    water_cooldown: u8,
}

impl Default for Susceptible {
    fn default() -> Self {
        Self {
            sources: Exposure::default(),
            dose: 0.,
            breath: 1000.,
            suffocation: 0.,
            water_cooldown: 0,
        }
    }
}

impl Susceptible {
    // Only these two values are measured in the creature's own HP.
    #[cfg(feature = "client")]
    pub(in crate::play) fn rescale(&mut self, scale: crate::creature::HealthScale) {
        self.dose = scale.apply(self.dose);
        self.suffocation = scale.apply(self.suffocation);
    }

    pub(in crate::play) fn expose(
        &mut self,
        room: &Room,
        field: &Field,
        (center, size): (Vec2, Vec2),
        (hp, max): (f32, f32),
        mut damage: impl FnMut(u8, f32),
    ) {
        let feet = center - Vec2::Y * size.y * 0.5;
        let submerged = room.swimming_at(feet, size.y);
        let wet = submerged || room.wading_at(feet, size.y);
        self.water_cooldown = self.water_cooldown.saturating_sub(1);
        if wet
            && self.water_cooldown == 0
            && let Some((kind, raw)) = field.background.contact
        {
            self.water_cooldown = REFERENCE_HZ as u8;
            damage(kind, raw);
        }
        let Some((internal, clouds)) = self.advance(
            field,
            Rect::from_center_size(center, size),
            wet,
            submerged,
            hp,
            max,
        ) else {
            return;
        };
        for (kind, raw) in std::iter::once((100, internal)).chain(cloud_damage(clouds)) {
            if raw > 0. {
                damage(kind, raw);
            }
        }
    }

    fn advance(
        &mut self,
        field: &Field,
        body: Rect,
        wet: bool,
        submerged: bool,
        health: f32,
        max: f32,
    ) -> Option<(f32, [f32; 3])> {
        let (rate, clouds) = self.sources.sample(field, body, wet);
        // Background exposure erodes capacity rather than adding another
        // wound to an already injured creature. Radiation alone spares 1 HP.
        self.dose = (self.dose + rate / REFERENCE_HZ).min((max - 1.).max(0.));
        if breathe(&mut self.breath, submerged, 1., 1.) {
            self.suffocation += max / 500.;
        }
        if self.sources.frames != 0 {
            return None;
        }
        let excess = (health.min(max) - (max - self.dose)).max(0.);
        Some((excess + std::mem::take(&mut self.suffocation), clouds))
    }
}

#[test]
fn creature_exposure_limits_capacity_and_separates_wading_from_suffocation() {
    let field = Field {
        background: crate::room::Radiation {
            air: 0.,
            water: REFERENCE_HZ,
            contact: None,
        },
        ..default()
    };
    let mut body = Susceptible::default();
    let period = |body: &mut Susceptible, hp, submerged| {
        let mut ticks = (0..31)
            .filter_map(|_| body.advance(&field, Rect::default(), true, submerged, hp, 100.));
        let tick = ticks.next().unwrap();
        assert!(ticks.next().is_none());
        tick
    };
    // First sample suppresses the room background. A prior injury already
    // larger than the loss of capacity receives no extra damage.
    assert_eq!(period(&mut body, 60., false), (0., [0.; 3]));
    assert_eq!(period(&mut body, 60., false), (21., [0.; 3]));
    assert_eq!(body.breath, 1000.);
    assert_eq!(period(&mut body, 39., false), (31., [0.; 3]));
    assert_eq!(period(&mut body, 8., false), (7., [0.; 3]));
    body.breath = 30.;
    assert_eq!(period(&mut body, 1., true), (0.2, [0.; 3]));
    assert_eq!(period(&mut body, 0.8, false), (0., [0.; 3]));
    assert_eq!(body.breath, 310.);
}

#[test]
fn radiation_shelters_follow_each_body_without_blocking_nearby_sources() {
    let mut field = Field::default();
    field.background.air = 1.;
    field.background.water = 2.;
    field.shelters.push(Rect::new(0., 0., 2., 2.));
    field.sources.push(Source {
        center: vec2(1., 1.5),
        intensity: 4.,
        radius: TILE,
        kind: 0,
    });
    let mut exposure = Exposure {
        first_frame: false,
        grace: 0,
        ..default()
    };
    let inside = Rect::new(0., 0., 2., 2.);
    let adjacent = Rect::new(2., 0., 4., 2.);
    assert_eq!(exposure.sample(&field, inside, true).0, 4.);
    assert_eq!(exposure.sample(&field, adjacent, true).0, 3.);
    assert_eq!(exposure.sample(&field, adjacent, false).0, 1.);
}

#[test]
fn radiation_grace_only_blocks_local_sources_and_residual_fades() {
    let mut v = Vitals::new(Physiology::default());
    let room = crate::room::Radiation {
        air: 2.,
        water: 4.,
        contact: None,
    };
    assert_eq!(v.sources.ambient(&room, true, false), 0.);
    for _ in 0..90 {
        assert_ne!(v.sources.grace, 0);
        v.sources.finish_frame();
    }
    assert_eq!(v.sources.grace, 0);
    v.contaminate(3.);
    v.enter_room();
    assert_eq!(v.sources.ambient(&room, true, false), 9.);
    assert_eq!(v.sources.ambient(&room, false, true), 2.9);
    v.resurrect();
    assert_eq!(v.sources.grace, 250);
    assert_eq!(v.sources.ambient(&room, false, false), 2.);
}

#[test]
fn radiation_distance_and_gas_use_distinct_curves_and_clocks() {
    let mut s = Exposure::default();
    let radius = 8. * TILE;
    assert_eq!(s.source(8., radius, 0, 16.), 4.);
    assert_eq!(s.source(8., radius, 0, 64.), 0.);
    for _ in 0..30 {
        assert_eq!(s.source(8., radius, 1, 16.), 0.);
        assert_eq!(s.source(8., radius, 2, 49.), 0.);
        assert_eq!(s.finish_frame(), [0.; 3]);
    }
    assert_eq!(s.finish_frame(), [8., 4., 0.]);
}

#[test]
#[ignore = "requires the 1.04 item and effect definitions"]
fn radiation_radx_protects_against_new_dose_and_antiradin_removes_old_dose() {
    let (catalog, data) = crate::content::test_game().test_inventory();
    let mut bag = Inventory::default();
    let mut v = Vitals::new(data.physiology);
    let mut take = |v: &mut Vitals, key: &str| {
        let id = catalog.find(crate::catalog::Kind::Item, key, 0).unwrap();
        bag.take(&catalog, id, Default::default()).unwrap();
        v.consume(&mut bag, &catalog, &data, id, false).unwrap()
    };
    v.radiation = 6.;
    take(&mut v, "radx");
    v.exposure = 4.;
    v.irradiate(1., 1.);
    assert_eq!(v.radiation, 9.);
    v.tick_effects(120., &data, None, |id, _| assert_eq!(id, "radx"));
    v.irradiate(1., 1.);
    assert_eq!(v.radiation, 13.);
    assert_eq!(take(&mut v, "antiradin").radiation, 13.);
    assert_eq!(v.radiation, 0.);
    v.radiation = v.max_health - 2.;
    v.health = 2.;
    assert_eq!(take(&mut v, "radcola").radiation, -1.);
    assert_eq!((v.radiation, v.health), (v.max_health - 1., 1.));
    take(&mut v, "pot1");
    assert_eq!(v.health, 1.);
    v.irradiate(1., 1.);
    assert_eq!(v.health, 0.);
}
