pub(super) use self::exists as export_exists;
use super::{
    SaveTarget, Storage,
    file::{MAX_BYTES, SaveNames, with_extension},
};
use crate::{profile::store, room::Language};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};
pub(super) use store::replace;

// A Save As dialog can also point back to a numbered slot. Unlike Windows,
// Linux may have both SLOT-03.rrsav and slot-03.rrsav in the same directory.
fn slot_in(folder: &Path, path: &Path) -> Option<usize> {
    let name = path.file_name()?.to_str()?;
    let index = (0..=10).find(|i| {
        let slot = format!("slot-{i:02}.rrsav");
        name == slot || cfg!(windows) && name.eq_ignore_ascii_case(&slot)
    })?;
    (path.parent()?.canonicalize().ok()? == folder.canonicalize().ok()?).then_some(index)
}

impl Storage {
    pub(super) fn numbered_slot(&self, path: &Path) -> Option<usize> {
        slot_in(&self.folder, path)
    }

    pub(super) fn is_backup(&self, path: &Path, slot: usize) -> io::Result<bool> {
        let backup = self
            .folder
            .join("backup")
            .join(format!("slot-{slot:02}.rrsav"));
        Ok(backup.is_file() && path.canonicalize()? == backup.canonicalize()?)
    }
}

pub(super) const DEFERRED: bool = false;

pub(super) fn committed() -> io::Result<bool> {
    Ok(true)
}

impl SaveTarget {
    pub(crate) fn selected() -> io::Result<Option<Self>> {
        Ok(None)
    }
}

impl Storage {
    pub(super) fn log_failure(&self, message: &str) {
        let _ = store::replace(&self.folder.join("last-error.txt"), &[message.as_bytes()]);
    }
}

pub(crate) fn log(world: &bevy::prelude::World, details: &str) {
    use std::{
        io::Write,
        time::{SystemTime, UNIX_EPOCH},
    };
    let Some(storage) = world.get_resource::<Storage>() else {
        return;
    };
    let save = || -> io::Result<()> {
        let path = storage.folder.join("recovery.log");
        std::fs::create_dir_all(&storage.folder)?;
        if path.metadata().is_ok_and(|m| m.len() >= 64 * 1024) {
            std::fs::rename(&path, path.with_extension("old.log"))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        writeln!(file, "[{}] {details}", now.as_secs())
    };
    if let Err(error) = save() {
        bevy::log::warn!("Could not record save diagnostics: {error}");
    }
}

pub(super) fn exists(path: &Path) -> io::Result<bool> {
    path.try_exists()
}

pub(super) fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    read_file(File::open(path)?)
}

fn read_file(source: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    source.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "save too large"));
    }
    Ok(bytes)
}

pub(super) fn publish(
    path: &Path,
    index: usize,
    chunks: &[&[u8]],
    verified: impl FnOnce(&[u8]) -> bool,
) -> io::Result<()> {
    preserve_slot(path, index, verified)
        .map_err(|e| io::Error::new(e.kind(), format!("backup: {e}")))?;
    replace(path, chunks).map_err(|e| io::Error::new(e.kind(), format!("publish: {e}")))
}

// One ordinary, user-loadable previous generation per numbered slot. Never
// displace a backup with corrupt data or silently discard an unknown format.
// An I/O failure leaves the primary untouched and goes through the normal UI.
fn preserve_slot(
    path: &Path,
    index: usize,
    verified: impl FnOnce(&[u8]) -> bool,
) -> io::Result<()> {
    let mut source = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let folder = path.with_file_name("backup");
    let invalid = || {
        folder.join(format!(
            "slot-{index:02}-{:016x}.invalid",
            fastrand::u64(..)
        ))
    };
    // The reader's size cap protects decoding. A pre-existing oversized file
    // still needs a complete archive before the slot can be reused.
    if source.metadata()?.len() > MAX_BYTES {
        return store::replace_with(&invalid(), |sink| io::copy(&mut source, sink).map(|_| ()));
    }
    let previous = read_file(source)?;
    let backup = if verified(&previous) {
        folder.join(format!("slot-{index:02}.rrsav"))
    } else {
        invalid()
    };
    store::replace(&backup, &[&previous])
}

#[cfg(windows)]
pub(super) fn date(ms: u64) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
    };

    // FILETIME counts 100 ns intervals since 1601-01-01 UTC.
    let ticks = ms.checked_add(11_644_473_600_000)?.checked_mul(10_000)?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: The output buffers are distinct. A null zone selects the system zone.
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
        {
            return None;
        }
    }
    Some(format!(
        "{:04}.{:02}.{:02}  {}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
    ))
}

impl SaveNames {
    #[cfg(any(windows, test))]
    fn switch(&self, typed: &str, filter: u32) -> Option<&str> {
        // Windows can already have replaced or hidden the suffix.
        let stem = typed
            .strip_suffix(".rrsav")
            .or_else(|| typed.strip_suffix(".sav"))
            .unwrap_or(typed);
        if self.native.strip_suffix(".rrsav") != Some(stem)
            && self.flash.strip_suffix(".sav") != Some(stem)
        {
            return None;
        }
        match filter {
            1 => Some(&self.native),
            2 => Some(&self.flash),
            _ => None,
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn save_type_changed(
    child: windows_sys::Win32::Foundation::HWND,
    message: u32,
    _: usize,
    data: isize,
) -> usize {
    use windows_sys::Win32::UI::{
        Controls::{Dialogs::*, NMHDR, edt1},
        WindowsAndMessaging::{GetParent, SendMessageW, WM_NOTIFY},
    };
    // SAFETY: On WM_NOTIFY the payload starts with NMHDR. Only the type
    // change notification carries the OFNOTIFY used below. The dialog and
    // its SaveNames live through this synchronous call to GetSaveFileNameW.
    unsafe {
        if message != WM_NOTIFY || data == 0 || (*(data as *const NMHDR)).code != CDN_TYPECHANGE {
            return 0;
        }
        let Some(dialog) = (*(data as *const OFNOTIFYW)).lpOFN.as_ref() else {
            return 0;
        };
        let Some(names) = (dialog.lCustData as *const SaveNames).as_ref() else {
            return 0;
        };
        let filter = dialog.nFilterIndex;
        let parent = GetParent(child);
        let mut text = [0u16; 260];
        let count = SendMessageW(parent, CDM_GETSPEC, text.len(), text.as_mut_ptr() as isize);
        if (1..=text.len() as isize).contains(&count)
            && let Ok(current) = String::from_utf16(&text[..count as usize - 1])
            && let Some(name) = names.switch(&current, filter)
        {
            let value: Vec<_> = name.encode_utf16().chain([0]).collect();
            SendMessageW(
                parent,
                CDM_SETCONTROLTEXT,
                edt1 as usize,
                value.as_ptr() as isize,
            );
        }
    }
    0
}

#[cfg(windows)]
pub(super) fn choose(
    character: Option<(&str, u32)>,
    language: &Language,
) -> io::Result<Option<PathBuf>> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::{
        Win32::UI::{
            Controls::Dialogs::*,
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
        core::w,
    };

    let names = character.map(|(name, level)| SaveNames::new(name, level));
    let save = names.is_some();
    let label = &language.0[if save { "pip/savefile" } else { "pip/loadfile" }].0;
    let title: Vec<_> = label.encode_utf16().chain([0]).collect();
    let mut file = vec![0; 32_768];
    if let Some(names) = &names {
        for (slot, value) in file.iter_mut().zip(names.native.encode_utf16()) {
            *slot = value;
        }
    }
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrTitle: title.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrFilter: if save {
            w!("Rust Remains (*.rrsav)\0*.rrsav\0Remains 1.04 (*.sav)\0*.sav\0")
        } else {
            w!(
                "Rust Remains / Remains 1.04 (*.rrsav, *.sav)\0*.rrsav;*.sav\0Rust Remains (*.rrsav)\0*.rrsav\0Remains 1.04 (*.sav)\0*.sav\0"
            )
        },
        nFilterIndex: 1,
        lpstrDefExt: w!(""),
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_HIDEREADONLY
            | OFN_PATHMUSTEXIST
            | if save { 0 } else { OFN_FILEMUSTEXIST },
        ..Default::default()
    };
    if let Some(names) = &names {
        dialog.Flags |= OFN_ENABLEHOOK;
        dialog.lpfnHook = Some(save_type_changed);
        dialog.lCustData = std::ptr::from_ref(names) as isize;
    }
    // SAFETY: All UTF-16 buffers outlive this synchronous call. nMaxFile counts u16s.
    unsafe {
        let owner = GetForegroundWindow();
        let mut pid = 0;
        if !owner.is_null() {
            GetWindowThreadProcessId(owner, &mut pid);
            if pid == std::process::id() {
                dialog.hwndOwner = owner;
            }
        }
        let ok = if save {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        };
        if ok == 0 {
            return match CommDlgExtendedError() {
                0 => Ok(None),
                code => Err(io::Error::other(format!(
                    "Win32 file dialog error 0x{code:04X}"
                ))),
            };
        }
    }
    let end = file
        .iter()
        .position(|&ch| ch == 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    let path = PathBuf::from(OsString::from_wide(&file[..end]));
    with_extension(path, save.then_some(dialog.nFilterIndex)).map(Some)
}

#[cfg(target_os = "linux")]
pub(super) fn date(ms: u64) -> Option<String> {
    let utc = chrono::DateTime::from_timestamp_millis(ms.try_into().ok()?)?;
    Some(
        utc.with_timezone(&chrono::Local)
            .format("%Y.%m.%d  %-H:%M")
            .to_string(),
    )
}

#[cfg(target_os = "linux")]
pub(super) fn choose(
    character: Option<(&str, u32)>,
    language: &Language,
) -> io::Result<Option<PathBuf>> {
    let dialog = rfd::FileDialog::new();
    let path = if let Some((name, level)) = character {
        // The portal returns a file name, not the selected filter.
        let names = SaveNames::new(name, level);
        dialog
            .set_title(format!(
                "{} · Remains 1.04: {}",
                language.0["pip/savefile"].0, names.flash
            ))
            .set_file_name(names.native)
            .add_filter("Rust Remains (*.rrsav)", &["rrsav"])
            .add_filter("Remains 1.04 (*.sav)", &["sav"])
            .save_file()
    } else {
        dialog
            .set_title(&language.0["pip/loadfile"].0)
            .add_filter("Rust Remains / Remains 1.04", &["rrsav", "sav"])
            .pick_file()
    };
    path.map(|p| with_extension(p, character.map(|_| 1)))
        .transpose()
}

#[test]
fn export_name_follows_format_until_the_player_edits_it() {
    let names = SaveNames::new("Littlepip", 10);
    assert_eq!(names.native, "Littlepip-Lv10.rrsav");
    assert_eq!(names.switch(&names.native, 2), Some("Littlepip(10).sav"));
    assert_eq!(
        names.switch("Littlepip(10).rrsav", 1),
        Some(names.native.as_str())
    );
    assert_eq!(
        names.switch("Littlepip-Lv10", 2),
        Some(names.flash.as_str())
    );
    assert_eq!(names.switch("My file.rrsav", 2), None);
    assert_eq!(names.switch("", 1), None);
    let imported = SaveNames::new("  小马/\\:*?  ", 1);
    assert_eq!(imported.native, "小马_____-Lv1.rrsav");
    assert_eq!(imported.flash, "小马_____(1).sav");
}

#[test]
fn only_the_resolved_slot_in_the_save_folder_is_internal() {
    let dir = std::env::temp_dir().join(format!("rr-dialog-{}", fastrand::u64(..)));
    std::fs::create_dir(&dir).unwrap();
    let bare = dir.join("slot-03");
    let main = with_extension(bare.clone(), Some(1)).unwrap();
    std::fs::write(&main, b"old").unwrap();
    assert!(export_exists(&main).unwrap());
    assert_eq!(slot_in(&dir, &main), Some(3));
    assert_eq!(
        slot_in(&dir, &dir.join("SLOT-03.rrsav")),
        cfg!(windows).then_some(3)
    );
    assert_eq!(slot_in(dir.parent().unwrap(), &main), None);
    assert_eq!(slot_in(&dir, &with_extension(bare, Some(2)).unwrap()), None);
    assert_eq!(with_extension(main.clone(), Some(2)).unwrap(), main);
    std::fs::remove_file(main).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
