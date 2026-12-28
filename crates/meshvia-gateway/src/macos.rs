//! Read-only macOS network observation.
//!
//! System tools are used as bounded diagnostics because the P0 desktop agent
//! is not entitled to the private NetworkExtension APIs. Every parser is pure
//! and unit-tested, so a command-format regression is visible without needing
//! the live machine. Observation is read-only: nothing here changes routes,
//! DNS, proxies, firewalls or other VPN processes.

#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use async_trait::async_trait;
use meshvia_types::{ErrorCode, IpFamily, MeshError};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::snapshot::{
    bounded_push, DefaultRoute, DnsResolver, InterfaceAddress, InterfaceInfo, InterfaceKind,
    MeshObservation, NetworkSnapshot, ProviderOwnership, ProxyEndpoint, ProxyEnvironment,
    ProxyListener, ProxyScheme, RouteDestination, RouteEntry, SnapshotGeneration,
    SystemProxyConfig, VpnProvider,
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_COMMAND_OUTPUT: usize = 2 * 1024 * 1024;
const MAX_INTERFACES: usize = 64;
const MAX_ROUTES: usize = 512;
const MAX_RESOLVERS: usize = 64;
const MAX_LISTENERS: usize = 256;
const MAX_LIMITATIONS: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
}

/// Bounded system command runner. Tests inject fixtures instead of invoking
/// macOS tools.
#[async_trait]
pub trait CommandRunner: Send + Sync {
    async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, MeshError>;
}

pub struct SystemCommandRunner;

#[async_trait]
impl CommandRunner for SystemCommandRunner {
    async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, MeshError> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("starting {program} failed: {error}"),
            )
        })?;
        let mut stdout = child.stdout.take().ok_or_else(|| {
            MeshError::with_context(ErrorCode::PlatformIo, "command stdout was not piped")
        })?;
        let mut stderr = child.stderr.take().ok_or_else(|| {
            MeshError::with_context(ErrorCode::PlatformIo, "command stderr was not piped")
        })?;
        let output = tokio::time::timeout(COMMAND_TIMEOUT, async {
            let stdout_task = tokio::spawn(async move {
                let mut buffer = Vec::new();
                (&mut stdout)
                    .take(MAX_COMMAND_OUTPUT as u64 + 1)
                    .read_to_end(&mut buffer)
                    .await
                    .ok();
                buffer
            });
            let stderr_task = tokio::spawn(async move {
                let mut buffer = Vec::new();
                (&mut stderr)
                    .take(MAX_COMMAND_OUTPUT as u64 + 1)
                    .read_to_end(&mut buffer)
                    .await
                    .ok();
                buffer
            });
            let status = child.wait().await;
            let stdout = stdout_task.await.unwrap_or_default();
            let stderr = stderr_task.await.unwrap_or_default();
            (status, stdout, stderr)
        })
        .await
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::PlatformTimeout,
                format!("{program} exceeded {}s", COMMAND_TIMEOUT.as_secs()),
            )
        })?;
        let (status, stdout, stderr) = output;
        let status = status.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("waiting for {program} failed: {error}"),
            )
        })?;
        if stdout.len() > MAX_COMMAND_OUTPUT {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("{program} output exceeded the bounded buffer"),
            ));
        }
        let mut text = String::from_utf8_lossy(&stdout).into_owned();
        if !stderr.is_empty() && text.trim().is_empty() {
            text = String::from_utf8_lossy(&stderr).into_owned();
        }
        Ok(CommandOutput {
            status: status.code().unwrap_or(-1),
            stdout: text,
        })
    }
}

/// Collect a snapshot on macOS. Optional sections degrade to an explicit
/// limitation; the function only fails when the platform itself is wrong.
#[cfg(target_os = "macos")]
pub async fn collect(
    runner: &dyn CommandRunner,
    mesh: Option<MeshObservation>,
) -> Result<NetworkSnapshot, MeshError> {
    collect_inner(runner, mesh).await
}

#[cfg(not(target_os = "macos"))]
pub async fn collect(
    _runner: &dyn CommandRunner,
    _mesh: Option<MeshObservation>,
) -> Result<NetworkSnapshot, MeshError> {
    Err(MeshError::with_context(
        ErrorCode::PlatformUnsupported,
        "the macOS network inspector is not available on this platform",
    ))
}

#[cfg(target_os = "macos")]
async fn collect_inner(
    runner: &dyn CommandRunner,
    mesh: Option<MeshObservation>,
) -> Result<NetworkSnapshot, MeshError> {
    let ifconfig = runner.run("/sbin/ifconfig", &["-a"]).await;
    let netstat_v4 = runner
        .run("/usr/sbin/netstat", &["-rn", "-f", "inet"])
        .await;
    let netstat_v6 = runner
        .run("/usr/sbin/netstat", &["-rn", "-f", "inet6"])
        .await;
    let dns = runner.run("/usr/sbin/scutil", &["--dns"]).await;
    let proxy = runner.run("/usr/sbin/scutil", &["--proxy"]).await;
    let lsof = runner
        .run("/usr/sbin/lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpcn"])
        .await;
    let hardware = runner
        .run("/usr/sbin/networksetup", &["-listallhardwareports"])
        .await;

    let mut limitations = Vec::new();
    let hardware_ports = match &hardware {
        Ok(output) if output.status == 0 => parse_hardware_ports(&output.stdout),
        _ => {
            bounded_push(
                &mut limitations,
                "hardware ports could not be read; Wi-Fi/Ethernet classification may be unknown"
                    .to_owned(),
                MAX_LIMITATIONS,
            );
            HashMap::new()
        }
    };

    let interfaces = match &ifconfig {
        Ok(output) if output.status == 0 => {
            let mut parsed = parse_ifconfig(&output.stdout);
            for interface in &mut parsed {
                if let Some(kind) = hardware_ports.get(&interface.name) {
                    interface.kind = *kind;
                }
            }
            parsed
        }
        _ => {
            bounded_push(
                &mut limitations,
                "ifconfig failed; the interface list is incomplete".to_owned(),
                MAX_LIMITATIONS,
            );
            Vec::new()
        }
    };

    let mut routes = Vec::new();
    let mut default_routes = Vec::new();
    for (family, result, label) in [
        (IpFamily::V4, netstat_v4, "IPv4"),
        (IpFamily::V6, netstat_v6, "IPv6"),
    ] {
        match result {
            Ok(output) if output.status == 0 => {
                let (parsed, defaults) = parse_netstat(&output.stdout, family);
                routes.extend(parsed);
                default_routes.extend(defaults);
            }
            _ => bounded_push(
                &mut limitations,
                format!("{label} routing table could not be read"),
                MAX_LIMITATIONS,
            ),
        }
    }

    let dns_resolvers = match &dns {
        Ok(output) if output.status == 0 => parse_dns(&output.stdout),
        _ => {
            bounded_push(
                &mut limitations,
                "DNS resolver configuration could not be read".to_owned(),
                MAX_LIMITATIONS,
            );
            Vec::new()
        }
    };

    let system_proxy = match &proxy {
        Ok(output) if output.status == 0 => parse_system_proxy(&output.stdout),
        _ => {
            bounded_push(
                &mut limitations,
                "system proxy configuration could not be read".to_owned(),
                MAX_LIMITATIONS,
            );
            SystemProxyConfig::default()
        }
    };
    if system_proxy.pac_url.is_some() {
        bounded_push(
            &mut limitations,
            "PAC contents are not fetched by the P0 inspector".to_owned(),
            MAX_LIMITATIONS,
        );
    }

    let proxy_listeners = match &lsof {
        Ok(output) if output.status == 0 || output.stdout.trim().is_empty() => {
            parse_lsof(&output.stdout)
        }
        _ => {
            bounded_push(
                &mut limitations,
                "TCP listener enumeration failed or was denied by the OS".to_owned(),
                MAX_LIMITATIONS,
            );
            Vec::new()
        }
    };

    let vpn_providers =
        match tokio::time::timeout(COMMAND_TIMEOUT, connected_vpns(runner, &mut limitations)).await
        {
            Ok(services) => services,
            Err(_) => {
                bounded_push(
                    &mut limitations,
                    "VPN service lookup timed out".to_owned(),
                    MAX_LIMITATIONS,
                );
                Vec::new()
            }
        };
    bounded_push(
        &mut limitations,
        "other processes' proxy environments are not readable and are not guessed".to_owned(),
        MAX_LIMITATIONS,
    );
    Ok(NetworkSnapshot {
        generation: SnapshotGeneration(now_ms()),
        observed_at_ms: now_ms(),
        platform: "macos".to_owned(),
        interfaces,
        routes,
        default_routes,
        dns_resolvers,
        system_proxy,
        process_proxy: inspect_proxy_environment(),
        proxy_listeners,
        vpn_providers,
        mesh,
        limitations,
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn parse_ifconfig(text: &str) -> Vec<InterfaceInfo> {
    let mut result: Vec<InterfaceInfo> = Vec::new();
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            if let Some((header, _)) = line.split_once(':') {
                let name = header.trim().to_owned();
                if name.is_empty() {
                    continue;
                }
                let flags: Vec<String> = line
                    .split_once('<')
                    .and_then(|(_, rest)| rest.split_once('>'))
                    .map(|(flags, _)| {
                        flags
                            .split(',')
                            .map(str::trim)
                            .filter(|flag| !flag.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let mtu = line
                    .split_once("mtu ")
                    .and_then(|(_, rest)| rest.split_whitespace().next())
                    .and_then(|value| value.parse::<u32>().ok());
                let kind = match name.as_str() {
                    "lo0" => InterfaceKind::Loopback,
                    name if name.starts_with("utun") => InterfaceKind::Utun,
                    name if name.starts_with("bridge") => InterfaceKind::Bridge,
                    _ => InterfaceKind::Other,
                };
                if result.len() < MAX_INTERFACES {
                    result.push(InterfaceInfo {
                        name,
                        kind,
                        up: flags.iter().any(|flag| flag == "UP"),
                        running: flags.iter().any(|flag| flag == "RUNNING"),
                        mtu,
                        addresses: Vec::new(),
                    });
                }
            }
            continue;
        }
        let trimmed = line.trim();
        let Some(interface) = result.last_mut() else {
            continue;
        };
        if let Some(rest) = trimmed.strip_prefix("inet ") {
            let mut parts = rest.split_whitespace();
            let Some(address) = parts.next().and_then(|value| value.parse::<IpAddr>().ok()) else {
                continue;
            };
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            let netmask = tokens
                .iter()
                .position(|token| *token == "netmask")
                .and_then(|index| tokens.get(index + 1))
                .and_then(|value| prefix_from_netmask(value))
                .unwrap_or(32);
            if interface.addresses.len() < 32 {
                interface.addresses.push(InterfaceAddress {
                    address,
                    prefix_len: netmask,
                    family: IpFamily::V4,
                });
            }
        } else if let Some(rest) = trimmed.strip_prefix("inet6 ") {
            let mut parts = rest.split_whitespace();
            let Some(raw_address) = parts.next() else {
                continue;
            };
            let address = raw_address.split('%').next().unwrap_or(raw_address);
            let Ok(address) = address.parse::<IpAddr>() else {
                continue;
            };
            let tokens: Vec<&str> = parts.collect();
            let prefix_len = tokens
                .iter()
                .position(|token| *token == "prefixlen")
                .and_then(|index| tokens.get(index + 1))
                .and_then(|value| value.parse::<u8>().ok())
                .unwrap_or(64);
            if interface.addresses.len() < 32 {
                interface.addresses.push(InterfaceAddress {
                    address,
                    prefix_len,
                    family: IpFamily::V6,
                });
            }
        } else if trimmed.starts_with("status: active") {
            interface.running = true;
        }
    }
    result
}

fn prefix_from_netmask(raw: &str) -> Option<u8> {
    let raw = raw.trim();
    if let Some(hex) = raw.strip_prefix("0x") {
        let value = u32::from_str_radix(hex, 16).ok()?;
        if value == 0 {
            return Some(0);
        }
        return u8::try_from(value.leading_ones()).ok();
    }
    raw.parse::<u8>().ok()
}

pub fn parse_netstat(text: &str, family: IpFamily) -> (Vec<RouteEntry>, Vec<DefaultRoute>) {
    let mut routes = Vec::new();
    let mut defaults = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("Routing tables")
            || line.starts_with("Internet")
            || line.starts_with("Destination")
        {
            continue;
        }
        let columns: Vec<&str> = line.split_whitespace().collect();
        if columns.len() < 4 {
            continue;
        }
        let destination = columns[0];
        let gateway_raw = columns[1];
        let flags: Vec<String> = columns[2].chars().map(|flag| flag.to_string()).collect();
        let interface = columns[3].trim_end_matches('!').to_owned();
        let gateway =
            (gateway_raw != "link#" && !gateway_raw.starts_with("link#") && gateway_raw != "-")
                .then(|| gateway_raw.to_owned());

        if destination == "default" {
            if defaults.len() < 16 {
                defaults.push(DefaultRoute {
                    family,
                    gateway,
                    interface,
                    flags,
                });
            }
            continue;
        }
        if routes.len() >= MAX_ROUTES {
            continue;
        }
        let destination = parse_destination(destination);
        routes.push(RouteEntry {
            destination,
            gateway,
            interface,
            flags,
            family,
        });
    }
    (routes, defaults)
}

fn parse_destination(raw: &str) -> RouteDestination {
    if let Some((address_raw, prefix)) = raw.split_once('/') {
        if let (Ok(address), Ok(prefix_len)) = (address_raw.parse::<IpAddr>(), prefix.parse::<u8>())
        {
            return RouteDestination::Prefix {
                address,
                prefix_len,
            };
        }
        // macOS netstat prints abbreviated IPv4 networks with an explicit
        // prefix, e.g. `10.9.9/24` or `127/8`.
        let octets: Vec<&str> = address_raw.split('.').collect();
        if (1..=3).contains(&octets.len()) && octets.iter().all(|octet| octet.parse::<u8>().is_ok())
        {
            if let Ok(prefix_len) = prefix.parse::<u8>() {
                let mut full = address_raw.to_owned();
                while full.split('.').count() < 4 {
                    full.push_str(".0");
                }
                if let Ok(address) = full.parse::<IpAddr>() {
                    return RouteDestination::Prefix {
                        address,
                        prefix_len,
                    };
                }
            }
        }
        return RouteDestination::Unparsed {
            display: raw.to_owned(),
        };
    }
    if raw.contains(':') {
        let cleaned = raw.split('%').next().unwrap_or(raw);
        return match cleaned.parse::<IpAddr>() {
            Ok(address) => RouteDestination::Host { address },
            Err(_) => RouteDestination::Unparsed {
                display: raw.to_owned(),
            },
        };
    }
    let octets: Vec<&str> = raw.split('.').collect();
    if octets.len() == 4 {
        if let Ok(address) = raw.parse::<IpAddr>() {
            return RouteDestination::Host { address };
        }
    }
    if (1..=3).contains(&octets.len()) && octets.iter().all(|octet| octet.parse::<u8>().is_ok()) {
        let prefix_len = (octets.len() * 8) as u8;
        let mut full = raw.to_owned();
        while full.split('.').count() < 4 {
            full.push_str(".0");
        }
        if let Ok(address) = full.parse::<IpAddr>() {
            return RouteDestination::Prefix {
                address,
                prefix_len,
            };
        }
    }
    RouteDestination::Unparsed {
        display: raw.to_owned(),
    }
}

pub fn parse_dns(text: &str) -> Vec<DnsResolver> {
    let mut resolvers = Vec::new();
    let mut current: Option<DnsResolver> = None;
    let flush = |current: &mut Option<DnsResolver>, resolvers: &mut Vec<DnsResolver>| {
        if let Some(resolver) = current.take() {
            if !resolver.nameservers.is_empty() && resolvers.len() < MAX_RESOLVERS {
                resolvers.push(resolver);
            }
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("resolver #") {
            flush(&mut current, &mut resolvers);
            current = Some(DnsResolver {
                id: trimmed.trim_start_matches("resolver #").trim().to_owned(),
                domains: Vec::new(),
                nameservers: Vec::new(),
                interface: None,
                reachable: None,
            });
            continue;
        }
        let Some(resolver) = current.as_mut() else {
            continue;
        };
        if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim();
            let value = value.trim();
            if key == "domain" || key.starts_with("search domain") {
                if !value.is_empty() && resolver.domains.len() < 16 {
                    resolver.domains.push(value.to_owned());
                }
            } else if key.starts_with("nameserver") {
                let address = value.split('%').next().unwrap_or(value);
                if let Ok(address) = address.parse::<IpAddr>() {
                    if resolver.nameservers.len() < 8 {
                        resolver.nameservers.push(address);
                    }
                }
            } else if key == "if_index" {
                if let Some(start) = value.find('(') {
                    if let Some(end) = value[start + 1..].find(')') {
                        resolver.interface = Some(value[start + 1..start + 1 + end].to_owned());
                    }
                }
            } else if key == "reach" {
                let lowered = value.to_ascii_lowercase();
                if lowered.contains("reachable") {
                    resolver.reachable = Some(!lowered.contains("unreachable"));
                }
            }
        }
    }
    flush(&mut current, &mut resolvers);
    // The command prints the global configuration twice (summary + scoped
    // list). Deduplicate identical records while preserving system order.
    let mut seen = std::collections::BTreeSet::new();
    let mut unique = Vec::new();
    for resolver in resolvers {
        let key = format!(
            "{}|{}|{}",
            resolver.domains.join(","),
            resolver
                .nameservers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(","),
            resolver.interface.clone().unwrap_or_default()
        );
        if seen.insert(key) {
            unique.push(resolver);
        }
    }
    unique
}

pub fn parse_system_proxy(text: &str) -> SystemProxyConfig {
    let mut config = SystemProxyConfig::default();
    let mut http_enabled = false;
    let mut https_enabled = false;
    let mut socks_enabled = false;
    let mut http_host = None;
    let mut https_host = None;
    let mut socks_host = None;
    let mut http_port = None;
    let mut https_port = None;
    let mut socks_port = None;
    let mut in_exceptions = false;
    let mut pac_url = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("ExceptionsList") {
            in_exceptions = true;
            config.observed = true;
            continue;
        }
        if in_exceptions {
            if trimmed == "}" || trimmed.starts_with('}') {
                in_exceptions = false;
                continue;
            }
            if let Some((_, value)) = trimmed.split_once(':') {
                let value = value.trim();
                if !value.is_empty() && config.bypass.len() < 64 {
                    config.bypass.push(value.to_owned());
                }
            }
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if !key.is_empty() {
            config.observed = true;
        }
        match key {
            "HTTPEnable" => http_enabled = value == "1",
            "HTTPSEnable" => https_enabled = value == "1",
            "SOCKSEnable" => socks_enabled = value == "1",
            "HTTPProxy" => http_host = Some(value.to_owned()),
            "HTTPSProxy" => https_host = Some(value.to_owned()),
            "SOCKSProxy" => socks_host = Some(value.to_owned()),
            "HTTPPort" => http_port = value.parse::<u16>().ok(),
            "HTTPSPort" => https_port = value.parse::<u16>().ok(),
            "SOCKSPort" => socks_port = value.parse::<u16>().ok(),
            "ProxyAutoConfigURLString" => pac_url = Some(value.to_owned()),
            _ => {}
        }
    }
    if http_enabled {
        config.http = endpoint(http_host, http_port);
    }
    if https_enabled {
        config.https = endpoint(https_host, https_port);
    }
    if socks_enabled {
        config.socks = endpoint(socks_host, socks_port);
    }
    config.pac_url = pac_url;
    config
}

fn endpoint(host: Option<String>, port: Option<u16>) -> Option<ProxyEndpoint> {
    match (host, port) {
        (Some(host), Some(port)) if !host.is_empty() && port != 0 => {
            Some(ProxyEndpoint { host, port })
        }
        _ => None,
    }
}

pub fn parse_lsof(text: &str) -> Vec<ProxyListener> {
    let mut listeners = Vec::new();
    let mut pid = 0u32;
    let mut process = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('p') {
            pid = rest.trim().parse().unwrap_or(0);
            process.clear();
        } else if let Some(rest) = line.strip_prefix('c') {
            process = rest.trim().to_owned();
        } else if let Some(rest) = line.strip_prefix('n') {
            if pid == 0 {
                continue;
            }
            if let Some(address) = parse_lsof_address(rest.trim()) {
                if listeners.len() < MAX_LISTENERS {
                    listeners.push(ProxyListener {
                        pid,
                        process: process.clone(),
                        address,
                        loopback: address.ip().is_loopback(),
                    });
                }
            }
        }
    }
    listeners
}

fn parse_lsof_address(raw: &str) -> Option<SocketAddr> {
    if let Some(rest) = raw.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?.parse::<u16>().ok()?;
        return Some(SocketAddr::new(host.parse::<IpAddr>().ok()?, port));
    }
    let (host, port) = raw.rsplit_once(':')?;
    let port = port.parse::<u16>().ok()?;
    let host = match host {
        "*" => "0.0.0.0".to_owned(),
        other => other.to_owned(),
    };
    Some(SocketAddr::new(host.parse::<IpAddr>().ok()?, port))
}

pub fn parse_hardware_ports(text: &str) -> HashMap<String, InterfaceKind> {
    let mut map = HashMap::new();
    let mut port: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("Hardware Port:") {
            port = Some(value.trim().to_ascii_lowercase());
        } else if let Some(value) = trimmed.strip_prefix("Device:") {
            let device = value.trim();
            if let Some(port) = port.take() {
                let kind = if port.contains("wi-fi") || port.contains("airport") {
                    InterfaceKind::Wifi
                } else if port.contains("ethernet") {
                    InterfaceKind::Ethernet
                } else if port.contains("bridge") {
                    InterfaceKind::Bridge
                } else {
                    InterfaceKind::Other
                };
                map.insert(device.to_owned(), kind);
            }
        }
    }
    map
}

#[cfg(target_os = "macos")]
async fn connected_vpns(
    runner: &dyn CommandRunner,
    limitations: &mut Vec<String>,
) -> Vec<VpnProvider> {
    let list = match runner.run("/usr/sbin/scutil", &["--nc", "list"]).await {
        Ok(output) if output.status == 0 && !output.stdout.trim().is_empty() => output.stdout,
        _ => {
            bounded_push(
                limitations,
                "VPN services could not be read".to_owned(),
                MAX_LIMITATIONS,
            );
            return Vec::new();
        }
    };
    let mut services = Vec::new();
    for line in list.lines() {
        let Some(rest) = line
            .trim_start_matches([' ', '*', '\t'])
            .strip_prefix("(Connected)")
        else {
            continue;
        };
        let Some((prefix, quoted)) = rest.split_once('"') else {
            bounded_push(
                limitations,
                "Unreadable connected service".to_owned(),
                MAX_LIMITATIONS,
            );
            continue;
        };
        let mut fields = prefix.split_whitespace();
        let id = fields.next().unwrap_or_default();
        if !matches!(fields.next(), Some("VPN" | "IPSec" | "PPP")) {
            continue;
        }
        let name = quoted
            .rsplit_once('"')
            .map(|(name, _)| name.trim())
            .unwrap_or_default();
        if id.len() != 36
            || !id.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
            || name.is_empty()
            || name.len() > 512
            || name.chars().any(char::is_control)
        {
            bounded_push(
                limitations,
                "Invalid VPN service identifier or name".to_owned(),
                MAX_LIMITATIONS,
            );
            continue;
        }
        if services.len() == MAX_INTERFACES {
            bounded_push(
                limitations,
                "VPN service list truncated".to_owned(),
                MAX_LIMITATIONS,
            );
            break;
        }
        let interface = match runner
            .run("/usr/sbin/scutil", &["--nc", "status", id])
            .await
        {
            Ok(output) if output.status == 0 => {
                let mut lines = output.stdout.lines();
                match lines.next().map(str::trim) {
                    Some("Connected") => connected_interface(lines),
                    Some("Disconnected" | "Disconnecting" | "Connecting") => continue,
                    _ => None,
                }
            }
            _ => None,
        };
        let ownership = if interface.is_some() {
            ProviderOwnership::Observed
        } else {
            bounded_push(
                limitations,
                "VPN interface mapping unavailable or ambiguous".to_owned(),
                MAX_LIMITATIONS,
            );
            ProviderOwnership::Unknown
        };
        services.push(VpnProvider {
            id: id.to_owned(),
            name: name.to_owned(),
            installed: true,
            running: true,
            pids: Vec::new(),
            ownership,
            interface,
            notes: Vec::new(),
        });
    }
    services
}

// Only the address-family dictionaries describe the tunnel. StartMessage
// and other dictionaries may refer to different interfaces.
#[cfg(target_os = "macos")]
fn connected_interface<'a>(lines: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut in_ip = false;
    let mut interface = None;
    for line in lines {
        if !line.starts_with("    ") {
            in_ip = matches!(
                line.trim(),
                "IPv4 : <dictionary> {" | "IPv6 : <dictionary> {"
            );
        } else if in_ip {
            if let Some(value) = line.strip_prefix("    InterfaceName : ") {
                let name = value.trim();
                if name.is_empty()
                    || name.len() > 64
                    || interface.is_some_and(|previous| previous != name)
                {
                    return None;
                }
                interface = Some(name);
            }
        }
    }
    interface.map(str::to_owned)
}

/// Read this process's proxy environment. Credentials are stripped; only the
/// endpoint and variable names are retained.
pub fn inspect_proxy_environment() -> ProxyEnvironment {
    let mut environment = ProxyEnvironment::default();
    let mut record = |name: &str, value: Option<&str>| {
        let Some(value) = value else {
            return;
        };
        environment.variables.push(name.to_owned());
        if name.eq_ignore_ascii_case("no_proxy") {
            environment.no_proxy = value
                .split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .take(64)
                .map(str::to_owned)
                .collect();
            return;
        }
        if let Some((endpoint, scheme)) = parse_proxy_url(value) {
            if name.eq_ignore_ascii_case("http_proxy") {
                environment.http = Some(endpoint);
            } else if name.eq_ignore_ascii_case("https_proxy") {
                environment.https = Some(endpoint);
            } else if name.eq_ignore_ascii_case("all_proxy") {
                environment.all = Some(endpoint);
                environment.all_scheme = Some(scheme);
            }
        }
    };
    record("http_proxy", std::env::var("http_proxy").ok().as_deref());
    record("HTTP_PROXY", std::env::var("HTTP_PROXY").ok().as_deref());
    record("https_proxy", std::env::var("https_proxy").ok().as_deref());
    record("HTTPS_PROXY", std::env::var("HTTPS_PROXY").ok().as_deref());
    record("all_proxy", std::env::var("all_proxy").ok().as_deref());
    record("ALL_PROXY", std::env::var("ALL_PROXY").ok().as_deref());
    record("no_proxy", std::env::var("no_proxy").ok().as_deref());
    record("NO_PROXY", std::env::var("NO_PROXY").ok().as_deref());
    environment.variables.sort();
    environment.variables.dedup();
    environment
}

fn parse_proxy_url(value: &str) -> Option<(ProxyEndpoint, ProxyScheme)> {
    let value = value.trim();
    let (scheme, rest) = value.split_once("://")?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "http" => ProxyScheme::Http,
        "https" => ProxyScheme::Https,
        "socks5" => ProxyScheme::Socks5,
        "socks5h" => ProxyScheme::Socks5h,
        _ => return None,
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    if host_port.starts_with('[') {
        let (host, tail) = host_port.strip_prefix('[')?.split_once(']')?;
        let port = tail.strip_prefix(':')?.parse::<u16>().ok()?;
        return (port != 0).then(|| {
            (
                ProxyEndpoint {
                    host: host.to_owned(),
                    port,
                },
                scheme,
            )
        });
    }
    let (host, port) = host_port.rsplit_once(':')?;
    let port = port.parse::<u16>().ok()?;
    if host.is_empty() || port == 0 {
        return None;
    }
    Some((
        ProxyEndpoint {
            host: host.to_owned(),
            port,
        },
        scheme,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_interfaces_and_addresses() {
        let text = "\
lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
\tinet 127.0.0.1 netmask 0xff000000
\tinet6 ::1 prefixlen 128
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.1.42 netmask 0xffffff00 broadcast 192.168.1.255
\tinet6 fe80::1c2d:3e4f%en0 prefixlen 64 secured scopeid 0x6
\tstatus: active
utun9: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
\tinet 198.18.0.2 --> 198.18.0.2 netmask 0xfffffe00
";
        let interfaces = parse_ifconfig(text);
        assert_eq!(interfaces.len(), 3);
        assert_eq!(interfaces[0].name, "lo0");
        assert_eq!(interfaces[0].kind, InterfaceKind::Loopback);
        assert!(interfaces[0].up && interfaces[0].running);
        assert_eq!(interfaces[1].name, "en0");
        assert_eq!(interfaces[1].mtu, Some(1500));
        assert_eq!(interfaces[1].addresses.len(), 2);
        assert_eq!(interfaces[1].addresses[0].prefix_len, 24);
        assert_eq!(interfaces[1].addresses[1].family, IpFamily::V6);
        assert_eq!(interfaces[2].kind, InterfaceKind::Utun);
    }

    #[test]
    fn abbreviated_ipv4_prefix_with_explicit_mask_is_parsed() {
        let v4 = "\
Routing tables

Internet:
Destination        Gateway            Flags        Netif Expire
default            10.9.9.1           UGScg        en1
10.9.9/24          link#17            UCS          en1
10.9.9.3/32        10.9.9.1           UGSc         en1
";
        let (routes, _) = parse_netstat(v4, IpFamily::V4);
        assert!(routes.iter().any(|route| matches!(
            route.destination,
            RouteDestination::Prefix { prefix_len: 24, address }
                if address == "10.9.9.0".parse::<IpAddr>().unwrap()
        )));
        assert!(routes.iter().any(|route| matches!(
            route.destination,
            RouteDestination::Prefix { prefix_len: 32, address }
                if address == "10.9.9.3".parse::<IpAddr>().unwrap()
        )));
        assert!(!routes
            .iter()
            .any(|route| matches!(route.destination, RouteDestination::Unparsed { .. })));
    }

    #[test]
    fn parses_default_and_network_routes() {
        let v4 = "\
Routing tables

Internet:
Destination        Gateway            Flags        Netif Expire
default            192.168.1.1        UGScg        en0
127                127.0.0.1          UCS          lo0
192.168.1          link#5             UCS          en0      !
10.8.0.0/24        10.8.0.1           UGSc         utun9
";
        let (routes, defaults) = parse_netstat(v4, IpFamily::V4);
        assert_eq!(defaults.len(), 1);
        assert_eq!(defaults[0].interface, "en0");
        assert_eq!(defaults[0].gateway.as_deref(), Some("192.168.1.1"));
        assert!(routes.iter().any(|route| matches!(
            route.destination,
            RouteDestination::Prefix { prefix_len: 8, .. }
        )));
        assert!(routes.iter().any(|route| matches!(
            route.destination,
            RouteDestination::Prefix { prefix_len: 24, .. }
        )));
    }

    #[test]
    fn parses_ipv6_default_route() {
        let v6 = "\
Internet6:
Destination                             Gateway                                 Flags         Netif Expire
default                                 fe80::1%en0                             UGc             en0
::1                                     ::1                                     UHL             lo0
fd7a:115c:a1e0::/48                      link#24                                 UCS             utun9
";
        let (routes, defaults) = parse_netstat(v6, IpFamily::V6);
        assert_eq!(defaults.len(), 1);
        assert_eq!(defaults[0].interface, "en0");
        assert!(routes.iter().any(|route| route.family == IpFamily::V6));
    }

    #[test]
    fn parses_scutil_dns_and_deduplicates() {
        let text = "\
DNS configuration

resolver #1
  nameserver[0] : 192.168.1.1
  if_index : 14 (en0)
  flags    : Request A records
  reach    : 0x00000002 (Reachable)

resolver #2
  domain   : local
  nameserver[0] : 192.168.1.1
  flags    : Request A records
  reach    : 0x00000002 (Reachable)

DNS configuration (for scoped queries)

resolver #1
  nameserver[0] : 192.168.1.1
  if_index : 14 (en0)
  flags    : Request A records
  reach    : 0x00000002 (Reachable)
";
        let resolvers = parse_dns(text);
        assert_eq!(resolvers.len(), 2);
        assert_eq!(resolvers[0].nameservers[0].to_string(), "192.168.1.1");
        assert_eq!(resolvers[0].interface.as_deref(), Some("en0"));
        assert_eq!(resolvers[0].reachable, Some(true));
        assert_eq!(resolvers[1].domains, vec!["local"]);
    }

    #[test]
    fn parses_system_proxy_and_exceptions() {
        let text = "\
<dictionary> {
  ExceptionsList : <array> {
    0 : *.local
    1 : 169.254/16
  }
  HTTPEnable : 1
  HTTPPort : 7898
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7898
  HTTPSProxy : 127.0.0.1
  ProxyAutoConfigEnable : 0
  SOCKSEnable : 0
  SOCKSPort : 1080
  SOCKSProxy : 127.0.0.1
}";
        let proxy = parse_system_proxy(text);
        assert!(proxy.observed);
        assert_eq!(
            proxy.http,
            Some(ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port: 7898
            })
        );
        assert_eq!(
            proxy.https.as_ref().map(ProxyEndpoint::label),
            Some("127.0.0.1:7898".to_owned())
        );
        assert!(proxy.socks.is_none());
        assert_eq!(proxy.bypass, vec!["*.local", "169.254/16"]);
    }

    #[test]
    fn parses_listeners_and_rejects_non_numeric_ports() {
        let text = "\
p269
cefanapp
n127.0.0.1:7898
n[::1]:7898
n*:7000
p999
cnode
nnot-a-port
";
        let listeners = parse_lsof(text);
        assert_eq!(listeners.len(), 3);
        assert_eq!(listeners[0].address.to_string(), "127.0.0.1:7898");
        assert!(listeners[0].loopback);
        assert_eq!(listeners[1].address.to_string(), "[::1]:7898");
        assert!(!listeners[2].loopback);
    }

    #[test]
    fn parses_proxy_environment_without_credentials() {
        assert_eq!(
            parse_proxy_url("http://user:secret@127.0.0.1:7898/path"),
            Some((
                ProxyEndpoint {
                    host: "127.0.0.1".to_owned(),
                    port: 7898
                },
                ProxyScheme::Http
            ))
        );
        assert_eq!(
            parse_proxy_url("socks5://[::1]:1080"),
            Some((
                ProxyEndpoint {
                    host: "::1".to_owned(),
                    port: 1080
                },
                ProxyScheme::Socks5
            ))
        );
        assert_eq!(parse_proxy_url("ftp://127.0.0.1:21"), None);
        assert_eq!(parse_proxy_url("http://127.0.0.1"), None);
    }

    #[test]
    fn hardware_port_classification_is_explicit() {
        let text = "\
Hardware Port: Wi-Fi
Device: en0
Ethernet Address: aa:bb:cc:dd:ee:ff

Hardware Port: Ethernet
Device: en5
Ethernet Address: 11:22:33:44:55:66
";
        let map = parse_hardware_ports(text);
        assert_eq!(map.get("en0"), Some(&InterfaceKind::Wifi));
        assert_eq!(map.get("en5"), Some(&InterfaceKind::Ethernet));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn dynamic_detection_drops_services_disconnected_during_collection() {
        struct Race;
        #[async_trait]
        impl CommandRunner for Race {
            async fn run(&self, _: &str, args: &[&str]) -> Result<CommandOutput, MeshError> {
                let stdout = match args {
                    ["--nc", "list"] => {
                        r#"* (Connected) 01234567-89AB-CDEF-0123-456789ABCDEF VPN "Just closed" [VPN]"#
                    }
                    ["--nc", "status", _] => "Disconnected",
                    _ => "",
                };
                Ok(CommandOutput {
                    status: 0,
                    stdout: stdout.to_owned(),
                })
            }
        }
        assert!(collect(&Race, None).await.unwrap().vpn_providers.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn dynamic_detection_uses_only_connected_system_services_and_their_interfaces() {
        struct Fixture;
        #[async_trait]
        impl CommandRunner for Fixture {
            async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, MeshError> {
                let stdout = match (program, args) {
                    ("/bin/ps", _) => "42 /Applications/Clash.app/Contents/MacOS/Clash",
                    (_, ["--nc", "list"]) => r#"Available network connection services in the current set (*=enabled):
* (Connected)      01234567-89AB-CDEF-0123-456789ABCDEF VPN (org.example.custom) "Office Link" [VPN:org.example.custom]
* (Disconnected)   11234567-89AB-CDEF-0123-456789ABCDEF VPN (org.example.old) "Old Link" [VPN:org.example.old]
* (Connected)      21234567-89AB-CDEF-0123-456789ABCDEF VPN (org.example.other) "No binding" [VPN:org.example.other]"#,
                    (_, ["--nc", "status", "01234567-89AB-CDEF-0123-456789ABCDEF"]) =>
                        "Connected\n  IPv4 : <dictionary> {\n    InterfaceName : utun42\n  }\n  IPv6 : <dictionary> {\n    InterfaceName : utun42\n  }",
                    (_, ["--nc", "status", "21234567-89AB-CDEF-0123-456789ABCDEF"]) =>
                        "Connected\n  StartMessage : <dictionary> {\n    InterfaceName : en0\n  }",
                    _ => "",
                };
                Ok(CommandOutput {
                    status: 0,
                    stdout: stdout.to_owned(),
                })
            }
        }
        let snapshot = collect(&Fixture, None).await.unwrap();
        let services = snapshot.vpn_providers;
        assert_eq!(
            services
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["Office Link", "No binding"]
        );
        assert!(services[0].running && services[0].pids.is_empty());
        assert_eq!(services[0].ownership, ProviderOwnership::Observed);
        assert_eq!(
            serde_json::to_value(&services[0]).unwrap()["interface"],
            "utun42"
        );
        assert_eq!(services[1].ownership, ProviderOwnership::Unknown);
        assert!(snapshot
            .limitations
            .iter()
            .any(|text| text.contains("VPN interface mapping unavailable")));
    }
}
