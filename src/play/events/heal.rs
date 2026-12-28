//! Unit.die grants a short-lived healing pickup on the final defeat only.
//! It belongs to the current visit and never enters the saved inventory.
use super::*;

#[derive(Component)]
pub(crate) struct HealBonus {
    pub center: Vec2,
    state: State,
}

enum State {
    Ready { remaining: f32, amount: f32 },
    Taken(f32),
    Expired(f32),
}

impl HealBonus {
    pub(crate) fn drop_at(commands: &mut Commands, center: Vec2, stats: &Vitals) {
        let value = stats.bonuses.value("bonusHeal", 0.);
        if value > 0. {
            // Terrain ties the bonus to the active room, like an inactive
            // Location expiring all temporary bonuses on departure.
            commands.spawn((Terrain, Self::new(center, value, stats.difficulty)));
        }
    }

    fn new(center: Vec2, value: f32, difficulty: u8) -> Self {
        let multiplier = match difficulty {
            3 => 0.75,
            4 => 0.5,
            _ => 1.,
        };
        Self {
            center,
            state: State::Ready {
                remaining: 300.,
                amount: value * multiplier,
            },
        }
    }

    #[cfg(feature = "client")]
    pub(crate) fn frame<'a>(
        &self,
        art: &'a crate::room::HazardArt,
    ) -> Option<&'a crate::room::Frame> {
        // Bonus.take starts at frame 2. A timeout jumps to 22 instead.
        match self.state {
            State::Ready { .. } => art.heal_bonus.first(),
            State::Taken(age) => art.heal_bonus.get(1 + age as usize),
            State::Expired(age) => art.heal_fade.get(age as usize),
        }
    }

    fn step(&mut self, frames: f32, touching: bool) -> Option<f32> {
        match &mut self.state {
            State::Ready { remaining, amount } => {
                *remaining -= frames;
                if *remaining <= 0. {
                    self.state = State::Expired(0.);
                } else if touching {
                    let amount = *amount;
                    self.state = State::Taken(0.);
                    return Some(amount);
                }
            }
            State::Taken(age) | State::Expired(age) => *age += frames,
        }
        None
    }
}

pub(in crate::play) fn advance(
    mut commands: Commands,
    time: Res<Time<Fixed>>,
    room: Res<Room>,
    player: Single<(&Player, &mut Vitals)>,
    mut bonuses: Query<(Entity, &mut HealBonus)>,
    mut sounds: MessageWriter<SpatialCue>,
    mut numbers: MessageWriter<CombatNumber>,
) {
    let (actor, mut stats) = player.into_inner();
    let size = vec2(room.player.width, actor.height(&room));
    let center = actor.feet + Vec2::Y * size.y * 0.5;
    let half = (size + Vec2::splat(40. / TILE)) * 0.5;
    for (entity, mut bonus) in &mut bonuses {
        let touching = stats.health > 0. && (center - bonus.center).abs().cmplt(half).all();
        if let Some(amount) = bonus.step(time.delta_secs() * REFERENCE_HZ, touching) {
            let recovered = stats.recover_health(amount);
            sound_at(&mut sounds, bonus.center, "bonus1", 1.);
            if let Some(number) = CombatNumber::healing(recovered, center, &time) {
                numbers.write(number);
            }
        }
        if matches!(bonus.state, State::Taken(age) | State::Expired(age) if age > 25.) {
            commands.entity(entity).despawn();
        }
    }
}

#[test]
fn healing_bonus_is_taken_once_and_expires_before_late_contact() {
    for (difficulty, hp) in [(2, 100.), (3, 75.), (4, 50.)] {
        let mut bonus = HealBonus::new(Vec2::ZERO, 100., difficulty);
        assert_eq!(bonus.step(299., false), None);
        assert_eq!(bonus.step(0.5, true), Some(hp));
        assert_eq!(bonus.step(0.5, true), None);
        assert!(matches!(bonus.state, State::Taken(_)));
    }
    let mut bonus = HealBonus::new(Vec2::ZERO, 100., 2);
    assert_eq!(bonus.step(300., true), None);
    assert!(matches!(bonus.state, State::Expired(_)));
}
