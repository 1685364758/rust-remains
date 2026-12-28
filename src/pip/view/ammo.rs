//! PipPage.infoItem keeps the short item name in the list. The details
//! show the full modifier on a separate line and never reserve preview space.
use super::*;

impl Canvas<'_, '_, '_, '_> {
    pub(super) fn ammunition(&mut self, c: &Content, id: Id, stats: &Vitals) {
        let item = c.entry(id);
        let (y, mut description) = if let Some(modifier) = item.ammo_modifier {
            let base = format!("item/{}", item.base);
            let label = format!("ammomod_{modifier}");
            let title = format!("{}\n{}", c.text(&base), c.pip(&label));
            let mut text = rich(c, &format!("info_{base}"));
            if modifier > 0 {
                text.push(("\n\n".into(), MINT));
                text.extend(rich(c, &format!("info_pip/{label}")));
            }
            (self.detail_title(&title), text)
        } else {
            // Content::key resolves the shared item/weapon IDs on this tab.
            let key = format!("info_{}", c.key(id));
            (self.detail_title(c.name(id)), rich(c, &key))
        };

        let mut spans = Vec::new();
        for (key, prefix, value) in [
            (
                "damage",
                "x",
                (item.ammo_damage != 1.).then_some(item.ammo_damage),
            ),
            ("pier", "", item.ammo_pier),
            (
                "tarmor",
                "x",
                (item.ammo_armor != 1.).then_some(item.ammo_armor),
            ),
            ("prec", "x", item.ammo_prec),
        ] {
            if let Some(value) = value {
                label_line(&mut spans, c, key);
                if !prefix.is_empty() {
                    spans.push((prefix.into(), MINT));
                }
                spans.push((value.to_string(), YELLOW));
            }
        }
        if item.det > 0 {
            let gap = if spans.is_empty() { "" } else { "\n" };
            spans.push((format!("{gap}{}", c.pip("det")), MINT));
        }
        inventory_values(c, item, stats, &mut spans);
        if !description.is_empty() && !spans.is_empty() {
            description.push(("\n\n".into(), MINT));
        }
        self.description("info", Some(y), description, spans);
    }
}
