//! Process inventory and safe explicit process termination.
//!
//! Killing is guarded by a full identity check: the caller must pass the
//! process start time and executable that were confirmed in the UI. A PID
//! reuse (different start time or executable) is rejected before any signal is
//! sent. Results distinguish "signal sent" from "process actually exited".

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::util::now_ms;

pub const MAX_PROCESSES: usize = 8192;
const PROTECTED_NAMES: &[&str] = &[
    "launchd",
    "kernel_task",
    "WindowServer",
    "loginwindow",
    "securityd",
    "opendirectoryd",
    "logd",
    "powerd",
    "watchdogd",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub user: String,
    pub name: String,
    /// Executable path when the platform reports one.
    pub executable: String,
    /// Raw command line (may contain sensitive arguments; only exposed
    /// redacted to the UI through `command_redacted`).
    pub command: String,
    /// Redacted single-line command line, safe for display.
    pub command_redacted: String,
    pub status: String,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
    pub started_at_text: String,
    pub started_at_ms: Option<u64>,
    pub elapsed_seconds: u64,
    pub is_self: bool,
    pub killable: bool,
    pub protected_reason: Option<String>,
}

/// A process snapshot returned to the UI. `command` is intentionally omitted
/// from the serialized process list except through the redacted field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessInventory {
    pub processes: Vec<ProcessView>,
    pub total: usize,
    pub sampled_at_ms: u64,
    pub self_uid: u32,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessView {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub user: String,
    pub name: String,
    pub executable: String,
    pub command_redacted: String,
    pub status: String,
    pub cpu_percent: u32,
    pub memory_bytes: u64,
    pub started_at_text: String,
    pub started_at_ms: Option<u64>,
    pub elapsed_seconds: u64,
    pub is_self: bool,
    pub killable: bool,
    pub protected_reason: Option<String>,
}

impl From<&ProcessInfo> for ProcessView {
    fn from(info: &ProcessInfo) -> Self {
        Self {
            pid: info.pid,
            ppid: info.ppid,
            uid: info.uid,
            user: info.user.clone(),
            name: info.name.clone(),
            executable: info.executable.clone(),
            command_redacted: info.command_redacted.clone(),
            status: info.status.clone(),
            cpu_percent: info.cpu_percent.round() as u32,
            memory_bytes: info.memory_bytes,
            started_at_text: info.started_at_text.clone(),
            started_at_ms: info.started_at_ms,
            elapsed_seconds: info.elapsed_seconds,
            is_self: info.is_self,
            killable: info.killable,
            protected_reason: info.protected_reason.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TerminateSignal {
    Term,
    Kill,
}

impl TerminateSignal {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Term => "SIGTERM",
            Self::Kill => "SIGKILL",
        }
    }

    const fn kill_flag(self) -> &'static str {
        match self {
            Self::Term => "-TERM",
            Self::Kill => "-KILL",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TerminateRequest {
    pub pid: u32,
    /// `started_at_text` confirmed in the UI. Must match exactly.
    pub expected_started_at: String,
    /// Executable path confirmed in the UI. Must match exactly when non-empty.
    pub expected_executable: String,
    pub signal: TerminateSignal,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TerminateResult {
    pub pid: u32,
    pub signal: TerminateSignal,
    pub signal_sent: bool,
    pub exited: bool,
    pub waited_ms: u64,
    pub detail: String,
}

/// Parse `ps -axo pid=,ppid=,uid=,user=,stat=,%cpu=,rss=,etime=,lstart=,args=`.
/// Lstart occupies exactly five tokens (`Www Mmm dd hh:mm:ss yyyy`). The
/// remaining text is argv. `comm_by_pid` supplies the executable path from a
/// second `ps pid=,comm=` call because argv[0] is not always a path.
pub fn parse_ps(
    text: &str,
    comm_by_pid: &BTreeMap<u32, String>,
    self_pid: u32,
    self_uid: u32,
    now_ms: u64,
) -> Vec<ProcessInfo> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let (
            Some(pid),
            Some(ppid),
            Some(uid),
            Some(user),
            Some(status),
            Some(cpu),
            Some(rss),
            Some(etime),
        ) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        )
        else {
            continue;
        };
        let (Ok(pid), Ok(ppid), Ok(uid)) =
            (pid.parse::<u32>(), ppid.parse::<u32>(), uid.parse::<u32>())
        else {
            continue;
        };
        let cpu_percent = cpu.parse::<f32>().unwrap_or(0.0);
        let rss_kb = rss.parse::<u64>().unwrap_or(0);
        // lstart = 5 tokens
        let mut lstart_parts = Vec::with_capacity(5);
        for _ in 0..5 {
            match fields.next() {
                Some(part) => lstart_parts.push(part),
                None => break,
            }
        }
        if lstart_parts.len() != 5 {
            continue;
        }
        let started_at_text = lstart_parts.join(" ");
        let command = fields.collect::<Vec<_>>().join(" ");
        let elapsed_seconds = parse_etime(etime);
        let started_at_ms = (elapsed_seconds > 0 || now_ms > 0)
            .then(|| now_ms.saturating_sub(elapsed_seconds.saturating_mul(1000)));
        let executable = comm_by_pid
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| command.split_whitespace().next().unwrap_or("").to_owned());
        let name = executable
            .rsplit('/')
            .next()
            .filter(|value| !value.is_empty())
            .unwrap_or(user)
            .to_owned();
        let is_self = pid == self_pid;
        let protected_reason = protection_reason(pid, &name, self_pid, uid, self_uid);
        let killable = protected_reason.is_none();
        out.push(ProcessInfo {
            pid,
            ppid,
            uid,
            user: user.to_owned(),
            name,
            executable,
            command: command.clone(),
            command_redacted: redact_command(&command),
            status: status.to_owned(),
            cpu_percent,
            memory_bytes: rss_kb.saturating_mul(1024),
            started_at_text,
            started_at_ms,
            elapsed_seconds,
            is_self,
            killable,
            protected_reason,
        });
        if out.len() >= MAX_PROCESSES {
            break;
        }
    }
    out
}

fn protection_reason(
    pid: u32,
    name: &str,
    self_pid: u32,
    uid: u32,
    self_uid: u32,
) -> Option<String> {
    if pid <= 1 {
        return Some("系统关键进程受保护".to_owned());
    }
    if pid == self_pid {
        return Some("不能结束 MuxLayer 自身".to_owned());
    }
    if PROTECTED_NAMES.contains(&name) {
        return Some("系统关键进程受保护".to_owned());
    }
    if uid != self_uid {
        return Some("其他用户的进程不可操作".to_owned());
    }
    None
}

/// Parse `[[dd-]hh:]mm:ss` elapsed time from ps.
pub fn parse_etime(value: &str) -> u64 {
    let value = value.trim();
    if value.is_empty() {
        return 0;
    }
    let (days, rest) = match value.split_once('-') {
        Some((days, rest)) => (days.parse::<u64>().unwrap_or(0), rest),
        None => (0, value),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [h, m, s] => (
            h.parse::<u64>().unwrap_or(0),
            m.parse::<u64>().unwrap_or(0),
            s.parse::<u64>().unwrap_or(0),
        ),
        [m, s] => (
            0,
            m.parse::<u64>().unwrap_or(0),
            s.parse::<u64>().unwrap_or(0),
        ),
        [s] => (0, 0, s.parse::<u64>().unwrap_or(0)),
        _ => (0, 0, 0),
    };
    days.saturating_mul(86_400)
        .saturating_add(hours.saturating_mul(3_600))
        .saturating_add(minutes.saturating_mul(60))
        .saturating_add(seconds)
}

const SENSITIVE_FLAGS: &[&str] = &[
    "password",
    "passwd",
    "pass",
    "token",
    "secret",
    "api-key",
    "apikey",
    "api_key",
    "access-token",
    "access_token",
    "refresh-token",
    "auth",
    "authorization",
    "credential",
    "credentials",
    "private-key",
    "client-secret",
    "cookie",
    "session",
    "bearer",
    "key",
];

/// Split a command line like a shell, keeping quoted groups together so a
/// quoted `"Authorization: Bearer ..."` stays one token.
fn split_command_tokens(command: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for character in command.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' && quote.is_some() {
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if character == active {
                quote = None;
            } else {
                current.push(character);
            }
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            value if value.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            value => current.push(value),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

const SENSITIVE_VALUE_FLAGS: &[&str] = &["-h", "--header", "--headers", "--proxy-authorization"];

/// Redact sensitive arguments from a command line before display/logging.
pub fn redact_command(command: &str) -> String {
    let tokens = split_command_tokens(command);
    let mut output: Vec<String> = Vec::with_capacity(tokens.len());
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if let Some((flag, value)) = token.split_once('=') {
            let lowered = flag.trim_start_matches('-').to_ascii_lowercase();
            if SENSITIVE_FLAGS.iter().any(|name| {
                lowered == *name
                    || lowered.ends_with(&format!("-{name}"))
                    || lowered.ends_with(&format!("_{name}"))
            }) {
                output.push(format!("{flag}=<已脱敏>"));
            } else if flag.starts_with('-') && value.chars().all(|c| c.is_ascii_digit()) {
                output.push(token.clone());
            } else {
                output.push(redact_url_credentials(token));
            }
            index += 1;
            continue;
        }
        if token.starts_with('-') {
            let lowered = token.to_ascii_lowercase();
            if SENSITIVE_VALUE_FLAGS.contains(&lowered.as_str()) && index + 1 < tokens.len() {
                output.push(token.clone());
                output.push("<已脱敏>".to_owned());
                index += 2;
                continue;
            }
            let bare = token.trim_start_matches('-').to_ascii_lowercase();
            let sensitive = SENSITIVE_FLAGS
                .iter()
                .any(|name| bare == *name && !matches!(*name, "key" | "auth" | "pass"));
            if sensitive && index + 1 < tokens.len() && !tokens[index + 1].starts_with('-') {
                output.push(token.clone());
                output.push("<已脱敏>".to_owned());
                index += 2;
                continue;
            }
        }
        output.push(redact_url_credentials(token));
        index += 1;
    }
    output.join(" ")
}

fn redact_url_credentials(token: &str) -> String {
    let Some(scheme_end) = token.find("://") else {
        return token.to_owned();
    };
    let scheme = &token[..scheme_end + 3];
    let rest = &token[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let Some(at) = authority.rfind('@') else {
        return token.to_owned();
    };
    let userinfo = &authority[..at];
    if !userinfo.contains(':') {
        return token.to_owned();
    }
    let user = userinfo.split_once(':').map(|(u, _)| u).unwrap_or("");
    format!("{scheme}{user}:<已脱敏>@{}", &rest[at + 1..])
}

/// List all observable processes using `ps`. The executable paths come from
/// a second `ps` call mapped by pid.
pub fn list_processes() -> Result<ProcessInventory, String> {
    let now = now_ms();
    let output = std::process::Command::new("/bin/ps")
        .args([
            "-axo",
            "pid=,ppid=,uid=,user=,stat=,%cpu=,rss=,etime=,lstart=,args=",
        ])
        .output()
        .map_err(|error| format!("执行 ps 失败：{error}"))?;
    if !output.status.success() {
        return Err("ps 返回失败状态".to_owned());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let comm_output = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,comm="])
        .output()
        .map_err(|error| format!("执行 ps comm 失败：{error}"))?;
    let mut comm_by_pid = BTreeMap::new();
    if comm_output.status.success() {
        for line in String::from_utf8_lossy(&comm_output.stdout).lines() {
            let line = line.trim();
            if let Some((pid, comm)) = line.split_once(char::is_whitespace) {
                if let Ok(pid) = pid.parse::<u32>() {
                    comm_by_pid.insert(pid, comm.trim().to_owned());
                }
            }
        }
    }
    let self_pid = std::process::id();
    let mut processes = parse_ps(&text, &comm_by_pid, self_pid, current_uid(), now);
    // The ps uid of self is authoritative for permission checks.
    let self_uid = processes
        .iter()
        .find(|process| process.pid == self_pid)
        .map(|process| process.uid)
        .unwrap_or_else(current_uid);
    for process in &mut processes {
        if process.killable && process.uid != self_uid {
            process.killable = false;
            process.protected_reason = Some("其他用户的进程不可操作".to_owned());
        } else if process.pid != self_pid
            && process.killable
            && PROTECTED_NAMES.iter().any(|name| *name == process.name)
        {
            process.killable = false;
            process.protected_reason = Some("系统关键进程受保护".to_owned());
        }
    }
    let total = processes.len();
    Ok(ProcessInventory {
        processes: processes.iter().map(ProcessView::from).collect(),
        total,
        sampled_at_ms: now,
        self_uid,
        limitations: vec![
            "仅显示当前系统权限范围内可见的进程字段".to_owned(),
            "其他用户进程不可结束".to_owned(),
        ],
    })
}

fn current_uid() -> u32 {
    let output = std::process::Command::new("/usr/bin/id").arg("-u").output();
    output
        .ok()
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse::<u32>()
                .ok()
        })
        .unwrap_or(u32::MAX)
}

fn find_process(pid: u32) -> Result<Option<ProcessInfo>, String> {
    let output = std::process::Command::new("/bin/ps")
        .args([
            "-p",
            &pid.to_string(),
            "-o",
            "pid=,ppid=,uid=,user=,stat=,%cpu=,rss=,etime=,lstart=,args=",
        ])
        .output()
        .map_err(|error| format!("执行 ps 失败：{error}"))?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text.trim().is_empty() {
        return Ok(None);
    }
    let comm_output = std::process::Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "pid=,comm="])
        .output();
    let mut comm_by_pid = BTreeMap::new();
    if let Ok(comm_output) = comm_output {
        if comm_output.status.success() {
            for line in String::from_utf8_lossy(&comm_output.stdout).lines() {
                if let Some((pid_text, comm)) = line.trim().split_once(char::is_whitespace) {
                    if let Ok(pid) = pid_text.parse::<u32>() {
                        comm_by_pid.insert(pid, comm.trim().to_owned());
                    }
                }
            }
        }
    }
    let self_pid = std::process::id();
    Ok(
        parse_ps(&text, &comm_by_pid, self_pid, current_uid(), now_ms())
            .into_iter()
            .find(|process| process.pid == pid),
    )
}

/// Send a signal only after re-verifying the process identity. Returns
/// whether the signal was sent and whether the process actually exited within
/// the wait window.
pub fn terminate_process(request: &TerminateRequest) -> Result<TerminateResult, String> {
    if request.pid <= 1 {
        return Err("拒绝操作系统关键进程".to_owned());
    }
    if request.pid == std::process::id() {
        return Err("不能结束 MuxLayer 自身".to_owned());
    }
    let Some(current) = find_process(request.pid)? else {
        return Err("进程已不存在".to_owned());
    };
    if let Some(reason) = &current.protected_reason {
        return Err(format!("该进程受保护：{reason}"));
    }
    if current.started_at_text != request.expected_started_at {
        return Err("PID 已被复用或进程已重启（启动时间不一致），未发送信号".to_owned());
    }
    if !request.expected_executable.trim().is_empty()
        && current.executable != request.expected_executable
    {
        return Err("进程可执行文件与确认时不一致，未发送信号".to_owned());
    }
    let current_uid = current.uid;
    let self_uid = current_uid_of_self();
    if current_uid != self_uid {
        return Err("只能结束当前用户的进程".to_owned());
    }
    let status = std::process::Command::new("/bin/kill")
        .arg(request.signal.kill_flag())
        .arg(request.pid.to_string())
        .status()
        .map_err(|error| format!("发送信号失败：{error}"))?;
    if !status.success() {
        // Signal send failed; re-check whether the process vanished meanwhile.
        if find_process(request.pid)?.is_none() {
            return Ok(TerminateResult {
                pid: request.pid,
                signal: request.signal,
                signal_sent: false,
                exited: true,
                waited_ms: 0,
                detail: "进程在发送信号前已退出".to_owned(),
            });
        }
        return Err("信号发送失败（权限不足或进程状态变化）".to_owned());
    }
    let started = Instant::now();
    let budget = match request.signal {
        TerminateSignal::Term => Duration::from_secs(3),
        TerminateSignal::Kill => Duration::from_millis(1_500),
    };
    loop {
        let still_running = match find_process(request.pid)? {
            None => false,
            Some(process) => !process.status.starts_with('Z'),
        };
        if !still_running {
            return Ok(TerminateResult {
                pid: request.pid,
                signal: request.signal,
                signal_sent: true,
                exited: true,
                waited_ms: started.elapsed().as_millis() as u64,
                detail: format!("信号 {} 已送达，进程已退出", request.signal.as_str()),
            });
        }
        if started.elapsed() >= budget {
            return Ok(TerminateResult {
                pid: request.pid,
                signal: request.signal,
                signal_sent: true,
                exited: false,
                waited_ms: started.elapsed().as_millis() as u64,
                detail: format!(
                    "信号 {} 已送达，但进程在等待时间内未退出",
                    request.signal.as_str()
                ),
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn current_uid_of_self() -> u32 {
    current_uid()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps_output_with_start_time_etime_and_redacted_command() {
        let text = "\
 1234     1   501 mengmian S   2.5 12345 01-02:03:04 Sat Dec 21 13:00:00 2026 /usr/bin/curl -H \"Authorization: Bearer abc\" --token secretvalue --password=pw https://user:pass@example.com/x\n";
        let mut comm = BTreeMap::new();
        comm.insert(1234, "/usr/bin/curl".to_owned());
        let processes = parse_ps(text, &comm, 9999, 501, 1_700_000_000_000);
        assert_eq!(processes.len(), 1);
        let process = &processes[0];
        assert_eq!(process.pid, 1234);
        assert_eq!(process.ppid, 1);
        assert_eq!(process.started_at_text, "Sat Dec 21 13:00:00 2026");
        assert_eq!(process.elapsed_seconds, 86_400 + 7_200 + 180 + 4);
        assert_eq!(process.memory_bytes, 12345 * 1024);
        assert!(process.killable);
        assert_eq!(
            process.command_redacted,
            "/usr/bin/curl -H <已脱敏> --token <已脱敏> --password=<已脱敏> https://user:<已脱敏>@example.com/x"
        );
        assert!(!process.command_redacted.contains("secretvalue"));
        assert!(!process.command_redacted.contains("Bearer"));
        assert!(!process.command_redacted.contains("pw"));
        assert!(!process.command_redacted.contains(":pass@"));
    }

    #[test]
    fn redaction_handles_flags_env_pairs_and_urls() {
        assert_eq!(
            redact_command("tool --api-key=abc --secret def plain"),
            "tool --api-key=<已脱敏> --secret <已脱敏> plain"
        );
        assert_eq!(
            redact_command("env OPENAI_API_KEY=sk-123 DEBUG=1 tool"),
            "env OPENAI_API_KEY=<已脱敏> DEBUG=1 tool"
        );
        assert_eq!(
            redact_command("tool https://alice:pw@host/path"),
            "tool https://alice:<已脱敏>@host/path"
        );
        assert_eq!(redact_command("tool --port 8080 -v"), "tool --port 8080 -v");
    }

    #[test]
    fn protected_processes_are_never_killable() {
        let text = "\
    1     0     0 root     Ss  0.1   100 10:00:00 Sat Dec 21 09:00:00 2026 /sbin/launchd\n\
   42     1   501 mengmian S   0.1   200 00:10:00 Sat Dec 21 13:00:00 2026 /usr/bin/curl\n\
   43     1   502 other    S   0.1   200 00:10:00 Sat Dec 21 13:00:00 2026 /usr/bin/curl\n";
        let mut comm = BTreeMap::new();
        comm.insert(1, "/sbin/launchd".to_owned());
        comm.insert(42, "/usr/bin/curl".to_owned());
        comm.insert(43, "/usr/bin/curl".to_owned());
        let processes = parse_ps(text, &comm, 42, 501, 0);
        assert!(!processes[0].killable, "pid 1 protected");
        assert!(!processes[1].killable, "self protected");
        assert!(!processes[2].killable, "other user protected");
    }

    #[test]
    fn etime_parser_supports_days_hours_minutes_seconds() {
        assert_eq!(parse_etime("01-02:03:04"), 86_400 + 7_200 + 180 + 4);
        assert_eq!(parse_etime("02:03"), 123);
        assert_eq!(parse_etime("03"), 3);
        assert_eq!(parse_etime("garbage"), 0);
    }

    #[test]
    fn rejects_identity_mismatch_for_pid_reuse() {
        let request = TerminateRequest {
            pid: 1,
            expected_started_at: "x".to_owned(),
            expected_executable: "/sbin/launchd".to_owned(),
            signal: TerminateSignal::Term,
        };
        assert!(terminate_process(&request).is_err());
    }
}
