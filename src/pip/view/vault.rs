//! PipPageVault shares the inventory frame, icons and inspected-item panel.
use super::*;
use crate::pip::status::round_tenth;
use crate::pip::vault::{ARROW, FIELD};

impl Canvas<'_, '_, '_, '_> {
    pub(super) fn vault(&mut self, c: &Content, m: &Menu, weight: Option<[(f32, f32); 5]>) {
        self.top(c, "vaultupr");
        self.numbered_tabs(c, m, m.vault.tab, "vault");
        let head = -Vec2::Y * ROW_HEIGHT;
        let fields = ["vault_name", "vault_carried"];
        let [x, _, _, _] = self.data.fields["vault_carried"].rect;
        self.pair(
            fields,
            head,
            RowName::Plain(c.pip("ii2")),
            Some(c.pip("ii7").into()),
            x + 170.,
            MINT,
        );
        if let Some(weight) = weight {
            self.label("vault_mass", head, c.pip("ii8"));
            self.label("vault_total", head, c.pip("ii9"));
            if let Some(&(n, max)) = weight.get(usize::from(m.vault.tab) + 1) {
                self.line(
                    "footer",
                    Vec2::ZERO,
                    &format!("{}: ", c.pip(&format!("allmass{}", m.vault.tab))),
                    MINT,
                    [(
                        format!("{}/{}", round_tenth(n), max.round()),
                        mass_color(n, max),
                    )],
                );
            }
        }
        self.rows(None);
    }

    pub(super) fn vault_row(&mut self, c: &Content, m: &Menu, id: Id, bag: &Inventory) {
        let by = Vec2::ZERO;
        // The icon starts one shortcut column earlier than the inventory's.
        let inset = -Vec2::X * 30.;
        let fields = ["vault_name", "vault_carried"];
        let [x, _, w, _] = self.data.fields["vault_carried"].rect;
        let carried = bag.quantity(id);
        let alpha = if carried == 0 { 0.5 } else { 1. };
        self.art("row", by);
        self.icon(&c.entry(id).icon, by + inset, 1.);
        self.pair(
            fields,
            by,
            RowName::Plain(c.name(id)),
            Some(carried.to_string()),
            x + w,
            MINT.with_alpha(alpha),
        );
        self.vault_count(by, bag.stored(id), m.vault.editing == Some(id));
        if m.limited_weight {
            let mass = c.entry(id).mass;
            self.label_with_alpha("vault_mass", by, &mass.to_string(), alpha);
            self.label_with_alpha(
                "vault_total",
                by,
                &round_tenth(mass * carried as f32).to_string(),
                alpha,
            );
        }
    }

    fn vault_count(&mut self, by: Vec2, count: u32, editing: bool) {
        let [x, y, w, h] = FIELD;
        let width = w - ARROW;
        let value = count.to_string();
        let size = self.data.fields["hp"]
            .size
            .min((width - 4.) / (value.len() as f32 * 0.6));
        let color = if editing { MINT } else { MINT.with_alpha(0.55) };
        self.parent
            .spawn((
                Node {
                    border: UiRect::all(px(1.)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..self.stage.rect([x, y, width, h], by)
                },
                BackgroundColor(Color::BLACK),
                BorderColor::all(color),
            ))
            .with_child((
                Text::new(value),
                TextLayout::default().with_no_wrap(),
                self.font.text(size * self.stage.unit),
                UiFont::DENSE,
                TextColor(MINT),
            ));
        for (up, top) in [(true, y), (false, y + h / 2.)] {
            self.image(
                "pip/scroll_arrow".into(),
                [x + width, top, ARROW, h / 2.],
                by,
                1.,
            );
            // NumericStepper uses the same 7×4 triangle in both directions.
            let center = x + width + ARROW * 0.5;
            for i in 0..4 {
                let half = i as f32 + 0.5;
                let line = if up { i } else { 3 - i };
                let y = top + h * 0.25 - 2. + line as f32;
                self.parent.spawn((
                    self.stage.rect([center - half, y, 2. * half, 1.], by),
                    BackgroundColor(MINT),
                ));
            }
        }
    }
}
