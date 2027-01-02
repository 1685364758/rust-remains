//! Target text for the current interaction layer.
use super::*;
use crate::{
    catalog::Kind,
    play::{LockAccess, WorkLayer},
    room::Object,
};

#[derive(Default)]
pub(super) struct Caption {
    pub state: String,
    pub color: Color,
    pub description: String,
    pub difficulty: Option<Difficulty>,
    pub pins: u32,
    pub bypass: Option<&'static str>,
    pub required: Option<(String, Color)>,
}

pub(super) enum Difficulty {
    Qualifier(String, Color),
    Chance(String, Color),
}

pub(super) fn describe(
    info: &HoverInfo,
    viewer: &ViewerItem<'_, '_>,
    charge_trap: Option<crate::room::Trap>,
    object: Option<&Object>,
    feet: Vec2,
    verb: &str,
) -> Caption {
    let keys = bindings(viewer.client, &info.keys);
    let tr = |key: &str| translate(&info.language, key, keys);
    let mut text = Caption {
        color: message_color(2),
        ..default()
    };
    if viewer.focus.carried.is_some() {
        if !info.preferences.telekinesis_hints {
            return text;
        }
        text.description = format!(
            "\n[{}] - {}",
            info.key(keys, Action::Telekinesis),
            tr("gui/drop")
        );
        return text;
    }
    let (bag, stats, actor) = (viewer.bag, viewer.stats, viewer.actor);
    let layer = match object {
        Some(obj) => obj.work_layer(stats),
        None => charge_trap.map_or(WorkLayer::Use, WorkLayer::Trap),
    };
    let (verb, state, color) = match layer {
        WorkLayer::Trap(trap) if trap.alarm => ("gui/shutoff", "gui/signal", 2),
        // Interact.update labels a trapped Box, not a mine itself.
        WorkLayer::Trap(_) if object.is_some_and(|obj| obj.box_priority > 0) => {
            ("gui/remine", "gui/mined", 5)
        }
        WorkLayer::Trap(_) => ("gui/remine", "", 2),
        WorkLayer::Lock(obj) => match (obj.lock.kind, obj.lock.level >= 100) {
            (0, _) => ("", "gui/lock", 2),
            (2, true) => ("gui/termunlock", "gui/block", 3),
            (2, false) => ("gui/termunlock", "gui/termlock", 2),
            (4, jammed) => ("gui/shutoff", "", if jammed { 3 } else { 2 }),
            (5, true) => ("gui/fixup", "gui/broken", 3),
            (5, false) => ("gui/fixup", "", 2),
            (_, true) => ("gui/unlock", "gui/zhopa", 3),
            (_, false) => ("gui/unlock", "gui/lock", 2),
        },
        WorkLayer::Use | WorkLayer::Snare => (verb, "", 2),
    };
    // Only the title, action and progress remain while holding. In
    // particular, "use key" is a prompt and never the ongoing action.
    if viewer.focus.working.is_some() {
        if !verb.is_empty() {
            text.description = format!("\n{}", tr(verb));
        }
        return text;
    }
    text.color = message_color(color);
    if let Some(obj) = object
        && !matches!(layer, WorkLayer::Trap(_))
    {
        if obj.opened && obj.is_loot_container() {
            text.state = format!(" [{}]", tr("gui/empty"));
            text.color = message_color(0);
            return text;
        }
        let sealed_prize = obj.prize && !obj.interactive;
        let sealed_lock = matches!(layer, WorkLayer::Lock(_))
            && obj.lock_key.is_empty()
            && (obj.lock.kind == 0
                || (!obj.interactive && obj.kind == ObjectKind::Door && obj.lock.level < 100));
        if !obj.opened && (sealed_prize || sealed_lock) {
            text.state = format!(" [{}]", tr("gui/lock"));
            if feet.distance_squared(actor.feet) <= crate::play::REACH.powi(2) {
                text.difficulty = Some(Difficulty::Qualifier(tr("gui/undef0"), message_color(3)));
            }
            return text;
        }
    }
    if !state.is_empty() {
        text.state = format!(" [{}]", tr(state));
    }
    if !viewer.focus.can_use {
        return text;
    }
    let key = info.key(keys, Action::Interact);
    let hold = |name: &str| format!("\n[{key}] ({}) - {}", tr("gui/hold"), tr(name));
    if let Some(obj) = object.filter(|_| !info.room.base) {
        text.bypass = obj
            .bypass(
                feet.distance(actor.feet),
                &info.journey,
                stats,
                bag,
                &info.catalog,
            )
            .map(|shortcut| shortcut.hint());
    }
    if let WorkLayer::Trap(trap) = layer {
        text.description = hold(verb);
        text.difficulty = relative_difficulty(i32::from(trap.level) - trap.skill(stats), tr);
        return text;
    }
    if let WorkLayer::Lock(obj) = layer {
        let lock = &obj.lock;
        let Some(access) = obj.lock_access(stats, bag, &info.catalog, &info.journey) else {
            if lock.kind == 0 && !obj.lock_key.is_empty() {
                let required = tr(&format!("item/{}", obj.lock_key));
                text.difficulty = Some(Difficulty::Qualifier(
                    format!("{} {required}", tr("gui/required")),
                    message_color(5),
                ));
            }
            return text;
        };
        if matches!(access, LockAccess::Key) {
            text.description = hold("gui/usekey");
            return text;
        }
        if info.room.base {
            return text;
        }
        if lock.kind == 1
            && let Some(id) = info.catalog.find(Kind::Item, "pin", 0)
        {
            text.pins = bag.quantity(id);
        }
        let LockAccess::Attempt(skill) = access else {
            let unknown = match lock.kind {
                1 => "gui/undef1",
                2 => "gui/undef2",
                _ => "gui/undef0",
            };
            text.difficulty = Some(Difficulty::Qualifier(tr(unknown), message_color(3)));
            return text;
        };
        text.description = hold(verb);
        if matches!(lock.kind, 1 | 2) {
            let chance = skill.map_or(0., |s| lock.base_chance(stats, s));
            text.difficulty = Some(lock_chance(chance));
            text.description
                .push_str(&format!("\n{}: ", tr("gui/chance")));
        } else if let Some(skill) = skill {
            text.difficulty = relative_difficulty(lock.level - skill, tr);
        }
        return text;
    }
    if !verb.is_empty() {
        if object.is_some_and(|obj| obj.hold_duration(&info.journey) > 0.) {
            text.description = hold(verb);
        } else {
            text.description = format!("\n[{key}] - {}", tr(verb));
            return text;
        }
    }
    if let Some(obj) = object.filter(|obj| !obj.consumes.is_empty()) {
        let item = tr(&format!("item/{}", obj.consumes));
        let owned = info
            .catalog
            .find(Kind::Item, &obj.consumes, 0)
            .map_or(0, |id| bag.quantity(id));
        text.required = Some(if owned == 0 {
            (
                format!("{}: {item} 0/1", tr("gui/required")),
                message_color(10),
            )
        } else {
            (format!("{item} {owned}/1"), text.color)
        });
    }
    text
}

// GUI.dif uses the skill gap for devices, alarms and repairs. Equal
// levels do not need a qualifier. Only locks and terminals use percentages.
fn relative_difficulty(gap: i32, tr: impl Fn(&str) -> String) -> Option<Difficulty> {
    let (key, color) = match gap {
        ..=-1 => ("gui/soft", 10),
        0 => return None,
        1 => ("gui/hard", 2),
        2 => ("gui/veryhard", 3),
        _ => ("gui/unreal", 5),
    };
    Some(Difficulty::Qualifier(tr(key), message_color(color)))
}

fn lock_chance(p: f32) -> Difficulty {
    let color = if p < 0.1 {
        message_color(5)
    } else if p < 0.3 {
        message_color(3)
    } else if p < 0.5 {
        message_color(2)
    } else {
        Color::srgb_u8(0, 255, 153)
    };
    Difficulty::Chance(format!("{}%", (p * 100.).round()), color)
}

#[test]
fn interaction_labels_use_the_mouse_only_after_both_keys_are_cleared() {
    use crate::input::{InputButton, rebind::assign_slot};
    use Action::{Interact, Telekinesis};

    let mut keys = Bindings::default();
    let mut texts = crate::story::data::Texts::default();
    texts.mouse.insert("rmb".into(), "RMB".into());
    let secondary = InputButton::Key(KeyCode::KeyE);
    assign_slot(&mut keys, Telekinesis, true, Some(secondary)).unwrap();
    assert_eq!(texts.action_name(&keys, Interact), "???");
    assign_slot(&mut keys, Telekinesis, false, None).unwrap();
    assert_eq!(texts.action_name(&keys, Telekinesis), "E");
    assign_slot(&mut keys, Telekinesis, true, None).unwrap();
    assert_eq!(texts.action_name(&keys, Telekinesis), "RMB");
}

#[test]
fn difficulty_tints_only_the_qualifier_and_leaves_percentages_unwrapped() {
    let label = |gap| relative_difficulty(gap, str::to_owned);
    assert!(label(0).is_none());
    assert!(matches!(
        label(2),
        Some(Difficulty::Qualifier(text, tint)) if text == "gui/veryhard" && tint == message_color(3)
    ));
    assert!(matches!(
        lock_chance(0.25),
        Difficulty::Chance(text, tint) if text == "25%" && tint == message_color(3)
    ));
}
