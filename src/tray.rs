//! Minimal Win32 system tray UI (`Shell_NotifyIconW`) with crisp 32×32 ARGB dot icons,
//! context menu, per-user auto-start toggle, and sleep/wake recovery (`WM_POWERBROADCAST`).

use std::cell::RefCell;
use std::env;
use std::path::PathBuf;
use std::sync::{mpsc::Receiver, Arc};
use std::time::Instant;

use windows::core::{w, HSTRING, Result};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos,
    GetMessageW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetForegroundWindow, SetTimer, TrackPopupMenu, TranslateMessage,
    CW_USEDEFAULT, HICON, ICONINFO, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, SW_SHOWNORMAL, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_NULL,
    WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMER, WM_USER, WNDCLASSW,
};

use crate::bluetooth::{A2dpManager, BackendEvent};
use crate::core::{AppState, ConnectionState, ReconnectBackoff, TrayStatus};

pub const WM_TRAYICON: u32 = WM_USER + 1;
pub const WM_BACKEND_EVENT: u32 = WM_APP + 1;
pub const WM_SHOW_MENU: u32 = WM_APP + 2;

const TRAY_WINDOW_CLASS: windows::core::PCWSTR = w!("btshare-winTrayWindow");
const RUN_KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: windows::core::PCWSTR = w!("btshare-win");

const TIMER_RECONNECT_ID: usize = 1;

const CMD_DEVICE_BASE: usize = 1000;
const CMD_TOGGLE_AUTOCONNECT: usize = 2001;
const CMD_TOGGLE_AUTOSTART: usize = 2002;
const CMD_TOGGLE_NOTIFICATIONS: usize = 2003;
const CMD_OPEN_BT_SETTINGS: usize = 2010;
const CMD_OPEN_SOUND_SETTINGS: usize = 2011;
const CMD_EXIT: usize = 2099;

/// If another instance is already running, asks it to open its tray menu at the cursor.
pub fn activate_existing_instance() -> bool {
    unsafe {
        if let Ok(hwnd) = FindWindowW(TRAY_WINDOW_CLASS, None) {
            if !hwnd.0.is_null() {
                let _ = PostMessageW(Some(hwnd), WM_SHOW_MENU, WPARAM(0), LPARAM(0));
                return true;
            }
        }
        false
    }
}

struct TrayContext {
    hwnd: HWND,
    state: AppState,
    config_path: PathBuf,
    rx: Receiver<BackendEvent>,
    a2dp: A2dpManager,
    backoff: ReconnectBackoff,
    icons: TrayIcons,
    timer_running: bool,
    taskbar_created_msg: u32,
}

struct TrayIcons {
    idle: HICON,
    connecting: HICON,
    connected: HICON,
}

impl TrayIcons {
    fn create() -> Result<Self> {
        Ok(Self {
            idle: create_dot_icon(0x88, 0x88, 0x88)?,       // Gray
            connecting: create_dot_icon(0xF5, 0x9E, 0x0B)?, // Amber
            connected: create_dot_icon(0x22, 0xC5, 0x5E)?,  // Green
        })
    }

    fn for_status(&self, status: TrayStatus) -> HICON {
        match status {
            TrayStatus::Idle => self.idle,
            TrayStatus::Connecting => self.connecting,
            TrayStatus::Connected => self.connected,
        }
    }
}

impl Drop for TrayIcons {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyIcon(self.idle);
            let _ = DestroyIcon(self.connecting);
            let _ = DestroyIcon(self.connected);
        }
    }
}

thread_local! {
    static TRAY_CTX: RefCell<Option<TrayContext>> = const { RefCell::new(None) };
}

/// Runs the hidden Win32 tray window and message loop until the user clicks "Exit".
pub fn run_tray_loop(state: AppState, config_path: PathBuf) -> Result<()> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = TRAY_WINDOW_CLASS;
        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            w!("btshare-win"),
            Default::default(),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;

        let (tx, rx) = std::sync::mpsc::channel();
        let hwnd_raw = hwnd.0 as isize;
        let notify = Arc::new(move || {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut _)),
                WM_BACKEND_EVENT,
                WPARAM(0),
                LPARAM(0),
            );
        });

        let a2dp = A2dpManager::start(tx, notify)?;
        let icons = TrayIcons::create()?;

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: icons.for_status(state.tray_status()),
            ..Default::default()
        };
        write_wide(&mut nid.szTip, &state.tooltip());
        if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
            return Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_FAIL,
            ));
        }

        TRAY_CTX.with(|cell| {
            *cell.borrow_mut() = Some(TrayContext {
                hwnd,
                state,
                config_path,
                rx,
                a2dp,
                backoff: ReconnectBackoff::default_schedule(),
                icons,
                timer_running: false,
                taskbar_created_msg,
            });
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let remove_nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &remove_nid);

        TRAY_CTX.with(|cell| {
            *cell.borrow_mut() = None;
        });

        Ok(())
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_BACKEND_EVENT => {
            TRAY_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    process_backend_events(ctx);
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_RECONNECT_ID {
                TRAY_CTX.with(|cell| {
                    if let Some(ctx) = cell.borrow_mut().as_mut() {
                        handle_reconnect_tick(ctx);
                    }
                });
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let event = wparam.0 as u32;
            if event == PBT_APMRESUMEAUTOMATIC || event == PBT_APMRESUMESUSPEND {
                TRAY_CTX.with(|cell| {
                    if let Some(ctx) = cell.borrow_mut().as_mut() {
                        ctx.backoff.trigger_now(Instant::now());
                        ensure_timer(ctx, true);
                    }
                });
            }
            LRESULT(1)
        }
        WM_TRAYICON => {
            let mouse_msg = (lparam.0 & 0xFFFF) as u32;
            if mouse_msg == WM_RBUTTONUP || mouse_msg == WM_LBUTTONUP {
                show_context_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_SHOW_MENU => {
            show_context_menu(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            handle_menu_command(cmd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        other => {
            let recreated = TRAY_CTX.with(|cell| {
                cell.borrow().as_ref().is_some_and(|ctx| {
                    ctx.taskbar_created_msg != 0 && other == ctx.taskbar_created_msg
                })
            });
            if recreated {
                TRAY_CTX.with(|cell| {
                    if let Some(ctx) = cell.borrow().as_ref() {
                        let mut nid = NOTIFYICONDATAW {
                            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                            hWnd: ctx.hwnd,
                            uID: 1,
                            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                            uCallbackMessage: WM_TRAYICON,
                            hIcon: ctx.icons.for_status(ctx.state.tray_status()),
                            ..Default::default()
                        };
                        write_wide(&mut nid.szTip, &ctx.state.tooltip());
                        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
                    }
                });
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }
}

fn process_backend_events(ctx: &mut TrayContext) {
    let mut should_notify_balloon: Option<String> = None;

    while let Ok(event) = ctx.rx.try_recv() {
        match event {
            BackendEvent::DeviceAdded { id, name } => {
                ctx.state.upsert_device(id, name);
                ctx.backoff.trigger_now(Instant::now());
            }
            BackendEvent::DeviceRemoved { id } => {
                ctx.state.remove_device(&id);
            }
            BackendEvent::StateChanged { id, state } => {
                let device_name = ctx
                    .state
                    .devices
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name.clone());
                ctx.state.set_device_state(&id, state);

                match state {
                    ConnectionState::Connected => {
                        ctx.backoff.reset();
                        ensure_timer(ctx, false);
                        if ctx.state.config.show_notifications {
                            if let Some(name) = device_name {
                                should_notify_balloon = Some(format!("Connected to {}", name));
                            }
                        }
                    }
                    ConnectionState::Disconnected | ConnectionState::Error => {
                        if ctx.state.next_auto_connect_target().is_some() {
                            ctx.backoff.schedule_next(Instant::now());
                            ensure_timer(ctx, true);
                        }
                        if state == ConnectionState::Disconnected
                            && ctx.state.config.show_notifications
                        {
                            if let Some(name) = device_name {
                                should_notify_balloon = Some(format!("Disconnected from {}", name));
                            }
                        }
                    }
                    ConnectionState::Connecting => {}
                }
            }
        }
    }

    update_tray_icon(ctx, should_notify_balloon.as_deref());

    if ctx.state.next_auto_connect_target().is_some() {
        if ctx.backoff.is_due(Instant::now()) {
            handle_reconnect_tick(ctx);
        } else {
            ensure_timer(ctx, true);
        }
    } else {
        ensure_timer(ctx, false);
    }
}

fn handle_reconnect_tick(ctx: &mut TrayContext) {
    let now = Instant::now();
    if let Some(target) = ctx.state.next_auto_connect_target().cloned() {
        if ctx.backoff.is_due(now) {
            ctx.backoff.schedule_next(now);
            ctx.a2dp.connect(target.id);
        }
    } else {
        ensure_timer(ctx, false);
    }
}

fn ensure_timer(ctx: &mut TrayContext, enable: bool) {
    unsafe {
        if enable && !ctx.timer_running {
            SetTimer(Some(ctx.hwnd), TIMER_RECONNECT_ID, 1000, None);
            ctx.timer_running = true;
        } else if !enable && ctx.timer_running {
            let _ = KillTimer(Some(ctx.hwnd), TIMER_RECONNECT_ID);
            ctx.timer_running = false;
        }
    }
}

fn update_tray_icon(ctx: &TrayContext, balloon_text: Option<&str>) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: ctx.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP,
            hIcon: ctx.icons.for_status(ctx.state.tray_status()),
            ..Default::default()
        };
        write_wide(&mut nid.szTip, &ctx.state.tooltip());

        if let Some(text) = balloon_text {
            nid.uFlags |= NIF_INFO;
            nid.dwInfoFlags = NIIF_INFO;
            write_wide(&mut nid.szInfoTitle, "btshare-win");
            write_wide(&mut nid.szInfo, text);
        }

        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn show_context_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };

        TRAY_CTX.with(|cell| {
            let borrow = cell.borrow();
            let Some(ctx) = borrow.as_ref() else {
                return;
            };

            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, w!("btshare-win"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            if ctx.state.devices.is_empty() {
                let _ = AppendMenuW(
                    menu,
                    MF_STRING | MF_GRAYED,
                    0,
                    w!("No paired Bluetooth phone found"),
                );
            } else {
                for (idx, device) in ctx.state.devices.iter().enumerate() {
                    let label = format!("{} ({})", device.name, device.state.label());
                    let wide = HSTRING::from(label);
                    let flags = if device.state == ConnectionState::Connected {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    let _ = AppendMenuW(menu, flags, CMD_DEVICE_BASE + idx, &wide);
                }
            }

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            let auto_connect_flags = if ctx.state.config.auto_connect {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let _ = AppendMenuW(
                menu,
                auto_connect_flags,
                CMD_TOGGLE_AUTOCONNECT,
                w!("Auto-connect phone"),
            );

            let autostart_flags = if autostart_is_enabled() {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let _ = AppendMenuW(
                menu,
                autostart_flags,
                CMD_TOGGLE_AUTOSTART,
                w!("Start with Windows"),
            );

            let notif_flags = if ctx.state.config.show_notifications {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let _ = AppendMenuW(
                menu,
                notif_flags,
                CMD_TOGGLE_NOTIFICATIONS,
                w!("Show connect notifications"),
            );

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_BT_SETTINGS,
                w!("Bluetooth Settings..."),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_SOUND_SETTINGS,
                w!("Sound / Mic Settings..."),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("Exit"));
        });

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

fn handle_menu_command(cmd: usize) {
    if cmd >= CMD_DEVICE_BASE && cmd < CMD_DEVICE_BASE + 500 {
        let index = cmd - CMD_DEVICE_BASE;
        TRAY_CTX.with(|cell| {
            if let Some(ctx) = cell.borrow_mut().as_mut() {
                if let Some(device) = ctx.state.devices.get(index).cloned() {
                    if device.state == ConnectionState::Connected
                        || device.state == ConnectionState::Connecting
                    {
                        ctx.state.manually_disconnected_id = Some(device.id.clone());
                        ctx.backoff.reset();
                        ensure_timer(ctx, false);
                        ctx.a2dp.disconnect(&device.id);
                    } else {
                        ctx.state.manually_disconnected_id = None;
                        ctx.state.config.preferred_device_id = Some(device.id.clone());
                        ctx.state.config.preferred_device_name = Some(device.name.clone());
                        let _ = ctx.state.config.save_to(&ctx.config_path);
                        ctx.backoff.reset();
                        ctx.a2dp.connect(device.id);
                    }
                }
            }
        });
        return;
    }

    match cmd {
        CMD_TOGGLE_AUTOCONNECT => {
            TRAY_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.state.config.auto_connect = !ctx.state.config.auto_connect;
                    let _ = ctx.state.config.save_to(&ctx.config_path);
                    if ctx.state.config.auto_connect {
                        ctx.backoff.trigger_now(Instant::now());
                        ensure_timer(ctx, true);
                    } else {
                        ctx.backoff.reset();
                        ensure_timer(ctx, false);
                    }
                }
            });
        }
        CMD_TOGGLE_AUTOSTART => {
            let currently = autostart_is_enabled();
            let _ = autostart_set_enabled(!currently);
        }
        CMD_TOGGLE_NOTIFICATIONS => {
            TRAY_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.state.config.show_notifications = !ctx.state.config.show_notifications;
                    let _ = ctx.state.config.save_to(&ctx.config_path);
                }
            });
        }
        CMD_OPEN_BT_SETTINGS => open_uri(w!("ms-settings:bluetooth")),
        CMD_OPEN_SOUND_SETTINGS => open_uri(w!("ms-settings:sound")),
        CMD_EXIT => {
            TRAY_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow().as_ref() {
                    ctx.a2dp.close_all();
                    unsafe {
                        let _ = DestroyWindow(ctx.hwnd);
                    }
                }
            });
        }
        _ => {}
    }
}

fn open_uri(uri: windows::core::PCWSTR) {
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), uri, None, None, SW_SHOWNORMAL);
    }
}

fn write_wide(buf: &mut [u16], text: &str) {
    buf.fill(0);
    let max_len = buf.len().saturating_sub(1);
    for (i, ch) in text.encode_utf16().take(max_len).enumerate() {
        buf[i] = ch;
    }
}

/// Procedurally creates a crisp 32×32 ARGB colored circle icon with a subtle contrast rim.
fn create_dot_icon(r: u8, g: u8, b: u8) -> Result<HICON> {
    unsafe {
        let size: i32 = 32;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color_bitmap = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        if bits.is_null() {
            let _ = DeleteObject(color_bitmap.into());
            return Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_FAIL,
            ));
        }

        let pixel_count = (size * size) as usize;
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, pixel_count * 4);
        let center = (size as f32 - 1.0) * 0.5;
        let outer_radius = 12.5_f32;
        let border_width = 1.6_f32;

        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 - center;
                let dy = y as f32 - center;
                let dist = (dx * dx + dy * dy).sqrt();
                let idx = ((y * size + x) as usize) * 4;

                let alpha_f = (outer_radius + 0.7 - dist).clamp(0.0, 1.0);
                if alpha_f <= 0.0 {
                    pixels[idx] = 0;
                    pixels[idx + 1] = 0;
                    pixels[idx + 2] = 0;
                    pixels[idx + 3] = 0;
                    continue;
                }

                let rim_t =
                    ((dist - (outer_radius - border_width)) / border_width).clamp(0.0, 1.0);
                let cr = (r as f32 * (1.0 - rim_t) + 255.0 * rim_t * 0.85) as u8;
                let cg = (g as f32 * (1.0 - rim_t) + 255.0 * rim_t * 0.85) as u8;
                let cb = (b as f32 * (1.0 - rim_t) + 255.0 * rim_t * 0.85) as u8;

                let a = (alpha_f * 255.0).round() as u8;
                pixels[idx] = ((cb as u16 * a as u16) / 255) as u8;
                pixels[idx + 1] = ((cg as u16 * a as u16) / 255) as u8;
                pixels[idx + 2] = ((cr as u16 * a as u16) / 255) as u8;
                pixels[idx + 3] = a;
            }
        }

        let mask_data = vec![0u8; (size as usize / 8) * size as usize];
        let mask_bitmap = CreateBitmap(size, size, 1, 1, Some(mask_data.as_ptr() as *const _));

        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bitmap,
            hbmColor: color_bitmap,
        };

        let icon = CreateIconIndirect(&icon_info);
        let _ = DeleteObject(color_bitmap.into());
        let _ = DeleteObject(mask_bitmap.into());
        icon
    }
}

// ---------------------------------------------------------------------------
// Per-user "Start with Windows" (HKCU\...\Run — no admin rights needed)
// ---------------------------------------------------------------------------

fn autostart_is_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, Some(0), KEY_QUERY_VALUE, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let status = RegQueryValueExW(hkey, RUN_VALUE, None, None, None, None);
        let _ = RegCloseKey(hkey);
        status == ERROR_SUCCESS
    }
}

fn autostart_set_enabled(enable: bool) -> Result<()> {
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
            let wide: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, RUN_VALUE, Some(0), REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(hkey, RUN_VALUE)
        };

        let _ = RegCloseKey(hkey);

        if result == ERROR_SUCCESS || !enable {
            Ok(())
        } else {
            Err(windows::core::Error::from_hresult(result.to_hresult()))
        }
    }
}
