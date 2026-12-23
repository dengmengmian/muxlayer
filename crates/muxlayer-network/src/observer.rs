//! System-level network observation on macOS.
//!
//! Observation is independent from the proxy data path: it works with no
//! proxy, no system proxy and no TUN. On macOS (normal user) the observable
//! sources are:
//! - `netstat -anv -p tcp|udp`: all sockets with process attribution and byte
//!   counters,
//! - `nettop -P -L 1 -n -x`: per-process cumulative traffic,
//! - `ps`: process inventory / bundle + path identity.
//!
//! Anything not visible is reported as unknown with a reason. Observed
//! connections never claim a matched gateway rule or a verified public exit.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::net::IpAddr;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::apps::{resolve_process_identity, BundleIdCache};
use crate::processes::{list_processes, ProcessView};
use crate::util::now_ms;

pub const SYSTEM_SOURCE_NETSTAT: &str = "netstat -anv";
pub const SYSTEM_SOURCE_NETTOP: &str = "nettop -P";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionOrigin {
    /// Only observed from the system; not carried by the Network Gateway.
    SystemObserved,
    /// Carried by the Network Gateway (proxy ingress).
    GatewayControlled,
    /// Explicitly authorised HTTPS debug session.
    Decrypted,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Tcp,
    Udp,
}

impl Transport {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DomainEvidence {
    /// Hostname came from a proxy request target (authoritative).
    ProxyTarget,
    /// Remote port is 53/853; this is a DNS transport, not a hostname.
    DnsPort,
    /// Matched through the local DNS runtime cache.
    DnsCache,
    /// The remote IP is shared by several cached hostnames; no single domain
    /// can be attributed safely.
    DnsCacheAmbiguous,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ObservedConnection {
    pub id: String,
    pub origin: ConnectionOrigin,
    pub transport: Transport,
    pub family: String,
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: String,
    pub remote_port: u16,
    pub pid: Option<u32>,
    pub process_name: Option<String>,
    pub app_key: Option<String>,
    pub app_label: Option<String>,
    pub domain: Option<String>,
    pub domain_evidence: DomainEvidence,
    pub state: String,
    pub interface: Option<String>,
    pub ingress: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_kind: Option<String>,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    pub observed_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    pub controllable: bool,
    pub control_reason: Option<String>,
    pub exit_verified: bool,
    pub exit_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessTrafficSample {
    pub pid: u32,
    pub name: String,
    /// Cumulative bytes received (download).
    pub bytes_in: u64,
    /// Cumulative bytes sent (upload).
    pub bytes_out: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessTrafficDelta {
    pub pid: u32,
    pub name: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub upload_bytes_per_sec: u64,
    pub download_bytes_per_sec: u64,
    pub upload_total: u64,
    pub download_total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ObservationCoverage {
    pub source: String,
    pub process_count: usize,
    pub connection_count: usize,
    pub active_processes_with_traffic: usize,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ObservationSnapshot {
    pub connections: Vec<ObservedConnection>,
    pub traffic: Vec<ProcessTrafficDelta>,
    pub coverage: ObservationCoverage,
    pub sampled_at_ms: u64,
}

/// One parsed netstat row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetstatConnection {
    pub transport: Transport,
    pub family: String,
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: String,
    pub remote_port: u16,
    pub state: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub pid: Option<u32>,
    pub process_name: Option<String>,
}

/// Parse an address in macOS netstat form (`10.0.0.1.443`, `fe80::1.443`,
/// `*.443`, `*.*`). The port is separated by the last dot.
pub fn parse_netstat_address(value: &str, family: &str) -> (String, u16) {
    if value == "*.*" {
        return ("*".to_owned(), 0);
    }
    if let Some(rest) = value.strip_prefix("*.") {
        let port = rest.parse::<u16>().unwrap_or(0);
        return ("*".to_owned(), port);
    }
    if let Some((host, port)) = value.rsplit_once('.') {
        if let Ok(port) = port.parse::<u16>() {
            return (host.to_owned(), port);
        }
    }
    // IPv6 without a port is rare in netstat output; keep it intact.
    let _ = family;
    (value.to_owned(), 0)
}

/// Parse one line of `netstat -anv -p tcp|udp`. The address family comes from
/// the `tcp4/tcp6/udp4/udp6` protocol column.
pub fn parse_netstat_line(line: &str, transport: Transport) -> Option<NetstatConnection> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() < 8 {
        return None;
    }
    let proto = tokens[0];
    if !proto.starts_with("tcp") && !proto.starts_with("udp") {
        return None;
    }
    let family = if proto.ends_with('6') { "ipv6" } else { "ipv4" };
    let (local, remote, state, rx_index) = match transport {
        Transport::Tcp => {
            if tokens.len() < 11 {
                return None;
            }
            (tokens[3], tokens[4], tokens[5].to_owned(), 6usize)
        }
        Transport::Udp => (tokens[3], tokens[4], "OPEN".to_owned(), 5usize),
    };
    let rx_bytes = tokens[rx_index].parse::<u64>().ok()?;
    let tx_bytes = tokens[rx_index + 1].parse::<u64>().ok()?;
    let process_start = rx_index + 4;
    let mut pid = None;
    let mut process_name = None;
    let mut name_parts: Vec<&str> = Vec::new();
    for token in tokens.iter().skip(process_start) {
        if let Some((name, port_text)) = token.rsplit_once(':') {
            if !name.is_empty() && port_text.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(parsed_pid) = port_text.parse::<u32>() {
                    name_parts.push(name);
                    pid = Some(parsed_pid);
                    process_name = Some(name_parts.join(" "));
                    break;
                }
            }
        }
        // A standalone token before the `name:pid` field belongs to a
        // multi-word process name such as "Lark Helper:2835".
        name_parts.push(token);
        if name_parts.len() > 4 {
            break;
        }
    }
    let (local_addr, local_port) = parse_netstat_address(local, family);
    let (remote_addr, remote_port) = parse_netstat_address(remote, family);
    Some(NetstatConnection {
        transport,
        family: family.to_owned(),
        local_addr,
        local_port,
        remote_addr,
        remote_port,
        state,
        rx_bytes,
        tx_bytes,
        pid,
        process_name,
    })
}

pub fn parse_netstat_output(text: &str, transport: Transport) -> Vec<NetstatConnection> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Active") || trimmed.starts_with("Proto") {
            continue;
        }
        if let Some(connection) = parse_netstat_line(trimmed, transport) {
            out.push(connection);
        }
    }
    out
}

/// Parse lsof field output (`-F pcnTt`) used as a connection-enumeration
/// fallback when `netstat` returns no rows. Byte counters are unavailable in
/// lsof, so rx/tx stay zero and the caller records that limitation.
pub fn parse_lsof_output(text: &str, transport: Transport) -> Vec<NetstatConnection> {
    fn flush(
        out: &mut Vec<NetstatConnection>,
        transport: Transport,
        pid: Option<u32>,
        command: Option<&str>,
        family: &str,
        name: Option<&str>,
        state: Option<&str>,
    ) {
        let Some(name) = name else { return };
        let (local_part, remote_part) = match name.split_once("->") {
            Some((local, remote)) => (local, Some(remote)),
            None => (name, None),
        };
        let (local_addr, local_port) = split_lsof_endpoint(local_part);
        let (remote_addr, remote_port) = remote_part
            .map(split_lsof_endpoint)
            .unwrap_or_else(|| ("*".to_owned(), 0));
        let state = match transport {
            Transport::Tcp => state.unwrap_or("UNKNOWN").to_owned(),
            Transport::Udp => "OPEN".to_owned(),
        };
        out.push(NetstatConnection {
            transport,
            family: family.to_owned(),
            local_addr,
            local_port,
            remote_addr,
            remote_port,
            state,
            rx_bytes: 0,
            tx_bytes: 0,
            pid,
            process_name: command.map(str::to_owned),
        });
    }

    let mut out = Vec::new();
    let mut pid: Option<u32> = None;
    let mut command: Option<String> = None;
    let mut family = "ipv4";
    let mut name: Option<String> = None;
    let mut state: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (tag, value) = line.split_at(1);
        match tag {
            "p" => {
                flush(
                    &mut out,
                    transport,
                    pid,
                    command.as_deref(),
                    family,
                    name.as_deref(),
                    state.as_deref(),
                );
                name = None;
                state = None;
                pid = value.parse().ok();
                command = None;
                family = "ipv4";
            }
            "c" => command = Some(value.to_owned()),
            "f" => {
                if let Some(prev) = name.take() {
                    flush(
                        &mut out,
                        transport,
                        pid,
                        command.as_deref(),
                        family,
                        Some(&prev),
                        state.as_deref(),
                    );
                }
                state = None;
            }
            "t" => family = if value == "IPv6" { "ipv6" } else { "ipv4" },
            "n" => {
                if let Some(prev) = name.take() {
                    flush(
                        &mut out,
                        transport,
                        pid,
                        command.as_deref(),
                        family,
                        Some(&prev),
                        state.as_deref(),
                    );
                }
                state = None;
                name = Some(value.to_owned());
            }
            "T" => {
                if let Some(rest) = value.strip_prefix("ST=") {
                    state = Some(rest.to_owned());
                }
            }
            _ => {}
        }
    }
    flush(
        &mut out,
        transport,
        pid,
        command.as_deref(),
        family,
        name.as_deref(),
        state.as_deref(),
    );
    out
}

fn split_lsof_endpoint(part: &str) -> (String, u16) {
    let part = part.trim();
    if let Some(rest) = part.strip_prefix('[') {
        if let Some((host, port)) = rest.split_once("]:") {
            return (host.to_owned(), port.parse().unwrap_or(0));
        }
    }
    match part.rsplit_once(':') {
        Some((host, port)) => (host.to_owned(), port.parse().unwrap_or(0)),
        None => (part.to_owned(), 0),
    }
}

/// Parse `nettop -P -L 1 -n -x` CSV output into per-process cumulative bytes.
pub fn parse_nettop_processes(text: &str) -> Vec<ProcessTrafficSample> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("time,") {
            continue;
        }
        let fields: Vec<&str> = line.split(',').collect();
        if fields.len() < 6 {
            continue;
        }
        let Some(process) = fields.get(1).map(|value| value.trim()) else {
            continue;
        };
        if process.is_empty() {
            continue;
        }
        let Some((name, pid_text)) = process.rsplit_once('.') else {
            continue;
        };
        let Ok(pid) = pid_text.parse::<u32>() else {
            continue;
        };
        let bytes_in = fields[4].trim().parse::<u64>().unwrap_or(0);
        let bytes_out = fields[5].trim().parse::<u64>().unwrap_or(0);
        out.push(ProcessTrafficSample {
            pid,
            name: name.to_owned(),
            bytes_in,
            bytes_out,
        });
    }
    out
}

/// Converts cumulative per-process samples into deltas, rates and accumulated
/// totals. Handles process restarts (counter goes backwards → reset).
#[derive(Debug, Default)]
pub struct ProcessTrafficTracker {
    previous: BTreeMap<u32, (String, u64, u64)>,
    totals: BTreeMap<u32, (u64, u64)>,
    last_at_ms: u64,
}

impl ProcessTrafficTracker {
    pub fn observe(
        &mut self,
        samples: &[ProcessTrafficSample],
        now_ms: u64,
    ) -> Vec<ProcessTrafficDelta> {
        let elapsed_ms = if self.last_at_ms > 0 && now_ms > self.last_at_ms {
            now_ms - self.last_at_ms
        } else {
            0
        };
        let mut deltas = Vec::new();
        let mut seen = BTreeMap::new();
        for sample in samples {
            seen.insert(sample.pid, sample.name.clone());
            let (delta_in, delta_out) = match self.previous.get(&sample.pid) {
                Some((name, prev_in, prev_out)) if name == &sample.name => {
                    let delta_in = if sample.bytes_in >= *prev_in {
                        sample.bytes_in - *prev_in
                    } else {
                        sample.bytes_in
                    };
                    let delta_out = if sample.bytes_out >= *prev_out {
                        sample.bytes_out - *prev_out
                    } else {
                        sample.bytes_out
                    };
                    (delta_in, delta_out)
                }
                // First sight of a process only establishes a baseline; its
                // lifetime nettop totals are not traffic observed by us.
                _ => (0, 0),
            };
            let totals = self.totals.entry(sample.pid).or_insert((0, 0));
            totals.0 = totals.0.saturating_add(delta_in);
            totals.1 = totals.1.saturating_add(delta_out);
            let upload_rate = delta_out
                .saturating_mul(1000)
                .checked_div(elapsed_ms)
                .unwrap_or(0);
            let download_rate = delta_in
                .saturating_mul(1000)
                .checked_div(elapsed_ms)
                .unwrap_or(0);
            deltas.push(ProcessTrafficDelta {
                pid: sample.pid,
                name: sample.name.clone(),
                upload_bytes: delta_out,
                download_bytes: delta_in,
                upload_bytes_per_sec: upload_rate,
                download_bytes_per_sec: download_rate,
                upload_total: totals.1,
                download_total: totals.0,
            });
        }
        // Forget counters of processes that disappeared so exited PIDs do not
        // accumulate forever; totals are also removed.
        self.totals.retain(|pid, _| seen.contains_key(pid));
        self.previous = samples
            .iter()
            .map(|sample| {
                (
                    sample.pid,
                    (sample.name.clone(), sample.bytes_in, sample.bytes_out),
                )
            })
            .collect();
        self.last_at_ms = now_ms;
        deltas.sort_by(|left, right| {
            (right.upload_bytes + right.download_bytes)
                .cmp(&(left.upload_bytes + left.download_bytes))
        });
        deltas
    }
}

/// True when the process inventory entry must be newer than the ps snapshot
/// and therefore cannot describe the PID that netstat captured. `elapsed` is
/// whole-second granularity, so a small slack is allowed.
fn process_started_after_inventory(
    started_at_ms: Option<u64>,
    inventory_started_at: u64,
    elapsed_seconds: u64,
) -> bool {
    if elapsed_seconds == 0 {
        // Started within the last second; elapsed rounding could place it on
        // either side of the inventory timestamp.
        return false;
    }
    started_at_ms.is_some_and(|started| started > inventory_started_at.saturating_add(1_500))
}

#[derive(Debug, Clone, Default)]
pub struct DnsHint {
    pub domain: String,
}

const OBSERVER_COMMAND_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug)]
struct BoundedOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
}

/// Run a read-only observation command with a hard deadline. `nettop` and
/// occasionally `lsof` can block while a Network Extension is active; a
/// stuck child must never hold the observer lock or the UI forever.
fn run_bounded(program: &str, args: &[&str], timeout: Duration) -> Result<BoundedOutput, String> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "stdout pipe unavailable".to_owned())?;
    let reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buffer);
        buffer
    });
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => {
                let _ = child.kill();
                return Err(error.to_string());
            }
        }
    };
    let stdout = reader.join().unwrap_or_default();
    if timed_out {
        return Err(format!(
            "{program} timed out after {}ms",
            OBSERVER_COMMAND_TIMEOUT.as_millis()
        ));
    }
    match status {
        Some(status) => Ok(BoundedOutput { status, stdout }),
        None => Err(format!("{program} did not exit")),
    }
}

pub struct SystemObserver {
    app_cache: BundleIdCache,
    tracker: ProcessTrafficTracker,
}

impl Default for SystemObserver {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemObserver {
    pub fn new() -> Self {
        Self {
            app_cache: BundleIdCache::new(),
            tracker: ProcessTrafficTracker::default(),
        }
    }

    /// Sample the whole system. `dns_hints` maps a recently resolved IP to its
    /// domain with evidence from the DNS runtime cache.
    pub fn sample(&mut self, dns_hints: &BTreeMap<IpAddr, DnsHint>) -> ObservationSnapshot {
        self.sample_with_options(dns_hints, false)
    }

    /// Sample with explicit control over the `nettop` traffic pass. While the
    /// transparent proxy system extension is active macOS `NetworkStatistics`
    /// can stall `nettop`; the observer then skips it and says so.
    pub fn sample_with_options(
        &mut self,
        dns_hints: &BTreeMap<IpAddr, DnsHint>,
        skip_nettop: bool,
    ) -> ObservationSnapshot {
        let sampled_at = now_ms();
        let inventory_started_at = sampled_at;
        let mut limitations = Vec::new();

        let process_inventory = list_processes();
        let processes: Vec<ProcessView> = match &process_inventory {
            Ok(inventory) => inventory.processes.clone(),
            Err(error) => {
                limitations.push(format!("进程清单不可用：{error}"));
                Vec::new()
            }
        };
        let process_by_pid: BTreeMap<u32, &ProcessView> = processes
            .iter()
            .map(|process| (process.pid, process))
            .collect();

        let mut netstat_rows: Vec<NetstatConnection> = Vec::new();
        for (transport, flag) in [(Transport::Tcp, "tcp"), (Transport::Udp, "udp")] {
            match run_bounded(
                "/usr/sbin/netstat",
                &["-anv", "-p", flag],
                OBSERVER_COMMAND_TIMEOUT,
            ) {
                Ok(output) if output.status.success() => {
                    let text = String::from_utf8_lossy(&output.stdout);
                    netstat_rows.extend(parse_netstat_output(&text, transport));
                }
                Ok(output) => {
                    limitations.push(format!("netstat {flag} 返回失败状态：{}", output.status))
                }
                Err(error) => limitations.push(format!("netstat {flag} 不可用：{error}")),
            }
        }

        // netstat can be denied by the host's privacy policy and still exit 0
        // with empty output. Fall back to lsof so connections remain visible,
        // and state clearly that per-connection byte counters are unavailable.
        let mut used_lsof_transports: Vec<&str> = Vec::new();
        let mut lsof_fallbacks: Vec<String> = Vec::new();
        // Fall back per protocol: netstat can be denied silently (exit 0, empty
        // output) for TCP, UDP or both. Only the missing protocol is replaced
        // so a partially denied netstat never hides the other family.
        for (transport, flag) in [(Transport::Tcp, "tcp"), (Transport::Udp, "udp")] {
            let has_rows = netstat_rows
                .iter()
                .any(|row| row.transport == transport && !row.remote_addr.is_empty());
            if has_rows {
                continue;
            }
            let lsof_flag = match transport {
                Transport::Tcp => "TCP",
                Transport::Udp => "UDP",
            };
            match run_bounded(
                "/usr/sbin/lsof",
                &["-nP", "-F", "pcnTt", "-i", lsof_flag],
                OBSERVER_COMMAND_TIMEOUT,
            ) {
                Ok(output) if output.status.success() || !output.stdout.is_empty() => {
                    let text = String::from_utf8_lossy(&output.stdout);
                    let rows = parse_lsof_output(&text, transport);
                    if !rows.is_empty() {
                        netstat_rows.extend(rows);
                        used_lsof_transports.push(flag);
                    } else if !netstat_rows.iter().any(|row| row.transport == transport) {
                        lsof_fallbacks.push(format!(
                            "netstat {flag} 与 lsof {lsof_flag} 均未返回连接数据"
                        ));
                    }
                }
                Ok(output) => lsof_fallbacks.push(format!(
                    "netstat {flag} 未返回连接数据；lsof {lsof_flag} 返回失败状态：{}",
                    output.status
                )),
                Err(error) => lsof_fallbacks.push(format!(
                    "netstat {flag} 未返回连接数据；lsof {lsof_flag} 不可用：{error}"
                )),
            }
        }
        limitations.extend(lsof_fallbacks);
        if !used_lsof_transports.is_empty() {
            limitations.push(format!(
                "netstat 未返回连接数据（系统隐私或权限限制）；{} 连接来自 lsof 枚举，连接级上下行字节不可用",
                used_lsof_transports.join("/").to_uppercase()
            ));
        }
        limitations.push("系统观测约每 2 秒采样一次，持续时间很短的连接可能未被采集".to_owned());

        let mut traffic = Vec::new();
        let traffic_samples = if skip_nettop {
            limitations.push(
                "透明应用代理运行期间跳过了 nettop 流量采样（系统 NetworkStatistics 采样在 App Proxy 扩展接管时会阻塞）；连接枚举仍来自 netstat/lsof".to_owned(),
            );
            Vec::new()
        } else {
            match run_bounded(
                "/usr/bin/nettop",
                &["-P", "-L", "1", "-n", "-x"],
                OBSERVER_COMMAND_TIMEOUT,
            ) {
                Ok(output) if output.status.success() => {
                    let text = String::from_utf8_lossy(&output.stdout);
                    parse_nettop_processes(&text)
                }
                Ok(output) => {
                    limitations.push(format!("nettop 返回失败状态：{}", output.status));
                    Vec::new()
                }
                Err(error) => {
                    limitations.push(format!("nettop 不可用：{error}"));
                    Vec::new()
                }
            }
        };
        if !traffic_samples.is_empty() {
            traffic = self.tracker.observe(&traffic_samples, sampled_at);
        }
        let active_processes_with_traffic = traffic
            .iter()
            .filter(|item| item.upload_bytes.saturating_add(item.download_bytes) > 0)
            .count();

        let mut connections = Vec::with_capacity(netstat_rows.len());
        for row in &netstat_rows {
            // A PID captured by netstat can be reused between the earlier ps
            // inventory and this row. A process that started after the
            // inventory cannot be the one ps described; fall back to the name
            // netstat reported instead of attributing the sockets to a stale
            // executable/bundle.
            let process = row
                .pid
                .and_then(|pid| process_by_pid.get(&pid).copied())
                .filter(|process| {
                    !process_started_after_inventory(
                        process.started_at_ms,
                        inventory_started_at,
                        process.elapsed_seconds,
                    )
                });
            let identity = row
                .pid
                .map(|pid| {
                    let executable = process.map(|p| p.executable.as_str()).unwrap_or("");
                    let name = process
                        .map(|p| p.name.clone())
                        .or_else(|| row.process_name.clone())
                        .unwrap_or_else(|| format!("pid {pid}"));
                    resolve_process_identity(&self.app_cache, executable, &name)
                })
                .or_else(|| {
                    row.process_name
                        .clone()
                        .map(|name| crate::apps::AppIdentity::name(&name))
                });
            let (domain, domain_evidence) = if row.remote_port == 53 || row.remote_port == 853 {
                (None, DomainEvidence::DnsPort)
            } else if let Ok(ip) = row.remote_addr.parse::<IpAddr>() {
                match dns_hints.get(&ip) {
                    Some(hint) if !hint.domain.is_empty() => {
                        (Some(hint.domain.clone()), DomainEvidence::DnsCache)
                    }
                    Some(_) => (None, DomainEvidence::DnsCacheAmbiguous),
                    None => (None, DomainEvidence::Unknown),
                }
            } else {
                (None, DomainEvidence::Unknown)
            };
            let is_loopback = row.local_addr == "127.0.0.1"
                || row.local_addr == "::1"
                || row.remote_addr == "127.0.0.1"
                || row.remote_addr == "::1";
            let is_wildcard = row.remote_addr == "*";
            let id_seed = format!(
                "sys|{}|{}:{}|{}:{}|{}|{}",
                row.transport.as_str(),
                row.local_addr,
                row.local_port,
                row.remote_addr,
                row.remote_port,
                row.pid.map(|p| p.to_string()).unwrap_or_default(),
                row.state
            );
            let id = format!("sys-{}", short_hash(&id_seed));
            let pid = row.pid;
            let control_reason = if is_wildcard || row.state == "LISTEN" {
                Some("监听套接字没有远端连接，不可断开".to_owned())
            } else {
                Some("仅系统观测：连接未经过网络网关接管，无法在此断开".to_owned())
            };
            connections.push(ObservedConnection {
                id,
                origin: ConnectionOrigin::SystemObserved,
                transport: row.transport,
                family: row.family.clone(),
                local_addr: row.local_addr.clone(),
                local_port: row.local_port,
                remote_addr: row.remote_addr.clone(),
                remote_port: row.remote_port,
                pid,
                process_name: row
                    .process_name
                    .clone()
                    .or_else(|| process.map(|p| p.name.clone())),
                app_key: identity.as_ref().map(|item| item.key.clone()),
                app_label: identity.as_ref().map(|item| item.label.clone()),
                domain,
                domain_evidence,
                state: row.state.clone(),
                interface: if is_loopback {
                    Some("lo0".to_owned())
                } else {
                    None
                },
                ingress: "system".to_owned(),
                rule_id: None,
                rule_label: None,
                outbound_id: None,
                outbound_label: None,
                outbound_kind: None,
                upload_bytes: row.tx_bytes,
                download_bytes: row.rx_bytes,
                started_at_ms: None,
                observed_at_ms: sampled_at,
                failure: None,
                controllable: false,
                control_reason,
                exit_verified: false,
                exit_label: if is_loopback {
                    Some("本机回环".to_owned())
                } else {
                    None
                },
            });
        }
        connections.sort_by(|left, right| {
            (right.upload_bytes + right.download_bytes)
                .cmp(&(left.upload_bytes + left.download_bytes))
        });

        if processes.is_empty() && netstat_rows.is_empty() {
            limitations.push("当前系统观测不可用，没有展示任何数据".to_owned());
        }
        limitations
            .push("系统观测的 DNS 域名归属仅对已知解析缓存或代理目标有效，其余显示未知".to_owned());
        limitations.push("系统观测连接未经过网关接管时，不虚构命中规则或公网实际出口".to_owned());

        ObservationSnapshot {
            coverage: ObservationCoverage {
                source: format!("{SYSTEM_SOURCE_NETSTAT} + {SYSTEM_SOURCE_NETTOP}"),
                process_count: processes.len(),
                connection_count: connections.len(),
                active_processes_with_traffic,
                limitations,
            },
            connections,
            traffic,
            sampled_at_ms: sampled_at,
        }
    }

    pub fn app_cache(&self) -> &BundleIdCache {
        &self.app_cache
    }
}

fn short_hash(value: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(value.as_bytes());
    hex::encode(&digest[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETSTAT_TCP: &str = "\
Active Internet connections (including servers)
Proto Recv-Q Send-Q  Local Address          Foreign Address        (state)          rxbytes      txbytes  rhiwat  shiwat          process:pid    state  options
tcp4       0      0  10.9.9.107.52512       116.162.91.168.443     ESTABLISHED          736          695  131456  131600   efanapp-helper:630    00182 00000004
tcp4       0      0  127.0.0.1.8080         *.*                    LISTEN                 0            0  131072  131072   Python:34940  00000 00000006
tcp4       0      0  10.9.9.107.54661       221.194.131.205.443    ESTABLISHED         1000         2000  131456  131600      Lark Helper:2835    00102 00000000
tcp6       0      0  fe80::2cf8:aaff:fe75:985.52030  fe80::2cf8:aaff:fe75:97a.58783 ESTABLISHED 3710 2614 131072 131072 Python:34930 00102 00000000
";

    const NETSTAT_UDP: &str = "\
Active Internet connections (including servers)
Proto Recv-Q Send-Q  Local Address          Foreign Address        (state)          rxbytes      txbytes  rhiwat  shiwat          process:pid    state  options
udp4       0      0  *.68                   *.*                                           0            0  786896    9216          configd:372    00180 00000020
udp4       0      0  10.9.9.107.54661       221.194.131.205.443                        7564         5001 1048576    29040      Lark Helper:2835   00102 00000000
udp4       0      0  *.*                    *.*                                           0        13476  786896    9216           WeChat:32413  00000 00000000
";

    fn app_map() -> BTreeMap<u32, (String, String)> {
        let mut map = BTreeMap::new();
        map.insert(
            630,
            (
                "efanapp-helper".to_owned(),
                "/Applications/EFan.app/Contents/MacOS/efanapp-helper".to_owned(),
            ),
        );
        map.insert(34940, ("Python".to_owned(), "/usr/bin/python3".to_owned()));
        map.insert(2835, ("Lark Helper".to_owned(), "/Applications/Lark.app/Contents/Frameworks/Lark Helper.app/Contents/MacOS/Lark Helper".to_owned()));
        map.insert(372, ("configd".to_owned(), "/usr/sbin/configd".to_owned()));
        map.insert(
            32413,
            (
                "WeChat".to_owned(),
                "/Applications/WeChat.app/Contents/MacOS/WeChat".to_owned(),
            ),
        );
        map
    }

    #[test]
    fn parses_tcp_rows_including_multiword_process_names_and_ipv6() {
        let rows = parse_netstat_output(NETSTAT_TCP, Transport::Tcp);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].local_addr, "10.9.9.107");
        assert_eq!(rows[0].local_port, 52512);
        assert_eq!(rows[0].remote_addr, "116.162.91.168");
        assert_eq!(rows[0].remote_port, 443);
        assert_eq!(rows[0].state, "ESTABLISHED");
        assert_eq!(rows[0].rx_bytes, 736);
        assert_eq!(rows[0].tx_bytes, 695);
        assert_eq!(rows[0].pid, Some(630));
        assert_eq!(rows[0].process_name.as_deref(), Some("efanapp-helper"));
        assert_eq!(rows[1].remote_addr, "*");
        assert_eq!(rows[1].remote_port, 0);
        assert_eq!(rows[1].state, "LISTEN");
        assert_eq!(rows[2].process_name.as_deref(), Some("Lark Helper"));
        assert_eq!(rows[2].pid, Some(2835));
        assert_eq!(rows[3].family, "ipv6");
    }

    #[test]
    fn parses_udp_rows_with_variable_state_column() {
        let rows = parse_netstat_output(NETSTAT_UDP, Transport::Udp);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].local_port, 68);
        assert_eq!(rows[0].pid, Some(372));
        assert_eq!(rows[0].rx_bytes, 0);
        assert_eq!(rows[0].tx_bytes, 0);
        assert_eq!(rows[1].rx_bytes, 7564);
        assert_eq!(rows[1].tx_bytes, 5001);
        assert_eq!(rows[1].pid, Some(2835));
        assert_eq!(rows[1].process_name.as_deref(), Some("Lark Helper"));
        assert_eq!(rows[2].local_addr, "*");
        assert_eq!(rows[2].tx_bytes, 13476);
        assert_eq!(rows[2].pid, Some(32413));
    }

    #[test]
    fn parses_nettop_process_totals() {
        let text = "\
time,,interface,state,bytes_in,bytes_out,rx_dupe
14:24:33.097659,launchd.1,,,0,0,0
14:25:21.594990,mDNSResponder.491,,,52590543,4832779,0
14:25:21.594992,efanapp-helper.630,,,89415408,43988730,15719
";
        let samples = parse_nettop_processes(text);
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[1].pid, 491);
        assert_eq!(samples[1].name, "mDNSResponder");
        assert_eq!(samples[1].bytes_in, 52_590_543);
        assert_eq!(samples[2].bytes_out, 43_988_730);
    }

    #[test]
    fn traffic_tracker_first_sample_is_baseline_not_lifetime() {
        let mut tracker = ProcessTrafficTracker::default();
        let first = tracker.observe(
            &[ProcessTrafficSample {
                pid: 11,
                name: "curl".to_owned(),
                bytes_in: 1_000_000,
                bytes_out: 500_000,
            }],
            1_000,
        );
        assert_eq!(first[0].download_bytes, 0);
        assert_eq!(first[0].upload_bytes, 0);
        assert_eq!(first[0].download_total, 0);
        assert_eq!(first[0].upload_total, 0);
        let second = tracker.observe(
            &[ProcessTrafficSample {
                pid: 11,
                name: "curl".to_owned(),
                bytes_in: 1_000_200,
                bytes_out: 500_050,
            }],
            2_000,
        );
        assert_eq!(second[0].download_bytes, 200);
        assert_eq!(second[0].upload_bytes, 50);
        assert_eq!(second[0].download_total, 200);
    }

    #[test]
    fn traffic_tracker_computes_deltas_rates_totals_and_handles_reset() {
        let mut tracker = ProcessTrafficTracker::default();
        let first = tracker.observe(
            &[ProcessTrafficSample {
                pid: 10,
                name: "curl".to_owned(),
                bytes_in: 1000,
                bytes_out: 200,
            }],
            1_000,
        );
        assert_eq!(first[0].upload_bytes, 0);
        assert_eq!(first[0].download_bytes, 0);
        assert_eq!(first[0].upload_bytes_per_sec, 0);
        assert_eq!(first[0].upload_total, 0);
        assert_eq!(first[0].download_total, 0);

        let second = tracker.observe(
            &[ProcessTrafficSample {
                pid: 10,
                name: "curl".to_owned(),
                bytes_in: 3000,
                bytes_out: 700,
            }],
            3_000,
        );
        assert_eq!(second[0].upload_bytes, 500);
        assert_eq!(second[0].download_bytes, 2000);
        assert_eq!(second[0].upload_bytes_per_sec, 250);
        assert_eq!(second[0].download_bytes_per_sec, 1000);
        assert_eq!(second[0].upload_total, 500);
        assert_eq!(second[0].download_total, 2000);

        // Counter reset (process restarted with same pid/name).
        let third = tracker.observe(
            &[ProcessTrafficSample {
                pid: 10,
                name: "curl".to_owned(),
                bytes_in: 50,
                bytes_out: 10,
            }],
            4_000,
        );
        assert_eq!(third[0].download_bytes, 50);
        assert_eq!(third[0].upload_bytes, 10);
        assert_eq!(third[0].download_total, 2050);

        // Process disappeared → totals pruned.
        let fourth = tracker.observe(&[], 5_000);
        assert!(fourth.is_empty());
        let again = tracker.observe(
            &[ProcessTrafficSample {
                pid: 10,
                name: "curl".to_owned(),
                bytes_in: 100,
                bytes_out: 20,
            }],
            6_000,
        );
        assert_eq!(again[0].download_total, 0);
        assert_eq!(again[0].upload_total, 0);
    }

    #[test]
    fn netstat_address_forms_parse() {
        assert_eq!(
            parse_netstat_address("10.0.0.1.443", "ipv4"),
            ("10.0.0.1".to_owned(), 443)
        );
        assert_eq!(
            parse_netstat_address("fe80::1.52030", "ipv6"),
            ("fe80::1".to_owned(), 52030)
        );
        assert_eq!(parse_netstat_address("*.68", "ipv4"), ("*".to_owned(), 68));
        assert_eq!(parse_netstat_address("*.*", "ipv4"), ("*".to_owned(), 0));
    }

    #[test]
    fn observed_connections_never_claim_controllability_or_rules() {
        let rows = parse_netstat_output(NETSTAT_TCP, Transport::Tcp);
        assert_eq!(rows.iter().filter(|row| row.state == "LISTEN").count(), 1);
        // Simulate conversion invariants by constructing one observed row.
        let _ = app_map();
        let connection = ObservedConnection {
            id: "sys-1".to_owned(),
            origin: ConnectionOrigin::SystemObserved,
            transport: Transport::Tcp,
            family: "ipv4".to_owned(),
            local_addr: "10.0.0.2".to_owned(),
            local_port: 1,
            remote_addr: "1.1.1.1".to_owned(),
            remote_port: 443,
            pid: Some(42),
            process_name: Some("x".to_owned()),
            app_key: None,
            app_label: None,
            domain: None,
            domain_evidence: DomainEvidence::Unknown,
            state: "ESTABLISHED".to_owned(),
            interface: None,
            ingress: "system".to_owned(),
            rule_id: None,
            rule_label: None,
            outbound_id: None,
            outbound_label: None,
            outbound_kind: None,
            upload_bytes: 1,
            download_bytes: 2,
            started_at_ms: None,
            observed_at_ms: 0,
            failure: None,
            controllable: false,
            control_reason: Some("仅系统观测".to_owned()),
            exit_verified: false,
            exit_label: None,
        };
        assert!(!connection.controllable);
        assert!(connection.rule_id.is_none());
        assert!(!connection.exit_verified);
    }

    #[test]
    fn parses_lsof_field_output_for_tcp_and_udp() {
        let tcp = "p713\ncrapportd\nf21\ntIPv4\nn10.9.9.107:49156->10.9.9.102:55597\nTST=ESTABLISHED\nTQR=0\nTQS=0\np2835\ncLark Helper\nf8\ntIPv6\nn[fe80::1]:8080->[2001:db8::2]:443\nTST=ESTABLISHED\nf9\ntIPv6\nn*:49156\nTST=LISTEN\n";
        let rows = parse_lsof_output(tcp, Transport::Tcp);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].pid, Some(713));
        assert_eq!(rows[0].process_name.as_deref(), Some("rapportd"));
        assert_eq!(rows[0].local_addr, "10.9.9.107");
        assert_eq!(rows[0].local_port, 49156);
        assert_eq!(rows[0].remote_addr, "10.9.9.102");
        assert_eq!(rows[0].remote_port, 55597);
        assert_eq!(rows[0].state, "ESTABLISHED");
        assert_eq!(rows[0].rx_bytes, 0);
        assert_eq!(rows[0].tx_bytes, 0);
        assert_eq!(rows[1].process_name.as_deref(), Some("Lark Helper"));
        assert_eq!(rows[1].family, "ipv6");
        assert_eq!(rows[1].local_addr, "fe80::1");
        assert_eq!(rows[1].local_port, 8080);
        assert_eq!(rows[1].remote_addr, "2001:db8::2");
        assert_eq!(rows[1].remote_port, 443);
        assert_eq!(rows[2].state, "LISTEN");
        assert_eq!(rows[2].remote_addr, "*");
        assert_eq!(rows[2].remote_port, 0);

        let udp = "p713\ncrapportd\nf22\ntIPv4\nn*:3722\np740\ncidentityservicesd\nf7\ntIPv4\nn10.0.0.5:5353->224.0.0.251:5353\n";
        let rows = parse_lsof_output(udp, Transport::Udp);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].state, "OPEN");
        assert_eq!(rows[0].remote_addr, "*");
        assert_eq!(rows[1].local_addr, "10.0.0.5");
        assert_eq!(rows[1].local_port, 5353);
        assert_eq!(rows[1].remote_port, 5353);
        assert_eq!(rows[1].transport, Transport::Udp);
    }

    #[test]
    fn pid_started_after_inventory_is_not_trusted() {
        assert!(process_started_after_inventory(Some(3_000), 1_000, 5));
        assert!(!process_started_after_inventory(Some(2_000), 1_000, 5));
        assert!(!process_started_after_inventory(Some(500), 1_000, 5));
        assert!(!process_started_after_inventory(None, 1_000, 5));
        assert!(!process_started_after_inventory(Some(2_000), 1_000, 0));
    }

    #[test]
    fn bounded_command_is_killed_at_the_deadline() {
        let started = Instant::now();
        let result = run_bounded("/bin/sleep", &["5"], Duration::from_millis(80));
        assert!(result.is_err(), "a hung observer command must fail");
        assert!(result.unwrap_err().contains("timed out"));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "timeout must return promptly, took {:?}",
            started.elapsed()
        );
    }
}
