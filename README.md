# BtAudioBridge

A tiny, zero-dependency **Windows 10 (2004+) / Windows 11** system-tray app written in **Rust (`windows-rs`)** that turns your laptop's **wired earphones, external speakers, wireless headphones, or built-in speakers** into a Bluetooth audio receiver for your phone — automatically in the background.

> **Think of it like Fedora's BlueZ + PipeWire phone-audio support, packaged as a single ~1 MB portable `.exe`.**

---

## Highlights

- **Ultra-lightweight:** Single portable `.exe`, ~2–5 MB idle RAM, ~0% CPU when idle or connected.
- **Zero prerequisites:** Statically linked CRT on Windows MSVC — no `.NET`, no `Visual C++ Redistributable`, no installer wizard.
- **Set it once, forget it:** Tick **Start with Windows** in the tray menu. It launches silently in the background after every reboot.
- **Automatic reconnect:** Watches paired Bluetooth devices via Windows events (no polling), reconnects with exponential backoff, and recovers automatically after laptop sleep/hibernate.
- **Minimal UI:** Just a small colored dot in your system tray (no open window):
  - **Gray** — Waiting for phone
  - **Amber** — Connecting
  - **Green** — Connected & streaming
- **Optional portable mode:** Drop an empty file named `portable.flag` next to `bt-audio-bridge.exe` to store `config.ini` in the same folder instead of `%APPDATA%`.

---

## Quick Start (End Users)

1. **Pair your phone once** in Windows **Settings → Bluetooth & devices**.
2. **Copy `bt-audio-bridge.exe`** anywhere you like (e.g., `C:\Tools\BtAudioBridge\`).
3. **Double-click `bt-audio-bridge.exe`** — a small dot icon appears in the system tray (bottom-right taskbar).
4. **Click or right-click the tray icon:**
   - Click your phone's name to connect (it is automatically remembered as your preferred device).
   - Tick **Auto-connect phone** (on by default).
   - Tick **Start with Windows** so you never have to open the app again after rebooting.
5. **Plug in your wired earphones** (or switch Windows output to any speaker/headset). Your phone's audio automatically routes through Windows' default playback device with zero extra CPU usage.

---

## What About Microphone & Phone Calls?

Windows exposes two different Bluetooth roles:

| Feature | How it works on Windows |
| :--- | :--- |
| **Music / Media Audio (Phone → Laptop earphones/speakers)** | Handled **directly by `bt-audio-bridge`** using the native WinRT `AudioPlaybackConnection` (A2DP Sink) API. |
| **Calls & Laptop Microphone (Phone ↔ Laptop speakers + mic)** | Windows restricts third-party desktop apps from registering as a Bluetooth Hands-Free telephony provider (`phoneLineTransportManagement`). |

**To get laptop mic + calls working just like Fedora:**
1. Open **Control Panel → Devices and Printers** → right-click your paired phone → **Properties → Services**.
2. Make sure **Handsfree Telephony** is checked.
3. Pair **Windows Phone Link** once if you want full call answering & microphone routing through Windows' built-in telephony stack (you can turn off notifications/photos/messages in Phone Link if you only want calls).
4. Use **Sound / Mic Settings...** in the tray menu anytime to pick which microphone and speaker Windows uses for calls.

For a deeper technical comparison between Fedora (BlueZ + PipeWire) and Windows, see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

---

## Tray Menu Reference

| Menu Item | What It Does |
| :--- | :--- |
| **Phone Name `(Connected / Disconnected)`** | Click to connect or disconnect. Selecting a phone also saves it as your preferred device. |
| **Auto-connect phone** | Automatically connects to your preferred phone when in range or after waking from sleep. |
| **Start with Windows** | Adds/removes a per-user `HKCU\...\Run` entry (no admin rights needed). |
| **Show connect notifications** | Optional Windows balloon notification on connect/disconnect. |
| **Bluetooth Settings...** | Opens Windows Bluetooth settings (`ms-settings:bluetooth`). |
| **Sound / Mic Settings...** | Opens Windows Sound & Microphone settings (`ms-settings:sound`). |
| **Exit** | Disconnects cleanly and removes the tray icon. |

---

## Configuration File

Settings are stored in a simple, human-editable `config.ini`:

- **Default location:** `%APPDATA%\BtAudioBridge\config.ini`
- **Portable mode:** Place an empty file named `portable.flag` beside `bt-audio-bridge.exe` → uses `<exe folder>\config.ini`

Example `config.ini`:
```ini
# BtAudioBridge configuration
auto_connect = true
show_notifications = false
preferred_device_id =
preferred_device_name = Pixel 8
```

---

## Building From Source

### Option 1: Build directly on Windows (Easiest)
1. Install Rust via [rustup.rs](https://rustup.rs) (select the default MSVC toolchain).
2. Open a terminal in this folder and run:
   ```powershell
   cargo build --release
   ```
3. Your standalone portable executable will be at:
   ```text
   target\release\bt-audio-bridge.exe
   ```

Because `.cargo/config.toml` enables `+crt-static` for MSVC targets, the compiled `.exe` runs on any Windows 10 (2004+) / Windows 11 PC without installing any extra runtimes.

### Option 2: Cross-compile from Fedora Linux
If you have `rustup` and `cargo-xwin` installed:
```bash
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin
cargo xwin build --release --target x86_64-pc-windows-msvc
```
Output:
```text
target/x86_64-pc-windows-msvc/release/bt-audio-bridge.exe
```

### Running Unit Tests (Works on Linux & Windows)
The platform-neutral core (`config`, `reconnect`, `app`) has zero external dependencies:
```bash
rustc --edition 2021 --test src/main.rs -o /tmp/bt-audio-bridge-tests && /tmp/bt-audio-bridge-tests
```
Or via Cargo (when crates.io is available):
```bash
cargo test
```

---

## Project Layout

```text
.
├── Cargo.toml                       # Release size tuning + Windows-only `windows` crate dep
├── .cargo/config.toml               # Static CRT (+crt-static) for zero-dependency .exe
├── build.rs                         # Minimal build hook
├── docs/
│   └── ARCHITECTURE.md              # Design overview & Fedora vs Windows BT details
└── src/
    ├── main.rs                      # Entry point (`windows_subsystem = "windows"`)
    ├── app.rs                       # Device list, tray status, auto-connect target logic
    ├── config.rs                    # Zero-dependency INI config + portable.flag support
    ├── reconnect.rs                 # Exponential-backoff retry scheduler
    └── windows_backend/
        ├── mod.rs                   # Single-instance guard + COM init + tray startup
        ├── a2dp.rs                  # WinRT DeviceWatcher + AudioPlaybackConnection
        ├── autostart.rs             # HKCU\...\Run registry toggle (no admin)
        ├── single_instance.rs       # Named Win32 mutex
        └── tray.rs                  # Shell_NotifyIconW tray UI + sleep/wake recovery
```

---

## Troubleshooting

- **Tray icon doesn't show my phone:** Make sure the phone is already paired in Windows **Bluetooth Settings**, Bluetooth is turned on, and your Windows version is **Windows 10 2004 (build 19041) or newer**.
- **No sound in wired earphones:** `bt-audio-bridge` routes audio to Windows' **Default Playback Device**. Click the speaker icon in the taskbar and confirm your wired earphones are selected.
- **Doesn't reconnect after sleep:** Ensure **Auto-connect phone** is checked. The app listens for `WM_POWERBROADCAST` wake events and triggers an immediate reconnect attempt with backoff.
- **Want to uninstall completely?** Untick **Start with Windows**, click **Exit**, and delete `bt-audio-bridge.exe` (and `%APPDATA%\BtAudioBridge` if you want to remove saved settings).
