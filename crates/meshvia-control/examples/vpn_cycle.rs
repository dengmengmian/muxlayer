//! End-to-end control-channel cycle against a running native VPN host.
//!
//! Starts a local split-tunnel configuration, waits for the real runtime, runs
//! IPv4/IPv6 ICMP round trips, then stops it. Used by the Windows CI service
//! smoke test; also works against a signed macOS host.
//!
//! Usage: cargo run -p meshvia-control --example vpn_cycle

use meshvia_control::{Command, ControlClient, ResponseBody};
use meshvia_platform::{Route, TunAddress, TunConfig};
use meshvia_types::{ErrorCode, InstanceId, IpFamily, MeshError, NetworkId, RuntimeState};
use std::process::ExitCode;
use std::time::Duration;
use tokio::time::sleep;

const INSTANCE: &str = "control-cycle";

fn tunnel() -> Result<TunConfig, MeshError> {
    let instance_id = InstanceId::new(INSTANCE).map_err(|error| {
        MeshError::with_context(ErrorCode::InvalidInstanceId, error.to_string())
    })?;
    let network_id = NetworkId::from_hex("b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2")
        .map_err(|error| MeshError::with_context(ErrorCode::InvalidNetworkId, error.to_string()))?;
    let config = TunConfig {
        instance_id,
        network_id,
        display_name: "MeshVia Control Cycle".to_owned(),
        addresses: vec![
            TunAddress {
                address: "10.89.0.1".parse().expect("static IPv4"),
                prefix_len: 24,
            },
            TunAddress {
                address: "fd89::1".parse().expect("static IPv6"),
                prefix_len: 64,
            },
        ],
        mtu: 1420,
        routes: vec![
            Route {
                destination: "10.89.0.0".parse().expect("static IPv4 route"),
                prefix_len: 24,
            },
            Route {
                destination: "fd89::".parse().expect("static IPv6 route"),
                prefix_len: 64,
            },
        ],
        dns_servers: Vec::new(),
        split_tunnel: true,
    };
    config.validate()?;
    Ok(config)
}

fn print_json<T: serde::Serialize>(label: &str, value: &T) {
    match serde_json::to_string(value) {
        Ok(json) => println!("{label}={json}"),
        Err(error) => println!("{label}_serialize_error={error}"),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(true) => {
            println!("RESULT=PASS");
            ExitCode::SUCCESS
        }
        Ok(false) => {
            println!("RESULT=FAIL");
            ExitCode::FAILURE
        }
        Err(error) => {
            print_json("ERROR", &error);
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<bool, MeshError> {
    let client = ControlClient::new()?.with_timeout(Duration::from_secs(45));
    let tunnel = tunnel()?;
    print_json("tunnel", &tunnel);

    match client.request(Command::Start { tunnel }).await? {
        ResponseBody::Accepted => {}
        other => {
            print_json("unexpected_start_response", &other);
            return Ok(false);
        }
    }

    let mut running = false;
    for _ in 0..80 {
        match client.request(Command::Probe).await? {
            ResponseBody::Probe { probe } => {
                print_json("probe", &probe);
                match probe.runtime.as_ref().map(|snapshot| snapshot.state) {
                    Some(RuntimeState::Running) => {
                        running = true;
                        break;
                    }
                    Some(RuntimeState::Failed) => return Ok(false),
                    _ => {}
                }
            }
            other => {
                print_json("unexpected_probe_response", &other);
                return Ok(false);
            }
        }
        sleep(Duration::from_millis(500)).await;
    }
    if !running {
        println!("runtime_did_not_reach_running");
        return Ok(false);
    }

    let mut passed = true;
    for family in [IpFamily::V4, IpFamily::V6] {
        match client
            .request(Command::SelfTest {
                family,
                timeout_ms: 8_000,
            })
            .await
        {
            Ok(ResponseBody::SelfTest { report }) => {
                print_json("selftest", &report);
                passed &= report.passed;
            }
            Ok(other) => {
                print_json("unexpected_selftest_response", &other);
                passed = false;
            }
            Err(error) => {
                print_json("selftest_error", &error);
                passed = false;
            }
        }
    }

    match client.request(Command::Stop).await {
        Ok(ResponseBody::Accepted) => println!("stop=accepted"),
        Ok(other) => {
            print_json("unexpected_stop_response", &other);
            passed = false;
        }
        Err(error) => {
            print_json("stop_error", &error);
            passed = false;
        }
    }

    // Wait until the service no longer exposes a runtime, or reports Stopped.
    let mut cleaned = false;
    for _ in 0..40 {
        match client.request(Command::Probe).await {
            Ok(ResponseBody::Probe { probe }) => {
                let state = probe.runtime.as_ref().map(|snapshot| snapshot.state);
                if probe.runtime.is_none()
                    || state == Some(RuntimeState::Stopped)
                    || state == Some(RuntimeState::Failed)
                {
                    print_json("final_probe", &probe);
                    cleaned = true;
                    break;
                }
            }
            Ok(other) => {
                print_json("unexpected_final_probe_response", &other);
                break;
            }
            Err(error) => {
                print_json("final_probe_error", &error);
                break;
            }
        }
        sleep(Duration::from_millis(500)).await;
    }
    if !cleaned {
        println!("runtime_did_not_stop_cleanly");
        passed = false;
    }
    Ok(passed)
}
