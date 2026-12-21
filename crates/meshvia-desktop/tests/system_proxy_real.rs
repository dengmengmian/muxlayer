//! Real macOS system proxy round trip.
//!
//! This test mutates the machine's system proxy, so it is `#[ignore]`d and only
//! runs when explicitly requested:
//!
//! ```text
//! MESHVIA_REAL_SYSTEM_PROXY=1 cargo test -p meshvia-desktop \
//!     --test system_proxy_real -- --ignored --nocapture
//! ```
//!
//! It exercises the production path with the real `networksetup` backend:
//! snapshot → forced takeover → verify → `shutdown()` → verify the snapshot is
//! back and the journal is gone. That is exactly what the application's exit
//! cleanup calls, so a pass here proves the restore transaction on the machine
//! rather than in a fake.

use std::path::PathBuf;
use std::process::Command;

use meshvia_desktop::SystemProxyManager;
use meshvia_gateway::snapshot::ProxyEndpoint;

fn scutil() -> String {
    let output = Command::new("scutil")
        .arg("--proxy")
        .output()
        .expect("running scutil");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn field(snapshot: &str, key: &str) -> String {
    snapshot
        .lines()
        .find_map(|line| line.trim().strip_prefix(key))
        .map(|value| value.trim().trim_start_matches(':').trim().to_owned())
        .unwrap_or_default()
}

fn proxy_view(snapshot: &str) -> (String, String, String, String, String, String) {
    (
        field(snapshot, "HTTPEnable"),
        field(snapshot, "HTTPProxy"),
        field(snapshot, "HTTPPort"),
        field(snapshot, "HTTPSPort"),
        field(snapshot, "SOCKSEnable"),
        field(snapshot, "SOCKSProxy"),
    )
}

fn temp_dir() -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("meshvia-real-system-proxy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore = "mutates the real macOS system proxy"]
fn a_real_takeover_is_restored_by_the_exit_path() {
    if std::env::var("MESHVIA_REAL_SYSTEM_PROXY").as_deref() != Ok("1") {
        eprintln!("set MESHVIA_REAL_SYSTEM_PROXY=1 to run this test");
        return;
    }

    let before = scutil();
    println!("--- scutil before ---\n{before}");

    let manager = SystemProxyManager::new(temp_dir());
    let status = manager.status(None);
    assert!(status.supported, "system proxy must be supported here");
    println!(
        "service={:?} state={:?} endpoints={:?}",
        status.service,
        status.state,
        status
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.enabled)
            .map(|endpoint| format!("{} {}:{}", endpoint.protocol, endpoint.host, endpoint.port))
            .collect::<Vec<_>>()
    );

    // A loopback port that is guaranteed free at the time of the test.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("reserving a loopback port");
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let target = ProxyEndpoint {
        host: "127.0.0.1".to_owned(),
        port,
    };

    // `force` is required when Clash or another app already owns the settings.
    manager
        .enable(&target, true)
        .expect("taking over the real system proxy");

    let during = scutil();
    println!("--- scutil during takeover ---\n{during}");
    assert_eq!(field(&during, "HTTPPort"), port.to_string());
    assert_eq!(field(&during, "HTTPSPort"), port.to_string());
    assert_eq!(field(&during, "HTTPProxy"), "127.0.0.1");
    assert_eq!(field(&during, "SOCKSEnable"), "1");
    assert!(manager.status(None).pending_restore, "a journal must exist");

    let outcome = manager.shutdown();
    println!("--- shutdown outcome ---\n{outcome:?}");
    assert!(outcome.attempted);
    assert!(outcome.restored, "the exit path must restore the proxy");
    assert!(
        !outcome.pending_restore,
        "a clean restore clears the journal"
    );

    let after = scutil();
    println!("--- scutil after ---\n{after}");
    assert_eq!(
        proxy_view(&before),
        proxy_view(&after),
        "the snapshot must be back byte-for-byte in the fields MeshVia writes"
    );
    assert!(!manager.status(None).pending_restore);
    println!("--- PASS: real takeover restored by the exit cleanup ---");
}
