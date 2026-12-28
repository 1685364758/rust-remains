//! Control preferences belong to the local player, independently of save slots.
use super::{Action, Bindings, InputButton};
use bevy::prelude::*;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;

// Row order is a UI choice. Profiles and localized hints use stable IDs.
pub const EDITABLE: [(Action, &str); 53] = [
    (Action::Left, "keyLeft"),
    (Action::Right, "keyRight"),
    (Action::Up, "keyBeUp"),
    (Action::Down, "keySit"),
    (Action::Jump, "keyJump"),
    (Action::Run, "keyRun"),
    (Action::Dash, "keyDash"),
    (Action::Hover, "keyHover"),
    (Action::Interact, "keyAction"),
    (Action::Telekinesis, "keyTele"),
    (Action::Punch, "keyPunch"),
    (Action::Crack, "keyCrack"),
    (Action::Inventory, "keyInvent"),
    (Action::Status, "keyStatus"),
    (Action::Skills, "keySkills"),
    (Action::Medical, "keyMed"),
    (Action::Map, "keyMap"),
    (Action::Quest, "keyQuest"),
    (Action::Pip, "keyPip"),
    (Action::UseItem, "keyItem"),
    (Action::ItemPrevious, "keyItemPrev"),
    (Action::ItemNext, "keyItemNext"),
    (Action::QuickHeal, "keyPot"),
    (Action::QuickMana, "keyMana"),
    (Action::Reload, "keyReload"),
    (Action::Attack, "keyAttack"),
    (Action::Throw, "keyGrenad"),
    (Action::Magic, "keyMagic"),
    (Action::Defend, "keyDef"),
    (Action::Pet, "keyPet"),
    (Action::Armor, "keyArmor"),
    (Action::Sats, "keySats"),
    (Action::SelectPrevious, "keyScrUp"),
    (Action::SelectNext, "keyScrDown"),
    (Action::Look, "keyLook"),
    (Action::Zoom, "keyZoom"),
    (Action::Fullscreen, "keyFull"),
    (Action::Shortcut1, "keyWeapon1"),
    (Action::Shortcut2, "keyWeapon2"),
    (Action::Shortcut3, "keyWeapon3"),
    (Action::Shortcut4, "keyWeapon4"),
    (Action::Shortcut5, "keyWeapon5"),
    (Action::Shortcut6, "keyWeapon6"),
    (Action::Shortcut7, "keyWeapon7"),
    (Action::Shortcut8, "keyWeapon8"),
    (Action::Shortcut9, "keyWeapon9"),
    (Action::Shortcut10, "keyWeapon10"),
    (Action::Shortcut11, "keyWeapon11"),
    (Action::Shortcut12, "keyWeapon12"),
    (Action::Spell1, "keySpell1"),
    (Action::Spell2, "keySpell2"),
    (Action::Spell3, "keySpell3"),
    (Action::Spell4, "keySpell4"),
];

pub(crate) fn action_for(id: &str) -> Option<Action> {
    EDITABLE
        .iter()
        .find_map(|&(action, key)| (key == id).then_some(action))
}

// Stable physical key names on disk. The same list excludes system keys and
// the menu's cancel/reset buttons during both capture and profile loading.
macro_rules! buttons {
    ($($key:ident),+ $(,)?) => {
        &[
            $((InputButton::Key(KeyCode::$key), stringify!($key)),)+
            (InputButton::Mouse(MouseButton::Back), "MouseBack"),
            (InputButton::Mouse(MouseButton::Forward), "MouseForward"),
        ]
    };
}

#[rustfmt::skip]
const BUTTONS: &[(InputButton, &str)] = buttons![
    KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM,
    KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    Backslash, BracketLeft, BracketRight, Comma, Equal, IntlBackslash,
    IntlRo, IntlYen, Minus, Period, Quote, Semicolon, Slash, Backspace, Enter, Space,
    ShiftLeft, ShiftRight, ControlLeft, ControlRight, AltLeft, AltRight,
    ArrowUp, ArrowDown, ArrowLeft, ArrowRight, PageUp, PageDown, Home, End, Insert,
    Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8,
    Numpad9, NumpadAdd, NumpadSubtract, NumpadMultiply, NumpadDivide, NumpadEnter,
    NumpadComma, NumpadDecimal, NumpadEqual,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F12,
    F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24,
];

#[derive(Debug)]
pub struct Conflict;

fn bound(bindings: &Bindings, action: Action) -> impl Iterator<Item = InputButton> + '_ {
    bindings
        .0
        .iter()
        .filter_map(move |(&button, &owner)| (action == owner).then_some(button))
}

// The port reserves these buttons for built-in mouse gestures. An editable
// key can share the action, but changing a key never takes away the gesture.
fn fixed(button: InputButton) -> bool {
    !matches!(
        button,
        InputButton::Key(_) | InputButton::Mouse(MouseButton::Back | MouseButton::Forward)
    )
}

pub fn primary(bindings: &Bindings, action: Action) -> Option<InputButton> {
    bound(bindings, action)
        .filter(|button| !fixed(*button) && bindings.1.get(&action) != Some(button))
        .min_by_key(|button| match button {
            InputButton::Key(code) => Some(*code),
            _ => None,
        })
}

pub(crate) fn hint(keys: &Bindings, action: Action) -> Option<InputButton> {
    primary(keys, action).or_else(|| keys.1.get(&action).copied())
}

pub(crate) fn binding(keys: &Bindings, action: Action) -> String {
    name(keys, action, hint(keys, action))
}

pub(crate) fn slot_name(keys: &Bindings, action: Action, second: bool) -> String {
    name(
        keys,
        action,
        if second {
            keys.1.get(&action).copied()
        } else {
            primary(keys, action)
        },
    )
}

/// Keep the AS default mouse icons in their own columns, never move one to
/// the other column just because a keyboard binding was cleared.
pub(crate) fn slot_mouse(keys: &Bindings, action: Action, second: bool) -> Option<&'static str> {
    (second == matches!(action, Action::Telekinesis | Action::Sats))
        .then(|| keys.mouse_icon(action))
        .flatten()
}

fn name(keys: &Bindings, action: Action, button: Option<InputButton>) -> String {
    use KeyCode::*;
    match button {
        Some(InputButton::Key(ShiftLeft | ShiftRight))
            if [ShiftLeft, ShiftRight]
                .into_iter()
                .map(InputButton::Key)
                .all(|k| keys.0.get(&k) == Some(&action) && keys.1.get(&action) != Some(&k)) =>
        {
            "Shift".into()
        }
        Some(InputButton::Key(code)) => match code {
            ShiftLeft => "LShift".into(),
            ShiftRight => "RShift".into(),
            ControlLeft => "LCtrl".into(),
            ControlRight => "RCtrl".into(),
            AltLeft => "LAlt".into(),
            AltRight => "RAlt".into(),
            Backquote => "`".into(),
            Backslash => "\\".into(),
            BracketLeft => "[".into(),
            BracketRight => "]".into(),
            Comma => ",".into(),
            Equal => "=".into(),
            Minus => "-".into(),
            Period => ".".into(),
            Quote => "'".into(),
            Semicolon => ";".into(),
            Slash => "/".into(),
            _ => format!("{code:?}")
                .trim_start_matches("Key")
                .trim_start_matches("Digit")
                .to_owned(),
        },
        Some(InputButton::Mouse(MouseButton::Back)) => "Mouse4".into(),
        Some(InputButton::Mouse(MouseButton::Forward)) => "Mouse5".into(),
        _ => String::new(),
    }
}

/// Ctr.retKey keeps an assigned slot visible even after its key is cleared.
/// The modifier precedes the keycap or the bare unbound marker.
pub(crate) fn shortcut_label(keys: &Bindings, slot: u8) -> String {
    use KeyCode::*;
    let (action, shifted) = super::Controls::shortcut(slot).expect("valid shortcut slot");
    let prefix = if shifted { "^" } else { "" };
    let Some(button) = hint(keys, action) else {
        return format!("{prefix}???");
    };
    let key = match button {
        InputButton::Key(code) => match code {
            Backspace => "Bksp".into(),
            PageDown => "PgDn".into(),
            PageUp => "PgUp".into(),
            NumpadAdd => "Num+".into(),
            NumpadSubtract => "Num-".into(),
            NumpadMultiply => "Num*".into(),
            NumpadDivide => "Num/".into(),
            NumpadEqual => "Num=".into(),
            NumpadDecimal => "Num.".into(),
            NumpadComma => "Num,".into(),
            NumpadEnter => "NumEnt".into(),
            IntlBackslash => "Intl\\".into(),
            IntlRo => "IntlRo".into(),
            IntlYen => "IntlY".into(),
            _ => name(keys, action, Some(button))
                .trim_start_matches("Arrow")
                .replace("Numpad", "Num"),
        },
        _ => name(keys, action, Some(button)),
    };
    format!("{prefix}[{key}]")
}

fn clear_slot(bindings: &mut Bindings, action: Action, second: bool) {
    if second {
        if let Some(button) = bindings.1.remove(&action) {
            bindings.0.remove(&button);
        }
    } else {
        let alternate = bindings.1.get(&action).copied();
        bindings.0.retain(|&button, owner| {
            fixed(button) || *owner != action || Some(button) == alternate
        });
    }
}

pub fn assign_slot(
    bindings: &mut Bindings,
    action: Action,
    second: bool,
    button: Option<InputButton>,
) -> Result<(), Conflict> {
    if !EDITABLE.iter().any(|&(a, _)| a == action)
        || button.is_some_and(|b| !BUTTONS.iter().any(|&(key, _)| key == b))
    {
        return Err(Conflict);
    }
    clear_slot(bindings, action, second);
    if let Some(b) = button {
        // PipPageOpt moves a key rather than leaving the old slot active.
        if let Some(&owner) = bindings.0.get(&b) {
            bindings.0.remove(&b);
            if bindings.1.get(&owner) == Some(&b) {
                bindings.1.remove(&owner);
            }
        }
        bindings.0.insert(b, action);
        if second {
            bindings.1.insert(action, b);
        }
    }
    Ok(())
}

pub fn reset(bindings: &mut Bindings) {
    bindings.1.clear();
    let editable = |a| EDITABLE.iter().any(|&(action, _)| action == a);
    bindings.0.retain(|_, a| !editable(*a));
    bindings.0.extend(
        Bindings::default()
            .0
            .into_iter()
            .filter(|&(_, a)| editable(a)),
    );
}

type Overrides<'a> = Vec<(&'a str, &'a str)>;

fn overrides(bindings: &Bindings) -> Vec<(String, &'static str)> {
    let defaults = Bindings::default();
    EDITABLE
        .into_iter()
        .filter_map(|(action, id)| {
            let key = primary(bindings, action);
            // An empty first slot can be intentional; a key moved to the
            // alternate slot no longer counts as the default primary key.
            if key == primary(&defaults, action)
                && bound(&defaults, action).all(|b| {
                    bindings.0.get(&b) == Some(&action) && bindings.1.get(&action) != Some(&b)
                })
            {
                return None;
            }
            let name = if let Some(key) = key {
                BUTTONS.iter().find(|&&(b, _)| b == key)?.1
            } else if primary(&defaults, action).is_some() {
                ""
            } else {
                return None;
            };
            Some((id.to_owned(), name))
        })
        .chain(EDITABLE.into_iter().filter_map(|(action, id)| {
            let key = bindings.1.get(&action)?;
            let &(_, name) = BUTTONS.iter().find(|(b, _)| b == key)?;
            Some((format!("{id}/2"), name))
        }))
        .collect()
}

impl Serialize for Bindings {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        overrides(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Bindings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let rows = Overrides::deserialize(deserializer)?;
        restore(rows).map_err(|_| serde::de::Error::custom("invalid key bindings"))
    }
}

fn restore(rows: Overrides<'_>) -> Result<Bindings, Conflict> {
    if rows.len() > 2 * EDITABLE.len() {
        return Err(Conflict);
    }
    let mut edits = HashMap::new();
    let mut secondary = HashMap::new();
    for (id, name) in rows {
        let second = id.strip_suffix("/2");
        let action = action_for(second.unwrap_or(id)).ok_or(Conflict)?;
        let key = if name.is_empty() && second.is_none() {
            None
        } else {
            Some(BUTTONS.iter().find(|&&(_, k)| k == name).ok_or(Conflict)?.0)
        };
        let target = if second.is_some() {
            &mut secondary
        } else {
            &mut edits
        };
        if target.insert(action, key).is_some() {
            return Err(Conflict);
        }
    }
    // Release all edited rows together so swapped keys load in either order.
    let mut next = Bindings::default();
    next.0
        .retain(|&button, action| fixed(button) || !edits.contains_key(action));
    for (second, rows) in [(false, edits), (true, secondary)] {
        for (action, button) in rows {
            // A persisted profile is a snapshot, not a sequence of edits.
            if button.is_some_and(|b| next.0.contains_key(&b)) {
                return Err(Conflict);
            }
            assign_slot(&mut next, action, second, button)?;
        }
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::{Action::*, InputButton::*, *};
    use KeyCode::*;

    fn assign(keys: &mut Bindings, action: Action, key: InputButton) -> Result<(), Conflict> {
        assign_slot(keys, action, false, Some(key))
    }

    #[test]
    fn reset_restores_both_modifiers_without_partial_edits() {
        let mut bindings = Bindings::default();
        assign(&mut bindings, Run, Key(ControlLeft)).unwrap();
        assign(&mut bindings, Hover, Key(ShiftRight)).unwrap();
        assert_eq!(primary(&bindings, Run), Some(Key(ControlLeft)));
        assert!(!bindings.0.contains_key(&Key(ShiftLeft)));
        for key in [Escape, Delete, Tab, SuperLeft, F11] {
            assert!(assign(&mut bindings, Hover, Key(key)).is_err());
        }
        assert_eq!(primary(&bindings, Hover), Some(Key(ShiftRight)));
        reset(&mut bindings);
        assert_eq!(bindings.0, Bindings::default().0);
    }

    #[test]
    fn secondary_slot_moves_a_key_and_works_alongside_the_mouse() {
        use super::super::Pending;
        use bevy::input::ButtonState::*;
        let mut keys = Bindings::default();
        let button = Key(KeyE);
        assign_slot(&mut keys, Telekinesis, true, Some(button)).unwrap();
        assert_eq!(slot_name(&keys, Telekinesis, false), "Q");
        assert_eq!(slot_name(&keys, Telekinesis, true), "E");
        assert!(primary(&keys, Interact).is_none());
        let bytes = postcard::to_allocvec(&keys).unwrap();
        let mut keys = postcard::from_bytes::<Bindings>(&bytes).unwrap();
        let mouse = Mouse(MouseButton::Right);
        let mut input = Pending::default();
        for (b, state) in [
            (button, Pressed),
            (mouse, Pressed),
            (button, Released),
            (mouse, Released),
        ] {
            input.button(b, state, &keys, std::time::Duration::ZERO, None);
        }
        assert_eq!(
            input
                .edges
                .iter()
                .map(|e| (e.action, e.state))
                .collect::<Vec<_>>(),
            [(Telekinesis, Pressed), (Telekinesis, Released)]
        );
        assign_slot(&mut keys, Telekinesis, false, None).unwrap();
        let bytes = postcard::to_allocvec(&keys).unwrap();
        let mut keys = postcard::from_bytes::<Bindings>(&bytes).unwrap();
        assert!(primary(&keys, Telekinesis).is_none());
        assert_eq!(binding(&keys, Telekinesis), "E");
        assign_slot(&mut keys, Telekinesis, true, None).unwrap();
        assert_eq!(keys.0.get(&mouse), Some(&Telekinesis));
        assert_eq!(slot_mouse(&keys, Telekinesis, true), Some("rmb"));
    }

    #[test]
    fn spell_slots_respect_existing_custom_keys_and_share_their_hud_names() {
        let mut keys = Bindings::default();
        assign(&mut keys, Dash, Key(KeyX)).unwrap();
        assert_eq!(primary(&keys, Dash), Some(Key(KeyX)));
        assert_eq!(shortcut_label(&keys, 25), "[Z]");
        assert_eq!(shortcut_label(&keys, 26), "???");
        assert_eq!(slot_name(&keys, Spell2, false), "");
        assign(&mut keys, Spell4, Key(Numpad5)).unwrap();
        assert_eq!(shortcut_label(&keys, 28), "[Num5]");
        assert_eq!(shortcut_label(&keys, 31), "[C]");
        let bytes = postcard::to_allocvec(&keys).unwrap();
        assert_eq!(postcard::from_bytes::<Bindings>(&bytes).unwrap().0, keys.0);
    }

    #[test]
    fn profile_keeps_key_swaps_and_rejects_invalid_rows() {
        let mut bindings = Bindings::default();
        assign(&mut bindings, Left, Key(ArrowLeft)).unwrap();
        assign(&mut bindings, Right, Key(KeyA)).unwrap();
        assign(&mut bindings, Left, Key(KeyD)).unwrap();
        assign(&mut bindings, Run, Key(ShiftLeft)).unwrap();
        assign(&mut bindings, Dash, Mouse(MouseButton::Back)).unwrap();
        assign(&mut bindings, Telekinesis, Mouse(MouseButton::Forward)).unwrap();
        assign(&mut bindings, Crack, Key(KeyQ)).unwrap();
        assign(&mut bindings, Shortcut3, Key(NumpadSubtract)).unwrap();
        assign(&mut bindings, SelectNext, Key(PageDown)).unwrap();
        assign(&mut bindings, Pip, Key(Backspace)).unwrap();
        assign(&mut bindings, Pet, Key(ArrowUp)).unwrap();
        assign_slot(&mut bindings, Pet, true, Some(Key(ArrowDown))).unwrap();
        assert_eq!(primary(&bindings, Pet), Some(Key(ArrowUp)));
        assert_eq!(action_for("keyPet"), Some(Pet));
        assert!(!bindings.0.contains_key(&Key(KeyU)));
        assert_eq!(shortcut_label(&bindings, 15), "^[Num-]");
        assert_eq!(primary(&bindings, SelectNext), Some(Key(PageDown)));
        assert_eq!(bindings.0.get(&WheelDown), Some(&SelectNext));
        assert!(!bindings.0.contains_key(&Key(Tab)));
        assert_eq!(
            bindings.0.get(&Mouse(MouseButton::Right)),
            Some(&Telekinesis)
        );
        assert_eq!(
            primary(&bindings, Telekinesis),
            Some(Mouse(MouseButton::Forward))
        );
        let bytes = postcard::to_allocvec(&bindings).unwrap();
        assert_eq!(
            postcard::from_bytes::<Bindings>(&bytes).unwrap().0,
            bindings.0
        );
        for bad in [
            ("keyDash", "MouseForward"),
            ("keyHover", "MouseBack"),
            ("keyHover", "KeyQ"),
            ("keyHover", "Unknown"),
            ("keyUnknown", "ArrowUp"),
        ] {
            assert!(restore(vec![("keyDash", "MouseBack"), bad]).is_err());
        }
    }
}
