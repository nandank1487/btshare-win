//! Windows backend entry point.

pub mod a2dp;
pub mod autostart;
pub mod single_instance;
pub mod tray;

use windows::core::Result;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

use crate::app::AppState;
use crate::config::{config_path, Config};

pub fn run() -> Result<()> {
    let Some(_guard) = single_instance::SingleInstanceGuard::acquire()? else {
        // Already running in the background.
        return Ok(());
    };

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }

    let path = config_path();
    let config = Config::load_from(&path);
    let state = AppState::new(config);

    let result = tray::run_tray_loop(state, path);

    unsafe {
        CoUninitialize();
    }

    result
}
