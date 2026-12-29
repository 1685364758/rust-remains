//! Compile staged assets. Running the tool with no arguments never rewrites a package.
use rust_remains::content::{self, Pack};
use std::{
    env,
    path::{Path, PathBuf},
};

mod game;
mod language;
mod media;
mod pages;
use rust_remains::room as model;
#[path = "../../scene.rs"]
mod scene;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Build {
    reference: PathBuf,
    play: PathBuf,
    chinese: PathBuf,
}

const HELP: &str =
    "rr-pack [--build DIR] <build | game | media | web PACKS SITE | lang CODE [--install] | files>";

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let (root, cmd) = match args.as_slice() {
        ["--build", dir, cmd @ ..] => (Path::new(dir), cmd),
        cmd => (Path::new(".build"), cmd),
    };
    let build = Build {
        reference: root.join("reference"),
        play: root.join("play"),
        chinese: "content/lang/zh.csv".into(),
    };
    match cmd {
        ["build"] => {
            game::compile(&build)?;
            media::compile(&build)
        }
        ["game"] => game::compile(&build),
        ["media"] => media::compile(&build),
        ["web", packs, site] => pages::export(Path::new(packs), Path::new(site)),
        ["lang", code, options @ ..] if content::language_code(code).is_some() => {
            language::run(&build, code, options)
        }
        ["files"] => {
            for file in content::package_paths() {
                println!("{file}");
            }
            Ok(())
        }
        ["--help"] => {
            println!("{HELP}");
            Ok(())
        }
        _ => Err(HELP.into()),
    }
}
