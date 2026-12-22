# btshare-win

A lightweight **Windows 10 (2004+) / Windows 11** desktop & system-tray app written in **Rust (`windows-rs`)** that turns your laptop's **wired earphones, external speakers, wireless headphones, or built-in speakers** into a Bluetooth audio receiver for your phone.

---

## Highlights

- **Ultra-lightweight:** Single ~350 KB `.exe`, zero external crates, statically linked CRT (`+crt-static`) — no `.NET`, no VC++ Redistributable.
- **Modern Windows 11 UI (locked design):**
  - Custom frameless title bar (draggable, Minimize, Close-to-tray, live `MSIX` / `Portable Mode` badge).
  - Navigation rail: **`Devices`** | **`Calls & Mic`** | **`Settings`**.
  - Compact **system tray dot icon** (Gray / Amber / Green) + quick flyout menu with **`Open App`**.
  - Auto **Dark / Light** theme, DWM rounded corners, and per-monitor HiDPI scaling.
- **Event-driven A2DP Sink:** Uses WinRT `AudioPlaybackConnection` + `DeviceWatcher` (no polling), exponential backoff (2s → 30s), and sleep/wake recovery (`WM_POWERBROADCAST`).
- **Experimental HFP (Calls & Mic) support:** Includes native `PhoneLineTransportDevice` diagnostics + sparse MSIX registration (`msix/install-msix.ps1`) for testing `phoneLineTransportManagement` on Windows 11.
- **Optional portable mode:** Place an empty `portable.flag` file next to `btshare-win.exe` to store `config.ini` in the same folder instead of `%APPDATA%\btshare-win\config.ini`.

---

## Quick Start

1. **Pair your phone once** in Windows **Settings → Bluetooth & devices**.
2. **Run `btshare-win.exe`** (from GitHub Releases or `release-versions\v0.2.5\`).
3. Use the **`Devices`** tab (or click the tray dot icon) to connect your phone — it is saved automatically as your preferred device.
4. Tick **Start with Windows** in **`Settings`** to launch silently in the tray (`--background`) after every reboot.

---

## Microphone & Phone Calls (HFP)

| Feature | Status on Windows |
| :--- | :--- |
| **Music / Media Audio (Phone → Laptop)** | Works directly via WinRT `AudioPlaybackConnection` (A2DP Sink). |
| **Calls & Laptop Mic (Phone ↔ Laptop)** | Windows requires package identity + restricted capability `phoneLineTransportManagement`. Use **`msix/install-msix.ps1`** (with Developer Mode ON) to register the sparse MSIX package and test via the **`Calls & Mic`** tab. |

```powershell
# Register sparse MSIX identity (requires Windows Developer Mode ON, no admin cert needed)
cd C:\Users\ASUS\Documents\btshare-win
.\msix\install-msix.ps1

# Remove sparse MSIX registration anytime
.\msix\install-msix.ps1 -Uninstall
```

---

## Project Layout

```text
btshare-win/
├── .cargo/config.toml              # Static CRT (+crt-static) for zero-dep .exe
├── .github/workflows/release.yml   # Automated Windows release workflow
├── .gitignore                      # Ignores target/, dist/, HANDOFF.md, release-versions/, msix/out/
├── Cargo.toml                      # Version 0.2.5 + Windows-only `windows` crate
├── Cargo.lock
├── README.md
├── msix/
│   ├── AppxManifest.xml            # Sparse MSIX manifest (phoneLineTransportManagement)
│   └── install-msix.ps1            # Cert-free Developer Mode registration helper
└── src/
    ├── main.rs                     # Entry point, single-instance guard, DPI, COM init, error dialog
    ├── core.rs                     # Config, ReconnectBackoff, AppState (A2DP + HFP) + unit tests
    ├── bluetooth.rs                # WinRT A2DP Sink + HFP PhoneLineTransportDevice engine
    └── tray.rs                     # Locked Windows 11 desktop window, tray icon & quick flyout
```

---

## Build, Test & Release

```powershell
# Run unit tests & build release executable (Windows MSVC)
cargo test --release
cargo build --release

# Trigger automated GitHub Release
git tag v0.2.5
git push origin v0.2.5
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
auto_connect_hfp = true
show_notifications = false
preferred_device_id =
preferred_device_name = Pixel 8
```

---

## Troubleshooting

- **Tray icon hidden:** Click the **`^`** hidden icons caret in the Windows taskbar. Double-clicking `btshare-win.exe` brings the main window forward.
- **No sound in wired earphones:** `btshare-win` routes to Windows' **Default Playback Device** — check the taskbar speaker menu.
- **Uninstall:** Untick **Start with Windows**, click **Quit App**, optionally run `.\msix\install-msix.ps1 -Uninstall`, and delete `btshare-win.exe`.
