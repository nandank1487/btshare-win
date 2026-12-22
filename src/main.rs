#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod core;

#[cfg(target_os = "windows")]
mod bluetooth;
#[cfg(target_os = "windows")]
mod tray;

fn main() {
    #[cfg(target_os = "windows")]
    {
        if let Err(err) = run_windows() {
            show_error(&format!("btshare-win failed to start:\n\n{err}"));
            std::process::exit(1);
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let path = core::config_path();
        let cfg = core::Config::load_from(&path);
        println!("btshare-win is a Windows 10 (2004+) / Windows 11 audio receiver.");
        println!("Config path: {}", path.display());
        println!(
            "Loaded defaults -> auto_connect={}, auto_connect_hfp={}, show_notifications={}",
            cfg.auto_connect, cfg.auto_connect_hfp, cfg.show_notifications
        );
    }
}

#[cfg(target_os = "windows")]
fn run_windows() -> windows::core::Result<()> {
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Threading::CreateMutexW;

    struct SingleInstanceGuard(HANDLE);
    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    let start_in_background = std::env::args().any(|a| a == "--background");

    let handle = unsafe { CreateMutexW(None, true, w!("Local\\btshare-win_SingleInstance"))? };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(handle);
        }
        // Already running: bring the main app window forward so relaunching always shows UI.
        tray::activate_existing_instance();
        return Ok(());
    }
    let _guard = SingleInstanceGuard(handle);

    // Crisp per-monitor DPI scaling before creating any windows.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }

    let path = core::config_path();
    let config = core::Config::load_from(&path);
    #[cfg(feature = "hfp")]
    let mut state = core::AppState::new(config);
    #[cfg(not(feature = "hfp"))]
    let state = core::AppState::new(config);
    #[cfg(feature = "hfp")]
    {
        let pkg = bluetooth::current_package_full_name();
        state.has_package_identity = pkg.is_some();
        state.package_full_name = pkg;
    }

    let result = tray::run_app_loop(state, path, !start_in_background);

    unsafe {
        CoUninitialize();
    }

    result
}

#[cfg(target_os = "windows")]
fn show_error(message: &str) {
    use windows::core::{w, HSTRING};
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let text = HSTRING::from(message);
    unsafe {
        let _ = MessageBoxW(None, &text, w!("btshare-win"), MB_OK | MB_ICONERROR);
    }
}
