//! Manages per-user "Start with Windows" registration without requiring admin rights.
//!
//! Uses `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::env;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

const RUN_KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE_NAME: windows::core::PCWSTR = w!("BtAudioBridge");

/// Returns `true` if the app is currently registered to launch at Windows sign-in.
pub fn is_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, Some(0), KEY_QUERY_VALUE, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let status = RegQueryValueExW(hkey, VALUE_NAME, None, None, None, None);
        let _ = RegCloseKey(hkey);
        status == ERROR_SUCCESS
    }
}

/// Enables or disables automatic startup at Windows sign-in.
pub fn set_enabled(enable: bool) -> windows::core::Result<()> {
    unsafe {
        let mut hkey = HKEY::default();
        let open_status =
            RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, Some(0), KEY_SET_VALUE, &mut hkey);
        if open_status != ERROR_SUCCESS {
            return Err(windows::core::Error::from_hresult(open_status.to_hresult()));
        }

        let result = if enable {
            let exe = env::current_exe().map_err(|_| {
                windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)
            })?;
            let command = format!("\"{}\" --background", exe.display());
            let wide: Vec<u16> = HSTRING::from(command).as_wide().iter().copied().chain(Some(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, VALUE_NAME, Some(0), REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(hkey, VALUE_NAME)
        };

        let _ = RegCloseKey(hkey);

        if result == ERROR_SUCCESS || !enable {
            Ok(())
        } else {
            Err(windows::core::Error::from_hresult(result.to_hresult()))
        }
    }
}
