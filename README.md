# btshare-win

A tiny, zero-dependency **Windows 10 (2004+) / Windows 11** system-tray app written in **Rust (`windows-rs`)** that turns your laptop's **wired earphones, external speakers, wireless headphones, or built-in speakers** into a Bluetooth audio receiver for your phone — automatically in the background.

---

## Highlights

- **Ultra-lightweight:** Single portable `.exe` (~300 KB), ~2–5 MB idle RAM, ~0% CPU when idle or connected.
- **Zero prerequisites:** Statically linked CRT (`+crt-static`) on Windows MSVC — no `.NET`, no VC++ Redistributable, no installer.
- **Set it once, forget it:** Tick **Start with Windows** in the tray menu to launch silently at sign-in (`HKCU\...\Run`, no admin needed).
- **Automatic reconnect:** Event-driven via WinRT `DeviceWatcher` + `StateChanged` (no polling), exponential backoff (2s → 30s), and sleep/wake recovery (`WM_POWERBROADCAST`).
- **Minimal UI:** Just a crisp colored dot in your system tray (or click `^` hidden icons):
  - **Gray** — Waiting for phone
  - **Amber** — Connecting
  - **Green** — Connected & streaming
- **Relaunch-friendly:** Double-clicking `btshare-win.exe` while it's already running opens its tray menu at the cursor.
- **Optional portable mode:** Place an empty `portable.flag` file next to `btshare-win.exe` to store `config.ini` in the same folder instead of `%APPDATA%\btshare-win\config.ini`.

---

## Quick Start

1. **Pair your phone once** in Windows **Settings → Bluetooth & devices**.
2. **Run `btshare-win.exe`** (from GitHub Releases or `dist\btshare-win-win64.zip`).
3. **Click or right-click the tray dot icon** (check the `^` overflow arrow on Windows 11):
   - Click your phone's name to connect (saved automatically as your preferred device).
   - Tick **Auto-connect phone** (on by default).
   - Tick **Start with Windows** to launch silently after every reboot.
4. Plug in your wired earphones (or switch Windows' default playback device to any speaker/headset). Audio routes automatically.

---

## Microphone & Phone Calls

| Feature | How it works on Windows |
| :--- | :--- |
| **Music / Media Audio (Phone → Laptop earphones/speakers)** | Handled **directly by `btshare-win`** via WinRT `AudioPlaybackConnection` (A2DP Sink). |
| **Calls & Laptop Microphone (Phone ↔ Laptop)** | Windows restricts third-party desktop apps from registering as a Bluetooth Hands-Free telephony provider (`phoneLineTransportManagement`). |

For calls & laptop mic, enable **Handsfree Telephony** under **Control Panel → Devices and Printers → your phone → Properties → Services**, pair **Windows Phone Link**, and use **Sound / Mic Settings...** in the tray menu to choose your call speaker/mic.

---

## Project Layout

```text
btshare-win/
├── .cargo/config.toml              # Static CRT (+crt-static) for zero-dep .exe
├── .github/workflows/release.yml   # Automated Windows release workflow
├── .gitignore                      # Ignores target/ and dist/
├── Cargo.toml
├── README.md
└── src/
    ├── main.rs                     # Entry point, single-instance guard, COM init, error dialog
    ├── core.rs                     # Config, ReconnectBackoff, AppState + unit tests
    ├── bluetooth.rs                # WinRT DeviceWatcher + AudioPlaybackConnection (A2DP Sink)
    └── tray.rs                     # Win32 tray icon, menu, auto-start toggle, wake recovery
```

---

## How It Works

```text
Phone (A2DP Source)
  └─▶ Windows Bluetooth Stack (OS-level decode & output routing)
        ├─ DeviceWatcher (Added / Removed)
        └─ AudioPlaybackConnection (StateChanged)
             └─▶ mpsc::channel + PostMessageW ─▶ Win32 tray loop (tray.rs)
```

`OpenAsync().join()` runs strictly on a worker thread so the tray UI never blocks. The 1-second reconnect timer is stopped whenever nothing is pending.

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

## Build, Test & Package

```powershell
# Run unit tests & build release executable (Windows MSVC)
cargo test --release
cargo build --release

# Package portable zip (includes portable.flag so config.ini stays beside the exe)
$stage = "dist\btshare-win-win64"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item "target\release\btshare-win.exe", "README.md" $stage -Force
New-Item -ItemType File -Force "$stage\portable.flag" | Out-Null
Compress-Archive -Path "$stage\*" -DestinationPath "dist\btshare-win-win64.zip" -Force
```

Zero-dependency core unit tests also run directly on Linux/macOS:
```bash
rustc --edition 2021 --test src/core.rs -o /tmp/btshare-win-tests && /tmp/btshare-win-tests
```

To publish a GitHub Release automatically via `.github/workflows/release.yml`:
```powershell
git tag v0.1.1
git push origin v0.1.1
```

---

## Troubleshooting

- **Tray icon not visible:** Click the **`^`** hidden icons caret in the taskbar. Double-clicking `btshare-win.exe` while it's running also opens its menu directly.
- **Phone doesn't appear:** Confirm it's paired in **Bluetooth Settings**, Bluetooth is on, and Windows is **10 (2004 / build 19041) or newer**.
- **No sound in earphones:** `btshare-win` routes to Windows' **Default Playback Device** — check the taskbar speaker menu.
- **Uninstall:** Untick **Start with Windows**, click **Exit**, and delete `btshare-win.exe` (and `%APPDATA%\btshare-win` if used).
