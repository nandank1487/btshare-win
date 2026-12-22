# btshare-win

A lightweight, single-file **Windows 10 (2004+) / Windows 11** desktop & system-tray app written in **Rust (`windows-rs`)** that turns your laptop's **wired earphones, external speakers, wireless headphones, or built-in speakers** into a Bluetooth audio receiver for your phone.

> **Current focus (`v0.3.0`):** High-quality **media audio transfer** (Phone → Laptop speakers/earphones) via Bluetooth A2DP Sink. Support for **calls, laptop microphone, and additional features** is planned for future updates.

---

## Highlights

- **Ultra-lightweight:** Single portable `.exe` (~315 KB), zero external crates, statically linked CRT (`+crt-static`) — no `.NET`, no VC++ Redistributable, no installer.
- **Clean Windows 11 UI:**
  - Frameless draggable title bar with live status dot, Minimize (`─`), and Close-to-tray (`×`).
  - Simple navigation rail: **`Devices`** and **`Settings`**.
  - Compact **system tray dot icon** (Gray / Amber / Green) + quick flyout with **`Open App`**.
  - Auto **Dark / Light** theme, DWM rounded corners, and per-monitor HiDPI scaling.
- **Event-driven & low-power:** Uses WinRT `AudioPlaybackConnection` + `DeviceWatcher` (no polling), exponential backoff (2s → 30s), and sleep/wake recovery (`WM_POWERBROADCAST`).
- **Set it once, forget it:** Tick **Start with Windows** in **`Settings`** to launch silently in the tray (`--background`) after every reboot.
- **Optional portable mode:** Place an empty `portable.flag` file next to `btshare-win.exe` to store `config.ini` in the same folder instead of `%APPDATA%\btshare-win\config.ini`.

---

## Quick Start

1. **Pair your phone once** in Windows **Settings → Bluetooth & devices**.
2. **Download & run `btshare-win.exe`** from the [Releases](https://github.com/nandank1487/btshare-win/releases) page (or `release-versions\v0.3.0\`).
3. Click **`Connect`** next to your phone on the **`Devices`** tab (or from the tray dot icon). It is saved automatically as your preferred device.
4. Tick **Start with Windows** in **`Settings`** if you want it running quietly after every reboot.
5. Plug in your wired earphones (or switch Windows' default playback device to any speaker/headset). Your phone's audio routes automatically.

---

## Calls & Microphone (Coming in Future)

This release focuses strictly on **Bluetooth media audio (Phone → Laptop)**. Calls and microphone support (HFP Hands-Free) are planned for a future update:

- On **Windows 11 (22H2+)**, Microsoft restricts `PhoneLineTransportDevice` registration (`IsRegistered()` stays `false` and `ConnectAsync()` returns `false` even with MSIX package identity and `phoneLineTransportManagement`), and raw Bluetooth SCO audio is limited to kernel-mode drivers (`BthHfAud`).
- **Interim option for calls & mic:** You can use **Microsoft Phone Link** alongside `btshare-win` (with notifications/photos/messages turned off in Phone Link if you only want calls).
- **For contributors:** The experimental HFP diagnostic code and sparse MSIX manifest (`msix/`) remain in the repo behind the optional Cargo feature `--features hfp` (disabled by default in release builds).

---

## Project Layout

```text
btshare-win/
├── .cargo/config.toml              # Static CRT (+crt-static) for zero-dep .exe
├── .github/workflows/release.yml   # Automated Windows release workflow
├── .gitignore                      # Ignores target/, dist/, HANDOFF.md, release-versions/, msix/out/
├── Cargo.toml                      # Version 0.3.0 + Windows-only `windows` crate + optional `hfp` feature
├── Cargo.lock
├── README.md
├── msix/                           # Optional sparse MSIX assets for future `--features hfp` work
│   ├── AppxManifest.xml
│   └── install-msix.ps1
└── src/
    ├── main.rs                     # Entry point, single-instance guard, DPI, COM init, error dialog
    ├── core.rs                     # Config, ReconnectBackoff, AppState + unit tests
    ├── bluetooth.rs                # WinRT A2DP Sink engine (+ feature-gated HFP code)
    └── tray.rs                     # Windows 11 desktop window, tray icon & quick flyout
```

---

## Build, Test & Release

```powershell
# Run unit tests & build release executable (Windows MSVC)
cargo test --release
cargo build --release

# Optional: compile with dormant experimental HFP diagnostics
cargo build --release --features hfp

# Trigger automated GitHub Release
git tag v0.3.0
git push origin v0.3.0
```

Zero-dependency core unit tests also run directly on Linux/macOS:
```bash
rustc --edition 2021 --test src/core.rs -o /tmp/btshare-win-tests && /tmp/btshare-win-tests
```

---

## Configuration (`config.ini`)

- **Default:** `%APPDATA%\btshare-win\config.ini`
- **Portable mode:** `<exe folder>\config.ini` when `portable.flag` exists next to `btshare-win.exe`

```ini
# btshare-win configuration
auto_connect = true
show_notifications = false
preferred_device_id =
preferred_device_name = Pixel 8
```

---

## Troubleshooting

- **Tray icon hidden:** Click the **`^`** hidden icons caret in the Windows taskbar. Double-clicking `btshare-win.exe` brings the main window forward.
- **Phone doesn't appear:** Confirm it's paired in **Bluetooth Settings**, Bluetooth is on, and Windows is **10 (2004 / build 19041) or newer**.
- **No sound in wired earphones:** `btshare-win` routes to Windows' **Default Playback Device** — check the taskbar speaker menu.
- **Uninstall:** Untick **Start with Windows**, click **Quit App**, and delete `btshare-win.exe` (and `%APPDATA%\btshare-win` if used).
