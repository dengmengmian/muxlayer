//! Rust bridge to the macOS host Objective-C module that owns
//! `OSSystemExtensionRequest` and `NETransparentProxyManager`.
//!
//! All calls are asynchronous and reply exactly once with a JSON object. On
//! non-macOS targets they report `platform_unsupported` without side effects.

use serde_json::{json, Value};
#[cfg(target_os = "macos")]
use std::time::Duration;

#[cfg(target_os = "macos")]
type HostCallback = extern "C" fn(*mut std::os::raw::c_void, *const std::os::raw::c_char);

#[cfg(target_os = "macos")]
struct ReplyState {
    sender: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<Value>>>,
}

#[cfg(target_os = "macos")]
extern "C" fn reply_trampoline(
    context: *mut std::os::raw::c_void,
    json_pointer: *const std::os::raw::c_char,
) {
    if context.is_null() {
        return;
    }
    // The C module guarantees a single reply per call; taking ownership here
    // frees the box exactly once.
    let state = unsafe { Box::from_raw(context as *mut ReplyState) };
    let text = if json_pointer.is_null() {
        "{}".to_owned()
    } else {
        unsafe { std::ffi::CStr::from_ptr(json_pointer) }
            .to_string_lossy()
            .into_owned()
    };
    let value = serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({"ok": false, "error": "host_invalid_reply"}));
    let sender = state
        .sender
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(sender) = sender {
        let _ = sender.send(value);
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::ffi::CString;
    use std::os::raw::{c_char, c_void};

    extern "C" {
        fn mux_transparent_host_status(
            extension_id: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_transparent_host_activate(
            extension_id: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_transparent_host_deactivate(
            extension_id: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_transparent_host_start(
            extension_id: *const c_char,
            options_json: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_transparent_host_stop(
            extension_id: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_transparent_host_remove(
            extension_id: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_transparent_host_stop_cached(extension_id: *const c_char);
        fn mux_transparent_host_send_message(
            extension_id: *const c_char,
            message_json: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_tun_host_status(
            extension_id: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_tun_host_activate(
            extension_id: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_tun_host_start(
            extension_id: *const c_char,
            options_json: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
        fn mux_tun_host_stop_with_callback(
            extension_id: *const c_char,
            callback: HostCallback,
            context: *mut c_void,
        );
    }

    async fn await_reply<F>(launch: F) -> Value
    where
        F: FnOnce(HostCallback, *mut c_void),
    {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let state = Box::into_raw(Box::new(ReplyState {
            sender: std::sync::Mutex::new(Some(sender)),
        }));
        launch(reply_trampoline, state as *mut c_void);
        match tokio::time::timeout(Duration::from_secs(30), receiver).await {
            Ok(Ok(value)) => value,
            Ok(Err(_)) => json!({"ok": false, "error": "host_channel_closed"}),
            // The callback may still arrive; the small box is intentionally
            // not reclaimed after a timeout to avoid a use-after-free.
            Err(_) => json!({"ok": false, "error": "host_timeout"}),
        }
    }

    fn c_string(value: &str) -> CString {
        CString::new(value).unwrap_or_else(|_| CString::new("").expect("empty C string"))
    }

    pub async fn status(extension_id: &str) -> Value {
        let extension_id = c_string(extension_id);
        await_reply(|callback, context| unsafe {
            mux_transparent_host_status(extension_id.as_ptr(), callback, context)
        })
        .await
    }

    pub async fn activate(extension_id: &str) -> Value {
        let extension_id = c_string(extension_id);
        await_reply(|callback, context| unsafe {
            mux_transparent_host_activate(extension_id.as_ptr(), callback, context)
        })
        .await
    }

    pub async fn deactivate(extension_id: &str) -> Value {
        let extension_id = c_string(extension_id);
        await_reply(|callback, context| unsafe {
            mux_transparent_host_deactivate(extension_id.as_ptr(), callback, context)
        })
        .await
    }

    pub async fn start(extension_id: &str, options: &Value) -> Value {
        let extension_id = c_string(extension_id);
        let options = c_string(&options.to_string());
        await_reply(|callback, context| unsafe {
            mux_transparent_host_start(extension_id.as_ptr(), options.as_ptr(), callback, context)
        })
        .await
    }

    pub async fn stop(extension_id: &str) -> Value {
        let extension_id = c_string(extension_id);
        await_reply(|callback, context| unsafe {
            mux_transparent_host_stop(extension_id.as_ptr(), callback, context)
        })
        .await
    }

    /// Best-effort synchronous stop for process exit paths where no async
    /// main-loop reply can be awaited. Safe when no tunnel exists.
    pub fn stop_cached(extension_id: &str) {
        let extension_id = c_string(extension_id);
        unsafe { mux_transparent_host_stop_cached(extension_id.as_ptr()) }
    }

    pub async fn remove(extension_id: &str) -> Value {
        let extension_id = c_string(extension_id);
        await_reply(|callback, context| unsafe {
            mux_transparent_host_remove(extension_id.as_ptr(), callback, context)
        })
        .await
    }

    pub async fn send_message(extension_id: &str, message: &Value) -> Value {
        let extension_id = c_string(extension_id);
        let message = c_string(&message.to_string());
        await_reply(|callback, context| unsafe {
            mux_transparent_host_send_message(
                extension_id.as_ptr(),
                message.as_ptr(),
                callback,
                context,
            )
        })
        .await
    }

    pub async fn tun_status(extension_id: &str) -> Value {
        let extension_id = c_string(extension_id);
        await_reply(|callback, context| unsafe {
            mux_tun_host_status(extension_id.as_ptr(), callback, context)
        })
        .await
    }

    pub async fn tun_activate(extension_id: &str) -> Value {
        let extension_id = c_string(extension_id);
        await_reply(|callback, context| unsafe {
            mux_tun_host_activate(extension_id.as_ptr(), callback, context)
        })
        .await
    }

    pub async fn tun_start(extension_id: &str, options: &Value) -> Value {
        let extension_id = c_string(extension_id);
        let options = c_string(&options.to_string());
        await_reply(|callback, context| unsafe {
            mux_tun_host_start(extension_id.as_ptr(), options.as_ptr(), callback, context)
        })
        .await
    }

    pub async fn tun_stop(extension_id: &str) -> Value {
        let extension_id = c_string(extension_id);
        await_reply(|callback, context| unsafe {
            mux_tun_host_stop_with_callback(extension_id.as_ptr(), callback, context)
        })
        .await
    }

}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;

    fn unsupported_status() -> Value {
        json!({
            "ok": false,
            "error": "platform_unsupported",
            "embedded": false,
            "host_entitlement": false,
            "activation_state": "unsupported_platform",
            "configured": false,
            "enabled": false,
            "connection_state": "unsupported_platform",
        })
    }

    pub async fn status(_extension_id: &str) -> Value {
        unsupported_status()
    }

    pub async fn activate(_extension_id: &str) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

    pub async fn deactivate(_extension_id: &str) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

    pub async fn start(_extension_id: &str, _options: &Value) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

    pub async fn stop(_extension_id: &str) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

    pub fn stop_cached(_extension_id: &str) {}

    pub async fn remove(_extension_id: &str) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

    pub async fn send_message(_extension_id: &str, _message: &Value) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

    fn tun_unsupported_status() -> Value {
        json!({
            "ok": false,
            "error": "platform_unsupported",
            "provider": "packet_tunnel",
            "embedded": false,
            "host_entitlement": false,
            "activation_state": "unsupported_platform",
            "configured": false,
            "enabled": false,
            "connection_state": "unsupported_platform",
        })
    }

    pub async fn tun_status(_extension_id: &str) -> Value {
        tun_unsupported_status()
    }

    pub async fn tun_activate(_extension_id: &str) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

    pub async fn tun_start(_extension_id: &str, _options: &Value) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

    pub async fn tun_stop(_extension_id: &str) -> Value {
        json!({"ok": false, "error": "platform_unsupported"})
    }

}

pub use imp::{
    activate, deactivate, remove, send_message, start, status, stop, stop_cached, tun_activate,
    tun_start, tun_status, tun_stop,
};
