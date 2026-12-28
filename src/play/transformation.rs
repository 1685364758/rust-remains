//! The potion changes the actual collision outline. The same shape must
//! be used for room crossings, aiming, narrow passages, and Avian contacts.
use super::*;
use crate::pip_data::PipData;

const SIZE: [f32; 2] = [30. / TILE, 17. / TILE];

impl Room {
    pub(super) fn apply_rat_size(&mut self, active: bool) {
        if active {
            self.standing_size
                .get_or_insert([self.player.width, self.player.height]);
            [self.player.width, self.player.height] = SIZE;
        } else if let Some(size) = self.standing_size.take() {
            [self.player.width, self.player.height] = size;
        }
    }

    fn stand_up_at(&self, feet: Vec2) -> Option<Vec2> {
        let size = Vec2::from(self.standing_size?);
        // UnitPlayer.ratOff tests the current position, then a half
        // rat-width to the right and left. Never clip into a closed door.
        [0., SIZE[0] * 0.5, -SIZE[0] * 0.5]
            .into_iter()
            .map(|dx| feet + Vec2::X * dx)
            .find(|&at| {
                at.x >= size.x * 0.5
                    && at.x + size.x * 0.5 <= self.columns as f32
                    && at.y >= 0.
                    && at.y + size.y <= self.rows as f32
                    && self.clear_for(at, size)
            })
    }
}

pub(super) fn active(room: Res<Room>, player: Query<&Vitals, With<Player>>) -> bool {
    room.standing_size.is_some() || player.single().is_ok_and(Vitals::rat_form)
}

pub(super) fn update(
    mut room: ResMut<Room>,
    (time, data): (Res<Time<Fixed>>, Res<PipData>),
    (mut input, mut focus): (ResMut<Controls>, ResMut<Focus>),
    player: Single<(
        &mut Player,
        &mut Vitals,
        &mut Inventory,
        &mut Position,
        &mut Collider,
    )>,
    mut fx: MessageWriter<PlayerEmission>,
) {
    let (mut actor, mut stats, mut bag, mut pos, mut collider) = player.into_inner();
    let cancel = input.pressed(Action::Punch);
    input.consume(&[
        Action::Punch,
        Action::Attack,
        Action::Interact,
        Action::Crack,
        Action::Telekinesis,
        Action::Defend,
        Action::Throw,
        Action::Magic,
        Action::Pet,
        Action::QuickHeal,
        Action::QuickMana,
        Action::UseItem,
        Action::ItemPrevious,
        Action::ItemNext,
        Action::Armor,
        Action::Sats,
        Action::Dash,
        Action::SelectPrevious,
        Action::SelectNext,
    ]);
    input.consume(&SHORTCUT_ACTIONS);

    let entering = room.standing_size.is_none();
    let feet = if entering {
        // Disable the follower before combat. pet::sync owns the recall
        // burst and removes the body on this same fixed step.
        stats.pets.suspend(&mut focus);
        // UnitPlayer.ratOn drops the held object but keeps the shield and cooldowns.
        focus.drop_carried();
        focus.working = None;
        actor.feet
    } else {
        if !cancel
            && stats
                .rat_remaining()
                .is_some_and(|left| left > time.delta_secs())
        {
            return;
        }
        let Some(at) = room.stand_up_at(actor.feet) else {
            stats.defer_rat_end();
            return;
        };
        // The timer announces natural expiry. An early cancellation can
        // only end the effect after the standing body actually fits.
        if cancel && stats.remove_effect(&data, "potion_rat") {
            fx.write_batch(focus.effect_ended("potion_rat", false, pos.0));
        }
        at
    };
    bag.set_rat(entering);
    actor.reshape(feet);
    room.apply_rat_size(entering);
    let shape = &room.player;
    pos.0 = feet + Vec2::Y * shape.height * 0.5;
    *collider = Collider::rectangle(shape.width, shape.height);
    fx.write(PlayerEmission::Morph(pos.0));
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled fort and effects"]
fn narrow_passage_delays_return_until_the_standing_body_fits() {
    use std::collections::BTreeMap;
    let game = crate::content::test_game();
    let data: PipData = game.decode("pip").unwrap();
    let maps: BTreeMap<String, Vec<u8>> = game.decode("lands").unwrap();
    let fort: crate::room::Region = postcard::from_bytes(&maps["art"]).unwrap();
    let mut stats = Vitals::new(data.physiology);
    let dose = &data.consumables["potion_rat"];
    assert!(dose.reusable);
    assert_eq!(dose.contamination, 5.);
    assert!(stats.add_effect(&data, dose.effect.as_deref().unwrap(), dose.seconds));
    assert_eq!(stats.rat_remaining(), Some(30.));
    stats.defer_rat_end();
    assert_eq!(stats.rat_remaining(), Some(30.));
    let mut rooms = fort.rooms.into_values();
    let (mut room, feet) = rooms
        .find_map(|mut room| {
            room.apply_rat_size(true);
            let at = (1..room.rows - 1).find_map(|y| {
                (1..room.columns - 1)
                    .map(|x| vec2(x as f32 + 0.5, y as f32 + 1. / TILE))
                    .find(|&p| {
                        room.tile(p.x.floor() as i32, y - 1).solid
                            && room.clear(p, room.player.height)
                            && room.stand_up_at(p).is_none()
                    })
            })?;
            Some((room, at))
        })
        .expect("fort has a passage for the potion");
    stats.effects[0].seconds = 0.1;
    stats.defer_rat_end();
    assert_eq!(stats.rat_remaining(), Some(29. / REFERENCE_HZ));
    room.apply_rat_size(false);
    assert!(!room.clear(feet, room.player.height));
}

#[test]
fn rat_jump_stays_above_the_floor_on_every_cut_and_below_a_low_ceiling() {
    use crate::terrain::Support;
    let mut room = crate::creature::tests::arena();
    room.apply_rat_size(true);
    let dt = 1. / crate::SIMULATION_HZ as f32;
    for cut in 0..=3 {
        for tile in &mut room.tiles[..room.columns as usize] {
            tile.cut = cut;
        }
        let floor = 1. - f32::from(cut) * 0.25;
        let ceiling = 2;
        room.tiles[(ceiling * room.columns + 3) as usize].solid = true;
        let mut player = Player::new(vec2(3.5, floor));
        player.exertion.jump = 11.;
        player.support = Some(Support::Ground);
        for _ in 0..3 {
            let mut peak = floor;
            for tick in 0..crate::SIMULATION_HZ {
                let keys = match tick {
                    0 => Controls::pressing(&[KeyCode::Space]),
                    1..=12 => Controls::holding(&[Action::Jump]),
                    _ => Controls::default(),
                };
                player.advance(&room, &keys, dt, |_| {});
                assert!(
                    player.feet.y >= floor,
                    "cut {cut}, tick {tick}, y={}",
                    player.feet.y
                );
                assert!(player.feet.y + room.player.height <= ceiling as f32);
                peak = peak.max(player.feet.y);
            }
            assert!(peak > floor);
            assert_eq!(player.feet.y, floor);
            assert_eq!(player.support, Some(Support::Ground));
        }
    }
}
