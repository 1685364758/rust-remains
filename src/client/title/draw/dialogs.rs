use super::*;
use crate::play::save::Browser;

impl Canvas<'_, '_> {
    pub(super) fn slots(&mut self, t: &Title, browser: Option<&Browser>) {
        let choosing = t.page == Page::Hardcore;
        self.panel(
            "dialLoad",
            if choosing {
                "gui/select_slot"
            } else {
                "gui/loadgame"
            },
        );
        if !choosing {
            self.button("dialLoad_butFile", "pip/loadfile", Target::File);
        }
        self.localized(
            "dialLoad_warn",
            if choosing {
                "gui/select_slot"
            } else if t.hover == Target::File {
                "pip/flashRead"
            } else {
                "gui/loadwarn"
            },
        );
        let Some(browser) = browser else { return };
        let text = |id: &str| tr(self.language, id);
        for (i, slot) in browser.slots.iter().enumerate().skip(usize::from(choosing)) {
            let key = format!("dialLoad_slot{i}");
            let area = self.area(&key);
            self.art(&key);
            self.hit(area, Target::Slot(i));
            // MainMenu.funOverSlot updates the preview only. The row
            // keeps its original background even over a playable save.
            let mut title = match slot {
                Slot::Empty => text("pip/freeslot").to_owned(),
                _ if i == 0 => text("pip/autoslot").to_owned(),
                _ => format!("{} {i}", text("pip/saveslot")),
            };
            if let Slot::Saved(info) = slot {
                if info.dead {
                    title.push_str(" [†]");
                } else if info.hardcore {
                    title.push_str(" {!}");
                }
                // The original fields overlap. Share their actual available width.
                let mut field = |column: &str, s: &str, x0: f32, x1: f32| {
                    let id = format!("{key}_{column}");
                    let mut r = self.field(&id);
                    r.min.x = area.min.x + x0;
                    r.max.x = area.min.x + x1;
                    self.label_at(&id, r, s, None);
                };
                let name = if info.name.is_empty() {
                    text("unit/littlepip")
                } else {
                    &info.name
                };
                field("ggName", &format!("{name} ({})", info.level), 108., 270.);
                field(
                    "land",
                    &text(&info.land).chars().take(18).collect::<String>(),
                    273.,
                    403.,
                );
                field("date", &info.date, 408., 557.);
            } else if matches!(slot, Slot::Invalid) {
                self.localized(&format!("{key}_date"), "info/noLoadGame");
            }
            self.label(&format!("{key}_nazv"), &title);
        }
        let Some(Slot::Saved(info)) = t.preview.and_then(|i| browser.slots.get(i)) else {
            return;
        };
        let name = if info.name.is_empty() {
            text("unit/littlepip")
        } else {
            &info.name
        };
        self.label("dialLoad_nazv", name);
        let (label, spans) = crate::pip::save_preview(info, self.language);
        let area = self.field("dialLoad_info");
        let size = self.data.fields["dialLoad_info"].size;
        let font = self
            .font
            .text(UiFont::snap(size * self.stage.scale, self.pixels_per_unit));
        let mut block = self.line(area, &label, size, GREEN, Justify::Left);
        block.insert(UiFont::DENSE);
        for (value, color) in spans {
            block.with_child((
                TextSpan::new(value),
                font.clone(),
                UiFont::DENSE,
                TextColor(color),
            ));
        }
    }

    pub(super) fn about(&mut self, t: &mut Title) {
        self.panel("dialAbout", "gui/about");
        let body = self.field("dialAbout_txt");
        let mut lines = Vec::new();
        for (id, size, color) in [
            ("info_gui/about", 16., GREEN),
            ("gui/usedmusic", 16., GREEN),
            ("info_gui/usedmusic", 12., GREEN),
            ("title/license", 14., rgb(0x66ff66)),
        ] {
            for line in tr(self.language, id).lines() {
                let line = line.trim();
                lines.push((
                    line,
                    size,
                    if line.starts_with('[') { YELLOW } else { color },
                    id == "title/license",
                ));
            }
            lines.push(("", size, color, false));
        }
        let height = lines.iter().map(|(_, size, ..)| *size * 1.35).sum::<f32>();
        t.scroll_limit = (height - body.height()).max(0.);
        t.scroll = t.scroll.min(t.scroll_limit);
        let mut y = body.min.y - t.scroll;
        for (line, size, color, link) in lines {
            let rect = Rect::new(body.min.x, y, body.max.x, y + size * 1.35);
            if rect.min.y >= body.min.y && rect.max.y <= body.max.y {
                if link {
                    self.hit(rect, Target::Link(usize::MAX));
                }
                let hover = link && t.hover == Target::Link(usize::MAX);
                let mut label = self.line(
                    rect,
                    line,
                    fit(line, rect.width(), size),
                    color,
                    Justify::Left,
                );
                if hover {
                    label.insert(bevy::text::Underline);
                }
            }
            y = rect.max.y;
        }
        if t.scroll_limit > 0. {
            let rail = self.area("dialAbout_scroll");
            self.solid(rail, GREEN.with_alpha(0.15));
            let length = rail.height() * body.height() / height;
            let y = rail.min.y + t.scroll / t.scroll_limit * (rail.height() - length);
            self.solid(Rect::new(rail.min.x, y, rail.max.x, y + length), GREEN);
            self.hit(rail, Target::Scroll);
        }
    }
}
