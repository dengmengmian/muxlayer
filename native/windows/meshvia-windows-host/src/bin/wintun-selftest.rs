#[cfg(windows)]
use meshvia_core::{InstanceConfig, MeshRuntime};
#[cfg(windows)]
use meshvia_platform::NetworkHost;
#[cfg(windows)]
use meshvia_types::{
    DeviceId, ErrorCode, InstanceId, IpFamily, MeshError, NetworkId, RuntimeEventKind,
};
use std::process::ExitCode;
#[cfg(windows)]
use std::sync::Arc;
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
fn build_config() -> Result<InstanceConfig, MeshError> {
    let mut config = InstanceConfig::new(
        InstanceId::new("windows-selftest").map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidInstanceId, error.to_string())
        })?,
        NetworkId::from_hex("a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1").map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidNetworkId, error.to_string())
        })?,
        Some(DeviceId::from_bytes([0x5a; 32])),
        "MeshVia Windows Selftest",
    );
    config.addresses = vec![
        meshvia_platform::TunAddress {
            address: "10.88.0.1".parse().expect("static IPv4"),
            prefix_len: 24,
        },
        meshvia_platform::TunAddress {
            address: "fd88::1".parse().expect("static IPv6"),
            prefix_len: 64,
        },
    ];
    config.routes = vec![
        meshvia_platform::Route {
            destination: "10.88.0.0".parse().expect("static IPv4 route"),
            prefix_len: 24,
        },
        meshvia_platform::Route {
            destination: "fd88::".parse().expect("static IPv6 route"),
            prefix_len: 64,
        },
    ];
    config.mtu = 1420;
    config.packet_queue_capacity = 256;
    config.start_timeout = Duration::from_secs(20);
    config.stop_timeout = Duration::from_secs(10);
    config.selftest_timeout = Duration::from_secs(8);
    config.validate()?;
    Ok(config)
}

#[cfg(windows)]
async fn run() -> Result<bool, MeshError> {
    use meshvia_windows_host::WintunHost;

    let dll = std::env::var("MESHVIA_WINTUN_DLL").unwrap_or_else(|_| "<default>".to_owned());
    println!("wintun_dll={dll}");
    if !WintunHost::available() {
        return Err(MeshError::with_context(
            ErrorCode::NativeHostUnavailable,
            "wintun.dll could not be loaded; set MESHVIA_WINTUN_DLL",
        ));
    }
    let config = build_config()?;
    let runtime = Arc::new(MeshRuntime::new(config)?);
    let host: Arc<dyn NetworkHost> = Arc::new(WintunHost::new());
    let mut events = runtime.subscribe();
    let event_task = tokio::spawn(async move {
        let mut printed = 0u32;
        while let Ok(event) = events.recv().await {
            if let RuntimeEventKind::PacketObserved { evidence } = &event.kind {
                if printed < 8 {
                    printed += 1;
                    println!(
                        "packet_event={}",
                        serde_json::to_string(evidence).unwrap_or_default()
                    );
                }
            }
        }
    });
    let generation = runtime.start(host).await?;
    println!("runtime_generation={generation}");
    diagnose();
    let warmup = std::env::var("MESHVIA_SELFTEST_WARMUP_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if warmup > 0 {
        println!("selftest_warmup_ms={warmup}");
        tokio::time::sleep(Duration::from_millis(warmup)).await;
    }
    println!(
        "snapshot={}",
        serde_json::to_string(&runtime.snapshot()).unwrap_or_default()
    );

    let v4 = runtime.run_self_test(IpFamily::V4).await?;
    println!("ipv4={}", serde_json::to_string(&v4).unwrap_or_default());
    let v6 = runtime.run_self_test(IpFamily::V6).await?;
    println!("ipv6={}", serde_json::to_string(&v6).unwrap_or_default());
    diagnose_neighbors();
    println!(
        "post_selftest_snapshot={}",
        serde_json::to_string(&runtime.snapshot()).unwrap_or_default()
    );

    let stop = runtime.stop().await;
    event_task.abort();
    println!(
        "stop={}",
        match &stop {
            Ok(()) => "ok".to_owned(),
            Err(error) => serde_json::to_string(error).unwrap_or_default(),
        }
    );
    stop?;
    Ok(v4.passed && v6.passed)
}

#[cfg(windows)]
fn diagnose() {
    use std::process::Command;
    let netsh = r"C:\Windows\System32\netsh.exe";
    let commands: &[&[&str]] = &[
        &["interface", "show", "interface"],
        &["interface", "ipv4", "show", "interfaces"],
        &["interface", "ipv6", "show", "interfaces"],
        &["interface", "ipv4", "show", "addresses"],
        &["interface", "ipv6", "show", "addresses"],
        &["interface", "ipv4", "show", "route"],
        &["advfirewall", "show", "currentprofile"],
    ];
    for args in commands {
        match Command::new(netsh).args(*args).output() {
            Ok(output) => {
                println!(
                    "diag `{}` status={} stdout={} stderr={}",
                    args.join(" "),
                    output.status,
                    String::from_utf8_lossy(&output.stdout).trim(),
                    String::from_utf8_lossy(&output.stderr).trim()
                );
            }
            Err(error) => println!("diag `{}` failed: {error}", args.join(" ")),
        }
    }
}

/// After a failed selftest, the neighbor table shows whether Windows tried to
/// resolve the synthetic peer address and never completed the exchange.
#[cfg(windows)]
fn diagnose_neighbors() {
    use std::process::Command;
    let netsh = r"C:\Windows\System32\netsh.exe";
    for args in [
        ["interface", "ipv4", "show", "neighbors"],
        ["interface", "ipv6", "show", "neighbors"],
    ] {
        match Command::new(netsh).args(args).output() {
            Ok(output) => {
                println!(
                    "neighbors `{}` status={} stdout={} stderr={}",
                    args.join(" "),
                    output.status,
                    String::from_utf8_lossy(&output.stdout).trim(),
                    String::from_utf8_lossy(&output.stderr).trim()
                );
            }
            Err(error) => println!("neighbors `{}` failed: {error}", args.join(" ")),
        }
    }
}

#[cfg(windows)]
fn main() -> ExitCode {
    let result = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))
        .and_then(|runtime| runtime.block_on(run()));
    match result {
        Ok(true) => {
            println!("RESULT=PASS");
            ExitCode::SUCCESS
        }
        Ok(false) => {
            println!("RESULT=FAIL");
            ExitCode::FAILURE
        }
        Err(error) => {
            println!(
                "RESULT=ERROR error={}",
                serde_json::to_string(&error).unwrap_or_default()
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("meshvia-wintun-selftest only runs on Windows");
    ExitCode::from(2)
}
