//! `meshvia-dev-host`: development-only macOS UTUN host.
//!
//! This binary is not the Tauri client and not the signed Network Extension.
//! It is a fixed-function privileged development host: it creates one fresh
//! utun unit, configures only the development ranges, and exposes the existing
//! typed control protocol over a same-user Unix socket. It never executes a
//! shell or an arbitrary command from a client.

#[cfg(target_os = "macos")]
mod control;
#[cfg(target_os = "macos")]
mod gates;

use std::path::PathBuf;
use std::process::ExitCode;

#[cfg(target_os = "macos")]
#[derive(Debug, Clone)]
pub struct Args {
    pub socket: Option<PathBuf>,
    pub once: bool,
    pub crash_after_start: bool,
    pub fail_after_address: bool,
    pub capture: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
fn usage() {
    eprintln!(
        "usage: meshvia-dev-host --backend utun [--socket PATH] [--once] [--capture PATH]\n\
         \n\
         Development backend. Requires root (sudo) to create a utun and add routes.\n\
         The control socket is owned by the invoking user and accepts only the typed\n\
         MeshVia Probe/Start/Stop/SelfTest commands within 10.88.0.0/24 and fd88::/64.\n\
         \n\
         --once                 start, run real IPv4/IPv6 self-tests, stop, verify cleanup\n\
         --capture PATH         with --once, capture the utun traffic with tcpdump\n\
         --crash-after-start    start, print the interface/state, then abort (Gate C)\n\
         --fail-after-address   inject a failure after address configuration (rollback test)\n"
    );
}

#[cfg(target_os = "macos")]
fn parse_args() -> Result<Args, String> {
    let mut backend = None;
    let mut socket = None;
    let mut once = false;
    let mut crash_after_start = false;
    let mut fail_after_address = false;
    let mut capture = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--backend" => {
                backend = Some(
                    arguments
                        .next()
                        .ok_or_else(|| "--backend requires a value".to_owned())?,
                );
            }
            "--socket" => {
                socket = Some(PathBuf::from(
                    arguments
                        .next()
                        .ok_or_else(|| "--socket requires a value".to_owned())?,
                ));
            }
            "--capture" => {
                capture = Some(PathBuf::from(
                    arguments
                        .next()
                        .ok_or_else(|| "--capture requires a value".to_owned())?,
                ));
            }
            "--once" => once = true,
            "--crash-after-start" => crash_after_start = true,
            "--fail-after-address" => fail_after_address = true,
            "--help" | "-h" => {
                usage();
                return Err("help".to_owned());
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if backend.as_deref() != Some("utun") {
        return Err("--backend utun is required; no other development backend exists".to_owned());
    }
    if crash_after_start || fail_after_address {
        once = true;
    }
    if capture.is_some() && !once {
        return Err("--capture requires --once".to_owned());
    }
    if socket.is_some() && once {
        return Err("--socket is for the control server, not --once".to_owned());
    }
    Ok(Args {
        socket,
        once,
        crash_after_start,
        fail_after_address,
        capture,
    })
}

#[cfg(target_os = "macos")]
#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            if message != "help" {
                eprintln!("meshvia-dev-host: {message}");
            }
            return if message == "help" {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            };
        }
    };
    let result = if args.once {
        gates::run(args).await
    } else {
        control::run(args).await
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!(
                "meshvia-dev-host: {}",
                serde_json::to_string(&error).unwrap_or_else(|_| error.to_string())
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() -> ExitCode {
    eprintln!("meshvia-dev-host is a macOS-only development backend");
    ExitCode::from(2)
}
