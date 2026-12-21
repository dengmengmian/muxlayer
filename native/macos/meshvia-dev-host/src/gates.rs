//! One-shot real UTUN gate: start, self-test, stop, recover, verify cleanup.

use crate::Args;
use meshvia_core::{InstanceConfig, MeshRuntime};
use meshvia_macos_utun::{
    default_ranges, interface_addresses, interface_exists, invoking_identity, MacSystemConfig,
    SystemConfig, UtunHost,
};
use meshvia_platform::{NetworkHost, Route, TunAddress};
use meshvia_types::{ErrorCode, InstanceId, IpFamily, MeshError, NetworkId, RuntimeEventKind};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const DEV_NETWORK_HEX: &str = "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3";

#[derive(Default)]
struct Checks {
    v4: bool,
    v6: bool,
    routes: bool,
    stop: bool,
    cleanup: bool,
    restart: bool,
    second_stop: bool,
    repeated_stop: bool,
}

impl Checks {
    fn failed(&self) -> Vec<&'static str> {
        let mut failed = Vec::new();
        if !self.v4 {
            failed.push("ipv4_selftest");
        }
        if !self.v6 {
            failed.push("ipv6_selftest");
        }
        if !self.routes {
            failed.push("route_probe");
        }
        if !self.stop {
            failed.push("stop");
        }
        if !self.cleanup {
            failed.push("cleanup");
        }
        if !self.restart {
            failed.push("restart");
        }
        if !self.second_stop {
            failed.push("second_stop");
        }
        if !self.repeated_stop {
            failed.push("repeated_stop");
        }
        failed
    }
}

pub async fn run(args: Args) -> Result<(), MeshError> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(MeshError::with_context(
            ErrorCode::PermissionDenied,
            "the UTUN development backend requires root; run with sudo",
        ));
    }
    let identity = invoking_identity()?;
    let state_path = identity.state_path();
    println!("backend=utun");
    println!("invoking_uid={}", identity.uid);
    println!("state={}", state_path.display());
    if args.fail_after_address {
        return run_failure_injection(&identity, &state_path).await;
    }
    let config = instance_config()?;
    let runtime = Arc::new(MeshRuntime::new(config)?);
    let host = Arc::new(UtunHost::new(
        default_ranges(),
        state_path.clone(),
        (identity.uid, identity.gid),
    ));
    let mut events = runtime.subscribe();
    let event_task = tokio::spawn(async move {
        let mut printed = 0u32;
        while let Ok(event) = events.recv().await {
            match &event.kind {
                RuntimeEventKind::PacketObserved { evidence } if printed < 8 => {
                    printed += 1;
                    println!(
                        "packet_event={}",
                        serde_json::to_string(evidence).unwrap_or_default()
                    );
                }
                RuntimeEventKind::ErrorRaised { error } => {
                    println!(
                        "runtime_error={}",
                        serde_json::to_string(error).unwrap_or_default()
                    );
                }
                _ => {}
            }
        }
    });

    let mut checks = Checks::default();
    let generation = match runtime.start(host.clone() as Arc<dyn NetworkHost>).await {
        Ok(generation) => generation,
        Err(error) => {
            println!(
                "start_error={}",
                serde_json::to_string(&error).unwrap_or_default()
            );
            event_task.abort();
            return Err(error);
        }
    };
    let ifname = host.interface_name().ok_or_else(|| {
        MeshError::with_context(ErrorCode::TunOpenFailed, "host did not report a utun name")
    })?;
    println!("utun={ifname}");
    println!("generation={generation}");
    print_ifconfig(&ifname);
    checks.routes = print_route_checks(&ifname);
    print_ifconfig_list();
    println!(
        "snapshot={}",
        serde_json::to_string(&runtime.snapshot()).unwrap_or_default()
    );

    if args.crash_after_start {
        println!("crash_after_start=aborting");
        std::process::abort();
    }

    let mut captures: Vec<Capture> = Vec::new();
    if let Some(path) = args.capture.as_ref() {
        if let Some(capture) = Capture::start(&ifname, path) {
            captures.push(capture);
        }
        let pktap_path = path.with_extension("pktap.pcap");
        if let Some(capture) = Capture::start(&format!("pktap,{ifname}"), &pktap_path) {
            captures.push(capture);
        }
    }
    for capture in &mut captures {
        capture.wait_ready().await;
    }
    print_kernel_icmp("before");

    match runtime.run_self_test(IpFamily::V4).await {
        Ok(report) => {
            checks.v4 = report.passed;
            println!(
                "ipv4={}",
                serde_json::to_string(&report).unwrap_or_default()
            );
        }
        Err(error) => {
            println!(
                "ipv4_error={}",
                serde_json::to_string(&error).unwrap_or_default()
            );
        }
    }
    match runtime.run_self_test(IpFamily::V6).await {
        Ok(report) => {
            checks.v6 = report.passed;
            println!(
                "ipv6={}",
                serde_json::to_string(&report).unwrap_or_default()
            );
        }
        Err(error) => {
            println!(
                "ipv6_error={}",
                serde_json::to_string(&error).unwrap_or_default()
            );
        }
    }
    print_kernel_icmp("after");
    for capture in captures {
        capture.finish();
    }
    println!(
        "post_selftest_snapshot={}",
        serde_json::to_string(&runtime.snapshot()).unwrap_or_default()
    );

    match runtime.stop().await {
        Ok(()) => {
            checks.stop = true;
            println!("stop=ok");
        }
        Err(error) => {
            println!(
                "stop_error={}",
                serde_json::to_string(&error).unwrap_or_default()
            );
        }
    }
    checks.cleanup = check_cleanup(&ifname, &state_path);
    print_ifconfig_list();

    match runtime.start(host.clone() as Arc<dyn NetworkHost>).await {
        Ok(generation) => {
            checks.restart = true;
            let second = host
                .interface_name()
                .unwrap_or_else(|| "<unknown>".to_owned());
            println!("restart=ok generation={generation} utun={second}");
            match runtime.stop().await {
                Ok(()) => {
                    checks.second_stop = true;
                    println!("second_stop=ok");
                }
                Err(error) => {
                    println!(
                        "second_stop_error={}",
                        serde_json::to_string(&error).unwrap_or_default()
                    );
                }
            }
        }
        Err(error) => {
            println!(
                "restart_error={}",
                serde_json::to_string(&error).unwrap_or_default()
            );
        }
    }
    match runtime.stop().await {
        Ok(()) => {
            checks.repeated_stop = true;
            println!("repeated_stop=ok");
        }
        Err(error) => {
            println!(
                "repeated_stop_error={}",
                serde_json::to_string(&error).unwrap_or_default()
            );
        }
    }
    event_task.abort();

    let failed = checks.failed();
    if failed.is_empty() {
        println!("RESULT=PASS");
        Ok(())
    } else {
        println!("RESULT=FAIL failed={}", failed.join(","));
        Err(MeshError::with_context(
            ErrorCode::InternalError,
            format!("UTUN gate checks failed: {}", failed.join(",")),
        ))
    }
}

async fn run_failure_injection(
    identity: &meshvia_macos_utun::Identity,
    state_path: &Path,
) -> Result<(), MeshError> {
    let config = instance_config()?;
    let runtime = MeshRuntime::new(config)?;
    let host = Arc::new(
        UtunHost::new(
            default_ranges(),
            state_path.to_path_buf(),
            (identity.uid, identity.gid),
        )
        .with_failure_injection(true),
    );
    let error = match runtime.start(host.clone() as Arc<dyn NetworkHost>).await {
        Ok(_) => {
            println!("injected_failure=not_triggered");
            return Err(MeshError::with_context(
                ErrorCode::InternalError,
                "injected failure did not trigger",
            ));
        }
        Err(error) => error,
    };
    println!(
        "injected_error={}",
        serde_json::to_string(&error).unwrap_or_default()
    );
    let leaked = interface_addresses()?.into_iter().any(|(_, address)| {
        address == "10.213.77.1".parse::<std::net::IpAddr>().unwrap()
            || address == "fd7d:213:77::1".parse::<std::net::IpAddr>().unwrap()
    });
    let state_gone = !state_path.exists();
    println!("leaked_addresses={leaked}");
    println!("state_gone={state_gone}");
    if leaked || !state_gone {
        println!("RESULT=FAIL");
        return Err(MeshError::with_context(
            ErrorCode::InternalError,
            "injected failure left interface addresses or state behind",
        ));
    }
    println!("RESULT=PASS");
    Ok(())
}

fn instance_config() -> Result<InstanceConfig, MeshError> {
    let mut config = InstanceConfig::new(
        InstanceId::new("macos-utun-dev").map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidInstanceId, error.to_string())
        })?,
        NetworkId::from_hex(DEV_NETWORK_HEX).map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidNetworkId, error.to_string())
        })?,
        None,
        "MeshVia macOS UTUN Dev",
    );
    config.addresses = vec![
        TunAddress {
            address: "10.213.77.1".parse().expect("static IPv4"),
            prefix_len: 24,
        },
        TunAddress {
            address: "fd7d:213:77::1".parse().expect("static IPv6"),
            prefix_len: 64,
        },
    ];
    config.routes = vec![
        Route {
            destination: "10.213.77.0".parse().expect("static IPv4 connected"),
            prefix_len: 24,
        },
        Route {
            destination: "fd7d:213:77::".parse().expect("static IPv6 connected"),
            prefix_len: 64,
        },
        Route {
            destination: "10.213.99.0".parse().expect("static IPv4 probe"),
            prefix_len: 24,
        },
        Route {
            destination: "fd7d:213:99::".parse().expect("static IPv6 probe"),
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

fn print_ifconfig(ifname: &str) {
    match Command::new("/sbin/ifconfig")
        .env("LC_ALL", "C")
        .arg(ifname)
        .output()
    {
        Ok(output) => {
            println!(
                "ifconfig status={} stdout={} stderr={}",
                output.status,
                String::from_utf8_lossy(&output.stdout).trim(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Err(error) => println!("ifconfig failed: {error}"),
    }
}

fn print_ifconfig_list() {
    match Command::new("/sbin/ifconfig")
        .env("LC_ALL", "C")
        .arg("-l")
        .output()
    {
        Ok(output) => println!(
            "interfaces={}",
            String::from_utf8_lossy(&output.stdout).trim()
        ),
        Err(error) => println!("ifconfig -l failed: {error}"),
    }
}

fn print_route_checks(ifname: &str) -> bool {
    let system = MacSystemConfig::system();
    let mut ok = true;
    for destination in default_ranges().route_probe_destinations() {
        match system.route_lookup(destination) {
            Ok(lookup) => {
                let matched = lookup
                    .as_ref()
                    .map(|lookup| lookup.interface == ifname)
                    .unwrap_or(false);
                ok &= matched;
                println!(
                    "route_get {destination} -> {} (expected {ifname})",
                    lookup
                        .as_ref()
                        .map(|lookup| format!(
                            "{} {}/{}",
                            lookup.interface, lookup.destination, lookup.prefix_len
                        ))
                        .unwrap_or_else(|| "<none>".to_owned())
                );
            }
            Err(error) => {
                ok = false;
                println!("route_get {destination} failed: {error}");
            }
        }
    }
    ok
}

fn print_kernel_icmp(label: &str) {
    for protocol in ["icmp", "icmp6"] {
        match Command::new("/usr/sbin/netstat")
            .args(["-s", "-p", protocol])
            .env("LC_ALL", "C")
            .output()
        {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let lines: Vec<&str> = stdout
                    .lines()
                    .filter(|line| line.contains("echo"))
                    .map(str::trim)
                    .collect();
                println!("kernel_{label}_{protocol}={}", lines.join("; "));
            }
            Err(error) => println!("kernel_{label}_{protocol}_failed={error}"),
        }
    }
}

fn check_cleanup(ifname: &str, state_path: &Path) -> bool {
    let interface_gone = !interface_exists(ifname);
    let leaked = interface_addresses()
        .map(|addresses| {
            addresses.into_iter().any(|(_, address)| {
                address == "10.213.77.1".parse::<std::net::IpAddr>().unwrap()
                    || address == "fd7d:213:77::1".parse::<std::net::IpAddr>().unwrap()
            })
        })
        .unwrap_or(true);
    let state_gone = !state_path.exists();
    let system = MacSystemConfig::system();
    let route_leaked = [
        "10.213.99.2".parse().unwrap(),
        "fd7d:213:99::2".parse().unwrap(),
    ]
    .into_iter()
    .any(|destination| {
        system
            .route_lookup(destination)
            .map(|lookup| {
                lookup
                    .map(|lookup| lookup.interface == ifname)
                    .unwrap_or(false)
            })
            .unwrap_or(true)
    });
    println!("cleanup interface_gone={interface_gone}");
    println!("cleanup addresses_leaked={leaked}");
    println!("cleanup state_gone={state_gone}");
    println!("cleanup routes_leaked={route_leaked}");
    interface_gone && !leaked && state_gone && !route_leaked
}

struct Capture {
    child: Child,
    path: PathBuf,
}

impl Capture {
    fn start(ifname: &str, path: &Path) -> Option<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(path);
        match Command::new("/usr/sbin/tcpdump")
            .args(["-i", ifname, "-n", "-s", "0", "-U", "-w"])
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => {
                println!("capture=started path={}", path.display());
                Some(Self {
                    child,
                    path: path.to_path_buf(),
                })
            }
            Err(error) => {
                println!("capture=spawn_failed error={error}");
                None
            }
        }
    }

    async fn wait_ready(&mut self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if self.path.exists() {
                println!("capture=ready path={}", self.path.display());
                return;
            }
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    println!(
                        "capture=exited status={status} stderr={}",
                        self.take_stderr()
                    );
                    return;
                }
                Ok(None) => {}
                Err(error) => {
                    println!("capture=wait_failed error={error}");
                    return;
                }
            }
            if tokio::time::Instant::now() >= deadline {
                println!("capture=not_ready path={}", self.path.display());
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn take_stderr(&mut self) -> String {
        let mut stderr = String::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        stderr.trim().to_owned()
    }

    fn finish(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let stderr = self.take_stderr();
        if !stderr.is_empty() {
            println!("capture_stderr={stderr}");
        }
        let _ = std::fs::set_permissions(
            &self.path,
            std::os::unix::fs::PermissionsExt::from_mode(0o644),
        );
        match std::fs::metadata(&self.path) {
            Ok(metadata) if metadata.len() > 0 => {
                println!("capture_bytes={}", metadata.len());
                match Command::new("/usr/sbin/tcpdump")
                    .args(["-r"])
                    .arg(&self.path)
                    .args(["-n", "-vv"])
                    .env("LC_ALL", "C")
                    .output()
                {
                    Ok(output) => println!(
                        "capture_read status={} stdout={} stderr={}",
                        output.status,
                        String::from_utf8_lossy(&output.stdout).trim(),
                        String::from_utf8_lossy(&output.stderr).trim()
                    ),
                    Err(error) => println!("capture_read failed: {error}"),
                }
            }
            Ok(_) => println!("capture_bytes=0 (no packets captured)"),
            Err(error) => println!("capture_metadata_failed={error}"),
        }
    }
}
