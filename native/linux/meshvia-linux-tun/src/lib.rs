//! Linux development TUN Host for the MeshVia Rust core.
//!
//! This is a development adapter, not the formal Linux production Host. It
//! creates one non-persistent TUN interface, configures only the fixed
//! `10.213.77.0/24` / `fd7d:213:77::/64` development ranges, and deletes the
//! interface on stop. The kernel destroys a non-persistent TUN when the last
//! file descriptor closes, so an abnormal process exit cannot leave a usable
//! interface behind.
//!
//! All system commands use explicit argument vectors through `Command`; no
//! shell is involved. Address and route changes fail closed when a required
//! check cannot be performed.

#![cfg(target_os = "linux")]

use async_trait::async_trait;
use meshvia_platform::{
    Capabilities, NetworkChangeMonitor, NetworkHost, PlatformLease, PlatformResult, Route,
    SecretKey, SecretStore, SecretValue, SocketFactory, TokioSocketFactory, TunAddress, TunConfig,
    TunDevice, TunnelSettingsLease, VpnPermissionStatus,
};
use meshvia_types::{ErrorCode, MeshError, PlatformKind};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::Command;
use std::sync::{Arc, Mutex};
use tokio::io::unix::AsyncFd;

const TUN_DEVICE: &str = "/dev/net/tun";
const TUNSETIFF: libc::c_ulong = 0x4004_54ca;
const IFF_TUN: libc::c_short = 0x0001;
const IFF_NO_PI: libc::c_short = 0x1000;
const MAX_CONTEXT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Net {
    pub network: Ipv4Addr,
    pub prefix: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv6Net {
    pub network: Ipv6Addr,
    pub prefix: u8,
}

impl Ipv4Net {
    pub fn contains(&self, address: Ipv4Addr) -> bool {
        if self.prefix == 0 {
            return true;
        }
        let mask = u32::MAX << (32 - u32::from(self.prefix));
        u32::from(self.network) & mask == u32::from(address) & mask
    }
}

impl Ipv6Net {
    pub fn contains(&self, address: Ipv6Addr) -> bool {
        if self.prefix == 0 {
            return true;
        }
        let mask = u128::MAX << (128 - u32::from(self.prefix));
        u128::from(self.network) & mask == u128::from(address) & mask
    }
}

/// Fixed ranges accepted by the development Host. Anything else is rejected
/// before a kernel resource is opened.
#[derive(Debug, Clone)]
pub struct DevRanges {
    pub address_v4: Ipv4Net,
    pub address_v6: Ipv6Net,
    pub routes_v4: Vec<Ipv4Net>,
    pub routes_v6: Vec<Ipv6Net>,
}

pub fn default_ranges() -> DevRanges {
    DevRanges {
        // Matches the macOS development Host so a cross-host dogfood uses the
        // same dedicated test prefixes on both ends.
        address_v4: Ipv4Net {
            network: "10.213.77.0".parse().expect("static"),
            prefix: 24,
        },
        address_v6: Ipv6Net {
            network: "fd7d:213:77::".parse().expect("static"),
            prefix: 64,
        },
        routes_v4: vec![
            Ipv4Net {
                network: "10.213.77.0".parse().expect("static"),
                prefix: 24,
            },
            Ipv4Net {
                network: "10.213.99.0".parse().expect("static"),
                prefix: 24,
            },
        ],
        routes_v6: vec![
            Ipv6Net {
                network: "fd7d:213:77::".parse().expect("static"),
                prefix: 64,
            },
            Ipv6Net {
                network: "fd7d:213:99::".parse().expect("static"),
                prefix: 64,
            },
        ],
    }
}

impl DevRanges {
    pub fn validate_tunnel(&self, config: &TunConfig) -> Result<(), MeshError> {
        config.validate()?;
        if !config.split_tunnel {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "development backend only supports split_tunnel=true",
            ));
        }
        if !config.dns_servers.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "development backend never changes DNS",
            ));
        }
        let mut v4 = 0usize;
        let mut v6 = 0usize;
        for address in &config.addresses {
            match address.address {
                IpAddr::V4(address_v4) => {
                    v4 += 1;
                    if address.prefix_len != self.address_v4.prefix
                        || !self.address_v4.contains(address_v4)
                    {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            format!(
                                "IPv4 address {address_v4}/{} is outside {}/{}",
                                address.prefix_len, self.address_v4.network, self.address_v4.prefix
                            ),
                        ));
                    }
                }
                IpAddr::V6(address_v6) => {
                    v6 += 1;
                    if address.prefix_len != self.address_v6.prefix
                        || !self.address_v6.contains(address_v6)
                    {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            format!(
                                "IPv6 address {address_v6}/{} is outside {}/{}",
                                address.prefix_len, self.address_v6.network, self.address_v6.prefix
                            ),
                        ));
                    }
                }
            }
        }
        if v4 != 1 || v6 != 1 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "development tunnel requires exactly one IPv4 and one IPv6 address",
            ));
        }
        for route in &config.routes {
            match route.destination {
                IpAddr::V4(destination) => {
                    if route.prefix_len == 0 || route.prefix_len > 32 {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidRoute,
                            "development routes must be non-default IPv4 prefixes",
                        ));
                    }
                    if !self
                        .routes_v4
                        .iter()
                        .any(|net| net.prefix == route.prefix_len && net.contains(destination))
                    {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidRoute,
                            format!(
                                "route {destination}/{} is outside the development ranges",
                                route.prefix_len
                            ),
                        ));
                    }
                }
                IpAddr::V6(destination) => {
                    if route.prefix_len == 0 || route.prefix_len > 128 {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidRoute,
                            "development routes must be non-default IPv6 prefixes",
                        ));
                    }
                    if !self
                        .routes_v6
                        .iter()
                        .any(|net| net.prefix == route.prefix_len && net.contains(destination))
                    {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidRoute,
                            format!(
                                "route {destination}/{} is outside the development ranges",
                                route.prefix_len
                            ),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[String]) -> Result<String, MeshError>;
}

#[derive(Debug, Default)]
pub struct StdCommandRunner;

impl CommandRunner for StdCommandRunner {
    fn run(&self, program: &str, args: &[String]) -> Result<String, MeshError> {
        let output = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .output()
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("running {program} failed: {error}"),
                )
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let context: String = stderr.trim().chars().take(MAX_CONTEXT).collect();
            return Err(MeshError::with_context(
                ErrorCode::RouteApplyFailed,
                format!("{program} exited with {}: {context}", output.status),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// Minimal system operations used by the Host. Abstracted so command argument
/// vectors and rollback ordering are testable without root.
pub trait SystemConfig: Send + Sync {
    fn configure_interface(
        &self,
        ifname: &str,
        addresses: &[TunAddress],
        mtu: u16,
    ) -> Result<(), MeshError>;
    fn verify_interface(&self, ifname: &str, addresses: &[TunAddress]) -> Result<(), MeshError>;
    fn add_route(&self, ifname: &str, route: &Route) -> Result<(), MeshError>;
    fn delete_link(&self, ifname: &str) -> Result<(), MeshError>;
    fn address_in_use(&self, address: IpAddr) -> Result<Option<String>, MeshError>;
}

pub struct LinuxSystemConfig {
    runner: Arc<dyn CommandRunner>,
}

impl LinuxSystemConfig {
    pub fn new(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    fn run(&self, args: &[String]) -> Result<String, MeshError> {
        self.runner.run("ip", args)
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

impl SystemConfig for LinuxSystemConfig {
    fn configure_interface(
        &self,
        ifname: &str,
        addresses: &[TunAddress],
        mtu: u16,
    ) -> Result<(), MeshError> {
        validate_ifname(ifname)?;
        self.run(&strings(&[
            "link",
            "set",
            "dev",
            ifname,
            "mtu",
            &mtu.to_string(),
        ]))?;
        for address in addresses {
            let value = format!("{}/{}", address.address, address.prefix_len);
            let mut args = vec!["addr".to_owned(), "add".to_owned(), value];
            if address.address.is_ipv6() {
                // DAD on a point-to-point development TUN only delays traffic
                // and cannot prove anything about the peer's address.
                args.push("nodad".to_owned());
            }
            args.push("dev".to_owned());
            args.push(ifname.to_owned());
            self.run(&args)?;
        }
        self.run(&strings(&["link", "set", "dev", ifname, "up"]))?;
        Ok(())
    }

    fn verify_interface(&self, ifname: &str, addresses: &[TunAddress]) -> Result<(), MeshError> {
        validate_ifname(ifname)?;
        let output = self.run(&strings(&["-o", "addr", "show", "dev", ifname]))?;
        for address in addresses {
            let expected = format!("{}/{}", address.address, address.prefix_len);
            if !output.contains(&expected) {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!("{ifname} is missing {expected} after configuration"),
                ));
            }
        }
        Ok(())
    }

    fn add_route(&self, ifname: &str, route: &Route) -> Result<(), MeshError> {
        validate_ifname(ifname)?;
        self.run(&strings(&[
            "route",
            "add",
            &format!("{}/{}", route.destination, route.prefix_len),
            "dev",
            ifname,
        ]))?;
        Ok(())
    }

    fn delete_link(&self, ifname: &str) -> Result<(), MeshError> {
        validate_ifname(ifname)?;
        match self.run(&strings(&["link", "del", ifname])) {
            Ok(_) => Ok(()),
            Err(error)
                if error.context.as_deref().is_some_and(|context| {
                    context.contains("Cannot find device")
                        || context.contains("does not exist")
                        || context.contains("No such device")
                }) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn address_in_use(&self, address: IpAddr) -> Result<Option<String>, MeshError> {
        let output = self.run(&strings(&["-o", "addr", "show"]))?;
        for line in output.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let Some(ifname) = fields.get(1) else {
                continue;
            };
            for index in 0..fields.len().saturating_sub(1) {
                if matches!(fields[index], "inet" | "inet6") {
                    let value = fields[index + 1];
                    let address_part = value.split('/').next().unwrap_or(value);
                    if address_part.parse::<IpAddr>().ok() == Some(address) {
                        return Ok(Some((*ifname).trim_end_matches(':').to_owned()));
                    }
                }
            }
        }
        Ok(None)
    }
}

fn validate_ifname(ifname: &str) -> Result<(), MeshError> {
    if ifname.len() < 2
        || ifname.len() > 15
        || !ifname.starts_with("meshvia")
        || !ifname
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("refusing unsafe interface name {ifname:?}"),
        ));
    }
    Ok(())
}

pub struct OpenedTun {
    pub fd: OwnedFd,
    pub ifname: String,
}

pub trait TunOpener: Send + Sync {
    fn open(&self) -> Result<OpenedTun, MeshError>;
}

#[derive(Debug, Default)]
pub struct LinuxTunOpener;

#[repr(C)]
struct IfReq {
    name: [libc::c_char; libc::IFNAMSIZ],
    flags: libc::c_short,
    _pad: [u8; 22],
}

impl TunOpener for LinuxTunOpener {
    fn open(&self) -> Result<OpenedTun, MeshError> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(TUN_DEVICE)
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!("opening {TUN_DEVICE} failed: {error}"),
                )
            })?;
        let fd: OwnedFd = file.into();
        // Nonblocking is required by tokio's AsyncFd.
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
        if flags < 0 {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                "reading TUN file status failed",
            ));
        }
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                "setting TUN nonblocking failed",
            ));
        }
        let mut request = IfReq {
            name: [0; libc::IFNAMSIZ],
            flags: IFF_TUN | IFF_NO_PI,
            _pad: [0; 22],
        };
        let template = b"meshvia%d\0";
        for (index, byte) in template.iter().enumerate() {
            request.name[index] = *byte as libc::c_char;
        }
        if unsafe { libc::ioctl(fd.as_raw_fd(), TUNSETIFF as _, &mut request) } < 0 {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("TUNSETIFF failed: {}", io::Error::last_os_error()),
            ));
        }
        let ifname = unsafe { std::ffi::CStr::from_ptr(request.name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        validate_ifname(&ifname)?;
        Ok(OpenedTun { fd, ifname })
    }
}

pub struct LinuxTunHost {
    ranges: DevRanges,
    system: Arc<dyn SystemConfig>,
    opener: Arc<dyn TunOpener>,
    interface: Arc<Mutex<Option<String>>>,
}

impl LinuxTunHost {
    pub fn new(
        ranges: DevRanges,
        system: Arc<dyn SystemConfig>,
        opener: Arc<dyn TunOpener>,
    ) -> Self {
        Self {
            ranges,
            system,
            opener,
            interface: Arc::new(Mutex::new(None)),
        }
    }

    pub fn interface_name(&self) -> Option<String> {
        self.interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn clear_interface(&self, ifname: &str) {
        let mut slot = self
            .interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.as_deref() == Some(ifname) {
            *slot = None;
        }
    }
}

#[async_trait]
impl NetworkHost for LinuxTunHost {
    fn platform(&self) -> PlatformKind {
        PlatformKind::Linux
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            tun: true,
            ipv4: true,
            ipv6: true,
            route_configuration: true,
            system_dns: false,
            secure_key_storage: false,
            network_change_events: false,
            socket_protection: false,
        }
    }

    fn permission_status(&self) -> VpnPermissionStatus {
        VpnPermissionStatus::NotRequired
    }

    async fn open_tun(&self, config: &TunConfig) -> PlatformResult<Box<dyn TunDevice>> {
        if unsafe { libc::geteuid() } != 0 {
            return Err(MeshError::with_context(
                ErrorCode::PermissionDenied,
                "the Linux TUN development backend requires root or CAP_NET_ADMIN",
            ));
        }
        self.ranges.validate_tunnel(config)?;
        if let Some(binding) = self.interface_name() {
            return Err(MeshError::with_context(
                ErrorCode::AlreadyRunning,
                format!("{binding} is already owned by this host"),
            ));
        }
        for address in &config.addresses {
            if let Some(owner) = self.system.address_in_use(address.address)? {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!(
                        "refusing to assign {}: already owned by interface {owner}",
                        address.address
                    ),
                ));
            }
        }
        let opened = self.opener.open()?;
        let ifname = opened.ifname.clone();
        if let Err(error) = self
            .system
            .configure_interface(&ifname, &config.addresses, config.mtu)
        {
            let _ = self.system.delete_link(&ifname);
            return Err(error);
        }
        if let Err(error) = self.system.verify_interface(&ifname, &config.addresses) {
            let _ = self.system.delete_link(&ifname);
            return Err(error);
        }
        match LinuxTunDevice::new(
            opened.fd,
            ifname.clone(),
            usize::from(config.mtu),
            self.interface.clone(),
            self.system.clone(),
        ) {
            Ok(device) => {
                *self
                    .interface
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ifname);
                Ok(Box::new(device))
            }
            Err(error) => {
                let _ = self.system.delete_link(&ifname);
                Err(error)
            }
        }
    }

    async fn apply_routes(&self, routes: &[Route]) -> PlatformResult<Box<dyn PlatformLease>> {
        if routes.is_empty() {
            return Ok(Box::new(TunnelSettingsLease));
        }
        let ifname = self.interface_name().ok_or_else(|| {
            MeshError::with_context(ErrorCode::NotRunning, "TUN interface is not open")
        })?;
        for route in routes {
            if let Err(error) = self.system.add_route(&ifname, route) {
                let _ = self.system.delete_link(&ifname);
                self.clear_interface(&ifname);
                return Err(error);
            }
        }
        Ok(Box::new(LinuxLinkLease {
            ifname,
            system: self.system.clone(),
            interface: self.interface.clone(),
        }))
    }

    async fn apply_dns(&self, _servers: &[IpAddr]) -> PlatformResult<Box<dyn PlatformLease>> {
        Err(MeshError::with_context(
            ErrorCode::SystemDnsUnsupported,
            "the Linux development backend never changes DNS",
        ))
    }

    fn network_changes(&self) -> Option<Box<dyn NetworkChangeMonitor>> {
        None
    }

    fn sockets(&self) -> Arc<dyn SocketFactory> {
        Arc::new(TokioSocketFactory::new(None))
    }

    fn secrets(&self) -> Arc<dyn SecretStore> {
        Arc::new(UnsupportedSecrets)
    }
}

pub struct LinuxLinkLease {
    ifname: String,
    system: Arc<dyn SystemConfig>,
    interface: Arc<Mutex<Option<String>>>,
}

#[async_trait]
impl PlatformLease for LinuxLinkLease {
    async fn revert(self: Box<Self>) -> PlatformResult<()> {
        self.system.delete_link(&self.ifname)?;
        let mut slot = self
            .interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.as_deref() == Some(self.ifname.as_str()) {
            *slot = None;
        }
        Ok(())
    }
}

pub struct LinuxTunDevice {
    fd: Option<AsyncFd<OwnedFd>>,
    ifname: String,
    mtu: usize,
    interface: Arc<Mutex<Option<String>>>,
    system: Arc<dyn SystemConfig>,
    closed: bool,
}

impl LinuxTunDevice {
    fn new(
        fd: OwnedFd,
        ifname: String,
        mtu: usize,
        interface: Arc<Mutex<Option<String>>>,
        system: Arc<dyn SystemConfig>,
    ) -> Result<Self, MeshError> {
        // SAFETY: `fd` is an owned TUN descriptor and stays inside this
        // AsyncFd for its whole lifetime; no other code closes or replaces it.
        let async_fd = unsafe { AsyncFd::register(fd) }.map_err(|error| {
            MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("registering TUN with tokio failed: {error}"),
            )
        })?;
        Ok(Self {
            fd: Some(async_fd),
            ifname,
            mtu,
            interface,
            system,
            closed: false,
        })
    }

    fn clear_slot(&self) {
        let mut slot = self
            .interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.as_deref() == Some(self.ifname.as_str()) {
            *slot = None;
        }
    }
}

fn platform_io(context: &str, error: io::Error) -> MeshError {
    MeshError::with_context(ErrorCode::PlatformIo, format!("{context}: {error}"))
}

#[async_trait]
impl TunDevice for LinuxTunDevice {
    fn mtu(&self) -> usize {
        self.mtu
    }

    async fn read_packet(&mut self, buffer: &mut [u8]) -> PlatformResult<usize> {
        let fd = self
            .fd
            .as_ref()
            .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))?;
        loop {
            let mut guard = fd
                .readable()
                .await
                .map_err(|error| platform_io("TUN readiness failed", error))?;
            match guard.try_io(|inner| {
                let result = unsafe {
                    libc::read(
                        inner.get_ref().as_raw_fd(),
                        buffer.as_mut_ptr() as *mut libc::c_void,
                        buffer.len(),
                    )
                };
                if result < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(result as usize)
                }
            }) {
                Ok(Ok(0)) => {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformClosed,
                        "TUN read returned zero bytes",
                    ));
                }
                Ok(Ok(length)) => return Ok(length),
                Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Ok(Err(error)) => return Err(platform_io("TUN read failed", error)),
                Err(_) => continue,
            }
        }
    }

    async fn write_packet(&mut self, packet: &[u8]) -> PlatformResult<()> {
        let fd = self
            .fd
            .as_ref()
            .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))?;
        loop {
            let mut guard = fd
                .writable()
                .await
                .map_err(|error| platform_io("TUN readiness failed", error))?;
            match guard.try_io(|inner| {
                let result = unsafe {
                    libc::write(
                        inner.get_ref().as_raw_fd(),
                        packet.as_ptr() as *const libc::c_void,
                        packet.len(),
                    )
                };
                if result < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(result as usize)
                }
            }) {
                Ok(Ok(length)) if length == packet.len() => return Ok(()),
                Ok(Ok(length)) => {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("TUN write accepted {length} of {} bytes", packet.len()),
                    ));
                }
                Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Ok(Err(error)) => return Err(platform_io("TUN write failed", error)),
                Err(_) => continue,
            }
        }
    }

    async fn close(&mut self) -> PlatformResult<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let result = self.system.delete_link(&self.ifname);
        self.fd.take();
        self.clear_slot();
        result
    }
}

impl Drop for LinuxTunDevice {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.system.delete_link(&self.ifname);
            self.clear_slot();
        }
        self.fd.take();
    }
}

struct UnsupportedSecrets;

#[async_trait]
impl SecretStore for UnsupportedSecrets {
    async fn get(&self, _key: &SecretKey) -> PlatformResult<Option<SecretValue>> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }

    async fn set(&self, _key: &SecretKey, _value: SecretValue) -> PlatformResult<()> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }

    async fn delete(&self, _key: &SecretKey) -> PlatformResult<bool> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct RecordingRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
        output: Mutex<String>,
    }

    impl CommandRunner for RecordingRunner {
        fn run(&self, program: &str, args: &[String]) -> Result<String, MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_owned(), args.to_vec()));
            Ok(self.output.lock().unwrap().clone())
        }
    }

    fn tunnel() -> TunConfig {
        TunConfig {
            instance_id: meshvia_types::InstanceId::new("test").unwrap(),
            network_id: meshvia_types::NetworkId::from_bytes([1; 16]),
            display_name: "MeshVia Test".to_owned(),
            addresses: vec![
                TunAddress {
                    address: "10.213.77.1".parse().unwrap(),
                    prefix_len: 24,
                },
                TunAddress {
                    address: "fd7d:213:77::1".parse().unwrap(),
                    prefix_len: 64,
                },
            ],
            mtu: 1280,
            routes: vec![Route {
                destination: "10.213.99.0".parse().unwrap(),
                prefix_len: 24,
            }],
            dns_servers: Vec::new(),
            split_tunnel: true,
        }
    }

    #[test]
    fn default_ranges_accept_the_bridge_tunnel() {
        default_ranges().validate_tunnel(&tunnel()).unwrap();
    }

    #[test]
    fn ranges_reject_foreign_addresses_routes_dns_and_default_routes() {
        let ranges = default_ranges();
        let mut foreign = tunnel();
        foreign.addresses[0].address = "10.89.0.1".parse().unwrap();
        assert!(ranges.validate_tunnel(&foreign).is_err());

        let mut route = tunnel();
        route.routes.push(Route {
            destination: "0.0.0.0".parse().unwrap(),
            prefix_len: 0,
        });
        assert!(ranges.validate_tunnel(&route).is_err());

        let mut dns = tunnel();
        dns.dns_servers.push("1.1.1.1".parse().unwrap());
        assert!(ranges.validate_tunnel(&dns).is_err());

        let mut full = tunnel();
        full.split_tunnel = false;
        assert!(ranges.validate_tunnel(&full).is_err());
    }

    #[test]
    fn interface_commands_use_fixed_argument_vectors() {
        let runner = Arc::new(RecordingRunner::default());
        let config = LinuxSystemConfig::new(runner.clone());
        config
            .configure_interface("meshvia0", &tunnel().addresses, 1280)
            .unwrap();
        let calls = runner.calls.lock().unwrap().clone();
        assert_eq!(calls[0].0, "ip");
        assert_eq!(
            calls[0].1,
            strings(&["link", "set", "dev", "meshvia0", "mtu", "1280"])
        );
        assert_eq!(
            calls[1].1,
            strings(&["addr", "add", "10.213.77.1/24", "dev", "meshvia0"])
        );
        assert_eq!(
            calls[2].1,
            strings(&[
                "addr",
                "add",
                "fd7d:213:77::1/64",
                "nodad",
                "dev",
                "meshvia0"
            ])
        );
        assert_eq!(
            calls[3].1,
            strings(&["link", "set", "dev", "meshvia0", "up"])
        );
    }

    #[test]
    fn unsafe_interface_names_are_rejected_before_commands_run() {
        let runner = Arc::new(RecordingRunner::default());
        let config = LinuxSystemConfig::new(runner.clone());
        assert!(config
            .configure_interface("eth0;rm", &tunnel().addresses, 1280)
            .is_err());
        assert!(runner.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn address_in_use_is_parsed_from_ip_output() {
        let runner = Arc::new(RecordingRunner::default());
        *runner.output.lock().unwrap() =
            "2: eth0    inet 172.17.159.231/20 brd 172.17.159.255 scope global eth0\n".to_owned();
        let config = LinuxSystemConfig::new(runner);
        assert_eq!(
            config
                .address_in_use("172.17.159.231".parse().unwrap())
                .unwrap(),
            Some("eth0".to_owned())
        );
        assert_eq!(
            config
                .address_in_use("10.213.77.1".parse().unwrap())
                .unwrap(),
            None
        );
    }

    #[test]
    fn link_lease_deletes_only_its_own_interface() {
        let runner = Arc::new(RecordingRunner::default());
        let system = Arc::new(LinuxSystemConfig::new(runner.clone()));
        let interface = Arc::new(Mutex::new(Some("meshvia0".to_owned())));
        let lease = Box::new(LinuxLinkLease {
            ifname: "meshvia0".to_owned(),
            system: system.clone(),
            interface: interface.clone(),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            lease.revert().await.unwrap();
        });
        assert_eq!(*interface.lock().unwrap(), None);
        let calls = runner.calls.lock().unwrap().clone();
        assert_eq!(
            calls.last().unwrap().1,
            strings(&["link", "del", "meshvia0"])
        );
    }
}
