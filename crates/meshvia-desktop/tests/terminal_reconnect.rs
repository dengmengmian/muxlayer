//! Deterministic transport-loss test for SSH auto-reconnect and remote PTY
//! reattachment.
//!
//! A local TCP proxy fronts the real remote sshd. Aborting the proxy's active
//! connection drops the SSH transport exactly as a network path failure does,
//! while the remote `screen` session keeps the PTY and its child processes
//! alive. The test then requires:
//!
//! - a typed `reconnecting` event followed by `restored { persistent: true }`;
//! - the same remote shell PID before and after the loss;
//! - the background job started before the loss still alive;
//! - a monotonically increasing counter written by that job.
//!
//! ```text
//! MESHVIA_SSH_TEST_HOST=10.x.y.z MESHVIA_SSH_TEST_USER=... MESHVIA_SSH_TEST_KEY=... \
//! cargo test -p meshvia-desktop --test terminal_reconnect -- --ignored --nocapture
//! ```

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use meshvia_connect::identity::DeviceId;
use meshvia_desktop::{SshManager, TerminalEvent};
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

fn config() -> Option<(IpAddr, String, PathBuf)> {
    let host = std::env::var("MESHVIA_SSH_TEST_HOST").ok()?;
    let user = std::env::var("MESHVIA_SSH_TEST_USER").ok()?;
    let key = std::env::var("MESHVIA_SSH_TEST_KEY").ok()?;
    Some((host.parse().ok()?, user, PathBuf::from(key)))
}

fn test_device() -> DeviceId {
    DeviceId::parse(&"5d".repeat(32)).expect("device id")
}

struct Proxy {
    addr: SocketAddr,
    accept: JoinHandle<()>,
    active: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Proxy {
    async fn start(target: SocketAddr) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("proxy listener");
        let addr = listener.local_addr().expect("proxy address");
        let active: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
        let accept_active = active.clone();
        let accept = tokio::spawn(async move {
            loop {
                let Ok((mut client, _)) = listener.accept().await else {
                    break;
                };
                let slot = accept_active.clone();
                let handle = tokio::spawn(async move {
                    let Ok(mut upstream) = TcpStream::connect(target).await else {
                        return;
                    };
                    let _ = copy_bidirectional(&mut client, &mut upstream).await;
                });
                if let Ok(mut tasks) = slot.lock() {
                    tasks.push(handle);
                };
            }
        });
        Self {
            addr,
            accept,
            active,
        }
    }

    /// Drops every live TCP connection while keeping the listener available
    /// for the reconnect attempt.
    fn abort_active(&self) {
        if let Ok(mut tasks) = self.active.lock() {
            for task in tasks.drain(..) {
                task.abort();
            }
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.accept.abort();
        self.abort_active();
    }
}

struct Tail {
    buffer: Vec<u8>,
    events: Vec<TerminalEvent>,
    failure: Option<String>,
    notify: Arc<Notify>,
}

impl Tail {
    fn push(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
        const KEEP: usize = 512 * 1024;
        if self.buffer.len() > KEEP {
            let drain = self.buffer.len() - KEEP;
            self.buffer.drain(..drain);
        }
        self.notify.notify_waiters();
    }

    fn contains(&self, marker: &str) -> bool {
        self.buffer
            .windows(marker.len())
            .any(|window| window == marker.as_bytes())
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.buffer).into_owned()
    }
}

async fn reader(mut events: UnboundedReceiver<TerminalEvent>, tail: Arc<Mutex<Tail>>) {
    while let Some(event) = events.recv().await {
        let mut state = tail.lock().unwrap();
        match &event {
            TerminalEvent::Data { data, .. } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap_or_default();
                state.push(&bytes);
            }
            TerminalEvent::Heartbeat { .. }
            | TerminalEvent::Ready { .. }
            | TerminalEvent::Restored { .. }
            | TerminalEvent::InputDropped { .. }
            | TerminalEvent::InputUncertain { .. } => {}
            TerminalEvent::Reconnecting { .. } => {}
            TerminalEvent::Exit { code } => {
                state.failure = Some(format!("remote exited ({code})"));
                state.notify.notify_waiters();
                return;
            }
            TerminalEvent::Closed { reason } => {
                state.failure = Some(format!("terminal closed: {reason}"));
                state.notify.notify_waiters();
                return;
            }
            TerminalEvent::Error { message } => {
                state.failure = Some(message.clone());
                state.notify.notify_waiters();
                return;
            }
        }
        state.events.push(event);
        state.notify.notify_waiters();
    }
}

async fn wait_marker(tail: &Arc<Mutex<Tail>>, marker: &str, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    loop {
        {
            let state = tail.lock().unwrap();
            if let Some(failure) = state.failure.as_ref() {
                panic!("terminal session failed: {failure}");
            }
            if state.contains(marker) {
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

async fn wait_event(
    tail: &Arc<Mutex<Tail>>,
    predicate: impl Fn(&TerminalEvent) -> bool,
    budget: Duration,
) -> bool {
    let deadline = Instant::now() + budget;
    loop {
        {
            let state = tail.lock().unwrap();
            if state.events.iter().any(&predicate) {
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

fn marker_value(text: &str, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    text.lines()
        .find_map(|line| line.trim().strip_prefix(&prefix).map(str::to_owned))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires MESHVIA_SSH_TEST_HOST / USER / KEY"]
async fn transport_loss_reattaches_the_same_remote_pty() {
    let Some((address, username, key_path)) = config() else {
        eprintln!("MESHVIA_SSH_TEST_HOST / USER / KEY are not set; skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!(
        "meshvia-terminal-reconnect-{}-{}",
        std::process::id(),
        meshvia_connect::wire::now_ms()
    ));
    let target = SocketAddr::new(address, 22);
    let proxy = Proxy::start(target).await;
    let manager = SshManager::with_port(&dir, proxy.addr.port()).expect("manager");
    let device = test_device();
    let local = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let fingerprint = match manager.inspect_host_key(device, local).await {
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

    let id = format!(
        "reconnect-{}-{}",
        std::process::id(),
        meshvia_connect::wire::now_ms()
    );
    let session = manager
        .open_terminal_with_id(
            device,
            local,
            &username,
            &key_path,
            120,
            30,
            Some(id.clone()),
        )
        .await
        .expect("open terminal");
    let tail = Arc::new(Mutex::new(Tail {
        buffer: Vec::new(),
        events: Vec::new(),
        failure: None,
        notify: Arc::new(Notify::new()),
    }));
    tokio::spawn(reader(session.events, tail.clone()));

    assert!(
        wait_event(
            &tail,
            |event| matches!(event, TerminalEvent::Ready { persistent: true }),
            Duration::from_secs(30)
        )
        .await,
        "the terminal did not report a persistent ready state; is screen available on the remote?"
    );

    let counter = format!("/tmp/meshvia-reconnect-counter-{id}");
    let setup = format!(
        "printf 'MESHVIA_SHELL_PID=%s\\n' $$\n\
         rm -f {counter}\n\
         ( i=0; while true; do i=$((i+1)); printf '%s\\n' \"$i\" > {counter}; sleep 1; done ) &\n\
         printf 'MESHVIA_JOB_PID=%s\\n' $!\n\
         printf 'MESHVIA_SETUP_DONE\\n'\n"
    );
    manager.write(&id, setup.into_bytes()).expect("write setup");
    assert!(
        wait_marker(&tail, "MESHVIA_SETUP_DONE", Duration::from_secs(20)).await,
        "setup command did not complete"
    );
    tokio::time::sleep(Duration::from_secs(2)).await;

    let before = tail.lock().unwrap().text();
    let shell_pid = marker_value(&before, "MESHVIA_SHELL_PID").expect("shell pid");
    let job_pid = marker_value(&before, "MESHVIA_JOB_PID").expect("job pid");

    // Drop the transport under the live SSH session.
    proxy.abort_active();
    assert!(
        wait_event(
            &tail,
            |event| matches!(event, TerminalEvent::Reconnecting { .. }),
            Duration::from_secs(30)
        )
        .await,
        "the terminal did not report the transport loss"
    );
    assert!(
        wait_event(
            &tail,
            |event| matches!(
                event,
                TerminalEvent::Restored {
                    persistent: true,
                    ..
                }
            ),
            Duration::from_secs(90)
        )
        .await,
        "the terminal did not restore the persistent remote session"
    );

    tokio::time::sleep(Duration::from_secs(2)).await;
    let verify = format!(
        "printf 'MESHVIA_SHELL_PID_AFTER=%s\\n' $$\n\
         if kill -0 {job_pid} 2>/dev/null; then printf 'MESHVIA_JOB_ALIVE=yes\\n'; else printf 'MESHVIA_JOB_ALIVE=no\\n'; fi\n\
         printf 'MESHVIA_COUNTER='; cat {counter}\n\
         printf 'MESHVIA_VERIFY_DONE\\n'\n"
    );
    manager
        .write(&id, verify.into_bytes())
        .expect("write verification");
    assert!(
        wait_marker(&tail, "MESHVIA_VERIFY_DONE", Duration::from_secs(30)).await,
        "verification command did not complete after reattachment"
    );

    let after = tail.lock().unwrap().text();
    let shell_pid_after = marker_value(&after, "MESHVIA_SHELL_PID_AFTER").expect("shell pid after");
    let job_alive = marker_value(&after, "MESHVIA_JOB_ALIVE").expect("job alive");
    let counter_after: u64 = marker_value(&after, "MESHVIA_COUNTER")
        .expect("counter")
        .trim()
        .parse()
        .expect("counter value");
    let reconnects = tail
        .lock()
        .unwrap()
        .events
        .iter()
        .filter(|event| {
            matches!(
                event,
                TerminalEvent::Restored {
                    persistent: true,
                    ..
                }
            )
        })
        .count();

    assert_eq!(
        shell_pid, shell_pid_after,
        "the reattached shell is a different process; this was a new shell, not the original PTY"
    );
    assert_eq!(
        job_alive, "yes",
        "the background job did not survive the loss"
    );
    assert!(
        counter_after > 2,
        "the background job counter did not advance after the loss (value {counter_after})"
    );
    assert!(reconnects >= 1, "no persistent restore event");

    println!(
        "MESHVIA_RECONNECT_PASS shell_pid={shell_pid} job_pid={job_pid} counter_after={counter_after} persistent_restores={reconnects}"
    );
    let _ = manager.write(&id, format!("rm -f {counter}\n").into_bytes());
    let _ = manager.end_remote_session(&id).await;
    let _ = manager.close(&id);
    let _ = std::fs::remove_dir_all(&dir);
}
