//! Event-driven Bluetooth A2DP Sink engine built on WinRT `AudioPlaybackConnection`.
//!
//! Zero polling: `DeviceWatcher` notifies us only when paired audio source devices
//! appear, update, or disappear, and `StateChanged` reports link transitions immediately.

use std::collections::HashMap;
use std::sync::{mpsc::Sender, Arc, Mutex};
use std::thread;

use windows::core::{HSTRING, Result};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationUpdate, DeviceWatcher};
use windows::Foundation::TypedEventHandler;
use windows::Media::Audio::{
    AudioPlaybackConnection, AudioPlaybackConnectionOpenResultStatus, AudioPlaybackConnectionState,
};

use crate::core::ConnectionState;

/// Events emitted from background WinRT callbacks to the main tray UI thread.
#[derive(Debug, Clone)]
pub enum BackendEvent {
    DeviceAdded { id: String, name: String },
    DeviceRemoved { id: String },
    StateChanged { id: String, state: ConnectionState },
}

pub struct A2dpManager {
    watcher: DeviceWatcher,
    connections: Arc<Mutex<HashMap<String, AudioPlaybackConnection>>>,
    tx: Sender<BackendEvent>,
    on_event_notify: Arc<dyn Fn() + Send + Sync>,
}

impl A2dpManager {
    /// Creates and starts watching paired Bluetooth A2DP source devices (e.g., phones).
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

    /// Initiates an asynchronous A2DP Sink connection to the given device ID.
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

            // Safe to block here because we are on a dedicated worker thread, never the UI thread.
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

    /// Closes an active A2DP Sink connection for the given device ID.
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

    /// Closes all active connections cleanly on exit.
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
