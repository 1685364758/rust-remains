//! Physical contact with a closed door, shared by live AI and responders
//! travelling in an adjacent room. Each strike uses the normal wall rules.
use super::*;
use crate::breakable::{WallChanges, WallHit};
use crate::room::{Object, Tile};

pub(crate) enum DoorContact {
    Push(usize),
    Strike(WallHit),
}

// The break itself has its own sound. Compare committed HP so a second
// attacker reaching an already breached doorway cannot produce a phantom hit.
fn impact(before: Tile, after: Tile) -> Option<(&'static str, f32)> {
    if !after.solid || after.hp >= before.hp {
        return None;
    }
    let (key, gain) = crate::play::impact_sound(before.mat, 0)?;
    Some((key, gain * crate::play::impact_gain(before.hp - after.hp)))
}

pub(super) fn strike(commands: &mut Commands, hit: WallHit) {
    commands.queue(move |world: &mut World| {
        world.resource_scope(|world, mut changes: Mut<WallChanges>| {
            let mut room = world.resource_mut::<Room>();
            let cell = hit.cell;
            let before = room.tile(cell.x, cell.y);
            changes.strike(&mut room, hit);
            if let Some((key, gain)) = impact(before, room.tile(cell.x, cell.y)) {
                world.write_message(SpatialCue(
                    Cue(key.into(), gain),
                    cell.as_vec2() + Vec2::splat(0.5),
                ));
            }
        });
    });
}

impl Brain {
    pub(super) fn breach_target(&self) -> bool {
        self.tracking
            || self.retaliation.is_some()
            || self.following().is_some_and(|trail| trail.follows_player())
    }

    pub(super) fn door_force(&self, stats: &Stats, obj: &Object) -> f32 {
        if !self.breach_target() {
            return 0.;
        }
        match stats.rig {
            Rig::Hellhound => self.hound_force(obj),
            Rig::Necros | Rig::Spectre => 20.,
            _ if stats.ghoul && stats.ghoul_power == 6 => 50.,
            _ if stats.ghoul => 20.,
            // Boss charges and rotor blades already resolve their own impacts.
            _ => 0.,
        }
    }

    pub(super) fn door_contact(
        &mut self,
        stats: &Stats,
        body: &Body,
        contacts: &Contacts,
        center: Vec2,
        damage: f32,
    ) -> Option<DoorContact> {
        if body.lifted || self.thrown != 0 || self.stun != 0 || self.shock != 0 || self.collapsing()
        {
            return None;
        }
        let room = body.room;
        let chasing = self.following().is_some() || self.tracking || self.mode.chasing();
        let cell = contacts
            .side
            .filter(|cell| room.tile(cell.x, cell.y).door_index().is_some())
            .or_else(|| {
                // Only a hatch on the way to the target counts. Standing
                // on a door while pursuing along a corridor is not a hit.
                let dy = self.target.y - center.y;
                if !chasing || dy.abs() <= body.size.y * 0.5 || self.velocity.y != 0. {
                    return None;
                }
                let y = center.y + (body.size.y * 0.5 + 1. / TILE).copysign(dy);
                Some(vec2(center.x, y).floor().as_ivec2())
            })?;
        let tile = room.tile(cell.x, cell.y);
        let index = tile.door_index()?;
        let door = &room.objects[index];
        if !tile.solid || !door.enabled || door.broken || door.opened {
            return None;
        }
        if self.passage(stats, body, cell).is_some() {
            self.wall = None;
            return Some(DoorContact::Push(index));
        }
        let toward = self.target - center;
        let contact = cell.as_vec2() + Vec2::splat(0.5) - center;
        if !chasing
            || contact.dot(toward) <= 0.
            || stats.fixed
            || damage <= 0.
            || body.wet
            || self.phasing()
            || door.lock.kind == 4
            || self.anchor.is_some()
        {
            return None;
        }
        // Touching at simulation rate must never turn into 128 hits/s.
        let hit = WallHit {
            impulse: bevy::prelude::Vec2::ZERO,
            cell,
            damage,
            decal: 4,
            point: None,
            audible: true,
        };
        if hit.effective_damage(&tile).is_none() {
            if self.following().is_some() {
                self.rest_pursuit();
            }
            return None;
        }
        // A reachable door is still the target between blows, not a detour.
        if contacts.side == Some(cell) {
            self.wall = None;
        }
        if self.door_recovery > 0. {
            return None;
        }
        self.door_recovery = f32::from(STRIKE_FRAMES);
        Some(DoorContact::Strike(hit))
    }
}

impl DoorContact {
    pub(crate) fn apply_at_rest(
        self,
        room: &mut Room,
        mut play: impl FnMut(&str, f32),
    ) -> Option<usize> {
        match self {
            Self::Push(index) => {
                play(&room.objects[index].open_sound, 1.);
                room.push_door(index);
            }
            Self::Strike(hit) => {
                let before = room.tile(hit.cell.x, hit.cell.y);
                let index = before.door_index()?;
                if crate::breakable::apply_hit(room, &hit) {
                    play(&room.objects[index].die_sound, 1.);
                    return Some(index);
                }
                if let Some((key, gain)) = impact(before, room.tile(hit.cell.x, hit.cell.y)) {
                    play(key, gain);
                }
            }
        }
        None
    }
}

#[test]
fn only_confirmed_breachers_attack_closed_doors() {
    let mut brain = Brain {
        mode: Mode::Search,
        memory: MEMORY,
        ..default()
    };
    assert!(!brain.breach_target());
    brain.tracking = true;
    assert!(brain.breach_target());
    brain.tracking = false;
    brain.register_hit(Some(Offender::Player), Vec2::ZERO, Vec2::X);
    assert!(brain.breach_target());
}

#[test]
#[ignore = "requires the compiled Enclave doors and creatures"]
fn hellhound_door_hits_only_sound_while_the_door_survives() {
    let game = crate::content::test_game();
    let data: CreatureData = game.decode("creatures").unwrap();
    let books: BTreeMap<String, crate::room::expedition::Library> =
        game.decode("libraries").unwrap();
    let base = &books["random_encl"];
    let hound = &base.encounters["hellhound1"];
    let stats = &data.entries[&hound.id].stats;
    let mut room = super::tests::arena();
    let mut door = base
        .templates
        .iter()
        .flat_map(|t| &t.room.objects)
        .find(|o| o.id == "encldoor" && o.enabled && o.lock.kind != 4)
        .unwrap()
        .clone();
    door.center = [4.5, 2.5];
    door.size = [1., 3.];
    room.objects.push(door);
    room.set_door(0, false);
    let mut brain = Brain {
        target: vec2(6., 2.),
        last_hp: hound.full_health(),
        tracking: true,
        ..default()
    };
    let force = brain.door_force(stats, hound);
    let body = Body {
        room: &room,
        feet: vec2(3.5, 1.),
        size: vec2(1., 2.),
        wet: false,
        lifted: false,
    };
    let contacts = Contacts {
        side: Some(ivec2(4, 1)),
        ..default()
    };
    let attempt = |b: &mut Brain| b.door_contact(stats, &body, &contacts, vec2(3.5, 2.), force);
    let mut world = World::new();
    world.insert_resource(room.clone());
    world.init_resource::<WallChanges>();
    world.init_resource::<Messages<SpatialCue>>();
    let mut adjacent = room.clone();
    let mut heard = Vec::new();
    // The fifth hit was requested before the fourth one opened the door.
    for _ in 0..5 {
        brain.door_recovery = 0.;
        let Some(DoorContact::Strike(hit)) = attempt(&mut brain) else {
            panic!()
        };
        assert!(attempt(&mut brain).is_none());
        strike(&mut world.commands(), hit);
        brain.door_recovery = 0.;
        attempt(&mut brain)
            .unwrap()
            .apply_at_rest(&mut adjacent, |key, _| heard.push(key.to_owned()));
    }
    world.flush();
    assert!(world.resource::<Room>().objects[0].broken && adjacent.objects[0].broken);
    assert_eq!(world.resource::<Messages<SpatialCue>>().len(), 3);
    assert_eq!(
        heard,
        ["hit_metal", "hit_metal", "hit_metal", "break_metal"]
    );
    brain.last_hp *= 0.3;
    assert_eq!(brain.door_force(stats, hound), 5000.);
}
