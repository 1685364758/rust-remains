use super::{Build, Result, content, game};
use std::fs;

pub fn run(build: &Build, code: &str, args: &[&str]) -> Result<()> {
    let install = match args {
        [] => false,
        ["--install"] => true,
        _ => return Err(super::HELP.into()),
    };
    game::language(build, code, &build.chinese)?;
    if install {
        let dest = build
            .play
            .with_file_name(format!("Rust-Remains-v{}", env!("CARGO_PKG_VERSION")))
            .join("data");
        if fs::read(build.play.join(content::GAMEPLAY))? != fs::read(dest.join(content::GAMEPLAY))?
        {
            return Err("installed and staged gameplay differ, rebuild the game".into());
        }
        let path = content::language_path(code);
        let target = dest.join(&path);
        let temp = target.with_extension("new");
        fs::copy(build.play.join(path), &temp)?;
        fs::rename(temp, &target)?;
        println!("Updated {}", target.display());
    }
    Ok(())
}
