use super::{Result, read};
use rust_remains::{
    catalog::{Catalog, Kind, Role},
    pip_data::{Collection, Quest, QuestGrant, QuestStage},
};
use std::{fs, path::Path};

#[derive(serde::Deserialize)]
struct Definition {
    id: String,
    main: u8,
    xp: u32,
    skill_points: u32,
    reputation: i32,
    vendor: Option<String>,
    land: Option<String>,
    requires: Option<String>,
    skill: Option<String>,
    points: u8,
    unlock: Option<String>,
    intro: Option<String>,
    outro: Option<String>,
    manual: u8,
    next: String,
}

pub(super) fn compile(data: &Path, sounds: &Path, catalog: &Catalog) -> Result<Vec<Quest>> {
    let mut quests = Vec::new();
    for def in read::<Definition>(&data.join("quests.csv"))? {
        quests.push(Quest {
            id: def.id,
            main: def.main != 0,
            xp: def.xp,
            skill_points: def.skill_points,
            reputation: def.reputation,
            vendor: def.vendor,
            land: def.land,
            requires: def.requires,
            skill: match (def.skill, def.points) {
                (None, 0) => None,
                (Some(key), points @ 1..) => Some((key, points)),
                _ => return Err("incomplete vendor skill requirement".into()),
            },
            unlock: def.unlock,
            intro: def.intro,
            outro: def.outro,
            manual: def.manual != 0,
            next: def.next.split_terminator('|').map(str::to_owned).collect(),
            rewards: Vec::new(),
            deposits: Vec::new(),
            stages: Vec::new(),
        });
    }
    for quest in &quests {
        for next in &quest.next {
            if next == &quest.id || !quests.iter().any(|q| q.id == *next) {
                return Err(format!("invalid quest successor {}/{next}", quest.id).into());
            }
        }
    }
    for (quest, item, count, deposit) in
        read::<(String, String, u32, u8)>(&data.join("quest_rewards.csv"))?
    {
        let parent = quests
            .iter_mut()
            .find(|q| q.id == quest)
            .ok_or("unknown quest")?;
        let id = catalog
            .grant_id(&item)
            .ok_or_else(|| format!("unknown quest grant {quest}/{item}"))?;
        let entry = catalog.get(id);
        let kind = entry.role.kind();
        if count == 0 {
            return Err(format!("invalid quest grant {quest}/{item}").into());
        }
        let grants = if deposit == 1 {
            &mut parent.deposits
        } else {
            &mut parent.rewards
        };
        grants.push(QuestGrant {
            kind,
            name: entry.name.to_string(),
            variant: entry.variant,
            // Invent.take creates one equipment instance even when a
            // reward supplies an Item.kol larger than one.
            count: if kind == Kind::Item { count } else { 1 },
        });
    }
    for (
        quest,
        id,
        invisible,
        collect,
        count,
        consume,
        source,
        pay,
        report,
        hidden,
        optional,
        usable,
        result,
    ) in read::<(
        String,
        u8,
        u8,
        Option<String>,
        u32,
        u8,
        String,
        Option<u32>,
        u8,
        u8,
        u8,
        u8,
        u8,
    )>(&data.join("quest_stages.csv"))?
    {
        let parent = quests
            .iter_mut()
            .find(|q| q.id == quest)
            .ok_or("unknown quest")?;
        if id == 0 || parent.stages.iter().any(|s| s.id == id) {
            return Err(format!("invalid quest stage {quest}/{id}").into());
        }
        let collect = match collect {
            None if count == 0 && consume == 0 && source == "item" => None,
            Some(id) if count > 0 && source == "event" && consume == 0 => {
                Some(Collection::Event(id))
            }
            Some(id)
                if count == 1
                    && source == "weapon"
                    && catalog
                        .find(Kind::Weapon, &id, 0)
                        .is_some_and(|key| catalog.get(key).role == Role::Equipment) =>
            {
                Some(Collection::Weapon(id))
            }
            Some(id)
                if count > 0 && source == "item" && catalog.find(Kind::Item, &id, 0).is_some() =>
            {
                Some(Collection::Item(id))
            }
            _ => return Err(format!("invalid collection goal {quest}/{id}").into()),
        };
        if usable != 0
            && (consume != 0 || pay.is_some() || !matches!(collect, Some(Collection::Item(_))))
            || pay.is_some()
                && (consume != 0
                    || !matches!(collect, Some(Collection::Item(_)))
                    || catalog.find(Kind::Item, "money", 0).is_none())
            || report != 0 && (collect.is_some() || parent.stages.iter().any(|s| s.report))
            || (pay.is_some() || report != 0) && parent.vendor.is_none()
        {
            return Err(format!("invalid quest delivery {quest}/{id}").into());
        }
        parent.stages.push(QuestStage {
            quest,
            id,
            invisible: invisible != 0,
            hidden: hidden != 0,
            report: report != 0,
            optional: optional != 0,
            usable: usable != 0,
            result: result != 0,
            pay,
            collect,
            count,
            consume: consume != 0,
        });
    }
    for sound in ["quest", "quest_ok", "skill"] {
        fs::metadata(sounds.join(format!("{sound}.wav")))?;
    }
    Ok(quests)
}
