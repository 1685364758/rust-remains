//! Cross-room scripts run on the host. Local actions keep their source
//! even if a conversation waits through a room handoff.
use super::*;
use crate::story::RoomScript;

pub(super) fn consumed(
    mut requests: ResMut<Messages<StoryRequest>>,
    mut levels: ResMut<Messages<LevelUp>>,
) {
    requests.clear();
    levels.clear();
}

pub(super) fn relay(from: &mut World, to: &mut World) {
    if from.resource::<Messages<StoryRequest>>().is_empty() {
        return;
    }
    let at = from.resource::<Journey>().scene.at;
    // A camp owns its land. A sibling room borrowed the parent land for
    // its step and has already returned it.
    let region = from
        .get_resource::<Room>()
        .unwrap_or_else(|| to.resource())
        .region
        .clone();
    let mut requests = from.resource_mut::<Messages<StoryRequest>>();
    to.write_message_batch(requests.drain().map(|request| {
        match request {
            StoryRequest::Script { .. } => StoryRequest::FromRoom(
                RoomScript {
                    region: region.clone(),
                    at,
                    request,
                }
                .into(),
            ),
            other => other,
        }
    }));
}

pub(super) fn pending(story: Res<StoryState>) -> bool {
    !story.room_commands.is_empty()
}

impl Journey {
    // Only the active expedition has a floor exit. A camp can occupy the
    // same grid coordinates without unlocking that expedition's next floor.
    pub(in crate::play) fn clear_exit(&mut self, region: &str, at: RoomKey) {
        if self.region_id == region
            && self.region.exit == Some(at)
            && let Some(run) = self.campaign.runs.get_mut(region)
        {
            run.cleared = true;
        }
    }

    pub(in crate::play) fn mark_passed(&mut self, region: &str) {
        self.campaign.triggers.insert(format!("passed_{region}"));
    }
}

pub(super) fn dispatch(main: &mut World) {
    main.resource_scope(|main, mut story: Mut<StoryState>| {
        for (source, command) in story.room_commands.drain(..) {
            // A guest may leave before the host finishes the dialogue.
            // Campaign progress must not wait for anyone to revisit the room.
            match command {
                StoryCommand::Passed => {
                    main.resource_mut::<Journey>().mark_passed(&source.region);
                    continue;
                }
                StoryCommand::UpLand => {
                    main.resource_mut::<Journey>()
                        .clear_exit(&source.region, source.at);
                    continue;
                }
                _ => {}
            }
            if main.resource::<Room>().region == source.region {
                send(main, source.at, command);
                continue;
            }
            #[cfg(feature = "client")]
            if let Some(camp) = main.resource_mut::<Rooms>().camps.get_mut(&source.region) {
                send(camp, source.at, command);
                continue;
            }
            warn!(
                "Script target was unloaded: {} {:?}",
                source.region, source.at
            );
        }
    });
}

fn send(land: &mut World, at: RoomKey, command: StoryCommand) {
    if land.resource::<Journey>().scene.at == at {
        land.write_message(command);
    } else if let Some(other) = land.resource_mut::<Rooms>().live.get_mut(&at) {
        other.write_message(command);
    } else {
        // Unoccupied rooms already resume their pending switches on entry.
        land.resource_mut::<Journey>()
            .rooms
            .entry(at)
            .or_default()
            .motion
            .pending
            .push(Trigger::ResumeScript(Box::new(command)));
    }
}
