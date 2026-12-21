//! Real-machine terminal regression.
//!
//! The historical blocker: russh buffers incoming channel messages for
//! `Channel::wait()`. A terminal that only used the client-handler callback
//! never drained that queue, so after roughly 100 output packets the SSH
//! session loop blocked — input stopped, no close event was emitted, and the
//! UI kept claiming "connected". This test drives the production
//! `SshManager` against a real host: it floods output, then requires 100
//! consecutive commands to be echoed back, and finally proves input still
//! works after the flood.
//!
//! It is ignored by default because it needs a reachable MeshVia SSH target.
//! Run it with:
//!
//! ```text
//! MESHVIA_SSH_TEST_HOST=10.x.y.z \
//! MESHVIA_SSH_TEST_USER=testuser \
//! MESHVIA_SSH_TEST_KEY="$HOME/Library/Application Support/MeshVia/desktop/ssh/id_ed25519_..." \
//! cargo test -p meshvia-desktop --test terminal_flow -- --ignored --nocapture
//! ```

use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use meshvia_connect::identity::DeviceId;
use meshvia_desktop::{SshManager, TerminalEvent};
use tokio::sync::mpsc::UnboundedReceiver;

fn config() -> Option<(IpAddr, String, PathBuf)> {
    let host = std::env::var("MESHVIA_SSH_TEST_HOST").ok()?;
    let user = std::env::var("MESHVIA_SSH_TEST_USER").ok()?;
    let key = std::env::var("MESHVIA_SSH_TEST_KEY").ok()?;
    Some((host.parse().ok()?, user, PathBuf::from(key)))
}

fn test_device() -> DeviceId {
    // A deterministic label is enough: known_hosts is scoped by this id.
    DeviceId::parse(&"5a".repeat(32)).expect("device id")
}

async fn wait_for(
    events: &mut UnboundedReceiver<TerminalEvent>,
    transcript: &mut Vec<u8>,
    marker: &str,
    budget: Duration,
) -> bool {
    let marker = marker.as_bytes().to_vec();
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if transcript
            .windows(marker.len())
            .any(|window| window == marker.as_slice())
        {
            return true;
        }
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(TerminalEvent::Data { data, .. })) => {
                transcript.extend_from_slice(
                    &base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .expect("base64"),
                );
            }
            Ok(Some(
                TerminalEvent::Heartbeat { .. }
                | TerminalEvent::Ready { .. }
                | TerminalEvent::Reconnecting { .. }
                | TerminalEvent::Restored { .. }
                | TerminalEvent::InputDropped { .. }
                | TerminalEvent::InputUncertain { .. },
            )) => {}
            Ok(Some(TerminalEvent::Closed { reason })) => {
                panic!("terminal closed before {marker:?}: {reason}")
            }
            Ok(Some(TerminalEvent::Error { message })) => {
                panic!("terminal error before {marker:?}: {message}")
            }
            Ok(Some(TerminalEvent::Exit { code })) => {
                panic!("remote exited before {marker:?}: {code}")
            }
            Ok(None) => panic!("terminal event stream ended before {marker:?}"),
            Err(_) => return false,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires MESHVIA_SSH_TEST_HOST / USER / KEY"]
async fn terminal_survives_output_flood_and_100_commands() {
    let Some((address, username, key_path)) = config() else {
        eprintln!("MESHVIA_SSH_TEST_HOST / USER / KEY are not set; skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!(
        "meshvia-terminal-flow-{}-{}",
        std::process::id(),
        meshvia_connect::wire::now_ms()
    ));
    let manager = SshManager::new(&dir).expect("manager");
    let device = test_device();
    let fingerprint = match manager.inspect_host_key(device, address).await {
        Ok(inspection) => inspection.fingerprint,
        // A first contact is reported as UnknownHostKey together with the
        // observed fingerprint; the test performs the same one-time trust the
        // setup UI asks the user to confirm.
        Err(error) => error
            .host_key
            .as_ref()
            .map(|prompt| prompt.fingerprint.clone())
            .unwrap_or_else(|| panic!("inspect host key: {error:?}")),
    };
    manager
        .trust_host_key(device, &fingerprint, false)
        .expect("trust host key");

    let session = manager
        .open_terminal_with_id(
            device,
            address,
            &username,
            &key_path,
            120,
            30,
            Some("flowtest".to_owned()),
        )
        .await
        .expect("open terminal");
    let id = session.id.clone();
    let mut events = session.events;

    let ready = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = events.recv().await {
            if matches!(event, TerminalEvent::Ready { .. }) {
                return true;
            }
        }
        false
    })
    .await
    .expect("ready timeout");
    assert!(ready, "the session never reported ready");

    let mut transcript = Vec::<u8>::new();

    // 1. Output flood: this is what filled russh's bounded channel before.
    manager
        .write(&id, b"seq 1 200000\n".to_vec())
        .expect("write flood");
    assert!(
        wait_for(
            &mut events,
            &mut transcript,
            "200000",
            Duration::from_secs(60)
        )
        .await,
        "the flood output never completed"
    );

    // 2. One hundred consecutive commands, each with a unique marker.
    for index in 0..100 {
        let marker = format!("MESHVIA_FLOW_{index:03}");
        manager
            .write(&id, format!("echo {marker}\n").into_bytes())
            .expect("write command");
        assert!(
            wait_for(
                &mut events,
                &mut transcript,
                &marker,
                Duration::from_secs(10)
            )
            .await,
            "command {index} ({marker}) was never echoed; terminal input is stuck"
        );
    }

    // 3. Input must still work after all of the above.
    manager
        .write(&id, b"echo MESHVIA_FLOW_LAST\n".to_vec())
        .expect("write last");
    assert!(
        wait_for(
            &mut events,
            &mut transcript,
            "MESHVIA_FLOW_LAST",
            Duration::from_secs(10)
        )
        .await,
        "input stopped working after the command burst"
    );

    let _ = manager.end_remote_session(&id).await;
    let _ = manager.close(&id);
    let _ = std::fs::remove_dir_all(&dir);
}
