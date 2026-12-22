//! Platform-neutral core: config, reconnect backoff, and application state (A2DP + HFP).
//! Kept zero-dependency so unit tests compile and run anywhere.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Config (zero-dependency INI storage + portable.flag support)
// ---------------------------------------------------------------------------

/// Application settings persisted across reboots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Automatically connect media audio (A2DP Sink) to the preferred phone.
    pub auto_connect: bool,
    /// Automatically attempt Hands-Free (HFP calls & mic) connection when packaged.
    pub auto_connect_hfp: bool,
    /// Show a Windows tray notification when a phone connects or disconnects.
    pub show_notifications: bool,
    /// Optional preferred Bluetooth device ID (WinRT `DeviceInformation.Id`).
    pub preferred_device_id: Option<String>,
    /// Human-readable name of the preferred device (for display before discovery finishes).
    pub preferred_device_name: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            auto_connect: true,
            auto_connect_hfp: true,
            show_notifications: false,
            preferred_device_id: None,
            preferred_device_name: None,
        }
    }
}

impl Config {
    /// Parses a simple `key = value` config string, ignoring comments and blank lines.
    pub fn parse(input: &str) -> Self {
        let mut cfg = Self::default();
        for raw_line in input.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            match key {
                "auto_connect" => {
                    if let Some(b) = parse_bool(value) {
                        cfg.auto_connect = b;
                    }
                }
                "auto_connect_hfp" => {
                    if let Some(b) = parse_bool(value) {
                        cfg.auto_connect_hfp = b;
                    }
                }
                "show_notifications" => {
                    if let Some(b) = parse_bool(value) {
                        cfg.show_notifications = b;
                    }
                }
                "preferred_device_id" => {
                    cfg.preferred_device_id = if value.is_empty() {
                        None
                    } else {
                        Some(value.to_string())
                    };
                }
                "preferred_device_name" => {
                    cfg.preferred_device_name = if value.is_empty() {
                        None
                    } else {
                        Some(value.to_string())
                    };
                }
                _ => {}
            }
        }
        cfg
    }

    /// Serializes settings into a clean, human-editable `key = value` file.
    pub fn serialize(&self) -> String {
        let mut out = String::new();
        out.push_str("# btshare-win configuration\n");
        out.push_str(&format!("auto_connect = {}\n", self.auto_connect));
        out.push_str(&format!("auto_connect_hfp = {}\n", self.auto_connect_hfp));
        out.push_str(&format!(
            "show_notifications = {}\n",
            self.show_notifications
        ));
        out.push_str(&format!(
            "preferred_device_id = {}\n",
            self.preferred_device_id.as_deref().unwrap_or("")
        ));
        out.push_str(&format!(
            "preferred_device_name = {}\n",
            self.preferred_device_name.as_deref().unwrap_or("")
        ));
        out
    }

    /// Loads config from disk, returning defaults if missing or unreadable.
    pub fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .map(|content| Self::parse(&content))
            .unwrap_or_default()
    }

    /// Saves config to disk, creating parent directories if needed.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, self.serialize())
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Resolves the config file path, honoring `portable.flag` next to the executable.
pub fn config_path() -> PathBuf {
    if let Ok(exe_path) = env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            if exe_dir.join("portable.flag").exists() {
                return exe_dir.join("config.ini");
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = env::var_os("APPDATA") {
            return PathBuf::from(appdata)
                .join("btshare-win")
                .join("config.ini");
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg)
                .join("btshare-win")
                .join("config.ini");
        }
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("btshare-win")
                .join("config.ini");
        }
    }

    PathBuf::from("config.ini")
}

// ---------------------------------------------------------------------------
// ReconnectBackoff (exponential backoff: 2s -> 4s -> 8s -> 16s -> 30s cap)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ReconnectBackoff {
    initial: Duration,
    max: Duration,
    attempts: u32,
    next_attempt_at: Option<Instant>,
}

impl ReconnectBackoff {
    pub fn default_schedule() -> Self {
        Self::new(Duration::from_secs(2), Duration::from_secs(30))
    }

    pub fn new(initial: Duration, max: Duration) -> Self {
        Self {
            initial,
            max: max.max(initial),
            attempts: 0,
            next_attempt_at: None,
        }
    }

    pub fn delay_for_attempt(&self, attempt_index: u32) -> Duration {
        let multiplier = 1u32.checked_shl(attempt_index.min(16)).unwrap_or(u32::MAX);
        self.initial.saturating_mul(multiplier).min(self.max)
    }

    pub fn schedule_next(&mut self, now: Instant) -> Duration {
        let delay = self.delay_for_attempt(self.attempts);
        self.attempts = self.attempts.saturating_add(1);
        self.next_attempt_at = Some(now + delay);
        delay
    }

    pub fn is_due(&self, now: Instant) -> bool {
        match self.next_attempt_at {
            Some(target) => now >= target,
            None => false,
        }
    }

    pub fn reset(&mut self) {
        self.attempts = 0;
        self.next_attempt_at = None;
    }

    pub fn trigger_now(&mut self, now: Instant) {
        self.attempts = 0;
        self.next_attempt_at = Some(now);
    }

    #[cfg(test)]
    pub fn attempts(&self) -> u32 {
        self.attempts
    }
}

// ---------------------------------------------------------------------------
// AppState (A2DP media devices + HFP Hands-Free call/mic devices)
// ---------------------------------------------------------------------------

/// Current A2DP Sink connection state for a paired Bluetooth device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Error,
}

impl ConnectionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting...",
            Self::Connected => "Connected",
            Self::Error => "Error",
        }
    }
}

/// Snapshot of a paired Bluetooth A2DP media source device (e.g., a phone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub state: ConnectionState,
}

/// Status of the Bluetooth Hands-Free (HFP) call & microphone transport.
#[cfg(any(feature = "hfp", test))]
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HfpState {
    Idle,
    Connecting,
    Connected,
    NeedsPackage,
    DeniedBySystem,
    RegistrationBlocked,
    Error,
}

#[cfg(any(feature = "hfp", test))]
#[allow(dead_code)]
impl HfpState {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::Connecting => "Connecting",
            Self::Connected => "Connected",
            Self::NeedsPackage => "Needs MSIX",
            Self::DeniedBySystem => "Denied",
            Self::RegistrationBlocked => "OS Blocked",
            Self::Error => "Error",
        }
    }
}

/// Snapshot of a paired Bluetooth Hands-Free (`PhoneLineTransportDevice`) endpoint.
#[cfg(any(feature = "hfp", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HfpDeviceInfo {
    pub id: String,
    pub name: String,
    pub state: HfpState,
    pub access_detail: String,
    pub registered: bool,
    pub routing_detail: String,
    pub last_message: String,
}

#[cfg(any(feature = "hfp", test))]
impl HfpDeviceInfo {
    pub fn new(id: String, name: String, has_package_identity: bool) -> Self {
        Self {
            id,
            name,
            state: if has_package_identity {
                HfpState::Idle
            } else {
                HfpState::NeedsPackage
            },
            access_detail: if has_package_identity {
                "Not checked yet".to_string()
            } else {
                "DeniedBySystem (no MSIX identity)".to_string()
            },
            registered: false,
            routing_detail: "Unknown".to_string(),
            last_message: if has_package_identity {
                "Click Connect to test HFP registration & call audio.".to_string()
            } else {
                "Run msix/install-msix.ps1 once (Developer Mode ON) to grant phoneLineTransportManagement."
                    .to_string()
            },
        }
    }
}

/// Overall tray icon indicator state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayStatus {
    Idle,
    Connecting,
    Connected,
}

/// Coordinates discovered A2DP + HFP devices, preferences, and auto-connect selection.
#[derive(Debug, Clone)]
pub struct AppState {
    pub config: Config,
    pub devices: Vec<DeviceInfo>,
    #[cfg(any(feature = "hfp", test))]
    pub hfp_devices: Vec<HfpDeviceInfo>,
    #[cfg(any(feature = "hfp", test))]
    pub has_package_identity: bool,
    #[cfg(feature = "hfp")]
    pub package_full_name: Option<String>,
    pub manually_disconnected_id: Option<String>,
}

impl AppState {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            devices: Vec::new(),
            #[cfg(any(feature = "hfp", test))]
            hfp_devices: Vec::new(),
            #[cfg(any(feature = "hfp", test))]
            has_package_identity: false,
            #[cfg(feature = "hfp")]
            package_full_name: None,
            manually_disconnected_id: None,
        }
    }

    pub fn upsert_device(&mut self, id: String, name: String) {
        if let Some(existing) = self.devices.iter_mut().find(|d| d.id == id) {
            existing.name = name;
        } else {
            self.devices.push(DeviceInfo {
                id,
                name,
                state: ConnectionState::Disconnected,
            });
        }
    }

    pub fn remove_device(&mut self, id: &str) {
        self.devices.retain(|d| d.id != id);
        if self.manually_disconnected_id.as_deref() == Some(id) {
            self.manually_disconnected_id = None;
        }
    }

    pub fn set_device_state(&mut self, id: &str, state: ConnectionState) {
        if let Some(device) = self.devices.iter_mut().find(|d| d.id == id) {
            device.state = state;
        }
    }

    #[cfg(any(feature = "hfp", test))]
    pub fn upsert_hfp_device(&mut self, id: String, name: String) {
        if let Some(existing) = self.hfp_devices.iter_mut().find(|d| d.id == id) {
            existing.name = name;
        } else {
            self.hfp_devices
                .push(HfpDeviceInfo::new(id, name, self.has_package_identity));
        }
    }

    #[cfg(feature = "hfp")]
    pub fn remove_hfp_device(&mut self, id: &str) {
        self.hfp_devices.retain(|d| d.id != id);
    }

    #[cfg(feature = "hfp")]
    pub fn update_hfp_status(
        &mut self,
        id: &str,
        state: HfpState,
        access_detail: String,
        registered: bool,
        routing_detail: String,
        last_message: String,
    ) {
        if let Some(dev) = self.hfp_devices.iter_mut().find(|d| d.id == id) {
            dev.state = state;
            dev.access_detail = access_detail;
            dev.registered = registered;
            dev.routing_detail = routing_detail;
            dev.last_message = last_message;
        }
    }

    pub fn tray_status(&self) -> TrayStatus {
        if self
            .devices
            .iter()
            .any(|d| d.state == ConnectionState::Connected)
        {
            TrayStatus::Connected
        } else if self
            .devices
            .iter()
            .any(|d| d.state == ConnectionState::Connecting)
        {
            TrayStatus::Connecting
        } else {
            TrayStatus::Idle
        }
    }

    pub fn tooltip(&self) -> String {
        if let Some(active) = self
            .devices
            .iter()
            .find(|d| d.state == ConnectionState::Connected)
        {
            return truncate_chars(&format!("btshare-win — {} (Connected)", active.name), 120);
        }
        if let Some(pending) = self
            .devices
            .iter()
            .find(|d| d.state == ConnectionState::Connecting)
        {
            return truncate_chars(
                &format!("btshare-win — Connecting to {}...", pending.name),
                120,
            );
        }
        if let Some(pref) = self.config.preferred_device_name.as_deref() {
            return truncate_chars(&format!("btshare-win — Waiting for {}", pref), 120);
        }
        "btshare-win — Waiting for phone".to_string()
    }

    pub fn next_auto_connect_target(&self) -> Option<&DeviceInfo> {
        if !self.config.auto_connect {
            return None;
        }
        if self
            .devices
            .iter()
            .any(|d| matches!(d.state, ConnectionState::Connected | ConnectionState::Connecting))
        {
            return None;
        }

        if let Some(pref_id) = self.config.preferred_device_id.as_deref() {
            if self.manually_disconnected_id.as_deref() == Some(pref_id) {
                return None;
            }
            return self.devices.iter().find(|d| d.id == pref_id);
        }

        if self.devices.len() == 1 {
            let only = &self.devices[0];
            if self.manually_disconnected_id.as_deref() == Some(only.id.as_str()) {
                return None;
            }
            return Some(only);
        }

        None
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_config() {
        let original = Config {
            auto_connect: false,
            auto_connect_hfp: false,
            show_notifications: true,
            preferred_device_id: Some("BLUETOOTH#1234-5678".to_string()),
            preferred_device_name: Some("Pixel 8".to_string()),
        };
        let parsed = Config::parse(&original.serialize());
        assert_eq!(original, parsed);
    }

    #[test]
    fn parses_comments_and_ignores_unknown_keys() {
        let input = r#"
            # User edited file
            ; Another comment
            auto_connect = yes
            unknown_key = 42
            show_notifications = off
            preferred_device_id =
            preferred_device_name = Galaxy S24
        "#;
        let cfg = Config::parse(input);
        assert!(cfg.auto_connect);
        assert!(cfg.auto_connect_hfp);
        assert!(!cfg.show_notifications);
        assert_eq!(cfg.preferred_device_id, None);
        assert_eq!(cfg.preferred_device_name.as_deref(), Some("Galaxy S24"));
    }

    #[test]
    fn invalid_bool_keeps_default() {
        let cfg = Config::parse("auto_connect = maybe\nshow_notifications = invalid");
        assert!(cfg.auto_connect);
        assert!(!cfg.show_notifications);
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let base = Instant::now();
        let mut backoff = ReconnectBackoff::new(Duration::from_secs(2), Duration::from_secs(10));

        assert_eq!(backoff.schedule_next(base), Duration::from_secs(2));
        assert_eq!(backoff.schedule_next(base), Duration::from_secs(4));
        assert_eq!(backoff.schedule_next(base), Duration::from_secs(8));
        assert_eq!(backoff.schedule_next(base), Duration::from_secs(10));
        assert_eq!(backoff.schedule_next(base), Duration::from_secs(10));
        assert_eq!(backoff.attempts(), 5);
    }

    #[test]
    fn due_and_reset_work_as_expected() {
        let t0 = Instant::now();
        let mut backoff = ReconnectBackoff::new(Duration::from_secs(5), Duration::from_secs(30));

        assert!(!backoff.is_due(t0));
        backoff.schedule_next(t0);
        assert!(!backoff.is_due(t0 + Duration::from_secs(4)));
        assert!(backoff.is_due(t0 + Duration::from_secs(5)));

        backoff.reset();
        assert!(!backoff.is_due(t0 + Duration::from_secs(60)));
        assert_eq!(backoff.attempts(), 0);
    }

    #[test]
    fn trigger_now_fires_immediately() {
        let t0 = Instant::now();
        let mut backoff = ReconnectBackoff::default_schedule();
        backoff.schedule_next(t0);
        backoff.schedule_next(t0);
        assert!(backoff.attempts() > 0);

        backoff.trigger_now(t0);
        assert_eq!(backoff.attempts(), 0);
        assert!(backoff.is_due(t0));
    }

    #[test]
    fn auto_connects_single_device_when_no_preference_is_set() {
        let mut state = AppState::new(Config::default());
        state.upsert_device("dev-1".into(), "Pixel 8".into());
        assert_eq!(
            state.next_auto_connect_target().map(|d| d.id.as_str()),
            Some("dev-1")
        );
    }

    #[test]
    fn respects_manual_disconnect() {
        let mut state = AppState::new(Config::default());
        state.upsert_device("dev-1".into(), "Pixel 8".into());
        state.manually_disconnected_id = Some("dev-1".into());
        assert!(state.next_auto_connect_target().is_none());
    }

    #[test]
    fn prefers_configured_device_when_multiple_exist() {
        let cfg = Config {
            preferred_device_id: Some("dev-2".into()),
            preferred_device_name: Some("iPhone".into()),
            ..Config::default()
        };
        let mut state = AppState::new(cfg);
        state.upsert_device("dev-1".into(), "Tablet".into());
        state.upsert_device("dev-2".into(), "iPhone".into());
        assert_eq!(
            state.next_auto_connect_target().map(|d| d.name.as_str()),
            Some("iPhone")
        );
    }

    #[test]
    fn tray_status_reflects_active_connections() {
        let mut state = AppState::new(Config::default());
        state.upsert_device("dev-1".into(), "Pixel 8".into());
        assert_eq!(state.tray_status(), TrayStatus::Idle);

        state.set_device_state("dev-1", ConnectionState::Connecting);
        assert_eq!(state.tray_status(), TrayStatus::Connecting);

        state.set_device_state("dev-1", ConnectionState::Connected);
        assert_eq!(state.tray_status(), TrayStatus::Connected);
        assert!(state.tooltip().contains("Pixel 8"));
        assert_eq!(ConnectionState::Connected.label(), "Connected");
    }

    #[test]
    fn hfp_device_reflects_package_identity() {
        let mut unpackaged = AppState::new(Config::default());
        unpackaged.upsert_hfp_device("hfp-1".into(), "Phone".into());
        assert_eq!(unpackaged.hfp_devices[0].state, HfpState::NeedsPackage);

        let mut packaged = AppState::new(Config::default());
        packaged.has_package_identity = true;
        packaged.upsert_hfp_device("hfp-1".into(), "Phone".into());
        assert_eq!(packaged.hfp_devices[0].state, HfpState::Idle);
    }
}
