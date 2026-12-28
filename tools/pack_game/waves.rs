use super::{Effect, Kind, Object, Path, Result, Room, expedition, read};
use expedition::{Wave, WaveMember};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Row {
    wave: usize,
    seconds: Option<u16>,
    id: String,
    hero: u8,
}

pub(super) fn compile(
    path: &Path,
    room: &Room,
    encounters: &BTreeMap<String, Object>,
) -> Result<Vec<Wave>> {
    if !room.objects.iter().any(|o| o.kind == Kind::EnemySpawn)
        || !room.objects.iter().any(|o| {
            o.kind == Kind::Button && o.actions.iter().any(|a| matches!(a, Effect::BeginWave))
        })
    {
        return Err(format!("missing wave gate or starter in {}", room.name).into());
    }
    let mut waves = Vec::new();
    for row in read::<Row>(&path.join("waves.csv"))? {
        if row.wave == waves.len() {
            waves.push(Wave {
                seconds: row.seconds,
                members: Vec::new(),
            });
        }
        let member = WaveMember {
            id: row.id,
            hero: row.hero,
        };
        if row.wave + 1 != waves.len()
            || row.seconds != waves[row.wave].seconds
            || row.seconds == Some(0)
            || member.hero > 4
            || !member.validate(encounters)
        {
            return Err(format!(
                "invalid wave {} actor {} in {}",
                row.wave, member.id, room.name
            )
            .into());
        }
        waves[row.wave].members.push(member);
    }
    if waves.is_empty() {
        return Err(format!("empty wave roster in {}", room.name).into());
    }
    Ok(waves)
}
