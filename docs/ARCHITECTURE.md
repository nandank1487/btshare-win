# Architecture Overview

## Why This Design?

`bt-audio-bridge` is designed around three goals:

1. **Minimal footprint:** No Electron, no webview, no .NET runtime, no external `.ico` files, and no `serde` dependency bloat.
2. **Event-driven (zero polling):** Idle CPU stays near `0%` because discovery and state changes come straight from Windows Runtime events (`DeviceWatcher` and `AudioPlaybackConnection::StateChanged`).
3. **One-time setup:** A single portable `.exe` with a per-user `HKCU\...\Run` auto-start toggle and sleep/wake recovery (`WM_POWERBROADCAST`).

---

## System Diagram

```text
Phone (Bluetooth A2DP Source)
        │
        ▼
Windows Bluetooth Stack (OS-level decoding & routing)
        │
        ├── DeviceWatcher (Added / Removed) ──┐
        └── AudioPlaybackConnection           ├──▶ mpsc::channel + PostMessageW
              (StateChanged)                  │            │
                                              ▼            ▼
                                      Win32 Message Loop (tray.rs)
                                       ├── AppState (device list, preferences)
                                       ├── ReconnectBackoff (2s → 4s → ... → 30s)
                                       ├── WM_POWERBROADCAST (wake recovery)
                                       └── Shell_NotifyIconW (procedural 16x16 dot icon)
```

---

## Fedora (BlueZ + PipeWire) vs. Windows

On Linux/Fedora, BlueZ + PipeWire lets any user-space stack act as both:

- **A2DP Sink** (high-quality stereo music from phone → laptop earphones/speakers)
- **HFP Hands-Free (HF)** (bidirectional mono call audio + laptop mic → phone)

On Windows 10 (2004+) / Windows 11:

- **A2DP Sink** is exposed publicly via `Windows.Media.Audio.AudioPlaybackConnection`. `bt-audio-bridge` uses this directly — zero drivers required, zero audio-buffer copying in user space.
- **HFP Hands-Free (HF)** is gated by Windows' restricted `phoneLineTransportManagement` capability. `PhoneLineTransportDevice.RegisterApp()` is generally rejected for third-party desktop apps. For calls and mic input, Windows expects you to use its built-in Hands-Free Telephony service (e.g., via Phone Link).

---

## Module Responsibilities

- **`src/config.rs`** — Parses/writes a minimal `config.ini` using only `std`. Supports portable mode when `portable.flag` exists next to the executable.
- **`src/reconnect.rs`** — Pure-Rust exponential backoff scheduler (2s initial, doubling up to a 30s cap). Resets on connect/manual disconnect; triggers immediately on wake from sleep.
- **`src/app.rs`** — Platform-neutral state machine (`AppState`, `DeviceInfo`, `ConnectionState`, `TrayStatus`) and auto-connect target selection.
- **`src/windows_backend/a2dp.rs`** — Owns the WinRT `DeviceWatcher` and active `AudioPlaybackConnection` instances. Calls `OpenAsync().and_then(|op| op.join())` strictly on a worker thread so the UI thread never blocks.
- **`src/windows_backend/tray.rs`** — Hidden Win32 window, procedural GDI 16×16 colored tray icons, context menu, balloon notifications, `WM_POWERBROADCAST` listener, and timer management (the 1-second reconnect timer is killed whenever nothing is pending).
- **`src/windows_backend/autostart.rs`** — Reads/writes/deletes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\BtAudioBridge`.
- **`src/windows_backend/single_instance.rs`** — Acquires `Local\BtAudioBridge_SingleInstance` so launching twice exits cleanly instead of spawning duplicate tray icons.
