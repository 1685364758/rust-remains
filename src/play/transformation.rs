//! The potion changes the actual collision outline. The same shape must
//! be used for room crossings, aiming, narrow passages, and Avian contacts.
use super::*;
use crate::pip_data::PipData;

impl Player {
    fn stand_up_at(&self, room: &Room) -> Option<Vec2> {
        let size = vec2(room.player.width, room.player.height);
        let shift = self.standing_size(room).x * 0.5;
        // UnitPlayer.ratOff tests the current position, then a half
        // rat-width to the right and left. Never clip into a closed door.
        [0., shift, -shift]
            .into_iter()
            .map(|dx| self.feet + Vec2::X * dx)
            .find(|&at| {
                at.x >= size.x * 0.5
                    && at.x + size.x * 0.5 <= room.columns as f32
                    && at.y >= 0.
                    && at.y + size.y <= room.rows as f32
                    && room.clear_for(at, size)
            })
    }
}

pub(super) fn update(
    room: Res<Room>,
    (time, data): (Res<Time<Fixed>>, Res<PipData>),
    mut players: Query<(
        &mut Player,
        &mut Vitals,
        &mut Inventory,
        &mut Position,
        &mut Collider,
        &mut Controls,
        &mut Focus,
    )>,
    mut fx: MessageWriter<PlayerEmission>,
) {
    for (mut actor, mut stats, mut bag, mut pos, mut collider, mut input, mut focus) in &mut players
    {
        let entering = !actor.rat_form();
        if entering && !stats.rat_form() {
            continue;
        }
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

        let feet = if entering {
            // Disable the follower before combat. pet::sync owns the recall
            // burst and removes the body on this same fixed step.
            stats.pets.suspend(&mut focus);
            // UnitPlayer.ratOn drops the held object but keeps the shield and cooldowns.
            focus.interrupt();
            actor.feet
        } else {
            if !cancel
                && stats
                    .rat_remaining()
                    .is_some_and(|left| left > time.delta_secs())
            {
                continue;
            }
            let Some(at) = actor.stand_up_at(&room) else {
                stats.defer_rat_end();
                continue;
            };
            // The timer announces natural expiry. An early cancellation can
            // only end the effect after the standing body actually fits.
            if cancel && stats.remove_effect(&data, "potion_rat") {
                fx.write_batch(focus.effect_ended("potion_rat", false, pos.0));
            }
            at
        };
        bag.set_rat(entering);
        actor.reshape(feet, entering);
        let size = actor.size(&room);
        pos.0 = feet + Vec2::Y * size.y * 0.5;
        *collider = Collider::rectangle(size.x, size.y);
        fx.write(PlayerEmission::Morph(pos.0));
    }
}

#[test]
#[ignore = "requires the compiled potion effects"]
fn rat_form_and_input_mask_only_change_for_the_player_who_drank() {
    use bevy::ecs::system::RunSystemOnce;
    let data: PipData = crate::content::test_game().decode("pip").unwrap();
    let room = crate::creature::tests::arena();
    let mut world = World::new();
    world.init_resource::<Time<Fixed>>();
    world.init_resource::<Messages<PlayerEmission>>();
    let mut spawn = |id, stats| {
        let feet = vec2(2. + id as f32 * 3., 1.);
        let actor = Player::new(feet);
        let size = actor.size(&room);
        world
            .spawn((
                PlayerId(id),
                actor,
                stats,
                Inventory::default(),
                Position(feet + Vec2::Y * size.y * 0.5),
                Collider::rectangle(size.x, size.y),
                Controls::holding(&[Action::Attack]),
            ))
            .id()
    };
    let other = spawn(0, Vitals::new(data.physiology));
    let mut stats = Vitals::new(data.physiology);
    assert!(stats.add_effect(&data, "potion_rat", 30.));
    let drinker = spawn(1, stats);
    for entity in [other, drinker] {
        let object = world.spawn_empty().id();
        world.get_mut::<Focus>(entity).unwrap().carried = Some(object);
    }
    world.insert_resource(room);
    world.insert_resource(data);
    world.run_system_once(update).unwrap();
    for (entity, rat) in [(drinker, true), (other, false)] {
        let actor = world.get::<Player>(entity).unwrap();
        let size = actor.size(world.resource::<Room>());
        let collider = world.get::<Collider>(entity).unwrap();
        assert_eq!(actor.rat_form(), rat);
        assert_eq!(world.get::<Focus>(entity).unwrap().carried.is_none(), rat);
        assert_eq!(world.get::<Inventory>(entity).unwrap().rat_form(), rat);
        assert_eq!(
            world.get::<Controls>(entity).unwrap().held(Action::Attack),
            !rat
        );
        assert_eq!(collider.shape().compute_local_aabb().maxs, size * 0.5);
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
#[ignore = "requires the compiled fort and effects"]
fn narrow_passage_delays_return_until_the_standing_body_fits() {
    let data = &crate::content::PIP;
    let fort = crate::content::test_land("art");
    let mut stats = Vitals::new(data.physiology);
    let dose = &data.consumables["potion_rat"];
    assert!(dose.reusable);
    assert_eq!(dose.contamination, 5.);
    assert!(stats.add_effect(data, dose.effect.as_deref().unwrap(), dose.seconds));
    assert_eq!(stats.rat_remaining(), Some(30.));
    stats.defer_rat_end();
    assert_eq!(stats.rat_remaining(), Some(30.));
    let mut player = Player::new(Vec2::ZERO);
    player.reshape(Vec2::ZERO, true);
    let (room, feet) = fort
        .rooms
        .into_values()
        .find_map(|room| {
            let at = (1..room.rows - 1).find_map(|y| {
                (1..room.columns - 1)
                    .map(|x| vec2(x as f32 + 0.5, y as f32 + 1. / TILE))
                    .find(|&p| {
                        player.feet = p;
                        room.tile(p.x.floor() as i32, y - 1).solid
                            && room.clear_for(p, player.size(&room))
                            && player.stand_up_at(&room).is_none()
                    })
            })?;
            Some((room, at))
        })
        .expect("fort has a passage for the potion");
    stats.effects[0].seconds = 0.1;
    stats.defer_rat_end();
    assert_eq!(stats.rat_remaining(), Some(29. / REFERENCE_HZ));
    let companion = Player::new(feet);
    assert!(!room.clear_for(feet, companion.size(&room)));
}

#[test]
fn rat_jump_stays_above_the_floor_on_every_cut_and_below_a_low_ceiling() {
    use crate::terrain::Support;
    let mut room = crate::creature::tests::arena();
    let dt = 1. / crate::SIMULATION_HZ as f32;
    for cut in 0..=3 {
        for tile in &mut room.tiles[..room.columns as usize] {
            tile.cut = cut;
        }
        let floor = 1. - f32::from(cut) * 0.25;
        let ceiling = 2;
        room.tiles[(ceiling * room.columns + 3) as usize].solid = true;
        let mut player = Player::new(vec2(3.5, floor));
        player.reshape(player.feet, true);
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
                assert!(player.feet.y + player.height(&room) <= ceiling as f32);
                peak = peak.max(player.feet.y);
            }
            assert!(peak > floor);
            assert_eq!(player.feet.y, floor);
            assert_eq!(player.support, Some(Support::Ground));
        }
    }
}
