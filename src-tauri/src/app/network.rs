//! Network Center service ownership for the desktop shell.
//!
//! The service is created once during setup and shared by the network
//! commands. A startup failure is surfaced to the UI instead of being
//! swallowed; the existing AI gateways keep running regardless.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use muxlayer_network::config::{AppPolicyMode, Profile};
use muxlayer_network::service::NetworkService;
use muxlayer_network::transparent::TransparentBridgeOptions;

use crate::errors::AppError;

pub struct NetworkManager {
    pub(crate) diagnosis: tokio::sync::Mutex<Option<(String, tokio::sync::oneshot::Sender<()>)>>,
    pub(crate) lifecycle: tokio::sync::Mutex<()>,
    service: Mutex<Option<Arc<NetworkService>>>,
    open_error: Mutex<Option<String>>,
    pending_deeplink: Mutex<Option<String>>,
}

impl NetworkManager {
    pub fn open(dir: PathBuf) -> Self {
        match NetworkService::open(&dir) {
            Ok(service) => {
                configure_transparent_bridge(&service);
                Self {
                    lifecycle: tokio::sync::Mutex::new(()),
                    diagnosis: Default::default(),
                    service: Mutex::new(Some(service)),
                    open_error: Mutex::new(None),
                    pending_deeplink: Mutex::new(None),
                }
            }
            Err(error) => Self {
                lifecycle: tokio::sync::Mutex::new(()),
                diagnosis: Default::default(),
                service: Mutex::new(None),
                open_error: Mutex::new(Some(format!("{}: {}", error.code, error.message))),
                pending_deeplink: Mutex::new(None),
            },
        }
    }

    /// Store a `muxlayer://install-config` URL received from the OS. The
    /// frontend consumes it through `network_take_pending_deeplink`, so cold
    /// starts (event before the webview is listening) are not lost.
    #[cfg(target_os = "macos")]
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

    /// Build the placement policy snapshot pushed to the system extension.
    /// It only contains stable identity keys and coarse classes; the extension
    /// uses it to fail closed for explicitly proxied/blocked apps when the
    /// gateway IPC is unavailable. The authoritative policy stays in Rust.
    pub fn policy_snapshot(profile: &Profile) -> serde_json::Value {
        let mut managed = Vec::new();
        let mut blocked = Vec::new();
        for policy in profile.app_policies.iter().filter(|policy| policy.enabled) {
            let key = &policy.identity_key;
            match policy.mode {
                AppPolicyMode::Block => blocked.push(key.clone()),
                AppPolicyMode::Direct => {}
                AppPolicyMode::Default
                | AppPolicyMode::Smart
                | AppPolicyMode::Fixed
                | AppPolicyMode::Custom => managed.push(key.clone()),
            }
        }
        serde_json::json!({
            "revision": profile.revision,
            "managed": managed,
            "blocked": blocked,
            "dns_intercept": profile.inbound.transparent_enabled,
            "strict_proxy": !profile.runtime.fallback_direct
                && profile.runtime.mode != muxlayer_network::config::RuntimeMode::Direct,
        })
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

/// Derive the extension bundle identifier and peer code-signature requirement
/// from the running host bundle and configure the transparent bridge before it
/// can start. Without a bundle (development binary) the default identifier is
/// used with the same fail-closed requirement.
pub fn configure_transparent_bridge(service: &NetworkService) {
    let host_bundle = host_bundle_identifier();
    let extension_id = format!("{host_bundle}.transparent");
    let team = std::env::var("MUXLAYER_APPLE_TEAM_ID")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "2X563CM9Y5".to_owned());
    let requirement = format!(
        "identifier \"{extension_id}\" and anchor apple generic and certificate leaf[subject.OU] = \"{team}\""
    );
    #[cfg(debug_assertions)]
    let peer_requirement = if crate::app::dev_tun::local_bridge_auth_enabled() {
        // Debug-only local development: allow the same-UID local bridge
        // client (the dev TUN session simulator / local packet probe) without
        // an Apple-signed extension. Compiled out of release builds, which
        // always require the Developer ID signature requirement above.
        eprintln!(
            "[dev-auth] local bridge peer signature requirement disabled (debug build, flag enabled)"
        );
        None
    } else {
        Some(requirement)
    };
    #[cfg(not(debug_assertions))]
    let peer_requirement = Some(requirement);
    service.set_transparent_bridge_options(TransparentBridgeOptions {
        peer_requirement,
        tun_bypass_interface: None,
    });
}

fn host_bundle_identifier() -> String {
    if let Ok(exe) = std::env::current_exe() {
        let executable = exe.to_string_lossy().into_owned();
        if let Some(bundle) = muxlayer_network::apps::app_bundle_path(&executable) {
            let plist = bundle.join("Contents/Info.plist");
            if let Some(identifier) =
                muxlayer_network::apps::read_plist_string(&plist, "CFBundleIdentifier")
            {
                if !identifier.trim().is_empty() {
                    return identifier;
                }
            }
        }
    }
    std::env::var("MUXLAYER_HOST_BUNDLE_ID")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "com.mengmian.agentgate".to_owned())
}
