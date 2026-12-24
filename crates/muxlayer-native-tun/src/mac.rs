//! macOS implementations for the native TUN helper.
//!
//! The system boundary uses absolute macOS tools and argument vectors (never
//! a shell). The utun kernel-control socket and packet framing are reused from
//! the audited `meshvia-macos-utun` crate (`open_utun`, `UtunDevice`); its
//! development `UtunHost`/`DevRanges` policy is not used here.

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meshvia_platform::TunDevice;
use meshvia_types::{ErrorCode, MeshError};

use crate::config::NativeTunAddress;
use crate::session::{OpenedUtun, PacketIo, SessionManager, UtunBackend};
use crate::system::{
    interface_config_args, route_command_args, DefaultRoute, Family, NativeSystem,
    RouteDeleteOutcome, RouteLookup, RouteSpec,
};

const IFCONFIG: &str = "/sbin/ifconfig";
const ROUTE: &str = "/sbin/route";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status == 0
    }
}

fn run(program: &str, args: &[String]) -> Result<CommandOutput, MeshError> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("spawning {program} failed: {error}"),
            )
        })?;
    Ok(CommandOutput {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn require_success(
    output: CommandOutput,
    program: &str,
    args: &[String],
    code: ErrorCode,
) -> Result<CommandOutput, MeshError> {
    if !output.success() {
        return Err(MeshError::with_context(
            code,
            format!(
                "{program} {} failed ({}): {}",
                args.join(" "),
                output.status,
                output.stderr.trim()
            ),
        ));
    }
    Ok(output)
}

#[derive(Debug, Default, Clone, Copy)]
pub struct MacNativeSystem;

impl NativeSystem for MacNativeSystem {
    fn default_route(&self, family: Family) -> Result<Option<DefaultRoute>, MeshError> {
        let mut args = vec!["-n".to_owned(), "get".to_owned()];
        if family == Family::V6 {
            args.push("-inet6".to_owned());
        }
        args.push("default".to_owned());
        let output = run(ROUTE, &args)?;
        if !output.success() {
            let missing = ["not in table", "Network is unreachable", "No route to host"];
            if missing
                .iter()
                .any(|needle| output.stderr.contains(needle) || output.stdout.contains(needle))
            {
                return Ok(None);
            }
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("route get default failed: {}", output.stderr.trim()),
            ));
        }
        Ok(parse_default_route_output(&output.stdout))
    }

    fn interface_exists(&self, ifname: &str) -> bool {
        let Ok(name) = std::ffi::CString::new(ifname) else {
            return false;
        };
        unsafe { libc::if_nametoindex(name.as_ptr()) > 0 }
    }

    fn interface_addresses(&self) -> Result<Vec<(String, IpAddr)>, MeshError> {
        meshvia_macos_utun::interface_addresses()
    }

    fn configure_interface(
        &self,
        ifname: &str,
        addresses: &[NativeTunAddress],
        mtu: u16,
    ) -> Result<(), MeshError> {
        for address in addresses {
            let args = interface_config_args(ifname, address);
            let output = run(IFCONFIG, &args)?;
            require_success(output, IFCONFIG, &args, ErrorCode::TunOpenFailed)?;
        }
        let args = vec![
            ifname.to_owned(),
            "mtu".to_owned(),
            mtu.to_string(),
            "up".to_owned(),
        ];
        let output = run(IFCONFIG, &args)?;
        require_success(output, IFCONFIG, &args, ErrorCode::TunOpenFailed)?;
        Ok(())
    }

    fn verify_interface(
        &self,
        ifname: &str,
        addresses: &[NativeTunAddress],
        mtu: u16,
    ) -> Result<(), MeshError> {
        let args = vec![ifname.to_owned()];
        let output = require_success(
            run(IFCONFIG, &args)?,
            IFCONFIG,
            &args,
            ErrorCode::TunOpenFailed,
        )?;
        if !output.stdout.contains("UP") {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("{ifname} is not up after configuration"),
            ));
        }
        let present: Vec<IpAddr> = self
            .interface_addresses()?
            .into_iter()
            .filter(|(name, _)| name == ifname)
            .map(|(_, address)| address)
            .collect();
        for address in addresses {
            if !present.contains(&address.address) {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!("{} was not assigned to {ifname}", address.address),
                ));
            }
        }
        let expected_mtu = format!("mtu {mtu}");
        if !output.stdout.contains(&expected_mtu) {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("{ifname} does not report {expected_mtu}"),
            ));
        }
        Ok(())
    }

    fn add_route(&self, route: &RouteSpec) -> Result<(), MeshError> {
        route.validate()?;
        let args = route_command_args("add", route);
        let output = run(ROUTE, &args)?;
        require_success(output, ROUTE, &args, ErrorCode::RouteApplyFailed)?;
        Ok(())
    }

    fn delete_route_if_owned(&self, route: &RouteSpec) -> Result<RouteDeleteOutcome, MeshError> {
        route.validate()?;
        let probe = route.probe_address();
        match self.route_lookup(probe)? {
            None => return Ok(RouteDeleteOutcome::AlreadyAbsent),
            Some(lookup) if lookup.cloned => return Ok(RouteDeleteOutcome::AlreadyAbsent),
            Some(lookup) if !lookup.matches(route) => {
                return Ok(RouteDeleteOutcome::Conflict(format!(
                    "route now belongs to {} (gateway {:?})",
                    lookup.interface, lookup.gateway
                )))
            }
            Some(_) => {}
        }
        let args = route_command_args("delete", route);
        let output = run(ROUTE, &args)?;
        if !output.success() {
            // The kernel may remove a route together with its interface, or
            // reject `-interface` on delete. Only report success when the
            // route is verifiably no longer ours.
            match self.route_lookup(probe)? {
                None => return Ok(RouteDeleteOutcome::AlreadyAbsent),
                Some(lookup) if lookup.cloned || !lookup.matches(route) => {
                    return Ok(RouteDeleteOutcome::AlreadyAbsent)
                }
                Some(_) => {
                    return Ok(RouteDeleteOutcome::Conflict(format!(
                        "route delete failed: {}",
                        output.stderr.trim()
                    )))
                }
            }
        }
        match self.route_lookup(probe)? {
            None => Ok(RouteDeleteOutcome::Removed),
            Some(lookup) if lookup.cloned || !lookup.matches(route) => {
                Ok(RouteDeleteOutcome::Removed)
            }
            Some(_) => Ok(RouteDeleteOutcome::Conflict(
                "route still points at the native TUN after delete".to_owned(),
            )),
        }
    }

    fn route_lookup(&self, destination: IpAddr) -> Result<Option<RouteLookup>, MeshError> {
        let mut args = vec!["-n".to_owned(), "get".to_owned()];
        if destination.is_ipv6() {
            args.push("-inet6".to_owned());
        }
        args.push(destination.to_string());
        let output = run(ROUTE, &args)?;
        if !output.success() {
            let missing = ["not in table", "Network is unreachable", "No route to host"];
            if missing
                .iter()
                .any(|needle| output.stderr.contains(needle) || output.stdout.contains(needle))
            {
                return Ok(None);
            }
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("route get {destination} failed: {}", output.stderr.trim()),
            ));
        }
        parse_route_get_output(&output.stdout)
    }
}

pub fn parse_default_route_output(output: &str) -> Option<DefaultRoute> {
    let mut interface = None;
    let mut gateway = None;
    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("interface:") {
            interface = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("gateway:") {
            gateway = value.trim().parse::<IpAddr>().ok();
        }
    }
    interface
        .filter(|name| !name.is_empty())
        .map(|interface| DefaultRoute { interface, gateway })
}

fn prefix_from_mask(mask: &str) -> Option<u8> {
    if let Ok(address) = mask.parse::<Ipv4Addr>() {
        return Some(u32::from(address).count_ones() as u8);
    }
    if let Ok(prefix) = mask.parse::<u8>() {
        return Some(prefix);
    }
    None
}

pub fn parse_route_get_output(output: &str) -> Result<Option<RouteLookup>, MeshError> {
    let mut destination = None;
    let mut mask = None;
    let mut interface = None;
    let mut gateway = None;
    let mut cloned = false;
    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("destination:") {
            destination = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("mask:") {
            mask = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("gateway:") {
            gateway = value.trim().parse::<IpAddr>().ok();
        } else if let Some(value) = line.strip_prefix("interface:") {
            interface = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("flags:") {
            cloned = value
                .split(',')
                .any(|flag| flag.trim().trim_matches(|c| c == '<' || c == '>') == "WASCLONED");
        }
    }
    let Some(interface) = interface else {
        return Ok(None);
    };
    let destination_text = destination.unwrap_or_default();
    let (destination_address, prefix_len) = if destination_text == "default" {
        (None, Some(0))
    } else if destination_text.is_empty() {
        (None, None)
    } else {
        let parsed: IpAddr = destination_text.parse().map_err(|_| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("route get returned an invalid destination {destination_text:?}"),
            )
        })?;
        let max = if parsed.is_ipv4() { 32 } else { 128 };
        let prefix = match mask.as_deref() {
            Some("default") => 0,
            Some(text) => prefix_from_mask(text).unwrap_or(max),
            None => max,
        };
        (Some(parsed), Some(prefix))
    };
    Ok(Some(RouteLookup {
        destination: destination_address,
        prefix_len,
        interface,
        gateway,
        cloned,
    }))
}

struct UtunPacketIo {
    device: meshvia_macos_utun::UtunDevice,
}

#[async_trait]
impl PacketIo for UtunPacketIo {
    async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        let mut buffer = vec![0u8; crate::protocol::MAX_PACKET_FRAME];
        match self.device.read_packet(&mut buffer).await {
            Ok(length) => Ok(Some(buffer[..length].to_vec())),
            Err(error) if error.code == ErrorCode::PlatformClosed => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        crate::protocol::validate_ip_packet(packet)?;
        self.device.write_packet(packet).await
    }
}

/// Opens a fresh Darwin utun unit (`sc_unit = 0`; the kernel allocates the
/// unit and returns its real `utunN` name).
pub struct MacUtunBackend {
    state_path: PathBuf,
}

impl MacUtunBackend {
    pub fn new(state_path: PathBuf) -> Self {
        Self { state_path }
    }
}

impl UtunBackend for MacUtunBackend {
    fn open(&self, mtu: u16) -> Result<OpenedUtun, MeshError> {
        if unsafe { libc::geteuid() } != 0 {
            return Err(MeshError::with_context(
                ErrorCode::PermissionDenied,
                "the native TUN helper must run as root to create a utun interface",
            ));
        }
        let opened = meshvia_macos_utun::open_utun()?;
        let ifname = opened.ifname.clone();
        let slot = Arc::new(Mutex::new(None));
        let device = meshvia_macos_utun::UtunDevice::new(
            opened.fd,
            ifname.clone(),
            usize::from(mtu),
            self.state_path.clone(),
            slot,
        )?;
        let writer = device.duplicate()?;
        Ok(OpenedUtun {
            ifname,
            reader: Box::new(UtunPacketIo { device }),
            writer: Box::new(UtunPacketIo { device: writer }),
        })
    }
}

/// Builds the production helper state manager for the given journal path.
pub fn mac_session_manager(
    journal_path: PathBuf,
    owner_pid: u32,
    owner_started: String,
) -> SessionManager {
    let state_path = journal_path.with_extension("utun-state.json");
    SessionManager::new(
        Arc::new(MacNativeSystem),
        Arc::new(crate::dns::MacDnsRegistrar),
        Arc::new(MacUtunBackend::new(state_path)),
        journal_path,
        owner_pid,
        owner_started,
    )
}

/// Verifies a peer process code signature against an Apple requirement string.
pub fn verify_peer_signature(pid: i32, requirement: &str) -> Result<(), String> {
    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };
    use std::str::FromStr;
    let mut attributes = GuestAttributes::new();
    attributes.set_pid(pid);
    let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)
        .map_err(|error| format!("peer code lookup failed: {error}"))?;
    let requirement = SecRequirement::from_str(requirement)
        .map_err(|error| format!("requirement failed: {error}"))?;
    code.check_validity(Flags::NONE, &requirement)
        .map_err(|error| format!("peer code signature rejected: {error}"))
}

/// Authorization rule for helper IPC peers: only the explicitly configured
/// desktop user, and only a process whose code signature satisfies the
/// configured Developer ID requirement. Root and other UIDs are rejected.
pub fn peer_is_authorized<F>(
    peer_uid: u32,
    target_uid: u32,
    peer_pid: Option<i32>,
    requirement: &str,
    verify: F,
) -> Result<(), String>
where
    F: FnOnce(i32, &str) -> Result<(), String>,
{
    if peer_uid != target_uid {
        return Err(format!("peer uid {peer_uid} is not the configured user"));
    }
    let pid = peer_pid
        .ok_or_else(|| "peer pid is unavailable; cannot verify code signature".to_owned())?;
    verify(pid, requirement)?;
    Ok(())
}

pub fn validate_peer_requirement(requirement: &str) -> Result<(), String> {
    use security_framework::os::macos::code_signing::SecRequirement;
    use std::str::FromStr;
    if requirement.trim().is_empty() || requirement.len() > 1024 {
        return Err("empty or oversized peer requirement".to_owned());
    }
    SecRequirement::from_str(requirement)
        .map(|_| ())
        .map_err(|error| format!("invalid peer requirement: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipv4_default_route() {
        let output = "   route to: default\ndestination: default\n       mask: default\n    gateway: 10.9.9.1\n  interface: en1\n      flags: <UP,GATEWAY,DONE,STATIC,PRCLONING,GLOBAL>\n";
        let route = parse_default_route_output(output).unwrap();
        assert_eq!(route.interface, "en1");
        assert_eq!(route.gateway, Some("10.9.9.1".parse().unwrap()));
        assert!(!route.is_external_tunnel());
    }

    #[test]
    fn detects_utun_default_route_as_external_tunnel() {
        let output =
            "destination: default\nmask: default\ngateway: fd7a:115c:a1e0::\ninterface: utun6\n";
        let route = parse_default_route_output(output).unwrap();
        assert!(route.is_external_tunnel());
        assert_eq!(route.gateway, Some("fd7a:115c:a1e0::".parse().unwrap()));
    }

    #[test]
    fn parses_cloned_host_route_and_explicit_net_route() {
        let cloned = "route to: 10.9.9.1\ndestination: 10.9.9.1\n  interface: en1\n      flags: <UP,HOST,DONE,LLINFO,WASCLONED,IFSCOPE,IFREF,ROUTER>\n";
        let lookup = parse_route_get_output(cloned).unwrap().unwrap();
        assert!(lookup.cloned);
        assert_eq!(lookup.prefix_len, Some(32));
        assert_eq!(lookup.interface, "en1");

        let net = "destination: 0.0.0.0\nmask: 255.255.255.255\ngateway: 172.19.0.2\ninterface: utun7\nflags: <UP,GATEWAY>\n";
        let lookup = parse_route_get_output(net).unwrap().unwrap();
        assert!(!lookup.cloned);
        assert_eq!(lookup.prefix_len, Some(32));
        assert_eq!(lookup.destination, Some("0.0.0.0".parse().unwrap()));
    }

    #[test]
    fn parses_default_route_get_as_prefix_zero() {
        let output = "route to: 203.0.113.7\ndestination: default\nmask: default\ngateway: 10.9.9.1\ninterface: en1\nflags: <UP,GATEWAY,DONE,STATIC,PRCLONING,GLOBAL>\n";
        let lookup = parse_route_get_output(output).unwrap().unwrap();
        assert_eq!(lookup.destination, None);
        assert_eq!(lookup.prefix_len, Some(0));
        assert_eq!(lookup.gateway, Some("10.9.9.1".parse().unwrap()));
    }

    #[test]
    fn rejects_malformed_route_destination() {
        let output = "destination: not-an-ip\nmask: default\ninterface: en1\n";
        assert!(parse_route_get_output(output).is_err());
    }

    #[test]
    fn peer_authorization_requires_configured_uid_and_signature() {
        use std::cell::Cell;
        let called = Cell::new(false);
        let requirement = "identifier \"com.mengmian.agentgate\" and anchor apple generic";
        assert!(
            peer_is_authorized(501, 501, Some(42), requirement, |pid, req| {
                called.set(true);
                assert_eq!(pid, 42);
                assert_eq!(req, requirement);
                Ok(())
            })
            .is_ok()
        );
        assert!(called.get());
        assert!(peer_is_authorized(0, 501, Some(42), requirement, |_, _| Ok(())).is_err());
        assert!(peer_is_authorized(502, 501, Some(42), requirement, |_, _| Ok(())).is_err());
        assert!(peer_is_authorized(501, 501, None, requirement, |_, _| Ok(())).is_err());
        assert!(
            peer_is_authorized(501, 501, Some(42), requirement, |_, _| Err(
                "bad signature".to_owned()
            ))
            .is_err()
        );
    }

    #[test]
    fn command_output_helpers_are_pure() {
        let ok = CommandOutput {
            status: 0,
            stdout: "ok".to_owned(),
            stderr: String::new(),
        };
        assert!(ok.success());
        let fail = CommandOutput {
            status: 64,
            stdout: String::new(),
            stderr: "bad".to_owned(),
        };
        assert!(!fail.success());
    }
}
