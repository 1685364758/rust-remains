use anyhow::{Context as _, Result, ensure};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
mod audio;
mod source;
mod swf;
mod xml;

#[path = "../../../src/content/terrain/alpha.rs"]
mod alpha;
mod art;
mod creature;
mod grid;
#[path = "../../../src/room/model.rs"]
#[allow(
    dead_code,
    reason = "Runtime fields marked serde(skip) are only read by the game"
)]
mod model;
mod room;
#[path = "../../scene.rs"]
mod scene;
mod stage;
#[path = "../../../src/content/terrain/format.rs"]
mod terrain;
mod vector;

struct Context {
    pub root: PathBuf,
    pub input: PathBuf,
    pub out: PathBuf,
}

impl Context {
    pub fn ffdec(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        log: &Path,
    ) -> Result<()> {
        let jar = self.root.join(".tool/ffdec/ffdec.jar");
        ffdec(&jar, args, log)
    }
}

fn ffdec(jar: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>, log: &Path) -> Result<()> {
    if let Some(dir) = log.parent() {
        fs::create_dir_all(dir)?;
    }
    let file = fs::File::create(log)?;
    let exit = Command::new("java")
        .args(["-Djava.awt.headless=true", "-Xmx2g", "-jar"])
        .arg(jar)
        .args(args)
        .stdout(file.try_clone()?)
        .stderr(file)
        .status()
        .context("launch FFDec")?;
    if !exit.success() {
        let text = fs::read_to_string(log).unwrap_or_default();
        let tail = text.lines().rev().take(10).collect::<Vec<_>>();
        anyhow::bail!(
            "FFDec {exit} ({})\n{}",
            log.display(),
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        );
    }
    Ok(())
}

fn weapon_model(
    node: &xml::Node,
    variant: usize,
    symbols: &BTreeMap<String, u16>,
) -> (String, bool) {
    let base = format!("vis{}", node.attr("id"));
    let mut model = if variant == 0 {
        base.clone()
    } else {
        format!("{base}_{variant}")
    };
    for (index, vis) in node.named("vis").enumerate() {
        if (index == 0 || index == variant)
            && let Some(name) = vis.get("vweap")
        {
            model = name.to_owned();
        }
    }
    if symbols.contains_key(&model) {
        (model, false)
    } else if !symbols.contains_key(&base) && symbols.contains_key("visp10mm") {
        ("visp10mm".into(), true)
    } else {
        (base, false)
    }
}

struct Assets {
    ui: swf::Movie,
    data: xml::Node,
    game: xml::Node,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Check,
    Full,
    ReuseArt,
}

// Build beside the current stage. Only generated entries are replaced.
// Research material under reference/ and previous imports survive input failures.
pub fn import(source: &Path, build: &Path, mode: Mode) -> Result<()> {
    let reference = build.join("reference");
    let mut cx = Context {
        root: std::env::current_dir()?,
        input: source::resolve(source)?,
        out: reference.clone(),
    };
    let manifest = source::manifest(&cx.input)?;
    let ui = swf::Movie::open(&cx, "pfeUI")?;
    let (data, game) = xml::tables(&ui.raw)?;
    let assets = Assets { ui, data, game };
    if mode == Mode::Check {
        let rooms = stage::selection(&cx, &assets.data, &assets.game)?;
        println!("Checked {} room templates", rooms.len());
        return Ok(());
    }
    fs::create_dir_all(&reference)?;
    ensure!(
        !cx.input
            .canonicalize()?
            .starts_with(reference.canonicalize()?),
        "keep source files outside {}",
        reference.display()
    );
    let temp = tempfile::Builder::new()
        .prefix("import-")
        .tempdir_in(build)?;
    cx.out = temp.path().join("reference");
    println!("Gameplay and translations");
    let (rooms, residents) = stage::run(&cx, &assets)?;
    // The importer can add room variants even when the Steam files are unchanged.
    let index = "scene/region.csv";
    let reuse = mode == Mode::ReuseArt
        && fs::read(reference.join("manifest.csv")).is_ok_and(|old| old == manifest)
        && ["source-jpeg.bin", "vector.bin", "terrain.bin", index]
            .iter()
            .all(|name| reference.join(name).is_file())
        && fs::read(reference.join(index))? == fs::read(cx.out.join(index))?;
    if reuse {
        println!("Reusing artwork and audio");
    } else {
        println!("Terrain and props");
        let mut originals = swf::Originals::new();
        room::run(&cx, &assets, &rooms, &mut originals)?;
        drop(rooms);
        println!("Interface and animations");
        art::run(&cx, &assets)?;
        creature::run(&cx, &assets, &mut originals)?;
        fs::write(
            cx.out.join("source-jpeg.bin"),
            postcard::to_allocvec(&originals)?,
        )?;
        drop(originals);
        vector::run(&cx, &assets, residents)?;
        audio::run(&cx)?;
    }
    fs::write(cx.out.join("manifest.csv"), manifest)?;
    let mut files = Vec::new();
    for entry in fs::read_dir(&cx.out)? {
        let entry = entry?;
        if entry.file_name() != "work" {
            files.push((entry.path(), reference.join(entry.file_name())));
        }
    }
    publish(files, temp.path())?;
    println!("Staged {}", reference.display());
    Ok(())
}

// A failed rename must not leave the old manifest pointing to different art.
fn publish(files: Vec<(PathBuf, PathBuf)>, scratch: &Path) -> Result<()> {
    let previous = scratch.join("previous");
    fs::create_dir(&previous)?;
    let mut moves = Vec::new();
    for (new, dest) in files {
        if dest.exists() {
            let old = previous.join(dest.file_name().unwrap());
            moves.push((dest.clone(), old));
        }
        moves.push((new, dest));
    }
    for (i, (from, to)) in moves.iter().enumerate() {
        if let Err(err) = fs::rename(from, to) {
            for (src, dst) in moves[..i].iter().rev() {
                fs::rename(dst, src)?;
            }
            return Err(err).with_context(|| format!("publishing {}", to.display()));
        }
    }
    Ok(())
}

#[test]
fn interrupted_update_keeps_the_previous_art_and_manifest_together() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let art = root.join("vector.bin");
    let input = root.join("manifest.csv");
    let next = root.join("new.bin");
    fs::write(&art, "original")?;
    fs::write(&input, "manifest")?;
    fs::write(&next, "replacement")?;
    assert!(
        publish(
            vec![(next, art.clone()), (root.join("missing"), input.clone())],
            root
        )
        .is_err()
    );
    assert_eq!(fs::read(art)?, b"original");
    assert_eq!(fs::read(input)?, b"manifest");
    Ok(())
}

#[test]
fn invalid_import_leaves_the_previous_stage_intact() -> Result<()> {
    let sandbox = tempfile::tempdir()?;
    let path = sandbox.path();
    fs::create_dir(path.join("reference"))?;
    let manifest = path.join("reference/manifest.csv");
    let art = path.join("reference/vector.bin");
    fs::write(&manifest, "original")?;
    fs::write(&art, "vector")?;
    fs::write(path.join("pfeUI.swf"), "incomplete")?;
    for mode in [Mode::Check, Mode::Full] {
        assert!(import(path, path, mode).is_err());
        assert_eq!(fs::read(&manifest)?, b"original");
        assert_eq!(fs::read(&art)?, b"vector");
    }
    Ok(())
}
