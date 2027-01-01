use super::*;
use crate::play::save::Browser;

// Presets share the five appearance channels with the RGB sliders.
const PALETTE: [[u32; 10]; 5] = [
    [
        0xffffff, 0xeeeeee, 0xcccccc, 0xa3a3a3, 0x888888, 0x666666, 0x444444, 0x333333, 0x191919,
        0x000000,
    ],
    [
        0xffc7c7, 0xffd6ac, 0xffefac, 0xe1f7b1, 0xaaf2cd, 0xa6f2ef, 0xaedaff, 0xcbc9ff, 0xe4c3ff,
        0xffc6e4,
    ],
    [
        0xf58181, 0xffa65c, 0xffda51, 0xa5de53, 0x50df94, 0x4addd8, 0x65b8ff, 0x908bff, 0xc28cff,
        0xff82bb,
    ],
    [
        0xff0000, 0xff8000, 0xffff00, 0x80ff00, 0x00ff00, 0x00ffff, 0x0080ff, 0x0000ff, 0x8000ff,
        0xff00ff,
    ],
    [
        0x8c2435, 0x854609, 0x96720e, 0x587926, 0x107547, 0x166b73, 0x20548f, 0x363773, 0x653780,
        0x922456,
    ],
];

impl Canvas<'_, '_> {
    pub(super) fn setup(&mut self, t: &Title) {
        self.panel("dialNew", "gui/newgame", "gui/cancel");
        self.button("dialNew_butOk", "title/ok", Target::Confirm);
        self.localized("dialNew_infoName", "gui/inputname");
        self.localized("dialNew_hardOpt", "gui/hardopt");
        self.localized("dialNew_warn", "gui/loadwarn");
        self.art("dialNew_inputName");
        let input = self.field("dialNew_inputName");
        self.hit(self.area("dialNew_inputName"), Target::EditName);
        if t.name.selected {
            self.solid(input, GREEN.with_alpha(0.34));
        }
        self.label("dialNew_inputName", &t.name.label(&t.game.name));
        for i in 0..5 {
            let key = format!("dialNew_dif{i}");
            let target = Target::Difficulty(i);
            let skin = if i == t.game.difficulty {
                format!("{key}_active")
            } else {
                key.clone()
            };
            self.art(&skin);
            self.hit(self.area(&key), target);
            self.localized(&key, &format!("gui/dif{i}"));
        }
        for (i, &enabled) in t.game.options.iter().enumerate() {
            let key = format!("dialNew_infoOpt{}", i + 1);
            let check = format!("dialNew_checkOpt{}", i + 1);
            let target = Target::Option(i);
            self.art(&if enabled {
                format!("{check}_active")
            } else {
                check.clone()
            });
            let field = self.field(&key);
            self.hit(field.union(self.area(&check)), target);
            self.localized(&key, &format!("gui/opt{}", i + 1));
        }
        self.button("dialNew_butVid", "gui/butvid", Target::Appearance);
        let key = match t.help {
            Target::Option(i) => format!("info_gui/opt{}", i + 1),
            _ => format!(
                "info_gui/dif{}",
                match t.help {
                    Target::Difficulty(i) => i,
                    _ => t.game.difficulty,
                }
            ),
        };
        let desc = tr(self.language, &key);
        let rect = self.field("dialNew_modeinfo");
        let lines = desc.lines().count().max(1) as f32;
        let size = self.data.fields["dialNew_modeinfo"]
            .size
            .min(rect.height() / (1.25 * lines));
        self.line(rect, desc, size, GREEN, Justify::Center);
    }

    pub(super) fn editor(&mut self, editor: &mut Editor, embedded: bool) {
        if embedded {
            self.localized("dialVid_title", "gui/butvid");
            self.button(
                "dialVid_butCancel",
                "gui/cancel",
                Target::Edit(Control::Cancel),
            );
        } else {
            self.panel("dialVid", "gui/butvid", "gui/cancel");
        }
        self.button("dialVid_butOk", "title/ok", Target::Edit(Control::Confirm));
        self.button(
            "dialVid_butDef",
            "pip/default",
            Target::Edit(Control::Reset),
        );
        for frame in 0..3 {
            self.art(&format!("dialVid_frame{frame}"));
        }
        for (i, part) in ["Fur", "Hair", "Hair1", "Eye", "Magic"].iter().enumerate() {
            let key = format!("dialVid_t{part}");
            let color = self.area(&format!("dialVid_color{part}"));
            let selected = i == editor.swatch;
            self.solid(color.inflate(1.), if selected { YELLOW } else { GREEN });
            self.solid(color, rgb(editor.draft.colors[i]));
            self.hit(color, Target::Edit(Control::Color(i)));
            let field = self.field(&key);
            self.hit(field, Target::Edit(Control::Color(i)));
            let label = tr(self.language, &format!("gui/vid{}", part.to_lowercase()));
            self.label_at(&key, field, label, selected.then_some(YELLOW));
        }
        for (hair, kind) in [(false, "Eye"), (true, "Hair")] {
            for (num, step) in [(1, -1), (2, 1)] {
                let key = format!("dialVid_b{num}{kind}");
                self.art(&key);
                self.hit(
                    self.area(&key).inflate(5.),
                    Target::Edit(Control::Style(hair, step)),
                );
            }
        }
        self.art(if editor.draft.streak {
            "dialVid_checkHair1_active"
        } else {
            "dialVid_checkHair1"
        });
        self.hit(
            self.area("dialVid_checkHair1").inflate(4.),
            Target::Edit(Control::Streak),
        );
        let [_, red, green, blue] = editor.draft.colors[editor.swatch].to_be_bytes();
        for (i, (key, value)) in [("Red", red), ("Green", green), ("Blue", blue)]
            .into_iter()
            .enumerate()
        {
            let rail = self.area(SLIDERS[i]);
            editor.sliders[i] = rail;
            self.hit(rail.inflate(9.), Target::Edit(Control::Channel(i)));
            self.solid(rail, GREEN.with_alpha(0.7));
            let p = vec2(
                rail.min.x + f32::from(value) / 255. * rail.width(),
                rail.center().y,
            );
            self.solid(Rect::from_center_size(p, vec2(7., 15.)), GREEN);
            self.label(
                &format!("dialVid_n{key}"),
                &format!("{}:{value}", &key[..1]),
            );
        }
        let panel = self.area("dialVid_frame1");
        let start = vec2(panel.center().x - 160., panel.max.y + 22.);
        for (row, colors) in PALETTE.iter().enumerate() {
            for (col, &color) in colors.iter().enumerate() {
                let p = start + vec2(col as f32 * 32., row as f32 * 27.);
                let cell = Rect::from_corners(p, p + vec2(32., 27.));
                let preset = Control::Preset(color);
                if editor.draft.colors[editor.swatch] == color {
                    self.solid(cell.inflate(-1.), YELLOW);
                } else if self.editor_hover == Some(preset) {
                    self.solid(cell.inflate(-1.), GREEN);
                }
                self.solid(cell.inflate(-3.), rgb(color));
                self.hit(cell, Target::Edit(preset));
            }
        }
    }

    pub(super) fn portrait(
        &mut self,
        t: &Title,
        slots: Option<&Browser>,
        frames: &mut Frames,
        motion: &Motion,
        density: f32,
    ) {
        let (node, appearance, outfit) = match t.page {
            Page::New => (motion.new_portrait, t.game.appearance, None),
            Page::Appearance => (motion.editor_portrait, t.editor.draft, None),
            Page::Load | Page::Hardcore => {
                let Some(Slot::Saved(info)) = t.preview.and_then(|i| slots?.slots.get(i)) else {
                    return;
                };
                (
                    motion.load_portrait,
                    info.appearance,
                    info.outfit.as_deref(),
                )
            }
            _ => return,
        };
        self.draw_portrait(node, appearance, outfit, frames, density);
    }

    pub(super) fn draw_portrait(
        &mut self,
        node: u32,
        appearance: Appearance,
        outfit: Option<&str>,
        frames: &mut Frames,
        density: f32,
    ) {
        let (handle, rect) = frames.preview(node, appearance, outfit, density);
        let rect = rect.translate(self.stage.dialog_offset());
        self.parent.spawn((self.stage.node(rect), image(handle)));
    }
}
