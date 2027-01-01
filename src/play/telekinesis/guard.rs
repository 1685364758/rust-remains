//! Bullet.run tests only the box currently held by the player. Query the
//! rotated body first so a nearer hit cannot spend mana or kick the box.
use super::*;
use crate::{creature::entry_fraction, pip_data::PipData};

pub(crate) type HeldBox = (
    Entity,
    &'static Prop,
    &'static Position,
    &'static Rotation,
    &'static mut LinearVelocity,
);

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct TeleGuard<'w, 's> {
    data: Res<'w, PipData>,
    pub(crate) boxes: Query<'w, 's, HeldBox, (With<Falling>, Without<Brain>)>,
}

impl TeleGuard<'_, '_> {
    pub(crate) fn contact(
        &self,
        room: &Room,
        carried: Option<Entity>,
        from: Vec2,
        to: Vec2,
    ) -> Option<(f32, Entity)> {
        let entity = carried?;
        let (_, prop, center, rotation, _) = self.boxes.get(entity).ok()?;
        let obj = room.objects.get(prop.0)?;
        if !obj.enabled || !self.data.bullet_shields.contains_key(&obj.id) {
            return None;
        }
        let local = rotation.inverse();
        let t = entry_fraction(
            local * (from - center.0),
            local * (to - from),
            Vec2::from(obj.size) * 0.5,
        )?;
        Some((t, entity))
    }

    /// Box.udarBullet(bullet, 0) rolls once per projectile and held box.
    /// A block transfers knockback to the body. The holder pays for
    /// the same impulse, even when another player was the intended victim.
    pub(crate) fn block(
        &mut self,
        room: &Room,
        entity: Entity,
        direction: Vec2,
        knock: f32,
    ) -> Option<(u8, f32)> {
        let (_, prop, _, _, mut velocity) = self.boxes.get_mut(entity).ok()?;
        let obj = room.objects.get(prop.0)?;
        let mut chance = *self.data.bullet_shields.get(&obj.id)?;
        if obj.broken {
            chance *= 0.25;
        }
        if fastrand::f32() >= chance {
            return None;
        }
        let impulse = knock * ((0.8 + fastrand::f32() * 0.4) / obj.mass).min(3.);
        velocity.0 += direction * (impulse * SPEED_UNIT);
        Some((obj.mat, impulse))
    }
}

impl Vitals {
    pub(crate) fn guard_recoil(&mut self, impulse: f32) {
        self.mana = (self.mana - self.lift_cost * impulse * 5.).max(0.);
    }
}

#[test]
#[ignore = "requires the compiled tutorial and box definitions"]
fn only_a_confirmed_hit_on_the_rotated_box_transfers_force_and_mana() {
    use bevy::ecs::system::RunSystemOnce;

    let game = crate::content::test_game();
    let mut region: crate::room::Region = game.decode("region").unwrap();
    let room = region.rooms.remove(&[1, 2, 0]).unwrap();
    let index = room
        .objects
        .iter()
        .position(|obj| obj.id == "woodbox")
        .unwrap();
    let mut data: PipData = game.decode("pip").unwrap();
    assert_eq!(data.bullet_shields.insert("woodbox".into(), 1.), Some(0.4));
    let rotation = Rotation::radians(std::f32::consts::FRAC_PI_4);
    let direction = rotation * Vec2::X;
    let ray = direction * room.objects[index].size[0];
    let mut world = World::new();
    world.insert_resource(data);
    let entity = world
        .spawn((
            Prop(index),
            Position::default(),
            rotation,
            LinearVelocity::default(),
            Falling::default(),
        ))
        .id();
    let check = move |mut guard: TeleGuard| {
        assert!(guard.contact(&room, None, -ray, ray).is_none());
        let (t, hit) = guard.contact(&room, Some(entity), -ray, ray).unwrap();
        assert!((t - 0.25).abs() < 1e-5 && entity == hit);
        let mut vitals = Vitals::new(default());
        vitals.mana = 100.;
        vitals.lift_cost = 1.;
        let (mat, impulse) = guard.block(&room, hit, direction, 1.).unwrap();
        assert_eq!(mat, 3);
        vitals.guard_recoil(impulse);
        (100. - vitals.mana) / 5.
    };
    let impulse = world.run_system_once(check).unwrap();
    let velocity = world.get::<LinearVelocity>(entity).unwrap().0;
    assert!(impulse > 0. && impulse <= 3.);
    assert!(velocity.abs_diff_eq(direction * (impulse * SPEED_UNIT), 1e-5));
}
