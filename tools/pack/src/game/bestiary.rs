//! Bind the ordered journal to compiled actor art. Combat code is not
//! required to construct a page, including for a species no longer on screen.
use super::{Path, Result, read};
use rust_remains::pip_data::{BestiaryEntry, BestiaryFact, BestiaryIcon, BestiaryKind};
use std::collections::BTreeMap;

pub(super) fn compile(data: &Path, art: &Path) -> Result<Vec<BestiaryEntry>> {
    use BestiaryFact::*;
    let mut portraits = BTreeMap::new();
    for (id, path, x, y, w, h) in
        read::<(String, String, f32, f32, f32, f32)>(&art.join("creatures/bestiary.csv"))?
    {
        let icon = BestiaryIcon {
            path,
            origin: [x, y],
            size: [w, h],
        };
        if !icon.size.iter().all(|v| v.is_finite() && *v > 0.)
            || portraits.insert(id, icon).is_some()
        {
            return Err("invalid field guide portrait".into());
        }
    }
    let mut facts = BTreeMap::<String, Vec<BestiaryFact>>::new();
    for (id, stat, value, detail) in
        read::<(String, String, String, String)>(&data.join("bestiary_facts.csv"))?
    {
        let fact = match stat.as_str() {
            "hp" => Health(value.parse()?),
            "skin" => Skin(value.parse()?),
            "armor" | "marmor" => Armor {
                magic: stat == "marmor",
                value: value.parse()?,
                coverage: detail.parse()?,
            },
            "melee" | "ranged" => Attack {
                ranged: stat == "ranged",
                kind: detail.parse()?,
                damage: value.parse()?,
            },
            "weapon" => Weapon {
                id: detail,
                damage: value.parse()?,
            },
            "dodge" => Dodge(value.parse()?),
            "observation" => Observation(value.parse()?),
            "accuracy" => Accuracy(value.parse()?),
            "resistance" => Resistance {
                kind: detail.parse()?,
                percent: value.parse()?,
            },
            _ => return Err(format!("unknown field guide attribute {id}/{stat}").into()),
        };
        facts.entry(id).or_default().push(fact);
    }
    let mut entries = Vec::new();
    for (id, kind, step) in read::<(String, BestiaryKind, u16)>(&data.join("bestiary.csv"))? {
        let icon = portraits.remove(&id);
        if (kind == BestiaryKind::Species) != icon.is_some() {
            return Err(format!("invalid portrait for {id}").into());
        }
        entries.push(BestiaryEntry {
            facts: facts.remove(&id).unwrap_or_default(),
            id,
            kind,
            step,
            icon,
        });
    }
    if !facts.is_empty() || !portraits.is_empty() {
        return Err("orphaned field guide data".into());
    }
    Ok(entries)
}
