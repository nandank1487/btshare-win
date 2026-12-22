//! Modern Windows 11 UI for `btshare-win`:
//! - Full app window with draggable custom title bar, Minimize / Close-to-tray buttons,
//!   and navigation rail (`Devices` | `Calls & Mic` | `Settings`).
//! - Compact system tray dot icon + quick flyout menu.
//! - Auto Dark/Light theme, HiDPI scaling, DWM rounded corners, and zero extra dependencies.

use std::cell::RefCell;
use std::env;
use std::path::PathBuf;
use std::sync::{mpsc::Receiver, Arc};
use std::time::Instant;

use windows::core::{w, Result};
use windows::Win32::Foundation::{
    COLORREF, ERROR_SUCCESS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateBitmap, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, RoundRect, SelectObject,
    SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HDC, HFONT, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, PS_NULL, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW, FindWindowW, GetClientRect, GetCursorPos, GetMessageW, GetWindowRect,
    IsWindowVisible, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    TranslateMessage, CW_USEDEFAULT, HICON, HTCAPTION, HTCLIENT, HWND_TOPMOST, ICONINFO,
    IDC_ARROW, IDC_HAND, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, SWP_NOACTIVATE,
    SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_PAINT, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WM_USER,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP,
};

use crate::bluetooth::{A2dpManager, BackendEvent};
#[cfg(feature = "hfp")]
use crate::bluetooth::HfpManager;
use crate::core::{AppState, ConnectionState, ReconnectBackoff, TrayStatus};
#[cfg(feature = "hfp")]
use crate::core::HfpState;

pub const WM_TRAYICON: u32 = WM_USER + 1;
pub const WM_BACKEND_EVENT: u32 = WM_APP + 1;
pub const WM_SHOW_APP: u32 = WM_APP + 2;

const TRAY_WINDOW_CLASS: windows::core::PCWSTR = w!("btshare-winTrayWindow");
const FLYOUT_WINDOW_CLASS: windows::core::PCWSTR = w!("btshare-winFlyoutWindow");
const MAIN_WINDOW_CLASS: windows::core::PCWSTR = w!("btshare-winMainWindow");

const RUN_KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: windows::core::PCWSTR = w!("btshare-win");
const THEME_KEY: windows::core::PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const THEME_VALUE: windows::core::PCWSTR = w!("AppsUseLightTheme");

const TIMER_RECONNECT_ID: usize = 1;
const WM_MOUSELEAVE_CUSTOM: u32 = 0x02A3;

const APP_VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

// Main window logical dimensions (scaled by window DPI).
const MAIN_W: i32 = 680;
const MAIN_H: i32 = 470;
const TITLEBAR_H: i32 = 44;
const NAV_W: i32 = 166;

// Tray flyout logical dimensions.
const FLYOUT_W: i32 = 340;
const PAD: i32 = 14;
const HEADER_H: i32 = 52;
const SECTION_H: i32 = 24;
const DEVICE_CARD_H: i32 = 62;
const DEVICE_GAP: i32 = 8;
const EMPTY_CARD_H: i32 = 54;
#[cfg(feature = "hfp")]
const MIC_CARD_H: i32 = 50;
const DIVIDER_GAP: i32 = 12;
const TOGGLE_ROW_H: i32 = 36;
const FOOTER_H: i32 = 50;

/// If another instance is already running, asks it to show the main app window.
pub fn activate_existing_instance() -> bool {
    unsafe {
        if let Ok(hwnd) = FindWindowW(TRAY_WINDOW_CLASS, None) {
            if !hwnd.0.is_null() {
                let _ = PostMessageW(Some(hwnd), WM_SHOW_APP, WPARAM(0), LPARAM(0));
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Devices,
    #[cfg(feature = "hfp")]
    CallsMic,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitTarget {
    // Title bar & navigation (main window)
    WinMinimize,
    WinClose,
    Nav(NavTab),
    // Shared actions
    Device(usize),
    #[cfg(feature = "hfp")]
    HfpDevice(usize),
    OpenApp,
    #[cfg(feature = "hfp")]
    OpenCallsTab,
    ToggleAutoConnect,
    #[cfg(feature = "hfp")]
    ToggleAutoConnectHfp,
    ToggleAutoStart,
    ToggleNotifications,
    BtnBluetooth,
    BtnSound,
    BtnExit,
}

#[derive(Clone, Copy)]
struct HitRegion {
    rect: RECT,
    target: HitTarget,
}

#[derive(Clone, Copy)]
struct Theme {
    is_dark: bool,
    bg: u32,
    sidebar: u32,
    titlebar: u32,
    card: u32,
    card_hover: u32,
    card_border: u32,
    divider: u32,
    text_primary: u32,
    text_secondary: u32,
    text_muted: u32,
    accent: u32,
    accent_hover: u32,
    accent_soft: u32,
    accent_text: u32,
    green: u32,
    green_bg: u32,
    green_text: u32,
    amber: u32,
    amber_bg: u32,
    amber_text: u32,
    #[cfg(feature = "hfp")]
    red_bg: u32,
    #[cfg(feature = "hfp")]
    red_text: u32,
    idle_dot: u32,
    pill_bg: u32,
    toggle_off_bg: u32,
    toggle_knob: u32,
    btn_bg: u32,
    btn_hover: u32,
    btn_border: u32,
    danger_hover_bg: u32,
    danger_text: u32,
}

impl Theme {
    fn detect() -> Self {
        if system_uses_dark_mode() {
            Self::dark()
        } else {
            Self::light()
        }
    }

    fn dark() -> Self {
        Self {
            is_dark: true,
            bg: rgb(0x1B, 0x1B, 0x20),
            sidebar: rgb(0x15, 0x15, 0x19),
            titlebar: rgb(0x14, 0x14, 0x18),
            card: rgb(0x25, 0x25, 0x2C),
            card_hover: rgb(0x2E, 0x2E, 0x37),
            card_border: rgb(0x36, 0x36, 0x42),
            divider: rgb(0x2A, 0x2A, 0x33),
            text_primary: rgb(0xF3, 0xF3, 0xF7),
            text_secondary: rgb(0xA4, 0xA4, 0xB2),
            text_muted: rgb(0x74, 0x74, 0x84),
            accent: rgb(0x4C, 0xC2, 0xFF),
            accent_hover: rgb(0x6E, 0xCF, 0xFF),
            accent_soft: rgb(0x1E, 0x32, 0x42),
            accent_text: rgb(0x0E, 0x13, 0x1A),
            green: rgb(0x22, 0xC5, 0x5E),
            green_bg: rgb(0x1A, 0x37, 0x26),
            green_text: rgb(0x52, 0xDE, 0x84),
            amber: rgb(0xF5, 0x9E, 0x0B),
            amber_bg: rgb(0x3A, 0x2D, 0x14),
            amber_text: rgb(0xFB, 0xBF, 0x24),
            #[cfg(feature = "hfp")]
            red_bg: rgb(0x3D, 0x1F, 0x24),
            #[cfg(feature = "hfp")]
            red_text: rgb(0xF8, 0x71, 0x71),
            idle_dot: rgb(0x88, 0x88, 0x96),
            pill_bg: rgb(0x30, 0x30, 0x3A),
            toggle_off_bg: rgb(0x42, 0x42, 0x50),
            toggle_knob: rgb(0xF8, 0xF8, 0xFA),
            btn_bg: rgb(0x2A, 0x2A, 0x33),
            btn_hover: rgb(0x36, 0x36, 0x42),
            btn_border: rgb(0x3C, 0x3C, 0x48),
            danger_hover_bg: rgb(0x5A, 0x23, 0x28),
            danger_text: rgb(0xFF, 0x8A, 0x8A),
        }
    }

    fn light() -> Self {
        Self {
            is_dark: false,
            bg: rgb(0xF4, 0xF5, 0xF8),
            sidebar: rgb(0xEB, 0xED, 0xF2),
            titlebar: rgb(0xE6, 0xE8, 0xEE),
            card: rgb(0xFF, 0xFF, 0xFF),
            card_hover: rgb(0xF6, 0xF7, 0xFA),
            card_border: rgb(0xDE, 0xE1, 0xE8),
            divider: rgb(0xDC, 0xDF, 0xE7),
            text_primary: rgb(0x18, 0x18, 0x1C),
            text_secondary: rgb(0x56, 0x56, 0x62),
            text_muted: rgb(0x82, 0x82, 0x8E),
            accent: rgb(0x00, 0x67, 0xC0),
            accent_hover: rgb(0x10, 0x74, 0xCC),
            accent_soft: rgb(0xDC, 0xEC, 0xFA),
            accent_text: rgb(0xFF, 0xFF, 0xFF),
            green: rgb(0x16, 0xA3, 0x4A),
            green_bg: rgb(0xDC, 0xFC, 0xE7),
            green_text: rgb(0x15, 0x80, 0x3D),
            amber: rgb(0xD9, 0x77, 0x06),
            amber_bg: rgb(0xFE, 0xF3, 0xC7),
            amber_text: rgb(0xB4, 0x53, 0x09),
            #[cfg(feature = "hfp")]
            red_bg: rgb(0xFE, 0xE2, 0xE2),
            #[cfg(feature = "hfp")]
            red_text: rgb(0xDC, 0x26, 0x26),
            idle_dot: rgb(0x80, 0x80, 0x8B),
            pill_bg: rgb(0xE4, 0xE6, 0xEE),
            toggle_off_bg: rgb(0xC3, 0xC6, 0xD0),
            toggle_knob: rgb(0xFF, 0xFF, 0xFF),
            btn_bg: rgb(0xFF, 0xFF, 0xFF),
            btn_hover: rgb(0xE8, 0xEB, 0xF2),
            btn_border: rgb(0xD4, 0xD8, 0xE2),
            danger_hover_bg: rgb(0xDC, 0x26, 0x26),
            danger_text: rgb(0xFF, 0xFF, 0xFF),
        }
    }
}

#[inline]
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

struct AppCtx {
    tray_hwnd: HWND,
    flyout_hwnd: HWND,
    main_hwnd: HWND,
    state: AppState,
    config_path: PathBuf,
    rx: Receiver<BackendEvent>,
    a2dp: A2dpManager,
    #[cfg(feature = "hfp")]
    hfp: HfpManager,
    backoff: ReconnectBackoff,
    icons: TrayIcons,
    timer_running: bool,
    taskbar_created_msg: u32,
    theme: Theme,
    active_tab: NavTab,
    // Flyout state
    flyout_hits: Vec<HitRegion>,
    flyout_hovered: Option<HitTarget>,
    flyout_tracking: bool,
    flyout_last_hide: Option<Instant>,
    // Main window state
    main_hits: Vec<HitRegion>,
    main_hovered: Option<HitTarget>,
    main_tracking: bool,
    titlebar_drag_h: i32,
}

struct TrayIcons {
    idle: HICON,
    connecting: HICON,
    connected: HICON,
}

impl TrayIcons {
    fn create() -> Result<Self> {
        Ok(Self {
            idle: create_dot_icon(0x88, 0x88, 0x88)?,
            connecting: create_dot_icon(0xF5, 0x9E, 0x0B)?,
            connected: create_dot_icon(0x22, 0xC5, 0x5E)?,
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
    static CTX: RefCell<Option<AppCtx>> = const { RefCell::new(None) };
}

/// Starts the tray icon, quick flyout, and full desktop app window message loop.
pub fn run_app_loop(state: AppState, config_path: PathBuf, show_main_on_start: bool) -> Result<()> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));

        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: TRAY_WINDOW_CLASS,
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(flyout_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: FLYOUT_WINDOW_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: MAIN_WINDOW_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });

        let tray_hwnd = CreateWindowExW(
            Default::default(),
            TRAY_WINDOW_CLASS,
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

        let flyout_hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            FLYOUT_WINDOW_CLASS,
            w!("btshare-win"),
            WS_POPUP,
            0,
            0,
            FLYOUT_W,
            320,
            Some(tray_hwnd),
            None,
            Some(hinstance.into()),
            None,
        )?;

        let main_hwnd = CreateWindowExW(
            Default::default(),
            MAIN_WINDOW_CLASS,
            w!("btshare-win"),
            WS_POPUP | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            MAIN_W,
            MAIN_H,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;

        let theme = Theme::detect();
        apply_dwm_style(flyout_hwnd, theme.is_dark);
        apply_dwm_style(main_hwnd, theme.is_dark);

        let (tx, rx) = std::sync::mpsc::channel();
        let hwnd_raw = tray_hwnd.0 as isize;
        let notify = Arc::new(move || {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut _)),
                WM_BACKEND_EVENT,
                WPARAM(0),
                LPARAM(0),
            );
        });

        #[cfg(feature = "hfp")]
        let a2dp = A2dpManager::start(tx.clone(), notify.clone())?;
        #[cfg(not(feature = "hfp"))]
        let a2dp = A2dpManager::start(tx, notify)?;
        #[cfg(feature = "hfp")]
        let hfp = HfpManager::start(tx, notify);
        let icons = TrayIcons::create()?;

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: tray_hwnd,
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

        let initial_scale = dpi_scale(main_hwnd);
        CTX.with(|cell| {
            *cell.borrow_mut() = Some(AppCtx {
                tray_hwnd,
                flyout_hwnd,
                main_hwnd,
                state,
                config_path,
                rx,
                a2dp,
                #[cfg(feature = "hfp")]
                hfp,
                backoff: ReconnectBackoff::default_schedule(),
                icons,
                timer_running: false,
                taskbar_created_msg,
                theme,
                active_tab: NavTab::Devices,
                flyout_hits: Vec::new(),
                flyout_hovered: None,
                flyout_tracking: false,
                flyout_last_hide: None,
                main_hits: Vec::new(),
                main_hovered: None,
                main_tracking: false,
                titlebar_drag_h: px(TITLEBAR_H, initial_scale),
            });
        });

        if show_main_on_start {
            show_main_window(None);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let remove_nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: tray_hwnd,
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &remove_nid);

        CTX.with(|cell| {
            *cell.borrow_mut() = None;
        });

        Ok(())
    }
}

fn apply_dwm_style(hwnd: HWND, is_dark: bool) {
    unsafe {
        let dark_val: i32 = if is_dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of::<windows::Win32::Graphics::Dwm::DWM_WINDOW_CORNER_PREFERENCE>()
                as u32,
        );
    }
}

fn dpi_scale(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

#[inline]
fn px(val: i32, scale: f32) -> i32 {
    (val as f32 * scale).round() as i32
}

fn show_main_window(switch_tab: Option<NavTab>) {
    unsafe {
        let hwnd = CTX.with(|cell| {
            if let Some(ctx) = cell.borrow_mut().as_mut() {
                if let Some(tab) = switch_tab {
                    ctx.active_tab = tab;
                }
                ctx.theme = Theme::detect();
                Some(ctx.main_hwnd)
            } else {
                None
            }
        });
        let Some(hwnd) = hwnd else {
            return;
        };

        let is_dark = CTX.with(|c| c.borrow().as_ref().is_some_and(|x| x.theme.is_dark));
        apply_dwm_style(hwnd, is_dark);

        let scale = dpi_scale(hwnd);
        let w = px(MAIN_W, scale);
        let h = px(MAIN_H, scale);
        CTX.with(|c| {
            if let Some(ctx) = c.borrow_mut().as_mut() {
                ctx.titlebar_drag_h = px(TITLEBAR_H, scale);
            }
        });

        if !IsWindowVisible(hwnd).as_bool() {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (x, y) = if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                let wk = mi.rcWork;
                (wk.left + (wk.right - wk.left - w) / 2, wk.top + (wk.bottom - wk.top - h) / 2)
            } else {
                (160, 120)
            };
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOACTIVATE);
        }

        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn flyout_logical_height(device_count: usize) -> i32 {
    let devices_h = if device_count == 0 {
        EMPTY_CARD_H
    } else {
        (device_count as i32) * DEVICE_CARD_H + ((device_count - 1) as i32) * DEVICE_GAP
    };
    #[cfg(feature = "hfp")]
    let extra_h = DEVICE_GAP + MIC_CARD_H;
    #[cfg(not(feature = "hfp"))]
    let extra_h = 0;

    HEADER_H
        + 1
        + SECTION_H
        + devices_h
        + extra_h
        + DIVIDER_GAP
        + 1
        + 6
        + TOGGLE_ROW_H * 3
        + 6
        + 1
        + FOOTER_H
}

fn toggle_flyout(force_show: bool) {
    unsafe {
        let flyout_hwnd = CTX.with(|cell| cell.borrow().as_ref().map(|c| c.flyout_hwnd));
        let Some(hwnd) = flyout_hwnd else {
            return;
        };

        if !force_show && IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_HIDE);
            return;
        }

        let recently_hidden = CTX.with(|cell| {
            cell.borrow()
                .as_ref()
                .and_then(|c| c.flyout_last_hide)
                .is_some_and(|t| t.elapsed().as_millis() < 180)
        });
        if !force_show && recently_hidden {
            return;
        }

        let theme = Theme::detect();
        apply_dwm_style(hwnd, theme.is_dark);

        let scale = dpi_scale(hwnd);
        let device_count = CTX.with(|c| c.borrow().as_ref().map_or(0, |x| x.state.devices.len()));
        let width = px(FLYOUT_W, scale);
        let height = px(flyout_logical_height(device_count), scale);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (x, y) = if GetMonitorInfoW(monitor, &mut mi).as_bool() {
            let work = mi.rcWork;
            let margin = px(10, scale);
            let mut x = pt.x - width / 2;
            let mut y = pt.y - height - px(12, scale);
            if x + width > work.right - margin {
                x = work.right - width - margin;
            }
            if x < work.left + margin {
                x = work.left + margin;
            }
            if y < work.top + margin {
                y = work.top + margin;
            }
            if y + height > work.bottom - margin {
                y = work.bottom - height - margin;
            }
            (x, y)
        } else {
            (pt.x - width, pt.y - height)
        };

        CTX.with(|cell| {
            if let Some(ctx) = cell.borrow_mut().as_mut() {
                ctx.theme = theme;
                ctx.flyout_hovered = None;
                ctx.flyout_tracking = false;
            }
        });

        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn refresh_visible_windows() {
    unsafe {
        let info = CTX.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|c| (c.flyout_hwnd, c.main_hwnd, c.state.devices.len()))
        });
        let Some((flyout_hwnd, main_hwnd, device_count)) = info else {
            return;
        };

        if IsWindowVisible(flyout_hwnd).as_bool() {
            let scale = dpi_scale(flyout_hwnd);
            let mut rect = RECT::default();
            let _ = GetWindowRect(flyout_hwnd, &mut rect);
            let width = px(FLYOUT_W, scale);
            let new_height = px(flyout_logical_height(device_count), scale);
            if rect.bottom - rect.top != new_height {
                let _ = SetWindowPos(
                    flyout_hwnd,
                    Some(HWND_TOPMOST),
                    rect.left,
                    rect.bottom - new_height,
                    width,
                    new_height,
                    SWP_NOACTIVATE,
                );
            }
            let _ = InvalidateRect(Some(flyout_hwnd), None, false);
        }

        if IsWindowVisible(main_hwnd).as_bool() {
            let _ = InvalidateRect(Some(main_hwnd), None, false);
        }
    }
}

// ---------------------------------------------------------------------------
// Window Procedures
// ---------------------------------------------------------------------------

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_BACKEND_EVENT => {
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    process_backend_events(ctx);
                }
            });
            refresh_visible_windows();
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_RECONNECT_ID {
                CTX.with(|cell| {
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
                CTX.with(|cell| {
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
                toggle_flyout(false);
            }
            LRESULT(0)
        }
        WM_SHOW_APP => {
            show_main_window(None);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        other => {
            let recreated = CTX.with(|cell| {
                cell.borrow().as_ref().is_some_and(|ctx| {
                    ctx.taskbar_created_msg != 0 && other == ctx.taskbar_created_msg
                })
            });
            if recreated {
                CTX.with(|cell| {
                    if let Some(ctx) = cell.borrow().as_ref() {
                        let mut nid = NOTIFYICONDATAW {
                            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                            hWnd: ctx.tray_hwnd,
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

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => {
            let sx = (lparam.0 & 0xFFFF) as i16 as i32;
            let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut wr = RECT::default();
            let _ = GetWindowRect(hwnd, &mut wr);
            let lx = sx - wr.left;
            let ly = sy - wr.top;
            let is_drag = CTX.with(|cell| {
                if let Some(ctx) = cell.borrow().as_ref() {
                    ly >= 0 && ly < ctx.titlebar_drag_h && hit_test(&ctx.main_hits, lx, ly).is_none()
                } else {
                    false
                }
            });
            if is_drag {
                LRESULT(HTCAPTION as isize)
            } else {
                LRESULT(HTCLIENT as isize)
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    paint_main_window(hwnd, hdc, ctx);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut changed = false;
            let mut need_track = false;
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    if !ctx.main_tracking {
                        ctx.main_tracking = true;
                        need_track = true;
                    }
                    let nh = hit_test(&ctx.main_hits, x, y);
                    if nh != ctx.main_hovered {
                        ctx.main_hovered = nh;
                        changed = true;
                    }
                }
            });
            if need_track {
                track_leave(hwnd);
            }
            if changed {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_CUSTOM => {
            let mut changed = false;
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.main_tracking = false;
                    if ctx.main_hovered.is_some() {
                        ctx.main_hovered = None;
                        changed = true;
                    }
                }
            });
            if changed {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let over = CTX.with(|c| c.borrow().as_ref().is_some_and(|x| x.main_hovered.is_some()));
            if let Ok(cursor) = LoadCursorW(None, if over { IDC_HAND } else { IDC_ARROW }) {
                SetCursor(Some(cursor));
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let target = CTX.with(|c| {
                c.borrow()
                    .as_ref()
                    .and_then(|ctx| hit_test(&ctx.main_hits, x, y))
            });
            if let Some(t) = target {
                handle_hit_action(t, hwnd, false);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn flyout_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    paint_flyout(hwnd, hdc, ctx);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut changed = false;
            let mut need_track = false;
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    if !ctx.flyout_tracking {
                        ctx.flyout_tracking = true;
                        need_track = true;
                    }
                    let nh = hit_test(&ctx.flyout_hits, x, y);
                    if nh != ctx.flyout_hovered {
                        ctx.flyout_hovered = nh;
                        changed = true;
                    }
                }
            });
            if need_track {
                track_leave(hwnd);
            }
            if changed {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_CUSTOM => {
            let mut changed = false;
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.flyout_tracking = false;
                    if ctx.flyout_hovered.is_some() {
                        ctx.flyout_hovered = None;
                        changed = true;
                    }
                }
            });
            if changed {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let over = CTX.with(|c| c.borrow().as_ref().is_some_and(|x| x.flyout_hovered.is_some()));
            if let Ok(cursor) = LoadCursorW(None, if over { IDC_HAND } else { IDC_ARROW }) {
                SetCursor(Some(cursor));
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let target =
                CTX.with(|c| c.borrow().as_ref().and_then(|ctx| hit_test(&ctx.flyout_hits, x, y)));
            if let Some(t) = target {
                handle_hit_action(t, hwnd, true);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                hide_flyout(hwnd);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide_flyout(hwnd);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn track_leave(hwnd: HWND) {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    let _ = TrackMouseEvent(&mut tme);
}

fn hide_flyout(hwnd: HWND) {
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.flyout_last_hide = Some(Instant::now());
                    ctx.flyout_hovered = None;
                    ctx.flyout_tracking = false;
                }
            });
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn hit_test(hits: &[HitRegion], x: i32, y: i32) -> Option<HitTarget> {
    hits.iter()
        .rev()
        .find(|h| x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom)
        .map(|h| h.target)
}

fn handle_hit_action(target: HitTarget, src_hwnd: HWND, from_flyout: bool) {
    match target {
        HitTarget::WinMinimize => unsafe {
            let _ = ShowWindow(src_hwnd, SW_MINIMIZE);
        },
        HitTarget::WinClose => unsafe {
            let _ = ShowWindow(src_hwnd, SW_HIDE);
        },
        HitTarget::Nav(tab) => {
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.active_tab = tab;
                    ctx.main_hovered = None;
                }
            });
            unsafe {
                let _ = InvalidateRect(Some(src_hwnd), None, false);
            }
        }
        HitTarget::OpenApp => {
            if from_flyout {
                hide_flyout(src_hwnd);
            }
            show_main_window(None);
        }
        #[cfg(feature = "hfp")]
        HitTarget::OpenCallsTab => {
            if from_flyout {
                hide_flyout(src_hwnd);
            }
            show_main_window(Some(NavTab::CallsMic));
        }
        HitTarget::Device(index) => {
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    if let Some(device) = ctx.state.devices.get(index).cloned() {
                        if matches!(
                            device.state,
                            ConnectionState::Connected | ConnectionState::Connecting
                        ) {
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
            refresh_visible_windows();
        }
        #[cfg(feature = "hfp")]
        HitTarget::HfpDevice(index) => {
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    if let Some(device) = ctx.state.hfp_devices.get(index).cloned() {
                        if matches!(device.state, HfpState::Connected | HfpState::Connecting) {
                            ctx.hfp.disconnect(&device.id);
                        } else {
                            ctx.hfp.connect(device.id);
                        }
                    }
                }
            });
            refresh_visible_windows();
        }
        HitTarget::ToggleAutoConnect => {
            CTX.with(|cell| {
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
            refresh_visible_windows();
        }
        #[cfg(feature = "hfp")]
        HitTarget::ToggleAutoConnectHfp => {
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.state.config.auto_connect_hfp = !ctx.state.config.auto_connect_hfp;
                    let _ = ctx.state.config.save_to(&ctx.config_path);
                }
            });
            refresh_visible_windows();
        }
        HitTarget::ToggleAutoStart => {
            let currently = autostart_is_enabled();
            let _ = autostart_set_enabled(!currently);
            refresh_visible_windows();
        }
        HitTarget::ToggleNotifications => {
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow_mut().as_mut() {
                    ctx.state.config.show_notifications = !ctx.state.config.show_notifications;
                    let _ = ctx.state.config.save_to(&ctx.config_path);
                }
            });
            refresh_visible_windows();
        }
        HitTarget::BtnBluetooth => {
            if from_flyout {
                hide_flyout(src_hwnd);
            }
            open_uri(w!("ms-settings:bluetooth"));
        }
        HitTarget::BtnSound => {
            if from_flyout {
                hide_flyout(src_hwnd);
            }
            open_uri(w!("ms-settings:sound"));
        }
        HitTarget::BtnExit => {
            if from_flyout {
                hide_flyout(src_hwnd);
            }
            CTX.with(|cell| {
                if let Some(ctx) = cell.borrow().as_ref() {
                    ctx.a2dp.close_all();
                    unsafe {
                        let _ = DestroyWindow(ctx.tray_hwnd);
                    }
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Full Desktop App Window Renderer (Title Bar + Nav Rail + 3 Tabs)
// ---------------------------------------------------------------------------

unsafe fn paint_main_window(hwnd: HWND, hdc: HDC, ctx: &mut AppCtx) {
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let w = (client.right - client.left).max(1);
    let h = (client.bottom - client.top).max(1);
    let scale = dpi_scale(hwnd);
    let t = ctx.theme;
    ctx.main_hits.clear();

    let mem_dc = CreateCompatibleDC(Some(hdc));
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, bmp.into());
    SetBkMode(mem_dc, TRANSPARENT);

    let font_title = make_font(px(14, scale), 600);
    let font_h1 = make_font(px(19, scale), 600);
    let font_bold = make_font(px(13, scale), 600);
    let font_body = make_font(px(12, scale), 400);
    let font_small = make_font(px(11, scale), 400);
    let font_small_bold = make_font(px(11, scale), 600);

    // Base fill.
    fill_rect_color(mem_dc, client, t.bg);

    // --- Custom Title Bar ---
    let tb_h = px(TITLEBAR_H, scale);
    fill_rect_color(
        mem_dc,
        RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: tb_h,
        },
        t.titlebar,
    );

    let status = ctx.state.tray_status();
    let dot_color = match status {
        TrayStatus::Connected => t.green,
        TrayStatus::Connecting => t.amber,
        TrayStatus::Idle => t.idle_dot,
    };
    let dot_sz = px(10, scale);
    draw_circle(mem_dc, px(16, scale), (tb_h - dot_sz) / 2, dot_sz, dot_color);

    let tx = px(34, scale);
    let tw = measure_text_width(mem_dc, font_title, "btshare-win");
    draw_text(
        mem_dc,
        font_title,
        "btshare-win",
        RECT {
            left: tx,
            top: 0,
            right: tx + tw + px(4, scale),
            bottom: tb_h,
        },
        t.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    let vx = tx + tw + px(8, scale);
    let vw = measure_text_width(mem_dc, font_small, APP_VERSION);
    draw_text(
        mem_dc,
        font_small,
        APP_VERSION,
        RECT {
            left: vx,
            top: px(1, scale),
            right: vx + vw + px(4, scale),
            bottom: tb_h,
        },
        t.text_muted,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    // Mode pill in titlebar (shown only when compiled with experimental `hfp` feature).
    #[cfg(feature = "hfp")]
    {
        let (mode_label, mode_bg, mode_fg) = if ctx.state.has_package_identity {
            ("MSIX · HFP Ready", t.green_bg, t.green_text)
        } else {
            ("Portable Mode", t.pill_bg, t.text_secondary)
        };
        let mp_w = measure_text_width(mem_dc, font_small_bold, mode_label) + px(18, scale);
        let mp_h = px(20, scale);
        let mp_rect = RECT {
            left: vx + vw + px(12, scale),
            top: (tb_h - mp_h) / 2,
            right: vx + vw + px(12, scale) + mp_w,
            bottom: (tb_h + mp_h) / 2,
        };
        draw_round_rect(mem_dc, mp_rect, mp_h, mode_bg, None);
        draw_text(
            mem_dc,
            font_small_bold,
            mode_label,
            mp_rect,
            mode_fg,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }

    // Window buttons (Minimize + Close-to-tray).
    let wb_w = px(44, scale);
    let close_rect = RECT {
        left: w - wb_w,
        top: 0,
        right: w,
        bottom: tb_h,
    };
    let min_rect = RECT {
        left: w - wb_w * 2,
        top: 0,
        right: w - wb_w,
        bottom: tb_h,
    };
    if ctx.main_hovered == Some(HitTarget::WinMinimize) {
        fill_rect_color(mem_dc, min_rect, t.btn_hover);
    }
    draw_text(
        mem_dc,
        font_title,
        "─",
        min_rect,
        t.text_secondary,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );
    ctx.main_hits.push(HitRegion {
        rect: min_rect,
        target: HitTarget::WinMinimize,
    });

    if ctx.main_hovered == Some(HitTarget::WinClose) {
        fill_rect_color(mem_dc, close_rect, t.danger_hover_bg);
    }
    draw_text(
        mem_dc,
        font_title,
        "×",
        close_rect,
        if ctx.main_hovered == Some(HitTarget::WinClose) {
            t.danger_text
        } else {
            t.text_secondary
        },
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );
    ctx.main_hits.push(HitRegion {
        rect: close_rect,
        target: HitTarget::WinClose,
    });

    draw_hline(mem_dc, 0, w, tb_h, t.divider);

    // --- Left Navigation Rail ---
    let nav_w = px(NAV_W, scale);
    fill_rect_color(
        mem_dc,
        RECT {
            left: 0,
            top: tb_h + 1,
            right: nav_w,
            bottom: h,
        },
        t.sidebar,
    );
    draw_vline(mem_dc, nav_w, tb_h + 1, h, t.divider);

    let nav_items = [
        (NavTab::Devices, "Devices", "Media & phones"),
        #[cfg(feature = "hfp")]
        (NavTab::CallsMic, "Calls & Mic", "HFP Hands-Free"),
        (NavTab::Settings, "Settings", "Startup & config"),
    ];
    let mut ny = tb_h + px(16, scale);
    for (tab, label, sub) in nav_items {
        let target = HitTarget::Nav(tab);
        let active = ctx.active_tab == tab;
        let hover = ctx.main_hovered == Some(target);
        let row = RECT {
            left: px(10, scale),
            top: ny,
            right: nav_w - px(10, scale),
            bottom: ny + px(48, scale),
        };
        if active {
            draw_round_rect(mem_dc, row, px(10, scale), t.accent_soft, None);
            // Active indicator bar on left.
            draw_round_rect(
                mem_dc,
                RECT {
                    left: row.left + px(4, scale),
                    top: row.top + px(12, scale),
                    right: row.left + px(7, scale),
                    bottom: row.bottom - px(12, scale),
                },
                px(4, scale),
                t.accent,
                None,
            );
        } else if hover {
            draw_round_rect(mem_dc, row, px(10, scale), t.card_hover, None);
        }
        draw_text(
            mem_dc,
            font_bold,
            label,
            RECT {
                left: row.left + px(16, scale),
                top: row.top + px(7, scale),
                right: row.right - px(8, scale),
                bottom: row.top + px(26, scale),
            },
            if active { t.text_primary } else { t.text_secondary },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        draw_text(
            mem_dc,
            font_small,
            sub,
            RECT {
                left: row.left + px(16, scale),
                top: row.top + px(25, scale),
                right: row.right - px(8, scale),
                bottom: row.bottom - px(6, scale),
            },
            t.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        ctx.main_hits.push(HitRegion { rect: row, target });
        ny += px(54, scale);
    }

    draw_text(
        mem_dc,
        font_small,
        "Close (×) hides to tray",
        RECT {
            left: px(16, scale),
            top: h - px(32, scale),
            right: nav_w - px(10, scale),
            bottom: h - px(10, scale),
        },
        t.text_muted,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    // --- Main Content Area ---
    let cx = nav_w + px(22, scale);
    let cr = w - px(22, scale);
    let mut cy = tb_h + px(20, scale);

    match ctx.active_tab {
        NavTab::Devices => {
            draw_text(
                mem_dc,
                font_h1,
                "Bluetooth Devices",
                RECT {
                    left: cx,
                    top: cy,
                    right: cr,
                    bottom: cy + px(28, scale),
                },
                t.text_primary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            cy += px(28, scale);
            draw_text(
                mem_dc,
                font_body,
                "Stream phone media audio (A2DP) to your laptop speakers or wired earphones.",
                RECT {
                    left: cx,
                    top: cy,
                    right: cr,
                    bottom: cy + px(20, scale),
                },
                t.text_secondary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            cy += px(30, scale);

            if ctx.state.devices.is_empty() {
                let card = RECT {
                    left: cx,
                    top: cy,
                    right: cr,
                    bottom: cy + px(86, scale),
                };
                draw_round_rect(mem_dc, card, px(12, scale), t.card, Some(t.card_border));
                draw_text(
                    mem_dc,
                    font_bold,
                    "No paired Bluetooth phone found",
                    RECT {
                        left: card.left + px(16, scale),
                        top: card.top + px(18, scale),
                        right: card.right - px(16, scale),
                        bottom: card.top + px(40, scale),
                    },
                    t.text_primary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                draw_text(
                    mem_dc,
                    font_body,
                    "Pair your phone in Windows Bluetooth Settings, then it will appear here automatically.",
                    RECT {
                        left: card.left + px(16, scale),
                        top: card.top + px(42, scale),
                        right: card.right - px(16, scale),
                        bottom: card.bottom - px(12, scale),
                    },
                    t.text_secondary,
                    DT_LEFT | DT_WORDBREAK,
                );
                #[cfg(feature = "hfp")]
                {
                    cy = card.bottom + px(14, scale);
                }
            } else {
                let pref_id = ctx.state.config.preferred_device_id.as_deref();
                for (idx, device) in ctx.state.devices.iter().enumerate() {
                    let card = RECT {
                        left: cx,
                        top: cy,
                        right: cr,
                        bottom: cy + px(72, scale),
                    };
                    let target = HitTarget::Device(idx);
                    let hover = ctx.main_hovered == Some(target);
                    let is_conn = device.state == ConnectionState::Connected;
                    let is_active = matches!(
                        device.state,
                        ConnectionState::Connected | ConnectionState::Connecting
                    );
                    draw_round_rect(
                        mem_dc,
                        card,
                        px(12, scale),
                        if hover { t.card_hover } else { t.card },
                        Some(if is_conn { t.green } else { t.card_border }),
                    );
                    let dc = match device.state {
                        ConnectionState::Connected => t.green,
                        ConnectionState::Connecting => t.amber,
                        _ => t.idle_dot,
                    };
                    draw_circle(
                        mem_dc,
                        card.left + px(16, scale),
                        card.top + (card.bottom - card.top - px(11, scale)) / 2,
                        px(11, scale),
                        dc,
                    );

                    let btn_w = px(92, scale);
                    let btn_h = px(32, scale);
                    let btn = RECT {
                        left: card.right - px(14, scale) - btn_w,
                        top: card.top + (card.bottom - card.top - btn_h) / 2,
                        right: card.right - px(14, scale),
                        bottom: card.top + (card.bottom - card.top + btn_h) / 2,
                    };
                    draw_round_rect(
                        mem_dc,
                        btn,
                        px(10, scale),
                        if is_active {
                            if hover { t.btn_hover } else { t.btn_bg }
                        } else if hover {
                            t.accent_hover
                        } else {
                            t.accent
                        },
                        if is_active { Some(t.btn_border) } else { None },
                    );
                    draw_text(
                        mem_dc,
                        font_small_bold,
                        if is_active { "Disconnect" } else { "Connect" },
                        btn,
                        if is_active { t.text_primary } else { t.accent_text },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    draw_text(
                        mem_dc,
                        font_title,
                        &device.name,
                        RECT {
                            left: card.left + px(38, scale),
                            top: card.top + px(14, scale),
                            right: btn.left - px(10, scale),
                            bottom: card.top + px(36, scale),
                        },
                        t.text_primary,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    let sub = match device.state {
                        ConnectionState::Connected => "Media audio (A2DP) · Streaming to default output",
                        ConnectionState::Connecting => "Connecting media audio...",
                        ConnectionState::Error => "Connection failed · Click to retry",
                        ConnectionState::Disconnected => {
                            if pref_id == Some(device.id.as_str()) {
                                "Preferred phone · Ready to connect"
                            } else {
                                "Paired · Click to connect"
                            }
                        }
                    };
                    draw_text(
                        mem_dc,
                        font_small,
                        sub,
                        RECT {
                            left: card.left + px(38, scale),
                            top: card.top + px(38, scale),
                            right: btn.left - px(10, scale),
                            bottom: card.bottom - px(12, scale),
                        },
                        if is_conn { t.green_text } else { t.text_secondary },
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );

                    ctx.main_hits.push(HitRegion { rect: card, target });
                    cy = card.bottom + px(10, scale);
                }
            }

            #[cfg(feature = "hfp")]
            {
                // Quick jump card to Calls & Mic.
                let jump = RECT {
                    left: cx,
                    top: cy + px(6, scale),
                    right: cr,
                    bottom: cy + px(62, scale),
                };
                let j_hover = ctx.main_hovered == Some(HitTarget::OpenCallsTab);
                draw_round_rect(
                    mem_dc,
                    jump,
                    px(12, scale),
                    if j_hover { t.card_hover } else { t.card },
                    Some(t.card_border),
                );
                let hfp_badge = ctx
                    .state
                    .hfp_devices
                    .first()
                    .map(|d| d.state.badge())
                    .unwrap_or("Check");
                draw_text(
                    mem_dc,
                    font_bold,
                    "Calls & Laptop Microphone (HFP)",
                    RECT {
                        left: jump.left + px(16, scale),
                        top: jump.top + px(8, scale),
                        right: jump.right - px(110, scale),
                        bottom: jump.top + px(28, scale),
                    },
                    t.text_primary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                draw_text(
                    mem_dc,
                    font_small,
                    "Open the Calls & Mic tab to register & test Hands-Free audio",
                    RECT {
                        left: jump.left + px(16, scale),
                        top: jump.top + px(29, scale),
                        right: jump.right - px(110, scale),
                        bottom: jump.bottom - px(8, scale),
                    },
                    t.text_secondary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                let bp = RECT {
                    left: jump.right - px(96, scale),
                    top: jump.top + px(16, scale),
                    right: jump.right - px(14, scale),
                    bottom: jump.bottom - px(16, scale),
                };
                draw_round_rect(mem_dc, bp, px(10, scale), t.amber_bg, None);
                draw_text(
                    mem_dc,
                    font_small_bold,
                    hfp_badge,
                    bp,
                    t.amber_text,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                ctx.main_hits.push(HitRegion {
                    rect: jump,
                    target: HitTarget::OpenCallsTab,
                });
            }

            #[cfg(not(feature = "hfp"))]
            {
                draw_text(
                    mem_dc,
                    font_small,
                    "Media audio (A2DP) · Call & mic support coming in a future update",
                    RECT {
                        left: cx,
                        top: h - px(34, scale),
                        right: cr,
                        bottom: h - px(12, scale),
                    },
                    t.text_muted,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
        }

        #[cfg(feature = "hfp")]
        NavTab::CallsMic => {
            draw_text(
                mem_dc,
                font_h1,
                "Calls & Microphone (HFP)",
                RECT {
                    left: cx,
                    top: cy,
                    right: cr,
                    bottom: cy + px(28, scale),
                },
                t.text_primary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            cy += px(28, scale);
            draw_text(
                mem_dc,
                font_body,
                "Native Windows PhoneLineTransportDevice bridge (no Phone Link required if OS allows).",
                RECT {
                    left: cx,
                    top: cy,
                    right: cr,
                    bottom: cy + px(20, scale),
                },
                t.text_secondary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            cy += px(28, scale);

            // Package identity card.
            let id_card = RECT {
                left: cx,
                top: cy,
                right: cr,
                bottom: cy + px(54, scale),
            };
            let (p_bg, p_fg, p_badge, p_msg) = if ctx.state.has_package_identity {
                (
                    t.green_bg,
                    t.green_text,
                    "MSIX Active",
                    ctx.state
                        .package_full_name
                        .as_deref()
                        .unwrap_or("Package identity detected"),
                )
            } else {
                (
                    t.amber_bg,
                    t.amber_text,
                    "Unpackaged",
                    "Turn on Developer Mode and run msix\\install-msix.ps1 to enable HFP access.",
                )
            };
            draw_round_rect(mem_dc, id_card, px(12, scale), t.card, Some(t.card_border));
            draw_text(
                mem_dc,
                font_bold,
                "Package Identity (phoneLineTransportManagement)",
                RECT {
                    left: id_card.left + px(14, scale),
                    top: id_card.top + px(8, scale),
                    right: id_card.right - px(108, scale),
                    bottom: id_card.top + px(27, scale),
                },
                t.text_primary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            draw_text(
                mem_dc,
                font_small,
                p_msg,
                RECT {
                    left: id_card.left + px(14, scale),
                    top: id_card.top + px(28, scale),
                    right: id_card.right - px(14, scale),
                    bottom: id_card.bottom - px(6, scale),
                },
                t.text_secondary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            let pb = RECT {
                left: id_card.right - px(98, scale),
                top: id_card.top + px(10, scale),
                right: id_card.right - px(12, scale),
                bottom: id_card.top + px(30, scale),
            };
            draw_round_rect(mem_dc, pb, px(10, scale), p_bg, None);
            draw_text(
                mem_dc,
                font_small_bold,
                p_badge,
                pb,
                p_fg,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            cy = id_card.bottom + px(12, scale);

            if ctx.state.hfp_devices.is_empty() {
                let empty = RECT {
                    left: cx,
                    top: cy,
                    right: cr,
                    bottom: cy + px(68, scale),
                };
                draw_round_rect(mem_dc, empty, px(12, scale), t.card, Some(t.card_border));
                draw_text(
                    mem_dc,
                    font_bold,
                    "No Hands-Free (HFP) device detected yet",
                    RECT {
                        left: empty.left + px(14, scale),
                        top: empty.top + px(12, scale),
                        right: empty.right - px(14, scale),
                        bottom: empty.top + px(34, scale),
                    },
                    t.text_primary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                draw_text(
                    mem_dc,
                    font_small,
                    "Ensure your phone is paired with Handsfree Telephony enabled.",
                    RECT {
                        left: empty.left + px(14, scale),
                        top: empty.top + px(36, scale),
                        right: empty.right - px(14, scale),
                        bottom: empty.bottom - px(10, scale),
                    },
                    t.text_secondary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                cy = empty.bottom + px(12, scale);
            } else {
                let hfp = ctx.state.hfp_devices[0].clone();
                let card = RECT {
                    left: cx,
                    top: cy,
                    right: cr,
                    bottom: cy + px(176, scale),
                };
                draw_round_rect(mem_dc, card, px(12, scale), t.card, Some(t.card_border));

                let is_active = matches!(hfp.state, HfpState::Connected | HfpState::Connecting);
                let btn_target = HitTarget::HfpDevice(0);
                let b_hover = ctx.main_hovered == Some(btn_target);
                let btn = RECT {
                    left: card.right - px(122, scale),
                    top: card.top + px(14, scale),
                    right: card.right - px(14, scale),
                    bottom: card.top + px(46, scale),
                };
                draw_round_rect(
                    mem_dc,
                    btn,
                    px(10, scale),
                    if is_active {
                        if b_hover { t.btn_hover } else { t.btn_bg }
                    } else if b_hover {
                        t.accent_hover
                    } else {
                        t.accent
                    },
                    if is_active { Some(t.btn_border) } else { None },
                );
                draw_text(
                    mem_dc,
                    font_small_bold,
                    if is_active { "Disconnect" } else { "Test / Connect" },
                    btn,
                    if is_active { t.text_primary } else { t.accent_text },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                ctx.main_hits.push(HitRegion {
                    rect: btn,
                    target: btn_target,
                });

                draw_text(
                    mem_dc,
                    font_title,
                    &hfp.name,
                    RECT {
                        left: card.left + px(14, scale),
                        top: card.top + px(12, scale),
                        right: btn.left - px(8, scale),
                        bottom: card.top + px(34, scale),
                    },
                    t.text_primary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                let (s_bg, s_fg) = match hfp.state {
                    HfpState::Connected => (t.green_bg, t.green_text),
                    HfpState::Connecting => (t.amber_bg, t.amber_text),
                    HfpState::Error | HfpState::DeniedBySystem | HfpState::RegistrationBlocked => {
                        (t.red_bg, t.red_text)
                    }
                    _ => (t.amber_bg, t.amber_text),
                };
                let sb_w = measure_text_width(mem_dc, font_small_bold, hfp.state.badge()) + px(18, scale);
                let sb = RECT {
                    left: card.left + px(14, scale),
                    top: card.top + px(36, scale),
                    right: card.left + px(14, scale) + sb_w,
                    bottom: card.top + px(54, scale),
                };
                draw_round_rect(mem_dc, sb, px(10, scale), s_bg, None);
                draw_text(
                    mem_dc,
                    font_small_bold,
                    hfp.state.badge(),
                    sb,
                    s_fg,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                draw_hline(mem_dc, card.left + px(14, scale), card.right - px(14, scale), card.top + px(64, scale), t.divider);

                let rows = [
                    ("Access:", hfp.access_detail.as_str()),
                    ("Registered:", if hfp.registered { "True" } else { "False" }),
                    ("Audio Routing:", hfp.routing_detail.as_str()),
                ];
                let mut ry = card.top + px(72, scale);
                for (k, v) in rows {
                    draw_text(
                        mem_dc,
                        font_small_bold,
                        k,
                        RECT {
                            left: card.left + px(14, scale),
                            top: ry,
                            right: card.left + px(112, scale),
                            bottom: ry + px(18, scale),
                        },
                        t.text_muted,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );
                    draw_text(
                        mem_dc,
                        font_small,
                        v,
                        RECT {
                            left: card.left + px(112, scale),
                            top: ry,
                            right: card.right - px(14, scale),
                            bottom: ry + px(18, scale),
                        },
                        t.text_primary,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    ry += px(20, scale);
                }

                draw_text(
                    mem_dc,
                    font_small,
                    &hfp.last_message,
                    RECT {
                        left: card.left + px(14, scale),
                        top: ry + px(4, scale),
                        right: card.right - px(14, scale),
                        bottom: card.bottom - px(10, scale),
                    },
                    t.text_secondary,
                    DT_LEFT | DT_WORDBREAK,
                );
                cy = card.bottom + px(12, scale);
            }

            // Bottom quick action buttons.
            let bw = px(150, scale);
            let bh = px(32, scale);
            for (i, (label, target)) in [
                ("Sound / Mic Settings", HitTarget::BtnSound),
                ("Bluetooth Settings", HitTarget::BtnBluetooth),
            ]
            .into_iter()
            .enumerate()
            {
                let br = RECT {
                    left: cx + (i as i32) * (bw + px(10, scale)),
                    top: cy,
                    right: cx + (i as i32) * (bw + px(10, scale)) + bw,
                    bottom: cy + bh,
                };
                let hv = ctx.main_hovered == Some(target);
                draw_round_rect(
                    mem_dc,
                    br,
                    px(10, scale),
                    if hv { t.btn_hover } else { t.btn_bg },
                    Some(t.btn_border),
                );
                draw_text(
                    mem_dc,
                    font_small_bold,
                    label,
                    br,
                    t.text_primary,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                ctx.main_hits.push(HitRegion { rect: br, target });
            }
        }

        NavTab::Settings => {
            draw_text(
                mem_dc,
                font_h1,
                "Settings",
                RECT {
                    left: cx,
                    top: cy,
                    right: cr,
                    bottom: cy + px(28, scale),
                },
                t.text_primary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            cy += px(38, scale);

            let toggles = [
                (
                    "Auto-connect media audio (A2DP)",
                    ctx.state.config.auto_connect,
                    HitTarget::ToggleAutoConnect,
                ),
                #[cfg(feature = "hfp")]
                (
                    "Auto-connect calls & mic (HFP)",
                    ctx.state.config.auto_connect_hfp,
                    HitTarget::ToggleAutoConnectHfp,
                ),
                (
                    "Start with Windows (tray mode)",
                    autostart_is_enabled(),
                    HitTarget::ToggleAutoStart,
                ),
                (
                    "Show connect notifications",
                    ctx.state.config.show_notifications,
                    HitTarget::ToggleNotifications,
                ),
            ];
            let toggle_count = toggles.len() as i32;
            let card = RECT {
                left: cx,
                top: cy,
                right: cr,
                bottom: cy + px(TOGGLE_ROW_H * toggle_count + 16, scale),
            };
            draw_round_rect(mem_dc, card, px(12, scale), t.card, Some(t.card_border));

            let mut ty = card.top + px(8, scale);
            for (i, (label, enabled, target)) in toggles.into_iter().enumerate() {
                let row = RECT {
                    left: card.left + px(6, scale),
                    top: ty,
                    right: card.right - px(6, scale),
                    bottom: ty + px(TOGGLE_ROW_H, scale),
                };
                if ctx.main_hovered == Some(target) {
                    draw_round_rect(mem_dc, row, px(8, scale), t.card_hover, None);
                }
                draw_text(
                    mem_dc,
                    font_body,
                    label,
                    RECT {
                        left: card.left + px(16, scale),
                        top: row.top,
                        right: card.right - px(62, scale),
                        bottom: row.bottom,
                    },
                    t.text_primary,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
                draw_toggle(mem_dc, card.right - px(16, scale), row.top + (px(TOGGLE_ROW_H, scale) - px(20, scale)) / 2, scale, enabled, t);
                ctx.main_hits.push(HitRegion { rect: row, target });
                if i + 1 < toggle_count as usize {
                    draw_hline(mem_dc, card.left + px(16, scale), card.right - px(16, scale), row.bottom, t.divider);
                }
                ty = row.bottom;
            }
            cy = card.bottom + px(14, scale);

            let cfg_card = RECT {
                left: cx,
                top: cy,
                right: cr,
                bottom: cy + px(54, scale),
            };
            draw_round_rect(mem_dc, cfg_card, px(12, scale), t.card, Some(t.card_border));
            draw_text(
                mem_dc,
                font_small_bold,
                "Config File Location",
                RECT {
                    left: cfg_card.left + px(14, scale),
                    top: cfg_card.top + px(8, scale),
                    right: cfg_card.right - px(14, scale),
                    bottom: cfg_card.top + px(25, scale),
                },
                t.text_muted,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            draw_text(
                mem_dc,
                font_small,
                &ctx.config_path.display().to_string(),
                RECT {
                    left: cfg_card.left + px(14, scale),
                    top: cfg_card.top + px(26, scale),
                    right: cfg_card.right - px(14, scale),
                    bottom: cfg_card.bottom - px(8, scale),
                },
                t.text_primary,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            cy = cfg_card.bottom + px(16, scale);

            let bh = px(32, scale);
            let gap = px(10, scale);
            let exit_w = px(92, scale);
            let flex_w = (cr - cx - exit_w - gap * 2) / 2;
            for (rect, label, target, danger) in [
                (RECT { left: cx, top: cy, right: cx + flex_w, bottom: cy + bh }, "Bluetooth Settings", HitTarget::BtnBluetooth, false),
                (RECT { left: cx + flex_w + gap, top: cy, right: cx + flex_w * 2 + gap, bottom: cy + bh }, "Sound Settings", HitTarget::BtnSound, false),
                (RECT { left: cr - exit_w, top: cy, right: cr, bottom: cy + bh }, "Quit App", HitTarget::BtnExit, true),
            ] {
                let hv = ctx.main_hovered == Some(target);
                let bg = if danger && hv {
                    t.danger_hover_bg
                } else if hv {
                    t.btn_hover
                } else {
                    t.btn_bg
                };
                let fg = if danger && hv { t.danger_text } else { t.text_primary };
                draw_round_rect(mem_dc, rect, px(10, scale), bg, Some(t.btn_border));
                draw_text(mem_dc, font_small_bold, label, rect, fg, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                ctx.main_hits.push(HitRegion { rect, target });
            }
        }
    }

    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);

    for f in [font_title, font_h1, font_bold, font_body, font_small, font_small_bold] {
        let _ = DeleteObject(f.into());
    }
    let _ = SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteDC(mem_dc);
}

// ---------------------------------------------------------------------------
// Compact System Tray Flyout Renderer
// ---------------------------------------------------------------------------

unsafe fn paint_flyout(hwnd: HWND, hdc: HDC, ctx: &mut AppCtx) {
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let w = (client.right - client.left).max(1);
    let h = (client.bottom - client.top).max(1);
    let scale = dpi_scale(hwnd);
    let t = ctx.theme;
    ctx.flyout_hits.clear();

    let mem_dc = CreateCompatibleDC(Some(hdc));
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, bmp.into());
    fill_rect_color(mem_dc, client, t.bg);
    SetBkMode(mem_dc, TRANSPARENT);

    let font_title = make_font(px(15, scale), 600);
    let font_bold = make_font(px(13, scale), 600);
    let font_body = make_font(px(12, scale), 400);
    let font_small = make_font(px(11, scale), 400);
    let font_small_bold = make_font(px(11, scale), 600);

    let pad = px(PAD, scale);
    let content_r = w - pad;

    let status = ctx.state.tray_status();
    let (status_dot, status_bg, status_fg, status_text) = match status {
        TrayStatus::Connected => (t.green, t.green_bg, t.green_text, "Connected"),
        TrayStatus::Connecting => (t.amber, t.amber_bg, t.amber_text, "Connecting"),
        TrayStatus::Idle => (t.idle_dot, t.pill_bg, t.text_secondary, "Waiting"),
    };

    let header_h = px(HEADER_H, scale);
    let dot_sz = px(10, scale);
    draw_circle(mem_dc, pad, (header_h - dot_sz) / 2, dot_sz, status_dot);
    let tx = pad + dot_sz + px(9, scale);
    let tw = measure_text_width(mem_dc, font_title, "btshare-win");
    draw_text(
        mem_dc,
        font_title,
        "btshare-win",
        RECT { left: tx, top: 0, right: tx + tw + px(4, scale), bottom: header_h },
        t.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    // Status pill.
    let pill_w = measure_text_width(mem_dc, font_small_bold, status_text) + px(24, scale);
    let pill_h = px(22, scale);
    let pill_rect = RECT {
        left: content_r - pill_w,
        top: (header_h - pill_h) / 2,
        right: content_r,
        bottom: (header_h + pill_h) / 2,
    };
    draw_round_rect(mem_dc, pill_rect, pill_h, status_bg, None);
    let pdot = px(6, scale);
    draw_circle(mem_dc, pill_rect.left + px(8, scale), pill_rect.top + (pill_h - pdot) / 2, pdot, status_dot);
    draw_text(
        mem_dc,
        font_small_bold,
        status_text,
        RECT { left: pill_rect.left + px(17, scale), top: pill_rect.top, right: pill_rect.right - px(6, scale), bottom: pill_rect.bottom },
        status_fg,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );

    let mut y = header_h;
    draw_hline(mem_dc, 0, w, y, t.divider);
    y += 1;

    draw_text(
        mem_dc,
        font_small_bold,
        "PAIRED DEVICES",
        RECT { left: pad + px(2, scale), top: y + px(4, scale), right: content_r, bottom: y + px(SECTION_H, scale) },
        t.text_muted,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    y += px(SECTION_H, scale);

    if ctx.state.devices.is_empty() {
        let card = RECT { left: pad, top: y, right: content_r, bottom: y + px(EMPTY_CARD_H, scale) };
        draw_round_rect(mem_dc, card, px(14, scale), t.card, Some(t.card_border));
        draw_text(mem_dc, font_bold, "No paired phone found", RECT { left: card.left + px(12, scale), top: card.top + px(9, scale), right: card.right - px(12, scale), bottom: card.top + px(28, scale) }, t.text_primary, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        draw_text(mem_dc, font_small, "Pair your phone in Bluetooth Settings", RECT { left: card.left + px(12, scale), top: card.top + px(27, scale), right: card.right - px(12, scale), bottom: card.bottom - px(6, scale) }, t.text_secondary, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        y = card.bottom;
    } else {
        for (idx, device) in ctx.state.devices.iter().enumerate() {
            let card = RECT { left: pad, top: y, right: content_r, bottom: y + px(DEVICE_CARD_H, scale) };
            let target = HitTarget::Device(idx);
            let hover = ctx.flyout_hovered == Some(target);
            let is_conn = device.state == ConnectionState::Connected;
            let is_active = matches!(device.state, ConnectionState::Connected | ConnectionState::Connecting);
            draw_round_rect(mem_dc, card, px(14, scale), if hover { t.card_hover } else { t.card }, Some(if is_conn { t.green } else { t.card_border }));
            draw_circle(mem_dc, card.left + px(13, scale), card.top + (card.bottom - card.top - px(9, scale)) / 2, px(9, scale), if is_conn { t.green } else if device.state == ConnectionState::Connecting { t.amber } else { t.idle_dot });

            let btn_w = px(78, scale);
            let btn_h = px(28, scale);
            let btn = RECT {
                left: card.right - px(11, scale) - btn_w,
                top: card.top + (card.bottom - card.top - btn_h) / 2,
                right: card.right - px(11, scale),
                bottom: card.top + (card.bottom - card.top + btn_h) / 2,
            };
            draw_round_rect(
                mem_dc,
                btn,
                px(10, scale),
                if is_active { if hover { t.btn_hover } else { t.btn_bg } } else if hover { t.accent_hover } else { t.accent },
                if is_active { Some(t.btn_border) } else { None },
            );
            draw_text(mem_dc, font_small_bold, if is_active { "Disconnect" } else { "Connect" }, btn, if is_active { t.text_primary } else { t.accent_text }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            draw_text(mem_dc, font_bold, &device.name, RECT { left: card.left + px(30, scale), top: card.top + px(11, scale), right: btn.left - px(8, scale), bottom: card.top + px(31, scale) }, t.text_primary, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            draw_text(mem_dc, font_small, device.state.label(), RECT { left: card.left + px(30, scale), top: card.top + px(32, scale), right: btn.left - px(8, scale), bottom: card.bottom - px(9, scale) }, if is_conn { t.green_text } else { t.text_secondary }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            ctx.flyout_hits.push(HitRegion { rect: card, target });
            y = card.bottom + if idx + 1 < ctx.state.devices.len() { px(DEVICE_GAP, scale) } else { 0 };
        }
    }

    #[cfg(feature = "hfp")]
    {
        y += px(DEVICE_GAP, scale);
        let mic_card = RECT { left: pad, top: y, right: content_r, bottom: y + px(MIC_CARD_H, scale) };
        let mic_hover = ctx.flyout_hovered == Some(HitTarget::OpenCallsTab);
        draw_round_rect(mem_dc, mic_card, px(14, scale), if mic_hover { t.card_hover } else { t.card }, Some(t.card_border));
        let badge_text = ctx.state.hfp_devices.first().map(|d| d.state.badge()).unwrap_or("HFP");
        let bw = measure_text_width(mem_dc, font_small_bold, badge_text) + px(16, scale);
        let badge = RECT { left: mic_card.right - px(11, scale) - bw, top: mic_card.top + px(9, scale), right: mic_card.right - px(11, scale), bottom: mic_card.top + px(28, scale) };
        draw_round_rect(mem_dc, badge, px(10, scale), t.amber_bg, None);
        draw_text(mem_dc, font_small_bold, badge_text, badge, t.amber_text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        draw_text(mem_dc, font_bold, "Calls & Mic (HFP)", RECT { left: mic_card.left + px(12, scale), top: mic_card.top + px(8, scale), right: badge.left - px(6, scale), bottom: mic_card.top + px(27, scale) }, t.text_primary, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        draw_text(mem_dc, font_small, "Click to open diagnostics & connect HFP", RECT { left: mic_card.left + px(12, scale), top: mic_card.top + px(27, scale), right: mic_card.right - px(12, scale), bottom: mic_card.bottom - px(7, scale) }, t.text_secondary, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        ctx.flyout_hits.push(HitRegion { rect: mic_card, target: HitTarget::OpenCallsTab });
        y = mic_card.bottom;
    }

    y += px(DIVIDER_GAP, scale);
    draw_hline(mem_dc, 0, w, y, t.divider);
    y += 1 + px(6, scale);

    for (label, enabled, target) in [
        ("Auto-connect phone", ctx.state.config.auto_connect, HitTarget::ToggleAutoConnect),
        ("Start with Windows", autostart_is_enabled(), HitTarget::ToggleAutoStart),
        ("Connect notifications", ctx.state.config.show_notifications, HitTarget::ToggleNotifications),
    ] {
        let row = RECT { left: px(8, scale), top: y, right: w - px(8, scale), bottom: y + px(TOGGLE_ROW_H, scale) };
        if ctx.flyout_hovered == Some(target) {
            draw_round_rect(mem_dc, row, px(10, scale), t.card_hover, None);
        }
        draw_text(mem_dc, font_body, label, RECT { left: pad + px(2, scale), top: row.top, right: content_r - px(48, scale), bottom: row.bottom }, t.text_primary, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        draw_toggle(mem_dc, content_r - px(2, scale), row.top + (px(TOGGLE_ROW_H, scale) - px(20, scale)) / 2, scale, enabled, t);
        ctx.flyout_hits.push(HitRegion { rect: row, target });
        y = row.bottom;
    }

    y += px(6, scale);
    draw_hline(mem_dc, 0, w, y, t.divider);
    y += 1;

    let bh = px(30, scale);
    let by = y + (px(FOOTER_H, scale) - bh) / 2;
    let gap = px(8, scale);
    let exit_w = px(64, scale);
    let flex_w = (content_r - pad - exit_w - gap * 2) / 2;
    for (rect, label, target, danger) in [
        (RECT { left: pad, top: by, right: pad + flex_w, bottom: by + bh }, "Open App", HitTarget::OpenApp, false),
        (RECT { left: pad + flex_w + gap, top: by, right: pad + flex_w * 2 + gap, bottom: by + bh }, "Sound", HitTarget::BtnSound, false),
        (RECT { left: content_r - exit_w, top: by, right: content_r, bottom: by + bh }, "Exit", HitTarget::BtnExit, true),
    ] {
        let hv = ctx.flyout_hovered == Some(target);
        draw_round_rect(mem_dc, rect, px(10, scale), if danger && hv { t.danger_hover_bg } else if hv { t.btn_hover } else { t.btn_bg }, Some(t.btn_border));
        draw_text(mem_dc, font_small_bold, label, rect, if danger && hv { t.danger_text } else { t.text_primary }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        ctx.flyout_hits.push(HitRegion { rect, target });
    }

    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
    for f in [font_title, font_bold, font_body, font_small, font_small_bold] {
        let _ = DeleteObject(f.into());
    }
    let _ = SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteDC(mem_dc);
}

// ---------------------------------------------------------------------------
// Drawing helpers
// ---------------------------------------------------------------------------

unsafe fn draw_toggle(hdc: HDC, right_edge: i32, top: i32, scale: f32, enabled: bool, t: Theme) {
    let sw_w = px(36, scale);
    let sw_h = px(20, scale);
    let sw_rect = RECT {
        left: right_edge - sw_w,
        top,
        right: right_edge,
        bottom: top + sw_h,
    };
    draw_round_rect(hdc, sw_rect, sw_h, if enabled { t.accent } else { t.toggle_off_bg }, None);
    let knob = px(14, scale);
    let knob_x = if enabled {
        sw_rect.right - knob - px(3, scale)
    } else {
        sw_rect.left + px(3, scale)
    };
    draw_circle(hdc, knob_x, sw_rect.top + (sw_h - knob) / 2, knob, t.toggle_knob);
}

unsafe fn make_font(height: i32, weight: i32) -> HFONT {
    CreateFontW(
        -height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
        windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
        windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        0,
        w!("Segoe UI"),
    )
}

unsafe fn draw_text(hdc: HDC, font: HFONT, text: &str, mut rect: RECT, color: u32, flags: DRAW_TEXT_FORMAT) {
    let old_font = SelectObject(hdc, font.into());
    SetTextColor(hdc, COLORREF(color));
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let _ = DrawTextW(hdc, &mut wide, &mut rect, flags | DT_NOPREFIX);
    let _ = SelectObject(hdc, old_font);
}

unsafe fn measure_text_width(hdc: HDC, font: HFONT, text: &str) -> i32 {
    let old_font = SelectObject(hdc, font.into());
    let mut rc = RECT::default();
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let _ = DrawTextW(hdc, &mut wide, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
    let _ = SelectObject(hdc, old_font);
    rc.right - rc.left
}

unsafe fn fill_rect_color(hdc: HDC, rect: RECT, color: u32) {
    let brush = CreateSolidBrush(COLORREF(color));
    let _ = FillRect(hdc, &rect, brush);
    let _ = DeleteObject(brush.into());
}

unsafe fn draw_round_rect(hdc: HDC, rect: RECT, radius: i32, fill_color: u32, border_color: Option<u32>) {
    let brush = CreateSolidBrush(COLORREF(fill_color));
    let pen = match border_color {
        Some(c) => CreatePen(PS_SOLID, 1, COLORREF(c)),
        None => CreatePen(PS_NULL, 0, COLORREF(0)),
    };
    let old_brush = SelectObject(hdc, brush.into());
    let old_pen = SelectObject(hdc, pen.into());
    let _ = RoundRect(hdc, rect.left, rect.top, rect.right, rect.bottom, radius, radius);
    let _ = SelectObject(hdc, old_brush);
    let _ = SelectObject(hdc, old_pen);
    let _ = DeleteObject(brush.into());
    let _ = DeleteObject(pen.into());
}

unsafe fn draw_circle(hdc: HDC, x: i32, y: i32, size: i32, color: u32) {
    let brush = CreateSolidBrush(COLORREF(color));
    let pen = CreatePen(PS_NULL, 0, COLORREF(0));
    let old_brush = SelectObject(hdc, brush.into());
    let old_pen = SelectObject(hdc, pen.into());
    let _ = Ellipse(hdc, x, y, x + size, y + size);
    let _ = SelectObject(hdc, old_brush);
    let _ = SelectObject(hdc, old_pen);
    let _ = DeleteObject(brush.into());
    let _ = DeleteObject(pen.into());
}

unsafe fn draw_hline(hdc: HDC, x1: i32, x2: i32, y: i32, color: u32) {
    fill_rect_color(hdc, RECT { left: x1, top: y, right: x2, bottom: y + 1 }, color);
}

unsafe fn draw_vline(hdc: HDC, x: i32, y1: i32, y2: i32, color: u32) {
    fill_rect_color(hdc, RECT { left: x, top: y1, right: x + 1, bottom: y2 }, color);
}

// ---------------------------------------------------------------------------
// Backend event processing, tray icon, theme & autostart
// ---------------------------------------------------------------------------

fn process_backend_events(ctx: &mut AppCtx) {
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
            #[cfg(feature = "hfp")]
            BackendEvent::HfpDeviceAdded { id, name } => {
                let is_new = !ctx.state.hfp_devices.iter().any(|d| d.id == id);
                ctx.state.upsert_hfp_device(id.clone(), name);
                if is_new && ctx.state.has_package_identity && ctx.state.config.auto_connect_hfp {
                    ctx.hfp.connect(id);
                }
            }
            #[cfg(feature = "hfp")]
            BackendEvent::HfpDeviceRemoved { id } => {
                ctx.state.remove_hfp_device(&id);
            }
            #[cfg(feature = "hfp")]
            BackendEvent::HfpStatusChanged {
                id,
                state,
                access_detail,
                registered,
                routing_detail,
                last_message,
            } => {
                ctx.state.update_hfp_status(
                    &id,
                    state,
                    access_detail,
                    registered,
                    routing_detail,
                    last_message,
                );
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

fn handle_reconnect_tick(ctx: &mut AppCtx) {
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

fn ensure_timer(ctx: &mut AppCtx, enable: bool) {
    unsafe {
        if enable && !ctx.timer_running {
            SetTimer(Some(ctx.tray_hwnd), TIMER_RECONNECT_ID, 1000, None);
            ctx.timer_running = true;
        } else if !enable && ctx.timer_running {
            let _ = KillTimer(Some(ctx.tray_hwnd), TIMER_RECONNECT_ID);
            ctx.timer_running = false;
        }
    }
}

fn update_tray_icon(ctx: &AppCtx, balloon_text: Option<&str>) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: ctx.tray_hwnd,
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

fn system_uses_dark_mode() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, THEME_KEY, Some(0), KEY_QUERY_VALUE, &mut hkey)
            != ERROR_SUCCESS
        {
            return true;
        }
        let mut val: u32 = 1;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = RegQueryValueExW(
            hkey,
            THEME_VALUE,
            None,
            None,
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        if status == ERROR_SUCCESS {
            val == 0
        } else {
            true
        }
    }
}

fn create_dot_icon(r: u8, g: u8, b: u8) -> Result<HICON> {
    unsafe {
        let size: i32 = 32;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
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
                    pixels[idx..idx + 4].fill(0);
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
