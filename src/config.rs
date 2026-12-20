//! Minimal zero-dependency configuration storage.
//!
//! By default, settings are stored at:
//!   `%APPDATA%\BtAudioBridge\config.ini` (on Windows)
//!
//! Portable mode: place an empty file named `portable.flag` next to the `.exe`
//! and settings will be stored right beside the executable as `config.ini`.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Application settings persisted across reboots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Automatically connect to preferred paired devices when detected or after wake.
    pub auto_connect: bool,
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
        out.push_str("# BtAudioBridge configuration\n");
        out.push_str(&format!("auto_connect = {}\n", self.auto_connect));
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
                .join("BtAudioBridge")
                .join("config.ini");
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg)
                .join("bt-audio-bridge")
                .join("config.ini");
        }
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("bt-audio-bridge")
                .join("config.ini");
        }
    }

    PathBuf::from("config.ini")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_config() {
        let original = Config {
            auto_connect: false,
            show_notifications: true,
            preferred_device_id: Some("BLUETOOTH#1234-5678".to_string()),
            preferred_device_name: Some("Pixel 8".to_string()),
        };

        let text = original.serialize();
        let parsed = Config::parse(&text);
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
}
