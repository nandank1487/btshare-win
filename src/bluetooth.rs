//! Event-driven Bluetooth engine for Windows:
//! - `A2dpManager`: Media audio (Phone -> Laptop earphones/speakers) via `AudioPlaybackConnection`.
//! - `HfpManager`: Hands-Free calls & laptop mic via `PhoneLineTransportDevice` (requires MSIX
//!   package identity + restricted capability `phoneLineTransportManagement`).

use std::collections::HashMap;
use std::sync::{mpsc::Sender, Arc, Mutex};
use std::thread;

use windows::core::{HSTRING, Result};
#[cfg(feature = "hfp")]
use windows::core::PWSTR;
#[cfg(feature = "hfp")]
use windows::ApplicationModel::Calls::{
    PhoneLineTransportDevice, TransportDeviceAudioRoutingStatus,
};
#[cfg(feature = "hfp")]
use windows::Devices::Enumeration::DeviceAccessStatus;
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationUpdate, DeviceWatcher};
use windows::Foundation::TypedEventHandler;
use windows::Media::Audio::{
    AudioPlaybackConnection, AudioPlaybackConnectionOpenResultStatus, AudioPlaybackConnectionState,
};
#[cfg(feature = "hfp")]
use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
#[cfg(feature = "hfp")]
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;

use crate::core::ConnectionState;
#[cfg(feature = "hfp")]
use crate::core::HfpState;

/// Events emitted from background WinRT callbacks to the UI thread.
#[derive(Debug, Clone)]
pub enum BackendEvent {
    DeviceAdded {
        id: String,
        name: String,
    },
    DeviceRemoved {
        id: String,
    },
    StateChanged {
        id: String,
        state: ConnectionState,
    },
    #[cfg(feature = "hfp")]
    HfpDeviceAdded {
        id: String,
        name: String,
    },
    #[cfg(feature = "hfp")]
    HfpDeviceRemoved {
        id: String,
    },
    #[cfg(feature = "hfp")]
    HfpStatusChanged {
        id: String,
        state: HfpState,
        access_detail: String,
        registered: bool,
        routing_detail: String,
        last_message: String,
    },
}

/// Returns the MSIX package full name if running with package identity, or `None` if unpackaged.
#[cfg(feature = "hfp")]
pub fn current_package_full_name() -> Option<String> {
    unsafe {
        let mut len: u32 = 0;
        let first = GetCurrentPackageFullName(&mut len, None);
        if first == APPMODEL_ERROR_NO_PACKAGE || len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        let second = GetCurrentPackageFullName(&mut len, Some(PWSTR(buf.as_mut_ptr())));
        if second.is_err() {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

// ---------------------------------------------------------------------------
// A2DP Sink Manager (media audio: Phone -> Laptop speakers/earphones)
// ---------------------------------------------------------------------------

pub struct A2dpManager {
    watcher: DeviceWatcher,
    connections: Arc<Mutex<HashMap<String, AudioPlaybackConnection>>>,
    tx: Sender<BackendEvent>,
    on_event_notify: Arc<dyn Fn() + Send + Sync>,
}

impl A2dpManager {
    pub fn start(
        tx: Sender<BackendEvent>,
        on_event_notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let selector = AudioPlaybackConnection::GetDeviceSelector()?;
        let watcher = DeviceInformation::CreateWatcherAqsFilter(&selector)?;
        let connections: Arc<Mutex<HashMap<String, AudioPlaybackConnection>>> =
            Arc::new(Mutex::new(HashMap::new()));

        {
            let tx = tx.clone();
            let notify = on_event_notify.clone();
            watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
                move |_, info| {
                    if let Some(info) = info.as_ref() {
                        let id = info.Id()?.to_string_lossy();
                        let name = info.Name()?.to_string_lossy();
                        let _ = tx.send(BackendEvent::DeviceAdded { id, name });
                        notify();
                    }
                    Ok(())
                },
            ))?;
        }

        {
            let tx = tx.clone();
            let notify = on_event_notify.clone();
            let connections = connections.clone();
            watcher.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(
                move |_, update| {
                    if let Some(update) = update.as_ref() {
                        let id = update.Id()?.to_string_lossy();
                        if let Ok(mut map) = connections.lock() {
                            if let Some(conn) = map.remove(&id) {
                                let _ = conn.Close();
                            }
                        }
                        let _ = tx.send(BackendEvent::DeviceRemoved { id });
                        notify();
                    }
                    Ok(())
                },
            ))?;
        }

        watcher.Start()?;

        Ok(Self {
            watcher,
            connections,
            tx,
            on_event_notify,
        })
    }

    pub fn connect(&self, device_id: String) {
        let connections = self.connections.clone();
        let tx = self.tx.clone();
        let notify = self.on_event_notify.clone();

        let _ = tx.send(BackendEvent::StateChanged {
            id: device_id.clone(),
            state: ConnectionState::Connecting,
        });
        notify();

        thread::spawn(move || {
            let conn = {
                let mut map = match connections.lock() {
                    Ok(m) => m,
                    Err(_) => return,
                };
                if let Some(existing) = map.get(&device_id) {
                    existing.clone()
                } else {
                    match AudioPlaybackConnection::TryCreateFromId(&HSTRING::from(&device_id)) {
                        Ok(created) => {
                            let tx_state = tx.clone();
                            let notify_state = notify.clone();
                            let id_for_cb = device_id.clone();
                            let _ = created.StateChanged(
                                &TypedEventHandler::<AudioPlaybackConnection, _>::new(
                                    move |sender, _| {
                                        if let Some(sender) = sender.as_ref() {
                                            if let Ok(state) = sender.State() {
                                                let mapped = match state {
                                                    AudioPlaybackConnectionState::Opened => {
                                                        ConnectionState::Connected
                                                    }
                                                    AudioPlaybackConnectionState::Closed => {
                                                        ConnectionState::Disconnected
                                                    }
                                                    _ => ConnectionState::Disconnected,
                                                };
                                                let _ = tx_state.send(BackendEvent::StateChanged {
                                                    id: id_for_cb.clone(),
                                                    state: mapped,
                                                });
                                                notify_state();
                                            }
                                        }
                                        Ok(())
                                    },
                                ),
                            );
                            let _ = created.Start();
                            map.insert(device_id.clone(), created.clone());
                            created
                        }
                        Err(_) => {
                            let _ = tx.send(BackendEvent::StateChanged {
                                id: device_id,
                                state: ConnectionState::Error,
                            });
                            notify();
                            return;
                        }
                    }
                }
            };

            let result = conn.OpenAsync().and_then(|op| op.join());
            let new_state = match result {
                Ok(open_result) => match open_result.Status() {
                    Ok(AudioPlaybackConnectionOpenResultStatus::Success) => {
                        ConnectionState::Connected
                    }
                    _ => ConnectionState::Disconnected,
                },
                Err(_) => ConnectionState::Error,
            };

            let _ = tx.send(BackendEvent::StateChanged {
                id: device_id,
                state: new_state,
            });
            notify();
        });
    }

    pub fn disconnect(&self, device_id: &str) {
        if let Ok(mut map) = self.connections.lock() {
            if let Some(conn) = map.remove(device_id) {
                let _ = conn.Close();
            }
        }
        let _ = self.tx.send(BackendEvent::StateChanged {
            id: device_id.to_string(),
            state: ConnectionState::Disconnected,
        });
        (self.on_event_notify)();
    }

    pub fn close_all(&self) {
        if let Ok(mut map) = self.connections.lock() {
            for (_, conn) in map.drain() {
                let _ = conn.Close();
            }
        }
    }
}

impl Drop for A2dpManager {
    fn drop(&mut self) {
        let _ = self.watcher.Stop();
        self.close_all();
    }
}

// ---------------------------------------------------------------------------
// HFP Hands-Free Manager (experimental, behind `--features hfp`)
// ---------------------------------------------------------------------------

#[cfg(feature = "hfp")]
pub struct HfpManager {
    watcher: Option<DeviceWatcher>,
    tx: Sender<BackendEvent>,
    on_event_notify: Arc<dyn Fn() + Send + Sync>,
}

#[cfg(feature = "hfp")]
impl HfpManager {
    pub fn start(
        tx: Sender<BackendEvent>,
        on_event_notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let watcher = (|| -> Result<DeviceWatcher> {
            let selector = PhoneLineTransportDevice::GetDeviceSelector()?;
            let watcher = DeviceInformation::CreateWatcherAqsFilter(&selector)?;

            {
                let tx = tx.clone();
                let notify = on_event_notify.clone();
                watcher.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
                    move |_, info| {
                        if let Some(info) = info.as_ref() {
                            let id = info.Id()?.to_string_lossy();
                            let name = info.Name()?.to_string_lossy();
                            let _ = tx.send(BackendEvent::HfpDeviceAdded { id, name });
                            notify();
                        }
                        Ok(())
                    },
                ))?;
            }

            {
                let tx = tx.clone();
                let notify = on_event_notify.clone();
                watcher.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(
                    move |_, update| {
                        if let Some(update) = update.as_ref() {
                            let id = update.Id()?.to_string_lossy();
                            let _ = tx.send(BackendEvent::HfpDeviceRemoved { id });
                            notify();
                        }
                        Ok(())
                    },
                ))?;
            }

            watcher.Start()?;
            Ok(watcher)
        })()
        .ok();

        Self {
            watcher,
            tx,
            on_event_notify,
        }
    }

    /// Runs the full `PhoneLineTransportDevice` probe + register + connect pipeline on a worker
    /// thread and reports exact step-by-step diagnostics back to the UI.
    pub fn connect(&self, device_id: String) {
        let tx = self.tx.clone();
        let notify = self.on_event_notify.clone();

        let _ = tx.send(BackendEvent::HfpStatusChanged {
            id: device_id.clone(),
            state: HfpState::Connecting,
            access_detail: "Requesting access...".to_string(),
            registered: false,
            routing_detail: "Checking...".to_string(),
            last_message: "Calling RequestAccessAsync() -> RegisterApp() -> ConnectAsync()..."
                .to_string(),
        });
        notify();

        thread::spawn(move || {
            let emit = |state: HfpState,
                        access_detail: String,
                        registered: bool,
                        routing_detail: String,
                        last_message: String| {
                let _ = tx.send(BackendEvent::HfpStatusChanged {
                    id: device_id.clone(),
                    state,
                    access_detail,
                    registered,
                    routing_detail,
                    last_message,
                });
                notify();
            };

            let dev = match PhoneLineTransportDevice::FromId(&HSTRING::from(&device_id)) {
                Ok(d) => d,
                Err(e) => {
                    emit(
                        HfpState::Error,
                        "FromId failed".to_string(),
                        false,
                        "Unknown".to_string(),
                        format!("PhoneLineTransportDevice::FromId failed: {e}"),
                    );
                    return;
                }
            };

            let access = match dev.RequestAccessAsync().and_then(|op| op.join()) {
                Ok(status) => status,
                Err(e) => {
                    emit(
                        HfpState::Error,
                        "RequestAccessAsync error".to_string(),
                        false,
                        routing_label(&dev),
                        format!("RequestAccessAsync failed: {e}"),
                    );
                    return;
                }
            };

            let access_str = format_access_status(access);
            if access != DeviceAccessStatus::Allowed {
                let state = if current_package_full_name().is_none() {
                    HfpState::NeedsPackage
                } else {
                    HfpState::DeniedBySystem
                };
                emit(
                    state,
                    access_str.clone(),
                    false,
                    routing_label(&dev),
                    format!(
                        "Access returned {access_str}. Enable Developer Mode and run msix/install-msix.ps1 to grant phoneLineTransportManagement."
                    ),
                );
                return;
            }

            let reg_err = dev.RegisterApp().err();
            let is_reg = dev.IsRegistered().unwrap_or(false);

            // Even if IsRegistered() stays false on Windows 11 22H2+, still attempt
            // ConnectAsync() so we know for certain whether the transport itself connects.
            let connect_res = dev.ConnectAsync().and_then(|op| op.join());
            let routing = routing_label(&dev);

            match connect_res {
                Ok(true) => {
                    let tx_rt = tx.clone();
                    let notify_rt = notify.clone();
                    let id_rt = device_id.clone();
                    let access_rt = access_str.clone();
                    let _ = dev.AudioRoutingStatusChanged(&TypedEventHandler::<
                        PhoneLineTransportDevice,
                        _,
                    >::new(move |sender, _| {
                        if let Some(s) = sender.as_ref() {
                            let r = routing_label(s);
                            let _ = tx_rt.send(BackendEvent::HfpStatusChanged {
                                id: id_rt.clone(),
                                state: HfpState::Connected,
                                access_detail: access_rt.clone(),
                                registered: s.IsRegistered().unwrap_or(false),
                                routing_detail: r.clone(),
                                last_message: format!("HFP audio routing updated: {r}"),
                            });
                            notify_rt();
                        }
                        Ok(())
                    }));

                    emit(
                        HfpState::Connected,
                        access_str,
                        is_reg || dev.IsRegistered().unwrap_or(false),
                        routing,
                        "Hands-Free (calls & laptop mic) connected!".to_string(),
                    );
                }
                Ok(false) => {
                    let msg = if !is_reg {
                        match reg_err {
                            Some(e) => format!(
                                "RegisterApp() failed ({e}), IsRegistered()=false, ConnectAsync()=false."
                            ),
                            None => "RegisterApp()=Ok, IsRegistered()=false, ConnectAsync()=false (Windows 11 broker refused third-party HFP registration)."
                                .to_string(),
                        }
                    } else {
                        "Registered OK, but ConnectAsync() returned false. Check phone is in range and Hands-Free is enabled."
                            .to_string()
                    };
                    emit(
                        if is_reg {
                            HfpState::Error
                        } else {
                            HfpState::RegistrationBlocked
                        },
                        access_str,
                        is_reg,
                        routing,
                        msg,
                    );
                }
                Err(e) => {
                    emit(
                        if is_reg {
                            HfpState::Error
                        } else {
                            HfpState::RegistrationBlocked
                        },
                        access_str,
                        is_reg,
                        routing,
                        format!(
                            "IsRegistered()={is_reg}, ConnectAsync() failed: {e}"
                        ),
                    );
                }
            }
        });
    }

    pub fn disconnect(&self, device_id: &str) {
        let tx = self.tx.clone();
        let notify = self.on_event_notify.clone();
        let id = device_id.to_string();
        thread::spawn(move || {
            let mut msg = "Disconnected from Hands-Free.".to_string();
            let mut access = "Unknown".to_string();
            let mut routing = "Unknown".to_string();
            if let Ok(dev) = PhoneLineTransportDevice::FromId(&HSTRING::from(&id)) {
                access = dev
                    .RequestAccessAsync()
                    .and_then(|op| op.join())
                    .map(format_access_status)
                    .unwrap_or_else(|_| "Unknown".to_string());
                routing = routing_label(&dev);
                if dev.IsRegistered().unwrap_or(false) {
                    if let Err(e) = dev.UnregisterApp() {
                        msg = format!("UnregisterApp() failed: {e}");
                    }
                }
            }
            let _ = tx.send(BackendEvent::HfpStatusChanged {
                id,
                state: HfpState::Idle,
                access_detail: access,
                registered: false,
                routing_detail: routing,
                last_message: msg,
            });
            notify();
        });
    }
}

#[cfg(feature = "hfp")]
impl Drop for HfpManager {
    fn drop(&mut self) {
        if let Some(watcher) = &self.watcher {
            let _ = watcher.Stop();
        }
    }
}

#[cfg(feature = "hfp")]
fn format_access_status(status: DeviceAccessStatus) -> String {
    match status {
        DeviceAccessStatus::Allowed => "Allowed".to_string(),
        DeviceAccessStatus::DeniedBySystem => "DeniedBySystem".to_string(),
        DeviceAccessStatus::DeniedByUser => "DeniedByUser".to_string(),
        _ => "Unspecified".to_string(),
    }
}

#[cfg(feature = "hfp")]
fn routing_label(dev: &PhoneLineTransportDevice) -> String {
    match dev.AudioRoutingStatus() {
        Ok(TransportDeviceAudioRoutingStatus::CanRouteToLocalDevice) => {
            "CanRouteToLocalDevice".to_string()
        }
        Ok(TransportDeviceAudioRoutingStatus::CannotRouteToLocalDevice) => {
            "CannotRouteToLocalDevice".to_string()
        }
        Ok(_) => "Unknown".to_string(),
        Err(_) => "Unavailable".to_string(),
    }
}
