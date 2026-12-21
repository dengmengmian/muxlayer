//! Terminal lifecycle/resource test (T7): 20 sequential open/close cycles.
//!
//! ```text
//! MESHVIA_SSH_TEST_HOST=... MESHVIA_SSH_TEST_USER=... MESHVIA_SSH_TEST_KEY=... \
//! cargo test -p meshvia-desktop --test terminal_lifecycle -- --ignored --nocapture
//! ```

use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use meshvia_connect::identity::DeviceId;
use meshvia_desktop::{SshManager, TerminalEvent};

fn config() -> Option<(IpAddr, String, PathBuf)> {
    let host = std::env::var("MESHVIA_SSH_TEST_HOST").ok()?;
    let user = std::env::var("MESHVIA_SSH_TEST_USER").ok()?;
    let key = std::env::var("MESHVIA_SSH_TEST_KEY").ok()?;
    Some((host.parse().ok()?, user, PathBuf::from(key)))
}

fn fd_count() -> usize {
    std::fs::read_dir("/dev/fd")
        .map(|entries| entries.count())
        .unwrap_or(0)
}

fn test_device() -> DeviceId {
    DeviceId::parse(&"5c".repeat(32)).expect("device id")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires MESHVIA_SSH_TEST_HOST / USER / KEY"]
async fn twenty_terminal_open_close_cycles_do_not_leak() {
    let Some((address, username, key_path)) = config() else {
        eprintln!("MESHVIA_SSH_TEST_HOST / USER / KEY are not set; skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!(
        "meshvia-terminal-lifecycle-{}-{}",
        std::process::id(),
        meshvia_connect::wire::now_ms()
    ));
    let manager = SshManager::new(&dir).expect("manager");
    let device = test_device();
    let fingerprint = match manager.inspect_host_key(device, address).await {
        Ok(inspection) => inspection.fingerprint,
        Err(error) => error
            .host_key
            .as_ref()
            .map(|prompt| prompt.fingerprint.clone())
            .unwrap_or_else(|| panic!("inspect host key: {error:?}")),
    };
    manager
        .trust_host_key(device, &fingerprint, false)
        .expect("trust host key");

    // Warm up one connection so TLS/runtime buffers do not count as a leak.
    {
        let session = manager
            .open_terminal_with_id(
                device,
                address,
                &username,
                &key_path,
                120,
                30,
                Some(format!("lifecycle-warmup-{}", std::process::id())),
            )
            .await
            .expect("warmup");
        let _ = manager.end_remote_session(&session.id).await;
        let _ = manager.close(&session.id);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let baseline = fd_count();

    for index in 0..20 {
        let id = format!("lifecycle-{index:02}-{}", std::process::id());
        let mut session = manager
            .open_terminal_with_id(
                device,
                address,
                &username,
                &key_path,
                120,
                30,
                Some(id.clone()),
            )
            .await
            .expect("open terminal");
        let marker = format!("LIFECYCLE_{index:02}");
        manager
            .write(&id, format!("echo {marker}\n").into_bytes())
            .expect("write");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut seen = false;
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, session.events.recv()).await {
                Ok(Some(TerminalEvent::Data { data, .. })) => {
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .unwrap_or_default();
                    if bytes
                        .windows(marker.len())
                        .any(|window| window == marker.as_bytes())
                    {
                        seen = true;
                        break;
                    }
                }
                Ok(Some(TerminalEvent::Closed { reason })) => {
                    panic!("cycle {index} closed early: {reason}")
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
        assert!(seen, "cycle {index} did not echo");
        let _ = manager.end_remote_session(&id).await;
        let _ = manager.close(&id);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = fd_count();
    println!("MESHVIA_LIFECYCLE_PASS cycles=20 baseline_fds={baseline} after_fds={after}");
    assert!(
        after <= baseline + 4,
        "file descriptors grew from {baseline} to {after}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
