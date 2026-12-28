//! PipPage.infoStr uses the current character's modifiers on the catalog
//! weapon. A worn copy, loaded ammunition and a target's armor are separate.
use super::*;
use crate::{play::WeaponStats, room::REFERENCE_HZ};

fn damage(value: f32, actual: f32) -> String {
    let round = |n: f32| (n * 10.).round() / 10.;
    if round(value) == round(actual) {
        round(value).to_string()
    } else {
        format!("{} ({})", round(value), round(actual))
    }
}

pub(super) fn details(c: &Content, id: Id, bag: &Inventory, stats: &Vitals, owned: bool) -> Runs {
    let def = c.catalog.get(id);
    let item = c.entry(id);
    let mut out = Runs::new();
    let swing = c
        .data
        .swings
        .get(&item.id)
        .and_then(|rows| rows.get(usize::from(def.variant)).or_else(|| rows.first()));
    let shot = c.data.ranged_emitter(def).map(|(spec, _)| spec);
    let toss = c.data.toss.get(&item.id);
    let current = stats.progress.weapon_rank(item.skill);
    let bonus = WeaponStats::new(stats, item, toss);
    let confidence = bonus.confidence;
    if item.skill > 0 {
        line(
            &mut out,
            c,
            "weapontip",
            c.pip(&format!("weapontip{}", item.skill)),
            YELLOW,
        );
    }
    if item.rank > 0 {
        line(&mut out, c, "lvl", item.rank, YELLOW);
        line(&mut out, c, "islvl", current, YELLOW);
        if confidence <= 0. {
            out.push((format!(" ({})", c.pip("weapnouse")), RAINBOW[0]));
        } else if confidence < 1. {
            let field = if swing.is_some() {
                "rapid"
            } else if toss.is_some() {
                "distance"
            } else {
                "precision"
            };
            out.push((
                format!(" (-{} {})", percent(1. - confidence), c.pip(field)),
                RAINBOW[0],
            ));
        }
    }
    if item.required_level > 0 {
        line(&mut out, c, "perslvl", item.required_level, YELLOW);
        line(&mut out, c, "isperslvl", stats.progress.level, YELLOW);
        if stats.progress.level < item.required_level {
            out.push((format!(" ({})", c.pip("weapnouse")), RAINBOW[0]));
        }
    }

    let mut projectiles = 1;
    let mut penetration = bonus.effects.penetration;
    let mut critical = bonus.effects.critical.chance;
    let (hit, splash, kind, interval, destroy) = if let Some(s) = shot {
        projectiles = s.count.max(1);
        penetration += s.penetration;
        critical += (s.crit - 1.) * 0.1;
        (s.damage, s.splash, s.kind, s.rapid, s.destroy)
    } else if let Some(s) = swing {
        critical += (s.crit - 1.) * 0.1;
        penetration += s.penetration;
        (
            s.damage,
            0.,
            s.kind,
            s.interval(stats, confidence),
            s.destroy,
        )
    } else if let Some(t) = toss {
        projectiles = t.pulses;
        let effects = t.player_effects(&bonus);
        critical = effects.critical.chance;
        penetration = effects.penetration;
        (0., t.damage, t.kind, 0., t.force)
    } else {
        return out;
    };
    let mut total = 0.;
    let mut text = String::new();
    if hit > 0. {
        total = bonus.damage(hit);
        text = damage(hit, total);
    }
    if splash > 0. {
        let actual = if let Some(t) = toss {
            t.player_damage(&bonus, stats.bonuses.value("sapper", 1.))
        } else {
            bonus.damage(splash)
        };
        total += actual;
        if hit > 0. {
            text.push_str(" + ");
        }
        text.push_str(&format!("{} {}", damage(splash, actual), c.pip("expldam")));
    }
    if projectiles > 1 {
        text.push_str(&format!(" [x{projectiles}]"));
    }
    if !text.is_empty() {
        line(&mut out, c, "damage", text, YELLOW);
    }
    let crate::pip_data::MagazineSpec {
        capacity,
        cost,
        reload_ticks: reload,
    } = item.magazine(def.variant);
    if interval > 0. && confidence > 0. {
        let rate = REFERENCE_HZ / interval;
        line(&mut out, c, "aps", format!("{rate:.1}"), YELLOW);
        let volley = total * f32::from(projectiles);
        let mut dps = format!("{:.1}", volley * rate);
        if capacity > 0 && reload > 0 {
            let downtime = f32::from(reload) * stats.bonuses.value("reloadMult", 1.) * cost as f32
                / capacity as f32;
            dps.push_str(&format!(
                " ({:.1})",
                volley * REFERENCE_HZ / (interval + downtime)
            ));
        }
        line(&mut out, c, "dps", dps, YELLOW);
    }
    line(&mut out, c, "critch", percent(critical), YELLOW);
    let kind = c.pip(&format!("tipdam{kind}"));
    if !kind.is_empty() {
        line(&mut out, c, "tipdam", kind, RAINBOW[4]);
    }
    if capacity > 0 {
        let ammo = if bag.selected() == Some(id) {
            bag.selected_ammo()
        } else {
            bag.ammo_id(id).filter(|_| owned)
        };
        let name = ammo.map_or_else(|| c.text(&format!("item/{}", item.ammo)), |a| c.name(a));
        line(&mut out, c, "inv5", name, YELLOW);
        line(&mut out, c, "holder", capacity, YELLOW);
        if cost > 1 {
            out.push((format!(" ({cost} {})", c.pip("rashod")), YELLOW));
        }
    }
    if let Some(s) = shot.filter(|s| !s.cast.is_empty()) {
        let strain = s.mana * stats.spell_cost_factor();
        line(&mut out, c, "dmana", strain.round(), YELLOW);
    }
    if let Some(s) = shot.filter(|s| s.precision > 0.) {
        line(
            &mut out,
            c,
            "prec",
            (s.precision * bonus.nominal_precision).round(),
            YELLOW,
        );
    }
    if penetration > 0. {
        line(&mut out, c, "pier", penetration.round(), YELLOW);
    }
    if let Some(s) = c
        .data
        .sats_for(def)
        .filter(|s| s.cost > 0. && confidence > 0.)
    {
        let ap = (s.cost * bonus.cost / bonus.sats_proficiency).round();
        let tint = if bonus.sats_proficiency < 1. {
            RAINBOW[0]
        } else {
            YELLOW
        };
        line(&mut out, c, "ap", ap, tint);
        if s.shots > 1 {
            out.push((format!(" (x{})", s.shots), YELLOW));
        }
    }
    if destroy >= 100. {
        out.push((format!("\n{}", c.pip("destroy")), MINT));
    }
    if !item.perk.is_empty() {
        let label = c.text(&format!("eff/{}", item.perk));
        if !label.is_empty() {
            line(&mut out, c, "refperk", label, PINK);
        }
    }
    if toss.is_some() {
        // A throwable's mass and storage category belong to the stack.
        inventory_mass(c, &c.data.entries[&Kind::Item][&item.id], stats, &mut out);
    } else if stats.progress.rules.limited_weight && shot.is_none_or(|s| s.cast.is_empty()) {
        line(&mut out, c, "mass2", mass_text(item.mass), MASS);
    }
    out
}
