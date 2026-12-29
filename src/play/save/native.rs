#[cfg(target_arch = "wasm32")]
pub(super) use super::web::{choose, date};
#[cfg(not(target_arch = "wasm32"))]
use crate::room::Language;
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
use std::path::Path;
use std::{io, path::PathBuf};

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

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn date(ms: u64) -> Option<String> {
    use chrono::{Datelike, Local, TimeZone, Timelike};

    // Saves store UTC Unix milliseconds. Only this display label follows the
    // current local timezone; the stored value and save ordering stay unchanged.
    let local = Local
        .timestamp_millis_opt(i64::try_from(ms).ok()?)
        .earliest()?;
    Some(format!(
        "{:04}.{:02}.{:02}  {}:{:02}",
        local.year(),
        local.month(),
        local.day(),
        local.hour(),
        local.minute()
    ))
}

pub(super) struct SaveNames {
    pub(super) native: String,
    pub(super) flash: String,
}

impl SaveNames {
    pub(super) fn new(name: &str, level: u32) -> Self {
        // Imported character names need not be valid Windows file names.
        // Leave room for the suffix even when every scalar uses two UTF-16 units.
        let clean: String = name
            .trim()
            .chars()
            .take((255 - "-Lv4294967295.rrsav".len()) / 2)
            .map(|c| {
                if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let name = clean.trim_matches([' ', '.']);
        let name = if name.is_empty() { "Remains" } else { name };
        Self {
            native: format!("{name}-Lv{level}.rrsav"),
            flash: format!("{name}({level}).sav"),
        }
    }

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

// A typed extension wins over the filter. Ask once, after resolving the
// full path, so an omitted suffix cannot bypass or misdirect confirmation.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
fn selected_path(
    path: PathBuf,
    save_filter: Option<u32>,
    confirm: impl FnOnce(&Path) -> io::Result<bool>,
) -> io::Result<Option<PathBuf>> {
    let path = with_extension(path, save_filter)?;
    if save_filter.is_some() && path.try_exists()? && !confirm(&path)? {
        return Ok(None);
    }
    Ok(Some(path))
}

pub(super) fn with_extension(mut path: PathBuf, save_filter: Option<u32>) -> io::Result<PathBuf> {
    if let Some(filter) = save_filter
        && path.extension().is_none_or(|ext| ext.is_empty())
    {
        path.set_extension(if filter == 2 { "sav" } else { "rrsav" });
    }
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rrsav") || ext.eq_ignore_ascii_case("sav"))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(path)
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
            WindowsAndMessaging::{
                GetForegroundWindow, GetWindowThreadProcessId, IDYES, MB_DEFBUTTON2,
                MB_ICONWARNING, MB_YESNO, MessageBoxW,
            },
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
    selected_path(path, save.then_some(dialog.nFilterIndex), |path| {
        use std::os::windows::ffi::OsStrExt;
        let message: Vec<_> = language.0["pip/confirmOverwrite"]
            .0
            .encode_utf16()
            .chain("\n\n".encode_utf16())
            .chain(path.as_os_str().encode_wide())
            .chain([0])
            .collect();
        // SAFETY: Both strings are NUL-terminated and live until the prompt returns.
        let result = unsafe {
            MessageBoxW(
                dialog.hwndOwner,
                message.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(result == IDYES)
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn choose(
    character: Option<(&str, u32)>,
    language: &Language,
) -> io::Result<Option<PathBuf>> {
    use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

    let names = character.map(|(name, level)| SaveNames::new(name, level));
    let save = names.is_some();
    let label = &language.0[if save { "pip/savefile" } else { "pip/loadfile" }].0;
    let mut dialog = FileDialog::new().set_title(label.as_str());
    if let Some(names) = &names {
        dialog = dialog
            .set_file_name(names.native.as_str())
            .add_filter("Rust Remains (*.rrsav)", &["rrsav"])
            .add_filter("Remains 1.04 (*.sav)", &["sav"]);
    } else {
        dialog = dialog.add_filter(
            "Rust Remains / Remains 1.04 (*.rrsav, *.sav)",
            &["rrsav", "sav"],
        );
    }
    let Some(path) = (if save {
        dialog.save_file()
    } else {
        dialog.pick_file()
    }) else {
        return Ok(None);
    };
    // Temporary Linux/macOS behavior: rfd returns only a path, not the selected
    // filter. Infer the export format from the suffix, defaulting to .rrsav.
    // Replace this with one explicit format chooser shared by Windows, Linux,
    // and macOS once the desktop save interface is unified.
    let save_filter = save.then(|| {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("sav"))
        {
            2
        } else {
            1
        }
    });
    selected_path(path, save_filter, |path| {
        let message = format!(
            "{}\n\n{}",
            language.0["pip/confirmOverwrite"].0,
            path.display()
        );
        let dialog = MessageDialog::new()
            .set_level(MessageLevel::Warning)
            .set_title(label.as_str())
            .set_description(message)
            .set_buttons(MessageButtons::YesNo);
        let result = dialog.show();
        Ok(matches!(result, MessageDialogResult::Yes))
    })
}

#[cfg(not(any(
    windows,
    target_arch = "wasm32",
    target_os = "linux",
    target_os = "macos"
)))]
pub(super) fn date(_ms: u64) -> Option<String> {
    None
}

#[cfg(not(any(
    windows,
    target_arch = "wasm32",
    target_os = "linux",
    target_os = "macos"
)))]
pub(super) fn choose(
    _character: Option<(&str, u32)>,
    _language: &Language,
) -> io::Result<Option<PathBuf>> {
    Ok(None)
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

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn save_dates_use_the_slot_label_shape() {
    let formatted = date(1_700_000_000_000).unwrap();
    let (day, time) = formatted.split_once("  ").unwrap();
    assert_eq!(day.len(), 10);
    assert_eq!(&day.as_bytes()[4..5], b".");
    assert_eq!(&day.as_bytes()[7..8], b".");
    let (hour, minute) = time.split_once(':').unwrap();
    assert!((1..=2).contains(&hour.len()));
    assert_eq!(minute.len(), 2);
    assert!(date(u64::MAX).is_none());
}

#[test]
fn confirm_only_the_resolved_save_destination() {
    let dir = std::env::temp_dir().join(format!("rr-dialog-{}", fastrand::u64(..)));
    std::fs::create_dir(&dir).unwrap();
    let bare = dir.join("测试");
    for (filter, ext) in [(1, "rrsav"), (2, "sav")] {
        let file = bare.with_extension(ext);
        assert_eq!(
            selected_path(bare.clone(), Some(filter), |_| unreachable!()).unwrap(),
            Some(file.clone())
        );
        std::fs::write(&file, b"old").unwrap();
        assert!(
            selected_path(bare.clone(), Some(filter), |p| {
                assert_eq!(p, file);
                Ok(false)
            })
            .unwrap()
            .is_none()
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        let mut asked = false;
        assert_eq!(
            selected_path(file.clone(), Some(3 - filter), |p| {
                asked = true;
                assert_eq!(p, file);
                Ok(true)
            })
            .unwrap(),
            Some(file.clone())
        );
        assert!(asked);
        assert_eq!(
            selected_path(file.clone(), None, |_| unreachable!()).unwrap(),
            Some(file.clone())
        );
        std::fs::remove_file(file).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}
