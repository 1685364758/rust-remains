//! Journal research is based on species totals. A boss can reveal all
//! of its authored values on first discovery, without another kill.
use super::{Color, Content, YELLOW, view::MINT};
use crate::pip_data::{BestiaryEntry, BestiaryFact::*};

const CYAN: Color = Color::srgb_u8(0, 255, 255);

impl BestiaryEntry {
    fn research(&self, defeats: u32) -> u32 {
        defeats
            .checked_div(u32::from(self.step))
            .unwrap_or(3)
            .min(3)
    }
}

impl Content<'_, '_> {
    pub(super) fn bestiary_text(&self, index: usize, defeats: u32) -> Vec<(String, Color)> {
        let entry = &self.data.bestiary[index];
        let tier = entry.research(defeats);
        let mut spans = Vec::new();
        let description = self.text(&format!("info_unit/{}", entry.id));
        if !description.is_empty() {
            spans.push((description.to_owned(), MINT));
        }
        if tier == 0 {
            return spans;
        }
        let mut previous = "";
        for fact in &entry.facts {
            let (key, word, value) = match fact {
                Health(n) => ("hp", "", n.to_string()),
                Skin(n) => ("skin", "", n.to_string()),
                Armor {
                    magic,
                    value,
                    coverage,
                } => (
                    if *magic { "marmor" } else { "armor" },
                    "",
                    format!("{value} ({coverage}%)"),
                ),
                Attack {
                    ranged,
                    kind,
                    damage,
                } if tier >= 2 => (
                    if *ranged { "dam_shoot" } else { "dam_melee" },
                    self.pip(&format!("tipdam{kind}")),
                    damage.to_string(),
                ),
                Weapon { id, damage } if tier >= 2 => (
                    "enemy_weap",
                    self.text(&format!("weapon/{id}")),
                    damage.to_string(),
                ),
                Dodge(n) if tier >= 3 => (
                    "dexter",
                    "",
                    format!("{}{n}%", if *n > 0 { "+" } else { "" }),
                ),
                Observation(n) if tier >= 3 => ("observ", "", format!("{n:+}")),
                Accuracy(n) if tier >= 3 => ("weapskill", "", format!("{n}%")),
                Resistance { kind, percent } if tier >= 3 => (
                    "resists",
                    self.pip(&format!("tipdam{kind}")),
                    format!("{percent}%"),
                ),
                _ => continue,
            };
            if key == previous {
                spans.push((if key == "resists" { "   " } else { ", " }.into(), MINT));
            } else {
                let gap = if spans.is_empty() {
                    ""
                } else if previous.is_empty() {
                    "\n\n"
                } else {
                    "\n"
                };
                spans.push((format!("{gap}{}: ", self.pip(key)), MINT));
            }
            if !word.is_empty() {
                spans.push((word.to_owned(), CYAN));
                spans.push((if key == "resists" { ": " } else { " (" }.into(), MINT));
            }
            spans.push((value, YELLOW));
            if !word.is_empty() && key != "resists" {
                spans.push((")".into(), MINT));
            }
            previous = key;
        }
        spans
    }
}
