use anyhow::{Result, bail};
use rr_import::{Mode, import};
use std::{env, path::Path};

const HELP: &str = "rr-import [--build DIR] <Steam or DLC directory> [--check-only | --reuse-art]";

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let (build, args) = match args.as_slice() {
        ["--build", path, rest @ ..] => (Path::new(path), rest),
        args => (Path::new(".build"), args),
    };
    let (path, mode) = match args {
        ["--help"] => {
            println!("{HELP}");
            return Ok(());
        }
        [source] => (*source, Mode::Full),
        [source, "--check-only"] => (*source, Mode::Check),
        [source, "--reuse-art"] => (*source, Mode::ReuseArt),
        _ => bail!(HELP),
    };
    import(Path::new(path), build, mode)
}
