//! Transactions run between menu input and presentation, including while the
//! virtual clock is paused. The game clock resumes for dialogue, not for trade.
use super::*;
use crate::options::GameOptions;
use crate::progression::Progress;

#[derive(Message)]
pub(crate) struct VendorQuest {
    pub vendor: String,
    pub quest: String,
}

#[derive(Message)]
pub(crate) struct AcceptAllQuests;

#[derive(Message, Clone, Copy)]
pub(crate) enum QuestUpdate {
    Trade,
    Dialogue,
    Journal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskState {
    Available,
    Report,
    Give,
    Active,
    Done,
}

struct Delivery {
    item: crate::catalog::Id,
    paid: u32,
    count: u32,
    price: u32,
}

impl QuestStage {
    // Quest.chGive caps the shipment before displaying the action or paying.
    fn delivery(&self, journey: &Journey, catalog: &Catalog, bag: &Inventory) -> Option<Delivery> {
        let price = self.pay?;
        let item = self.item(catalog).expect("validated delivery item");
        let paid = self.recorded(journey);
        let count = bag.quantity(item).min(self.count - paid);
        (count > 0).then_some(Delivery {
            item,
            paid,
            count,
            price,
        })
    }
}

impl Quest {
    fn offered(&self, journey: &Journey, data: &PipData, progress: &Progress) -> bool {
        self.vendor.is_some()
            && self
                .skill
                .as_ref()
                .is_none_or(|(name, needed)| progress.points(name) >= u16::from(*needed))
            && self
                .requires
                .as_ref()
                .is_none_or(|key| journey.campaign.triggers.contains(key))
            && self.land.as_ref().is_none_or(|id| {
                journey.visited_land(id)
                    || journey
                        .campaign
                        .triggers
                        .contains(&format!("openland_{id}"))
                    || data
                        .destinations
                        .iter()
                        .any(|land| land.id == *id && progress.level >= land.recommended)
            })
    }

    pub(crate) fn bulk_available(
        &self,
        room: &Room,
        journey: &Journey,
        data: &PipData,
        progress: &Progress,
    ) -> bool {
        room.base && !self.manual && !self.active(journey) && self.offered(journey, data, progress)
    }

    fn refresh_stages(&self, journey: &mut Journey, catalog: &Catalog, bag: &Inventory) {
        for stage in &self.stages {
            stage.refresh(journey, catalog, bag);
        }
    }

    fn report(&self, complete: impl Fn(&QuestStage) -> bool) -> Option<&QuestStage> {
        let report = self.stages.iter().find(|s| s.report)?;
        self.stages
            .iter()
            .all(|s| s.report || s.optional || complete(s))
            .then_some(report)
    }

    pub(crate) fn task_state(
        &self,
        vendor: &str,
        journey: &Journey,
        data: &PipData,
        progress: &Progress,
        catalog: &Catalog,
        bag: &Inventory,
    ) -> Option<TaskState> {
        if self.vendor.as_deref() != Some(vendor) || !self.offered(journey, data, progress) {
            return None;
        }
        Some(if self.done(journey) {
            TaskState::Done
        } else if !self.active(journey) {
            TaskState::Available
        } else if self
            .report(|s| s.status(journey, catalog, bag).done)
            .is_some()
        {
            TaskState::Report
        } else if self
            .stages
            .iter()
            .any(|s| s.delivery(journey, catalog, bag).is_some())
        {
            TaskState::Give
        } else {
            TaskState::Active
        })
    }
}

impl Rewards<'_, '_> {
    fn offer(&mut self, quest: &Quest, journey: &mut Journey, catalog: &Catalog, sound: bool) {
        self.start(quest, journey, catalog, sound);
        quest.refresh_stages(journey, catalog, &self.player.0);
    }

    fn submit(&mut self, quest: &Quest, journey: &mut Journey, catalog: &Catalog) {
        // Give first, then check report. A single click may finish the last
        // shipment and report it, even for several different types of goods.
        for stage in &quest.stages {
            if let Some(shipment) = stage.delivery(journey, catalog, &self.player.0) {
                let count = self.player.0.remove_up_to(shipment.item, shipment.count);
                let delivered = shipment.paid + count;
                journey
                    .campaign
                    .objectives
                    .counts
                    .insert(stage.completion(), delivered);
                self.grant(
                    catalog,
                    GoodKind::Item,
                    "money",
                    0,
                    count.saturating_mul(shipment.price),
                );
                self.focus.withdrawn(shipment.item, count);
                if delivered == stage.count {
                    self.focus.notify("info/doneStage").name = Some(stage.name_key());
                }
            }
        }
        quest.refresh_stages(journey, catalog, &self.player.0);
        if let Some(report) = quest.report(|s| s.done(journey))
            && journey.campaign.triggers.insert(report.completion())
        {
            self.focus.notify("info/doneStage").name = Some(report.name_key());
        }
        if quest.objectives_met(journey) {
            self.finish(quest, journey, catalog);
        }
    }
}

pub(in crate::play) fn transact(
    mut visits: MessageReader<VendorQuest>,
    mut batch: MessageReader<AcceptAllQuests>,
    (mut journey, room): (ResMut<Journey>, Res<Room>),
    (data, catalog): (Res<PipData>, Res<Catalog>),
    options: Res<GameOptions>,
    mut dialogue: MessageWriter<StoryRequest>,
    mut updates: MessageWriter<QuestUpdate>,
    mut rewards: Rewards,
) {
    let mut trade = None;
    for visit in visits.read() {
        trade.get_or_insert(QuestUpdate::Trade);
        let Some(quest) = data.quests.iter().find(|q| q.id == visit.quest) else {
            continue;
        };
        // A previous order in this batch may have consumed the proof or goods.
        let line = match quest.task_state(
            &visit.vendor,
            &journey,
            &data,
            &rewards.player.1.progress,
            &catalog,
            &rewards.player.0,
        ) {
            Some(TaskState::Available) => {
                rewards.offer(quest, &mut journey, &catalog, true);
                quest.intro.as_ref()
            }
            Some(TaskState::Give | TaskState::Report) => {
                rewards.submit(quest, &mut journey, &catalog);
                quest.outro.as_ref().filter(|_| quest.done(&journey))
            }
            Some(TaskState::Active) => {
                quest.refresh_stages(&mut journey, &catalog, &rewards.player.0);
                continue;
            }
            Some(TaskState::Done) | None => continue,
        };
        if options.dialogue
            && let Some(id) = line
        {
            dialogue.write(StoryRequest::Dialog(id.clone()));
            trade = Some(QuestUpdate::Dialogue);
        }
    }
    if let Some(update) = trade {
        updates.write(update);
    }
    if batch.read().count() > 0 {
        for quest in &data.quests {
            if quest.bulk_available(&room, &journey, &data, &rewards.player.1.progress) {
                rewards.offer(quest, &mut journey, &catalog, false);
            }
        }
        updates.write(QuestUpdate::Journal);
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/play/quests/vendors.rs"]
mod tests;
