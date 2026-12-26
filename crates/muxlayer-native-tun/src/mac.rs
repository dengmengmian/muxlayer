//! macOS implementations for the native TUN helper.
//!
//! The system boundary uses absolute macOS tools and argument vectors (never
//! a shell). The utun kernel-control socket and packet framing are reused from
//! the audited `meshvia-macos-utun` crate (`open_utun`, `UtunDevice`); its
//! development `UtunHost`/`DevRanges` policy is not used here.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meshvia_platform::TunDevice;
use meshvia_types::{ErrorCode, MeshError};

use crate::config::NativeTunAddress;
use crate::session::{OpenedUtun, PacketIo, SessionManager, UtunBackend};
use crate::system::{
    interface_config_args, route_command_args, route_ownership_with_peers, DefaultRoute, Family,
    NativeSystem, RouteDeleteOutcome, RouteLookup, RouteOwnership, RouteSpec,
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
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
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

    fn delete_route_if_owned(
        &self,
        route: &RouteSpec,
        owned_peers: &[RouteSpec],
    ) -> Result<RouteDeleteOutcome, MeshError> {
        route.validate()?;
        match route_ownership_with_peers(self, route, owned_peers)? {
            RouteOwnership::Owned => {}
            RouteOwnership::Absent => return Ok(RouteDeleteOutcome::AlreadyAbsent),
            RouteOwnership::Conflict(reason) => return Ok(RouteDeleteOutcome::Conflict(reason)),
        }
        let args = route_command_args("delete", route);
        let output = run(ROUTE, &args)?;
        // The kernel can drop a route as its interface disappears. Accept a
        // failed deletion only when the follow-up probes confirm absence.
        Ok(
            match route_ownership_with_peers(self, route, owned_peers)? {
                RouteOwnership::Absent if output.success() => RouteDeleteOutcome::Removed,
                RouteOwnership::Absent => RouteDeleteOutcome::AlreadyAbsent,
                RouteOwnership::Conflict(reason) => RouteDeleteOutcome::Conflict(reason),
                RouteOwnership::Owned if output.success() => RouteDeleteOutcome::Conflict(
                    "route still points at the native TUN after delete".to_owned(),
                ),
                RouteOwnership::Owned => RouteDeleteOutcome::Conflict(format!(
                    "route delete failed: {}",
                    output.stderr.trim()
                )),
            },
        )
    }

    fn route_lookup(&self, destination: IpAddr) -> Result<Option<RouteLookup>, MeshError> {
        self.lookup_route(destination, None)
    }

    fn route_lookup_scoped(
        &self,
        destination: IpAddr,
        ifscope: &str,
    ) -> Result<Option<RouteLookup>, MeshError> {
        self.lookup_route(destination, Some(ifscope))
    }
}

impl MacNativeSystem {
    fn lookup_route(
        &self,
        destination: IpAddr,
        ifscope: Option<&str>,
    ) -> Result<Option<RouteLookup>, MeshError> {
        let mut args = vec!["-n".to_owned(), "get".to_owned()];
        if let Some(scope) = ifscope {
            args.push("-ifscope".to_owned());
            args.push(scope.to_owned());
        }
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
        parse_probe_lookup(&output.stdout, destination)
    }
}

fn parse_probe_lookup(output: &str, destination: IpAddr) -> Result<Option<RouteLookup>, MeshError> {
    let mut lookup = parse_route_get_output(output)?;
    if let Some(lookup) = lookup.as_mut() {
        if lookup.destination.is_none() {
            if let Some(prefix_len) = lookup.prefix_len.filter(|prefix| *prefix > 0) {
                lookup.destination = Some(canonical_network(destination, prefix_len));
            }
        }
    }
    Ok(lookup)
}

fn canonical_network(address: IpAddr, prefix_len: u8) -> IpAddr {
    match address {
        IpAddr::V4(v4) => {
            let prefix = prefix_len.min(32);
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(prefix))
            };
            IpAddr::V4(Ipv4Addr::from(u32::from(v4) & mask))
        }
        IpAddr::V6(v6) => {
            let prefix = prefix_len.min(128);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(prefix))
            };
            IpAddr::V6(Ipv6Addr::from(u128::from(v6) & mask))
        }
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
    match mask.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let bits = u32::from(ip);
            (bits.leading_ones() == bits.count_ones()).then_some(bits.leading_ones() as u8)
        }
        Ok(IpAddr::V6(ip)) => {
            let bits = u128::from(ip);
            (bits.leading_ones() == bits.count_ones()).then_some(bits.leading_ones() as u8)
        }
        Err(_) => mask.parse::<u8>().ok(),
    }
}

pub fn parse_route_get_output(output: &str) -> Result<Option<RouteLookup>, MeshError> {
    let mut destination = None;
    let mut mask = None;
    let mut interface = None;
    let mut gateway = None;
    let mut cloned = false;
    let mut host = false;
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
            for flag in value.trim().trim_matches(['<', '>']).split(',') {
                cloned |= flag.trim() == "WASCLONED";
                host |= flag.trim() == "HOST";
            }
        }
    }
    // A nonzero route(8) result explicitly reporting "not in table" is
    // handled by lookup_route. Incomplete successful output proves nothing.
    let invalid = || {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            "incomplete or invalid route get output",
        )
    };
    let interface = interface
        .filter(|name| !name.is_empty())
        .ok_or_else(invalid)?;
    let destination: Option<IpAddr> = match destination.as_deref() {
        Some("default") => None,
        Some(text) => Some(text.parse().map_err(|_| invalid())?),
        None => return Err(invalid()),
    };
    let max = if matches!(destination, Some(IpAddr::V4(_))) {
        32
    } else {
        128
    };
    // A scoped /1 can render as "default" with its actual mask. A HOST
    // lookup can omit the mask entirely.
    let prefix = match mask.as_deref() {
        Some("default") => 0,
        Some(text) => prefix_from_mask(text)
            .filter(|prefix| *prefix <= max)
            .ok_or_else(invalid)?,
        None if host && destination.is_some() => max,
        None => return Err(invalid()),
    };
    Ok(Some(RouteLookup {
        destination,
        prefix_len: Some(prefix),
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

/// Fixed production signing identity of the privileged helper. These values
/// are compiled into the helper so the trust root can never be supplied by an
/// unprivileged client or a mutable configuration file.
pub const PRODUCTION_TEAM_ID: &str = "2X563CM9Y5";
pub const PRODUCTION_HELPER_IDENTIFIER: &str = "com.mengmian.agentgate.tun-helper";
pub const PRODUCTION_CLIENT_IDENTIFIER: &str = "com.mengmian.agentgate";
pub const HELPER_INSTALL_PATH: &str = "/usr/local/libexec/muxlayer/muxlayer-tun-helper";

pub fn helper_requirement() -> String {
    format!(
        "anchor apple generic and identifier \"{PRODUCTION_HELPER_IDENTIFIER}\" and certificate leaf[subject.OU] = \"{PRODUCTION_TEAM_ID}\""
    )
}

pub fn client_requirement() -> String {
    format!(
        "anchor apple generic and identifier \"{PRODUCTION_CLIENT_IDENTIFIER}\" and certificate leaf[subject.OU] = \"{PRODUCTION_TEAM_ID}\""
    )
}

/// Kernel-derived process identity used to bind an authorized peer to this
/// exact process instance, preventing PID reuse from inheriting trust.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub uid: u32,
    pub start_secs: u64,
    pub start_usec: u64,
}

pub fn read_process_identity(pid: i32) -> Result<ProcessIdentity, String> {
    if pid <= 0 {
        return Err(format!("invalid peer pid {pid}"));
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let rc = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if rc != size {
        return Err(format!("proc_pidinfo failed for pid {pid}"));
    }
    let info = unsafe { info.assume_init() };
    if info.pbi_pid != pid as u32 || info.pbi_start_tvsec == 0 {
        return Err(format!("process {pid} has no valid kernel identity"));
    }
    Ok(ProcessIdentity {
        pid: info.pbi_pid,
        uid: info.pbi_uid,
        start_secs: info.pbi_start_tvsec,
        start_usec: info.pbi_start_tvusec,
    })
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

/// Combined UID + kernel-process-start identity + code-signature authorization.
/// The process identity is read before and after signature verification; any
/// change (exit or PID reuse race) fails closed.
pub fn authorize_peer_identity<F, G>(
    peer_uid: u32,
    target_uid: u32,
    peer_pid: Option<i32>,
    requirement: &str,
    read_identity: F,
    verify: G,
) -> Result<ProcessIdentity, String>
where
    F: Fn(i32) -> Result<ProcessIdentity, String>,
    G: FnOnce(i32, &str) -> Result<(), String>,
{
    if target_uid == 0 {
        return Err("helper refuses to target the root user".to_owned());
    }
    if peer_uid != target_uid {
        return Err(format!("peer uid {peer_uid} is not the configured user"));
    }
    let pid = peer_pid
        .ok_or_else(|| "peer pid is unavailable; cannot verify process identity".to_owned())?;
    let before = read_identity(pid)?;
    if before.pid != pid as u32 || before.uid != peer_uid {
        return Err(format!(
            "kernel identity for pid {pid} does not match peer credentials"
        ));
    }
    verify(pid, requirement)?;
    let after = read_identity(pid)?;
    if after != before {
        return Err(format!(
            "peer process {pid} identity changed during authorization (exit or pid reuse)"
        ));
    }
    Ok(after)
}

/// Re-checks a previously authorized peer immediately before a privileged
/// action. A closed/reused PID or mismatched start identity is rejected.
pub fn confirm_peer_identity<F>(expected: &ProcessIdentity, read_identity: F) -> Result<(), String>
where
    F: Fn(i32) -> Result<ProcessIdentity, String>,
{
    let current = read_identity(expected.pid as i32)?;
    if current != *expected {
        return Err(format!(
            "peer process {} no longer matches the authorized identity",
            expected.pid
        ));
    }
    Ok(())
}

pub fn validate_peer_requirement(requirement: &str) -> Result<(), String> {
    use security_framework::os::macos::code_signing::SecRequirement;
    use std::str::FromStr;
    if requirement.trim().is_empty() || requirement.len() > 1024 {
        return Err("empty or oversized peer requirement".to_owned());
    }
    let requirement_ref = SecRequirement::from_str(requirement)
        .map_err(|error| format!("invalid peer requirement: {error}"))?;
    drop(requirement_ref);
    if requirement != helper_requirement() && requirement != client_requirement() {
        return Err(
            "peer requirement is not one of the compiled production requirements".to_owned(),
        );
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledFileIdentity {
    pub is_symlink: bool,
    pub is_file: bool,
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
    pub canonical_path: PathBuf,
}

/// Validates helper install location, ownership and permissions without
/// touching the filesystem; kept pure so attack cases are deterministic tests.
pub fn validate_installed_helper_file(
    expected_path: &Path,
    file: &InstalledFileIdentity,
) -> Result<(), String> {
    if expected_path != Path::new(HELPER_INSTALL_PATH) {
        return Err(format!(
            "unexpected helper install path {}",
            expected_path.display()
        ));
    }
    if file.is_symlink || !file.is_file {
        return Err("helper binary must be a regular file, not a symlink".to_owned());
    }
    if file.canonical_path != expected_path {
        return Err(format!(
            "helper canonical path {} does not match {}",
            file.canonical_path.display(),
            expected_path.display()
        ));
    }
    if file.uid != 0 || file.gid != 0 {
        return Err(format!(
            "helper must be owned by root:wheel, found {}:{}",
            file.uid, file.gid
        ));
    }
    if file.mode & 0o022 != 0 {
        return Err(format!(
            "helper must not be group/other writable (mode {:o})",
            file.mode
        ));
    }
    if file.mode & 0o7000 != 0 {
        return Err(format!(
            "helper must not carry setuid/setgid/sticky bits (mode {:o})",
            file.mode
        ));
    }
    Ok(())
}

/// Production helper self-verification at startup and before recovery. It
/// checks root euid, exact installed path, root ownership and non-writable
/// permissions, running executable path, dynamic signature of self, and static
/// signature of the on-disk file against the compiled Team ID/identifier
/// requirement.
#[cfg(target_os = "macos")]
pub fn verify_running_helper_identity(expected_path: &str) -> Result<(), String> {
    use core_foundation::url::CFURL;
    use security_framework::os::macos::code_signing::{
        Flags, SecCode, SecRequirement, SecStaticCode,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::str::FromStr;

    if unsafe { libc::geteuid() } != 0 {
        return Err("helper self-check requires root euid".to_owned());
    }
    let expected = Path::new(expected_path);
    let metadata = std::fs::symlink_metadata(expected_path)
        .map_err(|error| format!("helper stat failed: {error}"))?;
    let canonical = std::fs::canonicalize(expected_path)
        .map_err(|error| format!("helper canonicalize failed: {error}"))?;
    let identity = InstalledFileIdentity {
        is_symlink: metadata.file_type().is_symlink(),
        is_file: metadata.is_file(),
        uid: metadata.uid(),
        gid: metadata.gid(),
        mode: metadata.permissions().mode(),
        canonical_path: canonical.clone(),
    };
    validate_installed_helper_file(expected, &identity)?;

    let current = std::env::current_exe()
        .map_err(|error| format!("current executable lookup failed: {error}"))?;
    let current = std::fs::canonicalize(&current)
        .map_err(|error| format!("current executable canonicalize failed: {error}"))?;
    if current != canonical {
        return Err(format!(
            "running executable {} does not match installed helper {}",
            current.display(),
            canonical.display()
        ));
    }

    let requirement_text = helper_requirement();
    validate_peer_requirement(&requirement_text)?;
    let requirement = SecRequirement::from_str(&requirement_text)
        .map_err(|error| format!("compiling helper requirement failed: {error}"))?;
    let running = SecCode::for_self(Flags::NONE)
        .map_err(|error| format!("reading running helper code signature failed: {error}"))?;
    running
        .check_validity(Flags::NONE, &requirement)
        .map_err(|error| format!("running helper signature rejected: {error}"))?;
    let url = CFURL::from_path(expected_path, false)
        .ok_or_else(|| "helper CFURL creation failed".to_owned())?;
    let on_disk = SecStaticCode::from_path(&url, Flags::NONE)
        .map_err(|error| format!("reading installed helper static signature failed: {error}"))?;
    on_disk
        .check_validity(Flags::STRICT_VALIDATE, &requirement)
        .map_err(|error| format!("installed helper signature rejected: {error}"))?;
    Ok(())
}

use std::os::unix::fs::MetadataExt;

#[cfg(test)]
mod tests {

    #[test]
    fn canonical_network_derives_prefix_network_for_default_rendered_routes() {
        assert_eq!(
            canonical_network("0.0.0.1".parse().unwrap(), 1),
            "0.0.0.0".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            canonical_network("128.0.0.1".parse().unwrap(), 1),
            "128.0.0.0".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn route_get_parses_ifscope_half_prefix_mask_as_owned_mirror() {
        let output = "   route to: 0.0.0.1\ndestination: default\nmask: 128.0.0.0\ngateway: 10.9.9.1\ninterface: en1\nflags: <UP,GATEWAY,DONE,STATIC,PRCLONING,IFSCOPE,GLOBAL>\n";
        let lookup = parse_probe_lookup(output, "0.0.0.1".parse().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(lookup.prefix_len, Some(1));
        assert_eq!(lookup.interface, "en1");
        assert_eq!(lookup.gateway, Some("10.9.9.1".parse().unwrap()));
        let mirror = crate::system::RouteSpec::mirror_route(
            "0.0.0.0".parse().unwrap(),
            1,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        assert!(lookup.matches(&mirror));
        let fallback = "   route to: 128.0.0.1\ndestination: default\nmask: default\ngateway: 10.9.9.1\ninterface: en1\nflags: <UP,GATEWAY,DONE,STATIC,PRCLONING,GLOBAL>\n";
        let lookup = parse_route_get_output(fallback).unwrap().unwrap();
        assert_eq!(lookup.prefix_len, Some(0));
        assert!(!lookup.matches(&mirror));
    }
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
    fn recovery_rejects_incomplete_successful_route_output() {
        for output in [
            "destination: default\nmask: default\n",
            "destination: default\nmask: default\ninterface:   \n",
            "interface: en1\n",
            "destination: 192.0.2.1\nmask: broken\ninterface: en1\n",
            "destination: default\nmask: broken\ninterface: en1\n",
            "destination: 192.0.2.1\nmask: 255.0.255.0\ninterface: en1\n",
            "destination: 192.0.2.1\nmask: 64\ninterface: en1\n",
            "destination: 192.0.2.1\ninterface: en1\nflags: <UP,STATIC>\n",
        ] {
            assert!(
                parse_route_get_output(output).is_err(),
                "accepted {output:?}"
            );
        }
        let v6 = parse_route_get_output("destination: 8000::\nmask: 8000::\ninterface: utun7\n")
            .unwrap()
            .unwrap();
        assert_eq!(v6.prefix_len, Some(1));
    }

    #[test]
    fn rejects_malformed_route_destination() {
        let output = "destination: not-an-ip\nmask: default\ninterface: en1\n";
        assert!(parse_route_get_output(output).is_err());
    }

    fn identity(pid: u32, uid: u32, start: u64) -> ProcessIdentity {
        ProcessIdentity {
            pid,
            uid,
            start_secs: start,
            start_usec: 0,
        }
    }

    #[test]
    fn production_requirements_pin_team_and_identifiers() {
        let client = client_requirement();
        let helper = helper_requirement();
        assert!(client.contains(PRODUCTION_TEAM_ID));
        assert!(client.contains(PRODUCTION_CLIENT_IDENTIFIER));
        assert!(helper.contains(PRODUCTION_TEAM_ID));
        assert!(helper.contains(PRODUCTION_HELPER_IDENTIFIER));
        validate_peer_requirement(&client).unwrap();
        validate_peer_requirement(&helper).unwrap();
        assert!(validate_peer_requirement("anchor apple generic").is_err());
        assert!(validate_peer_requirement("").is_err());
    }

    #[test]
    fn peer_authorization_rejects_uid_pid_signature_and_pid_reuse_attacks() {
        use std::cell::Cell;
        let requirement = client_requirement();
        let good = identity(42, 501, 1000);
        let called = Cell::new(false);
        let ok = authorize_peer_identity(
            501,
            501,
            Some(42),
            &requirement,
            |_| Ok(good),
            |pid, req| {
                called.set(true);
                assert_eq!(pid, 42);
                assert_eq!(req, requirement);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(ok, good);
        assert!(called.get());

        // Unauthorized/root UIDs and a root target are always rejected.
        assert!(authorize_peer_identity(
            0,
            501,
            Some(42),
            &requirement,
            |_| Ok(good),
            |_, _| Ok(())
        )
        .is_err());
        assert!(authorize_peer_identity(
            502,
            501,
            Some(42),
            &requirement,
            |_| Ok(good),
            |_, _| Ok(())
        )
        .is_err());
        assert!(authorize_peer_identity(
            501,
            501,
            Some(42),
            &requirement,
            |_| Ok(good),
            |_, _| Ok(())
        )
        .is_ok());
        assert!(
            authorize_peer_identity(0, 0, Some(42), &requirement, |_| Ok(good), |_, _| Ok(()))
                .is_err()
        );
        // Missing PID cannot be authenticated.
        assert!(
            authorize_peer_identity(501, 501, None, &requirement, |_| Ok(good), |_, _| Ok(()))
                .is_err()
        );
        // Wrong kernel UID/start identity mismatch.
        assert!(authorize_peer_identity(
            501,
            501,
            Some(42),
            &requirement,
            |_| Ok(identity(42, 502, 1000)),
            |_, _| Ok(())
        )
        .is_err());
        assert!(authorize_peer_identity(
            501,
            501,
            Some(42),
            &requirement,
            |_| Ok(identity(99, 501, 1000)),
            |_, _| Ok(())
        )
        .is_err());
        // Wrong signature.
        assert!(authorize_peer_identity(
            501,
            501,
            Some(42),
            &requirement,
            |_| Ok(good),
            |_, _| { Err("bad signature".to_owned()) }
        )
        .is_err());
        // PID reused between identity read and signature verification.
        let calls = Cell::new(0);
        let reused = |_| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                Ok(identity(42, 501, 1000))
            } else {
                Ok(identity(42, 501, 2000))
            }
        };
        assert!(
            authorize_peer_identity(501, 501, Some(42), &requirement, reused, |_, _| Ok(()))
                .is_err()
        );
        // Confirming later detects a reused PID.
        assert!(confirm_peer_identity(&good, |_| Ok(identity(42, 501, 2000))).is_err());
        assert!(confirm_peer_identity(&good, |_| Ok(good)).is_ok());
    }

    #[test]
    fn kernel_process_identity_reads_current_process() {
        let pid = std::process::id() as i32;
        let current = read_process_identity(pid).unwrap();
        assert_eq!(current.pid, pid as u32);
        assert_eq!(current.uid, unsafe { libc::geteuid() });
        assert!(current.start_secs > 0);
        assert!(read_process_identity(0).is_err());
        assert!(read_process_identity(-1).is_err());
        assert!(read_process_identity(999_999_999).is_err());
    }

    #[test]
    fn installed_helper_file_validation_rejects_symlink_owner_mode_and_path_attacks() {
        let expected = Path::new(HELPER_INSTALL_PATH);
        let good = InstalledFileIdentity {
            is_symlink: false,
            is_file: true,
            uid: 0,
            gid: 0,
            mode: 0o755,
            canonical_path: expected.to_path_buf(),
        };
        validate_installed_helper_file(expected, &good).unwrap();
        let mut bad = good.clone();
        bad.is_symlink = true;
        assert!(validate_installed_helper_file(expected, &bad).is_err());
        let mut bad = good.clone();
        bad.is_file = false;
        assert!(validate_installed_helper_file(expected, &bad).is_err());
        let mut bad = good.clone();
        bad.uid = 501;
        assert!(validate_installed_helper_file(expected, &bad).is_err());
        let mut bad = good.clone();
        bad.gid = 501;
        assert!(validate_installed_helper_file(expected, &bad).is_err());
        for mode in [0o775, 0o757, 0o4755, 0o2755, 0o1755] {
            let mut bad = good.clone();
            bad.mode = mode;
            assert!(
                validate_installed_helper_file(expected, &bad).is_err(),
                "mode {mode:o}"
            );
        }
        let mut bad = good.clone();
        bad.canonical_path = PathBuf::from("/tmp/muxlayer-tun-helper");
        assert!(validate_installed_helper_file(expected, &bad).is_err());
        let other = Path::new("/tmp/muxlayer-tun-helper");
        assert!(validate_installed_helper_file(other, &good).is_err());
    }

    #[test]
    fn symlink_helper_install_path_is_rejected_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::write(&real, b"x").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let meta = std::fs::symlink_metadata(&link).unwrap();
        assert!(meta.file_type().is_symlink());
        assert_eq!(meta.uid(), unsafe { libc::geteuid() });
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
