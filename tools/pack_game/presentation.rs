//! Compile translated UI strings and common sprite layouts.
use super::{Result, Wording, dimensions, read};
use rust_remains::{
    pip_data::QuickItem,
    room::{Frame, HazardArt, HudArt, Language, RemarkLine},
};
use std::path::Path;

pub(super) fn title(dir: &Path) -> Result<rust_remains::pip_data::TitleData> {
    use rust_remains::pip_data::{Align, Field, TitleData};
    let mut data = TitleData::default();
    for (key, x, y, w, h) in read::<(String, f32, f32, f32, f32)>(&dir.join("layout.csv"))? {
        if !(w > 0. && h > 0.) || data.layout.insert(key.clone(), [x, y, w, h]).is_some() {
            return Err(format!("invalid title geometry {key}").into());
        }
    }
    for (key, x, y, w, h, size, color, align) in
        read::<(String, f32, f32, f32, f32, f32, u32, Align)>(&dir.join("fields.csv"))?
    {
        let [_, r, g, b] = color.to_be_bytes();
        let field = Field {
            rect: [x, y, w, h],
            size,
            rgb: [r, g, b],
            align,
        };
        if data.fields.insert(key.clone(), field).is_some() {
            return Err(format!("duplicate title field {key}").into());
        }
    }
    Ok(data)
}

pub(super) fn language(
    data: &Path,
    code: &str,
    quick: &[QuickItem],
    wording: &mut Wording,
) -> Result<Language> {
    let mut lang = Language::default();
    // Extra translated variants absent from the Chinese bank keep the
    // original Russian filter flag. Never copy untranslated Russian text.
    for bank in std::iter::once(code).chain((code == "zh").then_some("ru")) {
        let mut counts = std::collections::BTreeMap::new();
        for (action, text, flagged) in
            read::<(String, String, u8)>(&data.join(format!("{bank}_remarks.csv")))?
        {
            let n = counts.entry(action.clone()).or_insert(0usize);
            *n += 1;
            let key = format!("remark/{action}/{n:03}");
            let text = if bank == code {
                wording.line(&key, text)?
            } else if let Some(line) = wording.optional(&key, None) {
                line
            } else {
                continue;
            };
            let lines = lang.2.entry(action).or_default();
            if lines.len() + 1 != *n {
                return Err(format!("missing translation before {key}").into());
            }
            lines.push(RemarkLine::parse(text, flagged != 0).map_err(|e| format!("{key}: {e}"))?);
        }
    }
    for (kind, id, text, binding, style) in
        read::<(String, String, String, String, Option<u8>)>(&data.join(format!("{code}.csv")))?
    {
        if kind == "unfiltered" {
            if matches!(wording, Wording::Staged) && lang.3.other.insert(id, text).is_some() {
                return Err("duplicate unfiltered label".into());
            }
            continue;
        }
        let key = format!("{kind}/{id}");
        let text = wording.line(&key, text)?;
        if let Some(raw) = wording.optional(&format!("unfiltered/{key}"), None) {
            lang.3.other.insert(key.clone(), raw);
        }
        if let Some(index) = style {
            lang.1.insert(key.clone(), index);
        }
        if lang.0.insert(key, (text, binding)).is_some() {
            return Err("duplicate translation".into());
        }
    }
    if let Some(key) = lang.3.other.keys().find(|key| !lang.0.contains_key(*key)) {
        return Err(format!("unfiltered label has no default reading: {key}").into());
    }
    for QuickItem { id, .. } in quick {
        if lang
            .0
            .get(&format!("item/{id}"))
            .is_none_or(|(name, _)| name.is_empty())
        {
            return Err(format!("missing {code} name for quick item {id}").into());
        }
    }
    Ok(lang)
}

#[test]
#[ignore = "requires the compiled English language pack"]
fn filtering_changes_labels_and_quest_descriptions_without_affecting_console_lines() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".build/play");
    let pack = rust_remains::content::Pack::language(root, "en").unwrap();
    let mut ui: Language = pack.decode("ui").unwrap();
    let text =
        |ui: &Language| ["weapon/bfg", "quest_info/killAnthills"].map(|key| ui.0[key].0.clone());
    let safe = text(&ui);
    ui.set_filter(false);
    let raw = text(&ui);
    for (a, b) in safe.iter().zip(&raw) {
        assert_ne!(a, b);
        assert!(!a.contains('|') && !b.contains('|'));
    }
    ui.set_filter(false);
    assert_eq!(raw, text(&ui));
    ui.set_filter(true);
    assert_eq!(safe, text(&ui));
    assert!(ui.0["console/help"].0.contains('|'));
}

#[test]
#[ignore = "requires the freshly compiled Chinese language pack"]
fn packaged_chinese_uses_the_same_term_for_action_points() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".build/play");
    let pack = rust_remains::content::Pack::language(root, "zh").unwrap();
    let ui: Language = pack.decode("ui").unwrap();
    assert!(ui.0["info/noOd"].0.contains("行动点"));
    for key in ["ui", "story"] {
        let data = pack.read(key).unwrap();
        assert!(
            !data
                .windows("行动点数".len())
                .any(|s| s == "行动点数".as_bytes()),
            "outdated term in the {key} entry",
        );
    }
}

pub(super) fn layout(art: &Path, quick: &[String]) -> Result<HudArt> {
    let mut hud = HudArt::default();
    for table in [
        "hud/layout.csv",
        "hud/vitals.csv",
        "hud/visibility.csv",
        "hud/status.csv",
        "hud/throw.csv",
        "hud/equipped.csv",
        "hud/sign.csv",
        "held/swing.csv",
        "sats/layout.csv",
    ] {
        for (key, x, y, w, h) in read::<(String, f32, f32, f32, f32)>(&art.join(table))? {
            if hud.0.insert(key, [x, y, w, h]).is_some() {
                return Err(format!("duplicate HUD field in {table}").into());
            }
        }
    }
    for key in quick
        .iter()
        .map(|id| format!("quick_item/{id}"))
        .chain(["quick_name".into(), "quick_status".into()])
    {
        if !hud.0.contains_key(&key) {
            return Err(format!("missing HUD layout {key}").into());
        }
    }
    Ok(hud)
}

pub(super) fn hazards(stage: &Path) -> Result<HazardArt> {
    let [width, height] = dimensions(&stage.join("hazards.png"))?;
    let mut art = HazardArt::default();
    for (name, index, x, y, w, h, ax, ay, scale) in
        read::<(String, usize, u32, u32, u32, u32, f32, f32, f32)>(&stage.join("hazards.csv"))?
    {
        let clip = if name == "vismtrap" {
            &mut art.snare
        } else if name == "visualBonus" {
            &mut art.bonus
        } else if name == "visualHealBonus" {
            &mut art.heal_bonus
        } else if name == "visualHealBonusFade" {
            &mut art.heal_fade
        } else if matches!(
            name.as_str(),
            "vistrigcans"
                | "vistrigridge"
                | "vistriglaser"
                | "vistrigplate"
                | "visdamgren"
                | "visdamshot"
        ) {
            art.devices.entry(name[3..].to_owned()).or_default()
        } else {
            let id = name
                .strip_prefix("vistrap")
                .ok_or_else(|| format!("unknown hazard layer {name}"))?;
            if let Some(id) = id.strip_suffix('2') {
                &mut art.spikes.entry(id.to_owned()).or_default().front
            } else {
                &mut art.spikes.entry(id.to_owned()).or_default().back
            }
        };
        if index != clip.len() + 1
            || w == 0
            || h == 0
            || x + w > width
            || y + h > height
            || !ax.is_finite()
            || !ay.is_finite()
            || !(scale > 0. && scale.is_finite())
        {
            return Err(format!("invalid hazard frame {name}/{index}").into());
        }
        clip.push(Frame {
            page: 0,
            rect: [x, y, w, h],
            anchor: [ax, ay],
            scale,
        });
    }
    for (id, count) in [("spikes", 4), ("fspikes", 1)] {
        let Some(layers) = art.spikes.get(id) else {
            return Err(format!("missing hazard layers for {id}").into());
        };
        if layers.back.len() != count || layers.front.len() != count {
            return Err(format!("incomplete hazard layers for {id}").into());
        }
    }
    if art.snare.len() != 20 {
        return Err("incomplete snare timeline".into());
    }
    if art.bonus.len() != 19 || art.heal_bonus.len() != 19 || art.heal_fade.len() != 9 {
        return Err("incomplete bonus timeline".into());
    }
    for (id, count) in [
        ("trigcans", 37),
        ("trigridge", 3),
        ("triglaser", 82),
        ("trigplate", 3),
        ("damgren", 1),
        ("damshot", 1),
    ] {
        if art.devices.get(id).map(Vec::len) != Some(count) {
            return Err(format!("incomplete hazard timeline for {id}").into());
        }
    }
    Ok(art)
}
