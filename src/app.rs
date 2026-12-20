//! Platform-neutral application state shared between the tray UI and Bluetooth backend.

use crate::config::Config;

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

/// Snapshot of a paired Bluetooth audio source device (e.g., a phone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub state: ConnectionState,
}

/// Overall tray icon indicator state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayStatus {
    Idle,
    Connecting,
    Connected,
}

/// Coordinates discovered devices, preferences, and auto-connect selection.
#[derive(Debug, Clone)]
pub struct AppState {
    pub config: Config,
    pub devices: Vec<DeviceInfo>,
    /// Set to `true` when the user explicitly clicks "Disconnect" so auto-reconnect
    /// won't immediately pull the phone back in during the same session.
    pub manually_disconnected_id: Option<String>,
}

impl AppState {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            devices: Vec::new(),
            manually_disconnected_id: None,
        }
    }

    /// Adds or updates a discovered Bluetooth source device, keeping list order stable.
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

    /// Removes a device when unpaired or removed from Windows enumeration.
    pub fn remove_device(&mut self, id: &str) {
        self.devices.retain(|d| d.id != id);
        if self.manually_disconnected_id.as_deref() == Some(id) {
            self.manually_disconnected_id = None;
        }
    }

    /// Updates a device's connection state.
    pub fn set_device_state(&mut self, id: &str, state: ConnectionState) {
        if let Some(device) = self.devices.iter_mut().find(|d| d.id == id) {
            device.state = state;
        }
    }

    /// Computes the aggregate tray status across all devices.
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

    /// Returns a short tooltip string (kept under Windows' 128-character limit).
    pub fn tooltip(&self) -> String {
        if let Some(active) = self
            .devices
            .iter()
            .find(|d| d.state == ConnectionState::Connected)
        {
            return truncate_chars(&format!("BtAudioBridge — {} (Connected)", active.name), 120);
        }
        if let Some(pending) = self
            .devices
            .iter()
            .find(|d| d.state == ConnectionState::Connecting)
        {
            return truncate_chars(
                &format!("BtAudioBridge — Connecting to {}...", pending.name),
                120,
            );
        }
        if let Some(pref) = self.config.preferred_device_name.as_deref() {
            return truncate_chars(&format!("BtAudioBridge — Waiting for {}", pref), 120);
        }
        "BtAudioBridge — Waiting for phone".to_string()
    }

    /// Picks the best device to auto-connect to, if auto-connect is enabled and
    /// nothing is currently connected or connecting.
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

        // Prefer the user's last explicitly selected device.
        if let Some(pref_id) = self.config.preferred_device_id.as_deref() {
            if self.manually_disconnected_id.as_deref() == Some(pref_id) {
                return None;
            }
            return self.devices.iter().find(|d| d.id == pref_id);
        }

        // Fallback: if there is exactly one paired audio source device, auto-connect it.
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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
