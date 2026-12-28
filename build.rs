use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=content/remains.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var_os("CARGO_FEATURE_CLIENT").is_none()
    {
        return;
    }
    let sdk = find_msvc_tools::find_windows_sdk(&env::var("CARGO_CFG_TARGET_ARCH").unwrap())
        .expect("Install the Windows SDK to build the client");
    let compiler = sdk
        .path()
        .map(|dir| dir.join("rc.exe"))
        .find(|p| p.is_file())
        .expect("Missing Windows resource compiler");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let resource = out.join("remains.res");
    let version = env!("CARGO_PKG_VERSION");
    let numeric = version.replace('.', ",");
    std::fs::write(
        out.join("remains.rc"),
        format!(
            r#"1 ICON "content/remains.ico"
1 VERSIONINFO
FILEVERSION {numeric},0
PRODUCTVERSION {numeric},0
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileDescription", "Rust Remains"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "rust-remains"
            VALUE "OriginalFilename", "rust-remains.exe"
            VALUE "ProductName", "Rust Remains"
            VALUE "ProductVersion", "v{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
        ),
    )
    .unwrap();
    assert!(
        Command::new(compiler)
            .args(["/nologo", "/fo"])
            .arg(&resource)
            .arg(out.join("remains.rc"))
            .status()
            .unwrap()
            .success()
    );
    println!(
        "cargo:rustc-link-arg-bin=rust-remains={}",
        resource.display()
    );
}
