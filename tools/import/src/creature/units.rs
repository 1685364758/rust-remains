//! Compile physical parameters alongside animation and attachment positions.
use super::{Sheets, body, flight_states};
use crate::{
    Context,
    art::{
        self, pixels,
        stage::{CENTER, Crop, SCALE, Stage},
    },
    stage::{
        COMMANDER_GEAR, COMMANDERS, Fields, Row, SPECIES, flag, overlay, placement, real, row,
        unit_layers, write,
    },
    swf::Movie,
    vector,
    xml::Node,
};
use anyhow::{Context as _, Result, bail, ensure};
use image::{RgbaImage, imageops};
use indexmap::IndexMap;
use std::{collections::HashMap, fs, path::Path};

#[derive(serde::Deserialize)]
struct Point {
    x: f64,
    y: f64,
}
type Mounts = HashMap<&'static str, Vec<Vec<Point>>>;

fn mount_poses(cx: &Context) -> Result<Mounts> {
    // Blit strips omit the independent arm and spell origin. FFDec recovers
    // these placement arrays from the same UI movie that supplies the rigs.
    let dir = cx.out.join("work/mounts");
    fs::create_dir_all(&dir)?;
    let ui = cx.input.join("pfeUI.swf");
    let args = ["-selectclass", "fe.serv.BlitAnim", "-export", "script"];
    cx.ffdec(
        args.iter()
            .map(Path::new)
            .chain([dir.as_path(), ui.as_path()]),
        &dir.join("export.log"),
    )?;
    let script = fs::read_to_string(dir.join("scripts/fe/serv/BlitAnim.as"))?;
    let mut mounts = Mounts::new();
    for (rig, var) in [
        ("raider_m", "Raider1"),
        ("raider_w", "Raider2"),
        ("merc", "Griffon1"),
        ("alicorn", "Alicorn"),
        ("encl", "Encl1"),
        ("bossalicorn", "AlicornBoss"),
        ("ranger", "Ranger1"),
        ("zebra", "Zebra1"),
        ("gutsy", "Gutsy"),
    ] {
        let (_, tail) = script
            .split_once(&format!("wPos{var}:Array"))
            .with_context(|| format!("missing attachment table {rig}"))?;
        let data = tail
            .trim_start()
            .strip_prefix('=')
            .and_then(|s| s.split_once(';'))
            .context("invalid attachment initializer")?
            .0;
        mounts.insert(
            rig,
            serde_json::from_str(data).with_context(|| format!("invalid {rig} poses"))?,
        );
    }
    Ok(mounts)
}

struct Unit<'a> {
    id: &'static str,
    base: &'a str,
    rig: &'a str,
    class: &'a str,
    clips: IndexMap<&'a str, &'a Node>,
    vis: Node,
    shape: Node,
    motion: Node,
    combat: Node,
    resist: Node,
    traits: Node,
    ai: Node,
    faction: &'a str,
    armor_hp: &'a str,
    observ: f64,
    sound: String,
    arm: String,
    pony: bool,
    flying: bool,
    corpse: bool,
    levit: bool,
    fixed: bool,
}
impl<'a> Unit<'a> {
    fn load(data: &'a Node, id: &'static str) -> Result<Self> {
        let layers = unit_layers(data, id)?;
        let root = *layers.first().context("missing base unit")?;
        let base = root.or("cont", root.id());
        let base = placement(base).unwrap_or(base);
        let marker = match base {
            "bossultra" => "ultra",
            "bossdron" => "megadron",
            v => v,
        };
        let class = data.find("obj", marker).map_or("", |p| p.attr("cl"));
        let rig = match id {
            "spectre" | "transmitter" | "thunderhead" | "destr1" | "ttur" | "dront" => id,
            _ => match base {
                "ant" | "roller" | "msp" | "spritebot" | "robot" | "protect" | "gutsy" | "fish"
                | "vortex" | "bossraider" | "bossultra" | "eqd" | "sentinel" | "zebra"
                | "necros" | "dron" | "bossdron" | "encl" | "hellhound" | "bossencl" | "merc"
                | "alicorn" | "ranger" | "bossalicorn" | "scythe" | "bossnecr" => base,
                _ => "normal",
            },
        };
        let section = |tag: &str| overlay(layers.iter().flat_map(|u| u.named(tag)));
        let mut vis = section("vis");
        let symbol = body(id, layers.last().context("missing unit")?);
        if !symbol.is_empty() {
            vis.set("vclass", symbol);
        }
        let mut motion = section("move");
        let mut combat = section("comb");
        let mut resist = section("vulner");
        let traits = section("param");
        let ai = section("un");
        let commander = COMMANDERS.iter().position(|&name| name == id);
        if let Some(i) = commander {
            let (armor, magic, types) = [
                (20, 0, ["bul", "phis", "blade"]),
                (0, 20, ["laser", "plasma", "spark"]),
                (10, 10, ["expl", "fire", "cryo"]),
            ][i];
            vis.set("blit", format!("sprEnclboss{}", i + 1));
            combat.set("armor", armor);
            combat.set("marmor", magic);
            for kind in types {
                resist.set(kind, "0.7");
            }
        }
        let arm = if rig == "merc" {
            format!("visualGrifArm{}", id.trim_start_matches("merc"))
        } else if ai.has("enclweap") {
            "visencl".into()
        } else if let Some(i) = commander {
            format!("vis{}", COMMANDER_GEAR[i])
        } else {
            String::new()
        };
        let flying = matches!(
            class,
            "UnitBloat"
                | "UnitBat"
                | "UnitSpriteBot"
                | "UnitVortex"
                | "UnitBossUltra"
                | "UnitNecros"
                | "UnitSpectre"
                | "UnitDron"
                | "UnitBossDron"
                | "UnitBossEncl"
        ) || matches!(id, "thunderhead" | "dront");
        let pony = traits.attr("pony") == "1" || rig == "encl";
        let corpse = commander.is_none()
            && !matches!(id, "spectre" | "thunderhead" | "destr1")
            && traits.int("trup", 1)? > 0;
        let clips: IndexMap<_, _> = layers
            .iter()
            .flat_map(|u| u.named("blit"))
            .map(|clip| (clip.id(), clip))
            .collect();
        ensure!(
            !vis.has("blit") || !corpse || clips.contains_key("death"),
            "missing death clip {id}"
        );
        let mechanical = matches!(rig, "thunderhead" | "destr1" | "ttur" | "dront");
        let fixed = if mechanical {
            matches!(rig, "destr1" | "ttur")
        } else {
            motion.attr("fixed") == "1"
        };
        let levit =
            !mechanical && !matches!(rig, "spectre" | "scythe") && motion.num("levit", 1.)? > 0.;
        if mechanical || matches!(rig, "spectre" | "bossalicorn") {
            motion.set("knocked", "0");
        }
        let mut sound = section("snd").attr("die").to_owned();
        if sound == "rm" && vis.attr("sex") == "w" {
            sound = "rw".into();
        }
        let faction = layers
            .iter()
            .rev()
            .find_map(|u| u.get("fraction"))
            .unwrap_or(if rig == "scythe" { "1" } else { "0" });
        // Durability resets on each combat block, observation accumulates.
        let armor_hp = layers
            .iter()
            .rev()
            .find_map(|u| u.child("comb"))
            .map_or("0", |n| n.z("armorhp"));
        let mut observ = 0.;
        for c in layers.iter().flat_map(|u| u.named("comb")) {
            observ += c.num("observ", 0.)?;
        }
        Ok(Self {
            id,
            base,
            rig,
            class,
            clips,
            vis,
            shape: section("phis"),
            motion,
            combat,
            resist,
            traits,
            ai,
            faction,
            armor_hp,
            observ,
            sound,
            arm,
            pony,
            flying,
            corpse,
            levit,
            fixed,
        })
    }
    fn walker(&self) -> bool {
        self.ai.attr("walker") == "1"
    }
    fn female(&self) -> bool {
        self.vis.attr("sex") == "w"
    }

    fn parameters(&self, ui: &Movie) -> Result<Row> {
        let Self {
            motion: m,
            combat: c,
            traits: t,
            resist: r,
            vis: v,
            ai,
            shape,
            ..
        } = self;
        let (id, rig, class) = (self.id, self.rig, self.class);
        let slime = class == "UnitSlime";
        let ghoul = class == "UnitZombie";
        let blood = match rig {
            "necros" => "black",
            "bossalicorn" => "blood",
            _ => match t.z("blood") {
                "0" => "metal",
                "1" => "blood",
                "2" => "gblood",
                "3" => "pblood",
                b => bail!("invalid blood type {b}"),
            },
        };
        let bleed = if t.attr("blood") == "0" || t.has("mech") || t.has("robot") {
            "0"
        } else {
            r.one("bleed")
        };
        let fragments = match self.base {
            "tarakan" => 2,
            "bloat" | "transm" => 4,
            "ebloat" | "eant" => 16,
            _ => 0,
        };
        // Running and climbing use the original speed, even for slow walkers.
        let speed = m.num("speed", 0.)?;
        let run = match rig {
            "bossraider" => real(speed * 6.),
            "vortex" | "zebra" | "protect" | "bossnecr" | "dron" | "dront" => real(speed * 3.),
            "eqd" => real(speed * 2.5),
            "sentinel" | "necros" | "spectre" | "gutsy" | "robot" | "fish" => real(speed * 2.),
            "roller" | "msp" | "bossdron" => real(speed),
            _ if matches!(
                class,
                "UnitRaider" | "UnitSlaver" | "UnitRanger" | "UnitBat" | "UnitMerc" | "UnitEncl"
            ) =>
            {
                real(speed * 2.)
            }
            _ => m.z("run").into(),
        };
        let climb = if rig == "hellhound" {
            real(run.parse::<f64>()? * 0.6)
        } else if matches!(
            class,
            "UnitRaider" | "UnitSlaver" | "UnitRanger" | "UnitZebra"
        ) && !ai.has("flyer")
            && self.clips.contains_key("laz")
        {
            real(speed * 1.1)
        } else {
            "0".into()
        };
        let brake = if slime {
            real(m.num("accel", 0.)? / 2.)
        } else {
            m.z("brake").into()
        };
        let (grip_x, grip_y) = if self.arm.is_empty() {
            (0., 0.)
        } else {
            let (_, grip) = ui.child(*ui.symbols.get(&self.arm).context("missing arm")?, "emit")?;
            (grip.x, -grip.y)
        };
        let aspect = match id {
            "alicorn1" => "veil",
            "alicorn2" => "blink",
            "alicorn3" => "psy",
            _ => "",
        };
        let reaction = match class {
            "UnitRaider" | "UnitSlaver" => 40,
            "UnitZebra" | "UnitEncl" | "UnitMerc" | "UnitRanger" => 10,
            _ => 0,
        };
        let step = match rig {
            "bossnecr" => "45",
            "hellhound" => "10",
            _ => m.or("porog", "10"),
        };
        let color = v.z("telecolor");
        let color = if let Some(hex) = color.strip_prefix("0x") {
            u32::from_str_radix(hex, 16)?
        } else {
            color.parse()?
        };
        let distance = ai.or(
            "dist",
            match id {
                "bossraider" => "500",
                "bossraider1" => "2000",
                _ => "1000",
            },
        );
        let sit_y = if let Some(y) = shape.get("sitY") {
            y.into()
        } else {
            real(shape.num("sY", 0.)? / 2.)
        };
        Ok(row![
            id,
            shape.or("massa", "50"),
            real(if self.walker() { 2.5 } else { speed }),
            run,
            m.z("accel"),
            m.z("jump"),
            brake,
            c.z("damage"),
            c.attr("hp"),
            flag(ghoul || matches!(id, "rat" | "molerat")),
            blood,
            self.sound,
            fragments,
            v.or("noise", "200"),
            self.faction,
            c.one("ear"),
            self.levit,
            m.z("levit_max"),
            m.or("levitaccel", "1.6"),
            t.or("acttrap", "2"),
            self.flying,
            if matches!(rig, "merc" | "encl") {
                "1.5"
            } else {
                c.one("vision")
            },
            real(self.observ),
            t.int("overlook", 1)? > 0,
            ai.or("attr", "400"),
            ai.or("attch", "0.4"),
            c.z("skin"),
            r.one("bul"),
            r.one("fire"),
            r.one("laser"),
            r.one("plasma"),
            r.one("cryo"),
            m.z("damwall"),
            step,
            color,
            v.attr("replic"),
            self.female(),
            bleed,
            self.fixed,
            c.or("tipdam", "2"),
            c.z("raddamage"),
            r.one("blade"),
            r.one("phis"),
            r.one("venom"),
            r.one("acid"),
            self.pony,
            c.z("armor"),
            c.z("aqual"),
            c.one("skill"),
            class == "UnitBat",
            distance,
            ai.or("stalk", "500"),
            c.attr("krep") == "0",
            ai.has("sniper"),
            ai.has("gren"),
            slime,
            ghoul,
            rig,
            c.z("marmor"),
            r.z("emp"),
            r.one("spark"),
            r.one("expl"),
            r.one("poison"),
            r.one("pink"),
            self.corpse,
            shape.or("sitX", shape.attr("sX")),
            sit_y,
            m.one("float"),
            if ghoul { ai.z("ss") } else { "0" },
            ghoul && ai.has("res"),
            ai.has("gryz"),
            m.one("knocked"),
            t.int("retdam", 0)? > 0,
            self.arm,
            real(grip_x),
            real(grip_y),
            ai.z("och"),
            ai.z("grenader"),
            aspect,
            reaction,
            t.has("hbonus"),
            climb,
            self.armor_hp,
            t.has("robot"),
            t.has("mech"),
            c.one("levitatk"),
            ai.has("stay"),
            ai.attr("drop")
        ])
    }
}

#[derive(Default)]
struct Timelines {
    frames: Vec<Row>,
    motion: Vec<Row>,
}
struct Frame {
    rect: [i32; 4],
    anchor: [String; 2],
    scale: f64,
    mount: Option<[String; 2]>,
}
impl Timelines {
    fn push(&mut self, name: &str, clip: &str, index: impl ToString, frame: Frame) {
        let [x, y, w, h] = frame.rect;
        let [ax, ay] = frame.anchor;
        let [mx, my] = frame.mount.unwrap_or_default();
        self.frames.push(row![
            name,
            clip,
            index,
            x,
            y,
            w,
            h,
            ax,
            ay,
            frame.scale,
            mx,
            my
        ]);
    }
    fn vectors(&mut self, u: &Unit<'_>, poses: &[vector::Pose]) {
        for pose in poses {
            if pose.index == 1 {
                self.motion.push(row![u.id, pose.action, 1, pose.repeat]);
            }
            let [x, y, w, h, ax, ay] = pose.rect;
            self.push(
                u.id,
                &pose.action,
                pose.index,
                Frame {
                    rect: [x, y, w, h],
                    anchor: [ax.to_string(), ay.to_string()],
                    scale: pose.scale,
                    mount: pose.mount.map(|(x, y)| [real(x), real(y)]),
                },
            );
        }
        if u.corpse
            && let Some(last) = poses.iter().rev().find(|p| p.action == "die")
        {
            self.motion.push(row![u.id, "death", 1, -1]);
            let [x, y, w, h, ax, ay] = last.rect;
            self.push(
                u.id,
                "death",
                1,
                Frame {
                    rect: [x, y, w, h],
                    anchor: [ax.to_string(), ay.to_string()],
                    scale: last.scale,
                    mount: None,
                },
            );
        }
    }

    fn flight(&mut self, cx: &Context, ui: &Movie, u: &Unit<'_>, dir: &Path) -> Result<()> {
        // Freeze children, but play the selected outer pose for its full length.
        let mut stage = Stage::new(ui, false)?;
        let mut frames = vec![];
        for (key, clip, [scale, _, _, _, x, y]) in flight_states(ui, u.vis.attr("vclass"))? {
            let count = art::count(ui, clip);
            stage.include_clip(clip)?;
            let start = stage.play(clip, count, (CENTER.0 + x, CENTER.1 + y), scale, &[0])?;
            self.motion
                .push(row![u.id, key, 1, if key == "fly" { 0 } else { -1 }]);
            for frame in 0..count {
                frames.push((key.clone(), frame + 1, start + frame));
            }
        }
        let work = stage.finish(cx, &format!("flight/{}", u.id))?;
        let crops = frames
            .iter()
            .map(|(_, _, i)| Crop::read(&work, *i, u.id))
            .collect::<Result<Vec<_>>>()?;
        let width = crops
            .iter()
            .map(|c| c.image.width())
            .max()
            .context("missing flight frames")?
            + 2;
        let height = crops
            .iter()
            .map(|c| c.image.height())
            .max()
            .context("missing flight frames")?
            + 2;
        let columns = (frames.len() as f64).sqrt().ceil() as u32;
        let rows = (frames.len() as u32).div_ceil(columns);
        let mut sheet = RgbaImage::new(columns * width, rows * height);
        for (i, ((key, index, _), crop)) in frames.iter().zip(crops).enumerate() {
            let x = 1 + i as u32 % columns * width;
            let y = 1 + i as u32 / columns * height;
            imageops::replace(&mut sheet, &crop.image, x.into(), y.into());
            let (l, t) = crop.origin();
            let rect = [x, y, crop.image.width(), crop.image.height()].map(|n| n as i32);
            let frame = || Frame {
                rect,
                anchor: [CENTER.0 - l, CENTER.1 - t]
                    .map(|v| ((v * SCALE).round_ties_even() as i32).to_string()),
                scale: 1. / SCALE,
                mount: None,
            };
            self.push(u.id, key, index, frame());
            if key == "die" && frames.get(i + 1).is_none_or(|(next, _, _)| next != key) {
                self.motion.push(row![u.id, "death", 1, -1]);
                self.push(u.id, "death", 1, frame());
            }
        }
        sheet.save(art::png(dir, u.id))?;
        Ok(())
    }

    fn strip(&mut self, sheets: &mut Sheets, u: &Unit<'_>, mounts: &Mounts) -> Result<()> {
        let vis = &u.vis;
        let blit = vis.attr("blit");
        let image = sheets.image(blit)?;
        let width = vis.int("sprX", 0)?;
        let height = vis.int("sprY", width)?;
        ensure!(
            width > 0
                && height > 0
                && image.width().is_multiple_of(width as u32)
                && image.height().is_multiple_of(height as u32),
            "misaligned strip {blit}"
        );
        let ax = vis.num("sprDX", f64::from(width) / 2.)?;
        let ay = vis.num("sprDY", f64::from(height - 10))?;
        let rig = if u.pony && u.rig == "normal" {
            if u.female() { "raider_w" } else { "raider_m" }
        } else {
            u.rig
        };
        let commander = COMMANDERS.contains(&u.id);
        let shoulder = u.shape.num("sY", 0.)? * if commander { 0.58 } else { 0.5 };
        for (&key, &clip) in &u.clips {
            if u.pony && key == "walk" && !u.walker() {
                continue;
            }
            let first = clip.int("ff", 0)?;
            let mut count = clip.int("len", 1)?;
            let line = clip.int("y", 0)?;
            let y = line * height;
            let repeat = if clip.has("rep") {
                // The authored loop column is absolute. The runtime loops
                // within this clip, measured from its first painted column.
                let offset = clip.int("rf", 0)? - first;
                ensure!((0..count).contains(&offset), "invalid loop column {key}");
                offset
            } else {
                -1
            };
            if rig == "hellhound" && repeat == 1 {
                count = count.min(image.width() as i32 / width - first);
            }
            self.motion.push(row![u.id, key, clip.one("df"), repeat]);
            for i in 0..count {
                let x = (first + i) * width;
                ensure!(
                    x >= 0
                        && y >= 0
                        && x + width <= image.width() as i32
                        && y + height <= image.height() as i32,
                    "missing frame {key}/{}",
                    i + 1
                );
                let crop =
                    imageops::crop_imm(&image, x as u32, y as u32, width as u32, height as u32);
                let Some(bounds) = pixels::bbox(&crop.to_image()) else {
                    // A non-looping attack may end in an unpainted atlas cell.
                    if key == "attack" && i > 0 && i + 1 == count {
                        break;
                    }
                    bail!("empty frame {key}/{}", i + 1)
                };
                let [left, top, right, bottom] = bounds.map(|v| v as i32);
                let mount = if matches!(key, "die" | "death" | "fall") {
                    None
                } else if u.arm == "visencl" || commander {
                    Some(["0".into(), real(shoulder)])
                } else if let Some(poses) = mounts.get(rig) {
                    let point = poses
                        .get(line as usize)
                        .and_then(|row| row.get((first + i) as usize))
                        .with_context(|| format!("missing mount {rig}/{key}/{}", i + 1))?;
                    Some([real(point.x - ax), real(ay - point.y)])
                } else {
                    None
                };
                self.push(
                    u.id,
                    key,
                    i + 1,
                    Frame {
                        rect: [x + left, y + top, right - left, bottom - top],
                        anchor: [real(ax - f64::from(left)), real(ay - f64::from(top))],
                        scale: 1.,
                        mount,
                    },
                );
            }
        }
        sheets.save(u.id, blit, &image)
    }
    fn export(
        &mut self,
        cx: &Context,
        data: &Node,
        ui: &Movie,
        sheets: &mut Sheets,
        u: &Unit<'_>,
        mounts: &Mounts,
    ) -> Result<()> {
        if u.id == "thunderhead" {
            let blit = "sprThunderHead";
            let image = sheets.image(blit)?;
            let (w, h) = image.dimensions();
            self.motion.push(row![u.id, "stay", 1, -1]);
            self.push(
                u.id,
                "stay",
                1,
                Frame {
                    rect: [0, 0, w as i32, h as i32],
                    anchor: [real(f64::from(w) / 2.), real(f64::from(h) / 2.)],
                    scale: 3.,
                    mount: None,
                },
            );
            return sheets.save(u.id, blit, &image);
        }
        let poses = vector::poses(ui, data, u.id)?;
        if !poses.is_empty() {
            self.vectors(u, &poses);
            Ok(())
        } else if u.rig == "sentinel" || u.flying && !u.vis.has("blit") {
            self.flight(cx, ui, u, &sheets.dir)
        } else {
            self.strip(sheets, u, mounts)
        }
    }
}
pub(super) fn run(cx: &Context, data: &Node, ui: &Movie, sheets: &mut Sheets) -> Result<()> {
    let mounts = mount_poses(cx)?;
    let mut animation = Timelines::default();
    let mut units = vec![];
    for &id in SPECIES {
        let unit = Unit::load(data, id).with_context(|| format!("unit {id}"))?;
        units.push(
            unit.parameters(ui)
                .with_context(|| format!("parameters {id}"))?,
        );
        animation
            .export(cx, data, ui, sheets, &unit, &mounts)
            .with_context(|| format!("animation {id}"))?;
    }
    write(
        &sheets.dir,
        "frames",
        "id clip frame x y w h anchor_x anchor_y scale mount_x mount_y",
        animation.frames,
    )?;
    write(
        &sheets.dir,
        "motion",
        "id clip rate repeat",
        animation.motion,
    )?;
    write(&sheets.dir,"units","id mass walk run acceleration jump brake damage max_hp agile blood sound fragments
        noise faction hearing levit levit_max levit_accel acttrap flying vision observ overlook rush_range rush_chance
        skin bul fire laser plasma cryo damwall step_height telecolor speech female bleed fixed contact contact_radiation blade phis venom acid
        pony armor armor_chance skill roost engagement stalk floating_weapon sniper ignores_grenades slime ghoul rig magic_armor emp spark explosive poison pink
        corpse sit_x sit_y water_gravity ghoul_power resurrects clings knocked retaliates arm grip_x grip_y burst grenades aspect reaction heal_bonus climb armor_hp robot mechanism levit_attack
        no_stroll death_throw",units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combat_layers_accumulate_observation_but_reset_armor_durability() -> Result<()> {
        let data = crate::xml::parse(
            "<all>
                <unit id='heavy' parent='base'><comb observ='2'/></unit>
                <unit id='base'><comb hp='80' armorhp='20' observ='1.5'/></unit>
            </all>",
        )?;
        let unit = Unit::load(&data, "heavy")?;
        assert_eq!(unit.observ, 3.5);
        assert_eq!(unit.armor_hp, "0");
        assert_eq!(unit.combat.attr("hp"), "80");
        Ok(())
    }
}
