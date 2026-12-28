//! Keep the edit buffer at character boundaries. An IME preedit is display
//! only and must never be saved or counted again with the commit event.
use bevy::prelude::*;

#[derive(Default)]
pub(super) struct Edit {
    pub(super) focused: bool,
    pub(super) selected: bool,
    caret: usize,
    preedit: String,
}

impl Edit {
    pub(super) fn focus(&mut self, name: &str) {
        self.focused = true;
        self.selected = true;
        self.caret = name.len();
        self.preedit.clear();
    }
    pub(super) fn label(&self, name: &str) -> String {
        if !self.focused || self.selected && self.preedit.is_empty() {
            return name.into();
        }
        if self.selected {
            return format!("{}|", self.preedit);
        }
        let (left, right) = name.split_at(self.caret);
        format!("{left}{}|{right}", self.preedit)
    }
    pub(super) fn compose(&mut self, text: &str) {
        self.preedit = text.to_owned();
    }
    pub(super) fn insert(&mut self, name: &mut String, text: &str) {
        self.preedit.clear();
        let space = if self.selected {
            32
        } else {
            32usize.saturating_sub(name.chars().count())
        };
        let part: String = text
            .chars()
            .filter(|c| !c.is_control())
            .take(space)
            .collect();
        if part.is_empty() {
            return;
        }
        if self.selected {
            name.clear();
            self.caret = 0;
            self.selected = false;
        }
        name.insert_str(self.caret, &part);
        self.caret += part.len();
    }
    pub(super) fn key(&mut self, name: &mut String, code: KeyCode, text: Option<&str>, ctrl: bool) {
        if !self.preedit.is_empty() {
            return;
        }
        let prev = name[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = self.caret + name[self.caret..].chars().next().map_or(0, char::len_utf8);
        match code {
            KeyCode::KeyA if ctrl => {
                self.focus(name);
                return;
            }
            KeyCode::Backspace | KeyCode::Delete if self.selected => {
                name.clear();
                self.caret = 0
            }
            KeyCode::Backspace => {
                name.replace_range(prev..self.caret, "");
                self.caret = prev
            }
            KeyCode::Delete => name.replace_range(self.caret..next, ""),
            KeyCode::ArrowLeft => self.caret = if self.selected { 0 } else { prev },
            KeyCode::ArrowRight => self.caret = if self.selected { name.len() } else { next },
            KeyCode::Home => self.caret = 0,
            KeyCode::End => self.caret = name.len(),
            _ => {
                if !ctrl && let Some(text) = text {
                    self.insert(name, text)
                }
                return;
            }
        }
        self.selected = false;
    }
}

#[test]
fn title_name_ime_commit_replaces_selection_and_limits_unicode_characters() {
    let mut edit = Edit::default();
    let mut name = "old".to_owned();
    edit.focus(&name);
    edit.compose("d");
    assert_eq!(name, "old");
    edit.insert(&mut name, "冬青");
    edit.key(&mut name, KeyCode::ArrowLeft, None, false);
    edit.key(&mut name, KeyCode::Delete, None, false);
    edit.insert(&mut name, &"青".repeat(40));
    assert_eq!(name.chars().count(), 32);
    assert!(name.starts_with("冬青"));
}
