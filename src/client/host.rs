use bevy::prelude::*;

pub(super) struct HostPlugin;

impl Plugin for HostPlugin {
    fn build(&self, _app: &mut App) {
        #[cfg(windows)]
        _app.add_systems(PreUpdate, window_icons);
    }
}

pub(super) fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let path: Vec<u16> = url.encode_utf16().chain([0]).collect();
        // Only an explicit click can open an HTTP(S) URL. The string remains
        // live and terminated for the duration of the Windows API call.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }
    #[cfg(target_os = "linux")]
    {
        // xdg-open can wait for the browser to exit. Reap it off the game thread.
        let url = url.to_owned();
        if let Err(error) = std::thread::Builder::new().spawn(move || {
            match std::process::Command::new("xdg-open").arg(url).status() {
                Ok(status) if status.success() => {}
                Ok(status) => warn!("xdg-open exited with {status}"),
                Err(error) => warn!("Cannot run xdg-open: {error}"),
            }
        }) {
            warn!("Cannot start link opener: {error}");
        }
    }
}

#[cfg(windows)]
fn window_icons(
    _: bevy::ecs::system::NonSendMarker,
    mut created: MessageReader<bevy::window::WindowCreated>,
    mut scaled: MessageReader<bevy::window::WindowScaleFactorChanged>,
) {
    use winit::{
        dpi::PhysicalSize,
        platform::windows::{IconExtWindows, WindowExtWindows},
        window::Icon,
    };
    let windows = created
        .read()
        .map(|e| e.window)
        .chain(scaled.read().map(|e| e.window));
    for entity in windows {
        bevy::winit::WINIT_WINDOWS.with_borrow(|all| {
            let Some(window) = all.get_window(entity) else {
                return;
            };
            // Resource 1 is the multi-size ICO already linked by build.rs.
            let load = |size: f64| {
                let px = (size * window.scale_factor()).round() as u32;
                Icon::from_resource(1, Some(PhysicalSize::new(px, px)))
            };
            match (load(16.), load(32.)) {
                (Ok(small), Ok(large)) => {
                    window.set_window_icon(Some(small));
                    window.set_taskbar_icon(Some(large));
                }
                (Err(err), _) | (_, Err(err)) => warn!("Cannot load window icon: {err}"),
            }
        });
    }
}
