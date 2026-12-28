//! Invent.use and Pers.upSkill. A used skill book becomes a plain book.
use super::*;

impl Interaction<'_, '_> {
    pub(super) fn read_book(
        &mut self,
        c: &Content,
        id: Id,
        bag: &mut Inventory,
        stats: &mut Vitals,
        focus: &mut Focus,
    ) -> Option<&'static str> {
        if c.journey.in_battle() {
            return Some("info/noUseCombat");
        }
        let entry = c.entry(id);
        let p = &mut stats.progress;
        let abilities = &c.data.progression;
        let spent = c.catalog.find(Kind::Item, "lbook", 0)?;
        let mut ability = abilities.book(&entry.id, &entry.perk)?;
        if !ability.perk && p.points(&ability.id) >= ability.limit {
            // At the cap there is one roll, even if the chosen post skill
            // is also at its limit. This bypasses the manual spending gate.
            let post = self.rng.0.choice(["attack", "defense", "knowl"]).unwrap();
            ability = abilities.find(post)?;
        }
        if !bag.consume_one(id) {
            return None;
        }
        bag.add_stack(spent, 1);
        if ability.perk {
            focus.grant_perk(p, ability, &mut self.sound);
        } else if p.points(&ability.id) < ability.limit {
            focus.reward("info/skillUp", format!("eff/{}", ability.id), 1);
            self.sound.write(Cue("skill".into(), 1.));
            let mut learned = Vec::new();
            p.add_skill(ability, 1, &mut learned);
            focus.report_growth(learned, &mut self.sound);
        } else {
            focus.notify("info/noSkill");
        }
        stats.recalculate(&c.data);
        None
    }
}
