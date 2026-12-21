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
        println!("btshare-win is a Windows 10 (2004+) / Windows 11 tray utility.");
        println!("Config path: {}", path.display());
        println!(
            "Loaded defaults -> auto_connect={}, show_notifications={}",
            cfg.auto_connect, cfg.show_notifications
        );
        println!("See README.md for build instructions targeting Windows.");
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

    let handle = unsafe { CreateMutexW(None, true, w!("Local\\btshare-win_SingleInstance"))? };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(handle);
        }
        // Already running: pop open its tray menu so relaunching gives visible feedback.
        tray::activate_existing_instance();
        return Ok(());
    }
    let _guard = SingleInstanceGuard(handle);

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }

    let path = core::config_path();
    let config = core::Config::load_from(&path);
    let state = core::AppState::new(config);

    let result = tray::run_tray_loop(state, path);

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
