//! Cross-gateway AI correlation hooks.
//!
//! Model Gateway (AI request routing) and Network Gateway (network routing)
//! stay separate. This module is the narrow bridge: Model Gateway reports the
//! trusted request identity (request id, UA-derived client, selected provider)
//! and Network Center correlates it with connections carried by the dedicated
//! AI egress ingress using target host + time window + connection records.

use std::sync::{Mutex, OnceLock, Weak};

/// Hooks implemented by the network service; installed weakly so tests and
/// service restarts release the previous instance cleanly.
pub trait AiHooks: Send + Sync {
    fn ai_started(&self, request_id: &str, client: &str, route: &str);
    fn ai_selection(
        &self,
        request_id: &str,
        provider_id: &str,
        provider_name: &str,
        provider_hosts: &[String],
    );
    fn ai_model(&self, request_id: &str, model: &str);
    fn ai_finished(&self, request_id: &str);
}

static HOOKS: OnceLock<Mutex<Option<Weak<dyn AiHooks>>>> = OnceLock::new();

fn hooks_cell() -> &'static Mutex<Option<Weak<dyn AiHooks>>> {
    HOOKS.get_or_init(|| Mutex::new(None))
}

pub fn install_hooks(hooks: Weak<dyn AiHooks>) {
    *hooks_cell().lock().unwrap_or_else(|p| p.into_inner()) = Some(hooks);
}

fn with_hooks(f: impl FnOnce(&dyn AiHooks)) {
    let weak = hooks_cell()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if let Some(weak) = weak {
        if let Some(hooks) = weak.upgrade() {
            f(hooks.as_ref());
        }
    }
}

pub fn request_started(request_id: &str, client: &str, route: &str) {
    with_hooks(|hooks| hooks.ai_started(request_id, client, route));
}

pub fn request_selection(
    request_id: &str,
    provider_id: &str,
    provider_name: &str,
    provider_hosts: &[String],
) {
    with_hooks(|hooks| hooks.ai_selection(request_id, provider_id, provider_name, provider_hosts));
}

pub fn request_model(request_id: &str, model: &str) {
    with_hooks(|hooks| hooks.ai_model(request_id, model));
}

pub fn request_finished(request_id: &str) {
    with_hooks(|hooks| hooks.ai_finished(request_id));
}

static PROXY_SHIM: OnceLock<Mutex<Option<String>>> = OnceLock::new();

pub fn set_proxy_shim_url(url: Option<String>) {
    *PROXY_SHIM
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = url;
}

/// The local shim URL Model Gateway should use as its upstream HTTP proxy.
/// `None` when the Network Center is not running (for example CLI/headless).
pub fn proxy_shim_url() -> Option<String> {
    PROXY_SHIM
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}
