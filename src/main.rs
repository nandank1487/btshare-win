#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod config;
mod reconnect;

#[cfg(target_os = "windows")]
mod windows_backend;

fn main() {
    #[cfg(target_os = "windows")]
    {
        if let Err(err) = windows_backend::run() {
            eprintln!("BtAudioBridge error: {err}");
            std::process::exit(1);
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let path = config::config_path();
        let cfg = config::Config::load_from(&path);
        println!("bt-audio-bridge is a Windows 10 (2004+) / Windows 11 tray utility.");
        println!("Config path: {}", path.display());
        println!(
            "Loaded defaults -> auto_connect={}, show_notifications={}",
            cfg.auto_connect, cfg.show_notifications
        );
        println!("See README.md for build instructions targeting Windows.");
    }
}
