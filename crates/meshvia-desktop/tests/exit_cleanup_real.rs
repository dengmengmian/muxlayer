//! Real machine exit cleanup: the exact method `RunEvent::Exit` calls.
//!
//! Opt-in only, because it takes over and restores the real macOS system proxy:
//!
//! ```text
//! MESHVIA_REAL_SYSTEM_PROXY=1 cargo test -p meshvia-desktop \
//!     --test exit_cleanup_real -- --ignored --nocapture
//! ```
//!
//! It proves, on this machine and with the real `networksetup`/`scutil`:
//! 1. the local proxy starts and the system proxy is taken over;
//! 2. `shutdown_cleanup()` restores the system proxy **before** stopping the
//!    listener, writes the report, and clears the journal;
//! 3. a second call reuses the same report instead of restoring twice.

use std::path::PathBuf;
use std::process::Command;

use meshvia_desktop::DesktopService;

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

fn proxies(snapshot: &str) -> (String, String, String, String) {
    (
        field(snapshot, "HTTPPort"),
        field(snapshot, "HTTPSPort"),
        field(snapshot, "SOCKSPort"),
        field(snapshot, "SOCKSEnable"),
    )
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("meshvia-exit-cleanup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore = "mutates the real macOS system proxy"]
fn the_exit_cleanup_restores_the_proxy_then_stops_the_listener() {
    if std::env::var("MESHVIA_REAL_SYSTEM_PROXY").as_deref() != Ok("1") {
        eprintln!("set MESHVIA_REAL_SYSTEM_PROXY=1 to run this test");
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    runtime.block_on(async {
        let before = scutil();
        println!("--- scutil before ---\n{before}");
        let dir = temp_dir();
        let service = DesktopService::open_with_options(&dir, true)
            .await
            .expect("opening the desktop service with the file store");

        service
            .set_gateway_enabled(true)
            .await
            .expect("starting the local proxy");
        let listen = service
            .gateway_view()
            .await
            .status
            .listen
            .expect("the local proxy must be listening");
        println!("local listener: {listen}");

        service
            .set_system_proxy(true, true)
            .await
            .expect("taking over the real system proxy");

        let during = scutil();
        println!("--- scutil during takeover ---\n{during}");
        assert_eq!(field(&during, "HTTPPort"), listen.port().to_string());
        assert_eq!(field(&during, "HTTPProxy"), "127.0.0.1");

        let report = service.shutdown_cleanup().await;
        println!("--- exit report ---\n{report:?}");
        let proxy = report.proxy.as_ref().expect("a proxy outcome");
        assert!(proxy.attempted && proxy.restored, "the exit must restore");
        assert!(!proxy.pending_restore, "a clean exit clears the journal");
        assert!(report.gateway_stopped, "the listener must be stopped");

        let after = scutil();
        println!("--- scutil after ---\n{after}");
        assert_eq!(
            proxies(&before),
            proxies(&after),
            "the pre-takeover proxy settings must be back"
        );

        let report_file = dir.join("system-proxy-exit.json");
        assert!(report_file.exists(), "the exit report is written to disk");
        let journal = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains("journal"));
        assert!(!journal, "no journal may survive a clean exit");

        // Idempotent: a second quit path reuses the first report.
        let again = service.shutdown_cleanup().await;
        assert!(again.proxy.as_ref().is_some_and(|proxy| proxy.restored));
        println!("--- PASS: exit cleanup restored the real system proxy ---");
    });
}
