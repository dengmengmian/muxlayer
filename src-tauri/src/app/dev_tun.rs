//! Development-only local TUN session simulator.
//!
//! This module intentionally does nothing in release builds. When a debug
//! build is launched with `MUXLAYER_DEV_TUN_SIM=1`, the Tauri host skips the
//! Apple-signed Packet Tunnel extension activation and instead opens the same
//! authenticated local bridge session a real extension would use:
//!
//! authenticated hello -> `tun_session` -> session ack -> hold framed stream
//!
//! It never installs routes, never touches system DNS or system extensions and
//! never pretends to be a production network takeover. It exists so the
//! control plane, bridge, mode ownership and UI can be exercised locally
//! without a Developer ID provisioning profile. Production builds ignore the
//! environment variable.
//!
//! Release builds compile only the fail-closed stubs at the bottom of this
//! file: the simulator implementation and the local-bridge code-signature
//! downgrade are excluded with `#[cfg(all(debug_assertions, unix))]` at compile time,
//! not merely disabled by a runtime check.

#[cfg(all(debug_assertions, unix))]
use std::sync::{Mutex, OnceLock};

#[cfg(all(debug_assertions, unix))]
use serde_json::{json, Value};
#[cfg(all(debug_assertions, unix))]
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(all(debug_assertions, unix))]
use tokio::net::UnixStream;
#[cfg(all(debug_assertions, unix))]
use tokio::sync::oneshot;
#[cfg(all(debug_assertions, unix))]
use tokio::time::{timeout, Duration};

#[cfg(all(debug_assertions, unix))]
struct Active {
    cancel: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

#[cfg(all(debug_assertions, unix))]
fn slot() -> &'static Mutex<Option<Active>> {
    static SLOT: OnceLock<Mutex<Option<Active>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[cfg(all(debug_assertions, unix))]
fn flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| matches!(value.trim(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

/// True only in debug builds explicitly opted into the local simulator.
#[cfg(all(debug_assertions, unix))]
pub fn enabled() -> bool {
    flag("MUXLAYER_DEV_TUN_SIM")
}

/// Whether the local bridge should drop its code-signature peer requirement
/// for same-UID development clients. Never true in release builds.
#[cfg(all(debug_assertions, unix))]
pub fn local_bridge_auth_enabled() -> bool {
    flag("MUXLAYER_DEV_TUN_SIM") || flag("MUXLAYER_DEV_LOCAL_BRIDGE_AUTH")
}

#[cfg(all(debug_assertions, unix))]
pub fn status() -> Value {
    if !enabled() {
        return json!({
            "ok": false,
            "error": "dev_sim_disabled",
            "provider": "packet_tunnel",
            "simulated": false,
            "embedded": false,
            "host_entitlement": false,
            "system_extension_install_entitlement": false,
            "activation_state": "disabled",
            "configured": false,
            "enabled": false,
            "connection_state": "unconfigured",
        });
    }
    let connected = slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .is_some_and(|active| !active.task.is_finished());
    json!({
        "ok": true,
        "provider": "packet_tunnel",
        "simulated": true,
        "embedded": true,
        "host_entitlement": true,
        "system_extension_install_entitlement": true,
        "activation_state": "dev_simulated",
        "configured": connected,
        "enabled": connected,
        "connection_state": if connected { "connected" } else { "disconnected" },
    })
}

#[cfg(all(debug_assertions, unix))]
#[allow(dead_code)]
pub async fn activate() -> Value {
    if !enabled() {
        return json!({"ok": false, "error": "dev_sim_disabled"});
    }
    json!({
        "ok": true,
        "state": "dev_simulated",
        "reboot_required": false,
        "simulated": true,
    })
}

#[cfg(all(debug_assertions, unix))]
async fn read_json_line(stream: &mut UnixStream) -> Result<Value, String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        stream
            .read_exact(&mut byte)
            .await
            .map_err(|error| format!("bridge_read_failed: {error}"))?;
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > 64 * 1024 {
            return Err("bridge_line_too_long".to_owned());
        }
    }
    serde_json::from_slice(&line).map_err(|error| format!("bridge_invalid_json: {error}"))
}

#[cfg(all(debug_assertions, unix))]
async fn write_json_line(stream: &mut UnixStream, value: &Value) -> Result<(), String> {
    let mut bytes =
        serde_json::to_vec(value).map_err(|error| format!("bridge_encode_failed: {error}"))?;
    bytes.push(b'\n');
    stream
        .write_all(&bytes)
        .await
        .map_err(|error| format!("bridge_write_failed: {error}"))
}

#[cfg(all(debug_assertions, unix))]
async fn connect_session(socket_path: &str, token: &str) -> Result<UnixStream, String> {
    let mut stream = UnixStream::connect(socket_path)
        .await
        .map_err(|error| format!("bridge_socket_unavailable: {error}"))?;
    write_json_line(
        &mut stream,
        &json!({
            "version": 1,
            "token": token,
            "client": "muxlayer-dev-tun-sim",
        }),
    )
    .await?;
    let auth = read_json_line(&mut stream).await?;
    if auth.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "bridge_auth_failed: {}",
            auth.get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ));
    }
    if auth.get("gateway_available").and_then(Value::as_bool) != Some(true) {
        return Err("bridge_gateway_unavailable".to_owned());
    }
    write_json_line(&mut stream, &json!({"op": "tun_session"})).await?;
    let ack = read_json_line(&mut stream).await?;
    if ack.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "tun_session_rejected: {}",
            ack.get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        ));
    }
    Ok(stream)
}

#[cfg(all(debug_assertions, unix))]
async fn stop_existing() {
    let active = slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    let Some(mut active) = active else {
        return;
    };
    if let Some(cancel) = active.cancel.take() {
        let _ = cancel.send(());
    }
    if timeout(Duration::from_secs(2), &mut active.task)
        .await
        .is_err()
    {
        active.task.abort();
    }
}

#[cfg(all(debug_assertions, unix))]
pub async fn start(options: &Value) -> Value {
    if !enabled() {
        return json!({"ok": false, "error": "dev_sim_disabled"});
    }
    let Some(socket_path) = options.get("socketPath").and_then(Value::as_str) else {
        return json!({"ok": false, "state": "start_failed", "error": "invalid_start_options"});
    };
    let Some(token) = options.get("token").and_then(Value::as_str) else {
        return json!({"ok": false, "state": "start_failed", "error": "invalid_start_options"});
    };
    stop_existing().await;
    let mut stream =
        match timeout(Duration::from_secs(5), connect_session(socket_path, token)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => {
                return json!({
                    "ok": false,
                    "state": "start_failed",
                    "error": error,
                    "simulated": true,
                })
            }
            Err(_) => {
                return json!({
                    "ok": false,
                    "state": "start_failed",
                    "error": "bridge_handshake_timeout",
                    "simulated": true,
                })
            }
        };
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut buffer = [0u8; 4096];
        loop {
            tokio::select! {
                _ = &mut cancel_rx => break,
                result = stream.read(&mut buffer) => {
                    match result {
                        Ok(0) | Err(_) => break,
                        // The bridge never sends JSON after the session ack;
                        // consume raw packet frames until shutdown or EOF.
                        Ok(_) => {}
                    }
                }
            }
        }
    });
    *slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Active {
        cancel: Some(cancel_tx),
        task,
    });
    json!({
        "ok": true,
        "state": "starting",
        "connection_state": "connected",
        "simulated": true,
    })
}

#[cfg(all(debug_assertions, unix))]
pub async fn stop() -> Value {
    if !enabled() {
        return json!({"ok": false, "error": "dev_sim_disabled"});
    }
    stop_existing().await;
    json!({
        "ok": true,
        "state": "stopping",
        "connection_state": "disconnected",
        "simulated": true,
    })
}

#[cfg(all(test, debug_assertions, unix))]
mod tests {
    use super::*;
    use serial_test::serial;
    use tokio::net::UnixListener;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial(env)]
    async fn simulator_completes_authenticated_tun_session_and_stops() {
        let socket = std::env::temp_dir().join(format!(
            "muxlayer-dev-tun-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let server_socket = socket.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let hello = read_json_line(&mut stream).await.unwrap();
            assert_eq!(hello["version"], 1);
            assert_eq!(hello["token"], "dev-token");
            assert_eq!(hello["client"], "muxlayer-dev-tun-sim");
            write_json_line(
                &mut stream,
                &json!({"ok": true, "protocol_version": 1, "gateway_available": true}),
            )
            .await
            .unwrap();
            let session = read_json_line(&mut stream).await.unwrap();
            assert_eq!(session["op"], "tun_session");
            write_json_line(&mut stream, &json!({"ok": true}))
                .await
                .unwrap();
            // Keep the socket open so the session stays connected until stop.
            let mut buffer = [0u8; 64];
            let _ = stream.read(&mut buffer).await;
        });

        std::env::set_var("MUXLAYER_DEV_TUN_SIM", "1");
        assert!(enabled());
        assert!(local_bridge_auth_enabled());
        let started = start(&json!({
            "socketPath": socket.to_string_lossy(),
            "token": "dev-token",
        }))
        .await;
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(started["simulated"], true);
        let status = self::status();
        assert_eq!(status["simulated"], true);
        assert_eq!(status["connection_state"], "connected");
        assert_eq!(status["system_extension_install_entitlement"], true);
        let stopped = stop().await;
        assert_eq!(stopped["ok"], true);
        assert_eq!(stopped["connection_state"], "disconnected");
        assert_eq!(self::status()["connection_state"], "disconnected");
        server.await.unwrap();
        std::env::remove_var("MUXLAYER_DEV_TUN_SIM");
        let _ = std::fs::remove_file(&server_socket);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial(env)]
    async fn simulator_reports_disconnected_when_bridge_drops_and_cleans_up() {
        let socket = std::env::temp_dir().join(format!(
            "muxlayer-dev-tun-drop-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let server_socket = socket.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _hello = read_json_line(&mut stream).await.unwrap();
            write_json_line(
                &mut stream,
                &json!({"ok": true, "protocol_version": 1, "gateway_available": true}),
            )
            .await
            .unwrap();
            let _session = read_json_line(&mut stream).await.unwrap();
            write_json_line(&mut stream, &json!({"ok": true}))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await;
            // Abruptly drop the bridge connection like a crashed gateway.
            drop(stream);
        });

        std::env::set_var("MUXLAYER_DEV_TUN_SIM", "1");
        let started = start(&json!({
            "socketPath": socket.to_string_lossy(),
            "token": "dev-token",
        }))
        .await;
        assert_eq!(started["ok"], true, "{started}");
        server.await.unwrap();
        let mut disconnected = false;
        for _ in 0..50 {
            let status = self::status();
            if status["connection_state"] == "disconnected" {
                disconnected = true;
                assert_eq!(status["configured"], false);
                assert_eq!(status["enabled"], false);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            disconnected,
            "dropped bridge must clear the simulator session"
        );
        let stopped = stop().await;
        assert_eq!(stopped["ok"], true);
        assert_eq!(stopped["connection_state"], "disconnected");
        assert_eq!(self::status()["connection_state"], "disconnected");
        std::env::remove_var("MUXLAYER_DEV_TUN_SIM");
        let _ = std::fs::remove_file(&server_socket);
    }
}

#[cfg(not(all(debug_assertions, unix)))]
#[allow(dead_code)]
mod release {
    use serde_json::{json, Value};

    fn disabled_status() -> Value {
        json!({
            "ok": false,
            "error": "dev_sim_disabled",
            "provider": "packet_tunnel",
            "simulated": false,
            "embedded": false,
            "host_entitlement": false,
            "system_extension_install_entitlement": false,
            "activation_state": "disabled",
            "configured": false,
            "enabled": false,
            "connection_state": "unconfigured",
        })
    }

    pub fn enabled() -> bool {
        false
    }

    pub fn local_bridge_auth_enabled() -> bool {
        false
    }

    pub fn status() -> Value {
        disabled_status()
    }

    pub async fn activate() -> Value {
        json!({"ok": false, "error": "dev_sim_disabled"})
    }

    pub async fn start(_options: &Value) -> Value {
        json!({"ok": false, "error": "dev_sim_disabled", "simulated": false})
    }

    pub async fn stop() -> Value {
        json!({"ok": false, "error": "dev_sim_disabled", "simulated": false})
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serial_test::serial;

        #[test]
        #[serial(env)]
        fn release_build_ignores_dev_env_flags_and_never_lowers_bridge_auth() {
            std::env::set_var("MUXLAYER_DEV_TUN_SIM", "1");
            std::env::set_var("MUXLAYER_DEV_LOCAL_BRIDGE_AUTH", "1");
            assert!(!enabled(), "release build must ignore MUXLAYER_DEV_TUN_SIM");
            assert!(
                !local_bridge_auth_enabled(),
                "release build must never drop the bridge signature requirement"
            );
            let status = status();
            assert_eq!(status["ok"], false);
            assert_eq!(status["error"], "dev_sim_disabled");
            assert_eq!(status["simulated"], false);
            std::env::remove_var("MUXLAYER_DEV_TUN_SIM");
            std::env::remove_var("MUXLAYER_DEV_LOCAL_BRIDGE_AUTH");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        #[serial(env)]
        async fn release_build_rejects_simulator_activate_start_and_stop() {
            std::env::set_var("MUXLAYER_DEV_TUN_SIM", "1");
            std::env::set_var("MUXLAYER_DEV_LOCAL_BRIDGE_AUTH", "1");
            assert_eq!(activate().await["ok"], false);
            let started = start(&json!({"socketPath": "/tmp/never", "token": "dev"})).await;
            assert_eq!(started["ok"], false);
            assert_eq!(started["error"], "dev_sim_disabled");
            assert_eq!(stop().await["ok"], false);
            std::env::remove_var("MUXLAYER_DEV_TUN_SIM");
            std::env::remove_var("MUXLAYER_DEV_LOCAL_BRIDGE_AUTH");
        }
    }
}

#[cfg(not(all(debug_assertions, unix)))]
#[allow(unused_imports)]
pub use release::*;
