//! Long-running real-machine terminal stability test (T5).
//!
//! Runs one GUI-equivalent SSH terminal session through the production
//! `SshManager` for `MESHVIA_STABILITY_MINUTES` minutes (default 60). It keeps
//! real interaction going instead of idling: a unique command every 30 s, an
//! output flood every 5 minutes, and a full Vim edit/save/exit every 10
//! minutes. Any missed echo, closed channel, or timeout fails the test.
//!
//! ```text
//! MESHVIA_SSH_TEST_HOST=10.x.y.z MESHVIA_SSH_TEST_USER=... MESHVIA_SSH_TEST_KEY=... \
//! MESHVIA_STABILITY_MINUTES=60 \
//! cargo test -p meshvia-desktop --test terminal_stability -- --ignored --nocapture
//! ```

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use meshvia_connect::identity::DeviceId;
use meshvia_desktop::{SshManager, TerminalEvent};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::Notify;

fn config() -> Option<(IpAddr, String, PathBuf)> {
    let host = std::env::var("MESHVIA_SSH_TEST_HOST").ok()?;
    let user = std::env::var("MESHVIA_SSH_TEST_USER").ok()?;
    let key = std::env::var("MESHVIA_SSH_TEST_KEY").ok()?;
    Some((host.parse().ok()?, user, PathBuf::from(key)))
}

struct Tail {
    buffer: Vec<u8>,
    bytes: u64,
    heartbeats: u64,
    reconnects: u64,
    restores: u64,
    dropped_input: u64,
    uncertain_input: u64,
    last_reconnect_attempt: u32,
    last_restored_persistent: bool,
    failure: Option<String>,
    notify: Arc<Notify>,
}

impl Tail {
    fn push(&mut self, data: &[u8]) {
        self.bytes += data.len() as u64;
        self.buffer.extend_from_slice(data);
        const KEEP: usize = 256 * 1024;
        if self.buffer.len() > KEEP {
            let drain = self.buffer.len() - KEEP;
            self.buffer.drain(..drain);
        }
        self.notify.notify_waiters();
    }

    fn contains(&self, marker: &[u8]) -> bool {
        self.buffer
            .windows(marker.len())
            .any(|window| window == marker)
    }
}

async fn wait_marker(tail: &Arc<Mutex<Tail>>, marker: &str, budget: Duration) -> bool {
    let marker = marker.as_bytes().to_vec();
    let deadline = Instant::now() + budget;
    loop {
        {
            let state = tail.lock().unwrap();
            if let Some(failure) = state.failure.as_ref() {
                panic!("terminal session failed: {failure}");
            }
            if state.contains(&marker) {
                return true;
            }
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let notified = tail.lock().unwrap().notify.clone().notified_owned();
        let _ = tokio::time::timeout(deadline - now, notified).await;
    }
}

async fn reader(
    mut events: UnboundedReceiver<TerminalEvent>,
    tail: Arc<Mutex<Tail>>,
    manager: Arc<SshManager>,
    id: String,
) {
    while let Some(event) = events.recv().await {
        let mut state = tail.lock().unwrap();
        match event {
            TerminalEvent::Data { data, .. } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap_or_default();
                state.push(&bytes);
                // Acknowledge parsed output so the production 4 MiB credit
                // window does not pause the reader during the long run.
                let _ = manager.ack(&id, bytes.len(), "parsed");
            }
            TerminalEvent::Heartbeat { .. } => {
                state.heartbeats += 1;
                state.notify.notify_waiters();
            }
            TerminalEvent::Ready { .. } => {}
            TerminalEvent::Reconnecting { attempt, .. } => {
                state.reconnects = state.reconnects.saturating_add(1);
                state.last_reconnect_attempt = attempt;
                state.notify.notify_waiters();
            }
            TerminalEvent::Restored {
                attempt,
                persistent,
            } => {
                state.restores = state.restores.saturating_add(1);
                state.last_restored_persistent = persistent;
                state.last_reconnect_attempt = attempt;
                state.notify.notify_waiters();
            }
            TerminalEvent::InputDropped { bytes } => {
                state.dropped_input = state.dropped_input.saturating_add(bytes);
            }
            TerminalEvent::InputUncertain { bytes } => {
                state.uncertain_input = state.uncertain_input.saturating_add(bytes);
            }
            TerminalEvent::Exit { code } => {
                state.failure = Some(format!("remote exited ({code})"));
                state.notify.notify_waiters();
                return;
            }
            TerminalEvent::Closed { reason } => {
                state.failure = Some(format!("channel closed: {reason}"));
                state.notify.notify_waiters();
                return;
            }
            TerminalEvent::Error { message } => {
                state.failure = Some(message);
                state.notify.notify_waiters();
                return;
            }
        }
    }
    let mut state = tail.lock().unwrap();
    state.failure = Some("event stream ended".to_owned());
    state.notify.notify_waiters();
}

fn test_device() -> DeviceId {
    DeviceId::parse(&"5b".repeat(32)).expect("device id")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires MESHVIA_SSH_TEST_HOST / USER / KEY"]
async fn terminal_stays_interactive_for_the_requested_duration() {
    let Some((address, username, key_path)) = config() else {
        eprintln!("MESHVIA_SSH_TEST_HOST / USER / KEY are not set; skipping");
        return;
    };
    let minutes: u64 = std::env::var("MESHVIA_STABILITY_MINUTES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(60);
    let dir = std::env::temp_dir().join(format!(
        "meshvia-terminal-stability-{}-{}",
        std::process::id(),
        meshvia_connect::wire::now_ms()
    ));
    let manager = Arc::new(SshManager::new(&dir).expect("manager"));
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

    let session = manager
        .open_terminal_with_id(
            device,
            address,
            &username,
            &key_path,
            120,
            30,
            Some(format!(
                "stability-{}-{}",
                std::process::id(),
                meshvia_connect::wire::now_ms()
            )),
        )
        .await
        .expect("open terminal");
    let id = session.id.clone();
    let tail = Arc::new(Mutex::new(Tail {
        buffer: Vec::new(),
        bytes: 0,
        heartbeats: 0,
        reconnects: 0,
        restores: 0,
        dropped_input: 0,
        uncertain_input: 0,
        last_reconnect_attempt: 0,
        last_restored_persistent: false,
        failure: None,
        notify: Arc::new(Notify::new()),
    }));
    let reader_tail = tail.clone();
    let reader_manager = manager.clone();
    let reader_id = id.clone();
    tokio::spawn(reader(
        session.events,
        reader_tail,
        reader_manager,
        reader_id,
    ));

    assert!(
        wait_marker(&tail, "Last login", Duration::from_secs(20)).await,
        "no initial prompt"
    );
    let started = Instant::now();
    let deadline = started + Duration::from_secs(minutes * 60);
    let mut iteration = 0u64;
    let mut floods = 0u64;
    let mut vims = 0u64;
    while Instant::now() < deadline {
        iteration += 1;
        let marker = format!("MESHVIA_STABLE_{iteration:04}");
        manager
            .write(&id, format!("echo {marker}\n").into_bytes())
            .expect("write command");
        assert!(
            wait_marker(&tail, &marker, Duration::from_secs(10)).await,
            "iteration {iteration} was not echoed; elapsed {:?}",
            started.elapsed()
        );

        if iteration % 10 == 0 {
            floods += 1;
            manager
                .write(&id, b"seq 1 100000\n".to_vec())
                .expect("write flood");
            assert!(
                wait_marker(&tail, "100000", Duration::from_secs(30)).await,
                "flood {floods} did not complete"
            );
        }
        let vim_every: u64 = std::env::var("MESHVIA_STABILITY_VIM_EVERY")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(20);
        if iteration % vim_every == 0 {
            vims += 1;
            let marker = format!("VIM_DONE_{vims}");
            manager
                .write(
                    &id,
                    format!(
                        "vim -c 'normal iMESHVIA_STABILITY' -c 'wq' /tmp/meshvia-stability-vim.txt; echo {marker}\n"
                    )
                    .into_bytes(),
                )
                .expect("write vim");
            assert!(
                wait_marker(&tail, &marker, Duration::from_secs(20)).await,
                "vim cycle {vims} did not return to the shell"
            );
        }
        if Instant::now() < deadline {
            let remaining = deadline - Instant::now();
            tokio::time::sleep(remaining.min(Duration::from_secs(30))).await;
        }
    }

    let (bytes, heartbeats, reconnects, restores, dropped_input, uncertain_input) = {
        let state = tail.lock().unwrap();
        (
            state.bytes,
            state.heartbeats,
            state.reconnects,
            state.restores,
            state.dropped_input,
            state.uncertain_input,
        )
    };
    println!(
        "MESHVIA_STABILITY_PASS minutes={minutes} iterations={iteration} floods={floods} vims={vims} bytes={bytes} heartbeats={heartbeats} reconnects={reconnects} restores={restores} dropped_input={dropped_input} uncertain_input={uncertain_input}"
    );
    let _ = manager.end_remote_session(&id).await;
    let _ = manager.close(&id);
    let _ = std::fs::remove_dir_all(&dir);
}
