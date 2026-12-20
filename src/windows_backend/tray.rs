//! Minimal Win32 system tray UI (`Shell_NotifyIconW`) with dynamic colored dot icons,
//! context menu, sleep/wake recovery (`WM_POWERBROADCAST`), and zero-resource footprint.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{mpsc::Receiver, Arc};
use std::time::Instant;

use windows::core::{w, HSTRING, Result};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject, Ellipse,
    SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    KillTimer, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer,
    TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, HICON, ICONINFO, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
    SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP, WM_COMMAND,
    WM_DESTROY, WM_LBUTTONUP, WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMER, WM_USER, WNDCLASSW,
};

use crate::app::{AppState, ConnectionState, TrayStatus};
use crate::reconnect::ReconnectBackoff;
use crate::windows_backend::a2dp::{A2dpManager, BackendEvent};
use crate::windows_backend::autostart;

pub const WM_TRAYICON: u32 = WM_USER + 1;
pub const WM_BACKEND_EVENT: u32 = WM_APP + 1;

const TIMER_RECONNECT_ID: usize = 1;

const CMD_DEVICE_BASE: usize = 1000;
const CMD_TOGGLE_AUTOCONNECT: usize = 2001;
const CMD_TOGGLE_AUTOSTART: usize = 2002;
const CMD_TOGGLE_NOTIFICATIONS: usize = 2003;
const CMD_OPEN_BT_SETTINGS: usize = 2010;
const CMD_OPEN_SOUND_SETTINGS: usize = 2011;
const CMD_EXIT: usize = 2099;

struct TrayContext {
    hwnd: HWND,
    state: AppState,
    config_path: PathBuf,
    rx: Receiver<BackendEvent>,
    a2dp: A2dpManager,
    backoff: ReconnectBackoff,
    icons: TrayIcons,
    timer_running: bool,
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
pub fn run_tray_loop(
    state: AppState,
    config_path: PathBuf,
) -> Result<()> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("BtAudioBridgeTrayWindow");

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
            w!("BtAudioBridge"),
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
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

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
            });
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Remove tray icon cleanly before exiting.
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
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            handle_menu_command(cmd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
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
                        if state == ConnectionState::Disconnected && ctx.state.config.show_notifications {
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
            write_wide(&mut nid.szInfoTitle, "BtAudioBridge");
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

            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, w!("BtAudioBridge"));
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

            let autostart_flags = if autostart::is_enabled() {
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
            let currently = autostart::is_enabled();
            let _ = autostart::set_enabled(!currently);
        }
        CMD_TOGGLE_NOTIFICATIONS => {
            TRAY_CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.state.config.show_notifications = !ctx.state.config.show_notifications;
                    let _ = ctx.state.config.save_to(&ctx.config_path);
                }
            });
        }
        CMD_OPEN_BT_SETTINGS => {
            open_uri(w!("ms-settings:bluetooth"));
        }
        CMD_OPEN_SOUND_SETTINGS => {
            open_uri(w!("ms-settings:sound"));
        }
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

/// Procedurally creates a tiny 16×16 colored circle icon so no external `.ico` file is required.
fn create_dot_icon(r: u8, g: u8, b: u8) -> Result<HICON> {
    unsafe {
        let size = 16i32;
        let color_bitmap = CreateBitmap(size, size, 1, 32, None);
        let mask_bitmap = CreateBitmap(size, size, 1, 1, None);

        let dc = CreateCompatibleDC(None);
        let old_bmp = SelectObject(dc, color_bitmap.into());

        // Fill background with transparent black, then draw colored circle.
        let brush = CreateSolidBrush(COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16)));
        let old_brush = SelectObject(dc, brush.into());
        let _ = Ellipse(dc, 2, 2, size - 2, size - 2);

        SelectObject(dc, old_brush);
        SelectObject(dc, old_bmp);
        let _ = DeleteObject(brush.into());
        let _ = DeleteDC(dc);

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
