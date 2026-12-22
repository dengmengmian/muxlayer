//! Network Center service ownership for the desktop shell.
//!
//! The service is created once during setup and shared by the network
//! commands. A startup failure is surfaced to the UI instead of being
//! swallowed; the existing AI gateways keep running regardless.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use muxlayer_network::service::NetworkService;

use crate::errors::AppError;

pub struct NetworkManager {
    service: Mutex<Option<Arc<NetworkService>>>,
    open_error: Mutex<Option<String>>,
    pending_deeplink: Mutex<Option<String>>,
}

impl NetworkManager {
    pub fn open(dir: PathBuf) -> Self {
        match NetworkService::open(&dir) {
            Ok(service) => Self {
                service: Mutex::new(Some(service)),
                open_error: Mutex::new(None),
                pending_deeplink: Mutex::new(None),
            },
            Err(error) => Self {
                service: Mutex::new(None),
                open_error: Mutex::new(Some(format!("{}: {}", error.code, error.message))),
                pending_deeplink: Mutex::new(None),
            },
        }
    }

    /// Store a `muxlayer://install-config` URL received from the OS. The
    /// frontend consumes it through `network_take_pending_deeplink`, so cold
    /// starts (event before the webview is listening) are not lost.
    pub fn queue_deeplink(&self, raw: String) {
        if raw.len() > 4096 {
            return;
        }
        *self
            .pending_deeplink
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(raw);
    }

    pub fn take_deeplink(&self) -> Option<String> {
        self.pending_deeplink
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub fn service(&self) -> Result<Arc<NetworkService>, AppError> {
        if let Some(service) = self
            .service
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return Ok(service);
        }
        let message = self
            .open_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .unwrap_or_else(|| "网络服务未初始化".to_owned());
        Err(AppError::new("NETWORK_SERVICE_UNAVAILABLE", message))
    }
}
