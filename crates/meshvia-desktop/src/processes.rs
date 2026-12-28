//! Local process inventory and explicit process termination.
//!
//! Reading processes is a bounded `ps` observation. Killing is an explicit
//! user action, never automatic: only processes owned by the current user can
//! be signalled, PID 0/1 and MeshVia itself are protected, and the caller must
//! pass the exact PID it confirmed in the UI.

#![cfg_attr(not(unix), allow(dead_code))]

use std::time::{SystemTime, UNIX_EPOCH};

use meshvia_types::{ErrorCode, MeshError};
use serde::Serialize;

const MAX_PROCESSES: usize = 2000;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProcessView {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub user: String,
    pub name: String,
    pub command: String,
    pub status: String,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
    pub killable: bool,
    pub is_self: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessSnapshot {
    pub processes: Vec<ProcessView>,
    pub total: usize,
    pub sampled_at_ms: u64,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessKillResult {
    pub pid: u32,
    pub signal: String,
    pub detail: String,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions and never fails.
        unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Parse `ps -axo pid=,ppid=,uid=,user=,stat=,%cpu=,%mem=,rss=,args=`.
pub fn parse_processes(text: &str, self_pid: u32, self_uid: u32) -> Vec<ProcessView> {
    let mut processes = Vec::new();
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
            Some(_mem),
            Some(rss),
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
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        let Ok(ppid) = ppid.parse::<u32>() else {
            continue;
        };
        let Ok(uid) = uid.parse::<u32>() else {
            continue;
        };
        let Ok(rss) = rss.parse::<u64>() else {
            continue;
        };
        let cpu_percent = cpu.parse::<f32>().unwrap_or(0.0);
        let command = fields.collect::<Vec<_>>().join(" ");
        let name = process_name(&command);
        let is_self = pid == self_pid;
        let killable = pid > 1 && !is_self && uid == self_uid;
        processes.push(ProcessView {
            pid,
            ppid,
            uid,
            user: user.to_owned(),
            name,
            command,
            status: status.to_owned(),
            cpu_percent,
            memory_bytes: rss.saturating_mul(1024),
            killable,
            is_self,
        });
        if processes.len() >= MAX_PROCESSES {
            break;
        }
    }
    processes.sort_by(|left, right| {
        right
            .memory_bytes
            .cmp(&left.memory_bytes)
            .then_with(|| right.cpu_percent.total_cmp(&left.cpu_percent))
            .then_with(|| left.pid.cmp(&right.pid))
    });
    processes
}

fn process_name(command: &str) -> String {
    let first = command.split_whitespace().next().unwrap_or_default();
    let base = first.rsplit('/').next().unwrap_or(first);
    if base.is_empty() {
        format!("pid-{}", command.len())
    } else {
        base.to_owned()
    }
}

pub fn list_processes() -> Result<ProcessSnapshot, MeshError> {
    #[cfg(not(unix))]
    {
        return Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "当前平台不支持本机进程列表",
        ));
    }
    #[cfg(unix)]
    {
        let output = std::process::Command::new("ps")
            .args(["-axo", "pid=,ppid=,uid=,user=,stat=,%cpu=,%mem=,rss=,args="])
            .output()
            .map_err(|error| {
                MeshError::with_context(ErrorCode::PlatformIo, format!("读取本机进程失败：{error}"))
            })?;
        if !output.status.success() {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "读取本机进程失败：ps 返回非零状态",
            ));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let processes = parse_processes(&text, std::process::id(), current_uid());
        let total = processes.len();
        Ok(ProcessSnapshot {
            processes,
            total,
            sampled_at_ms: now_ms(),
            limitations: vec![
                "进程列表来自本机 ps 快照，只展示当前用户可见的进程。".to_owned(),
                "只能结束当前用户拥有且不是 MeshVia 自身的进程；系统进程与他用户进程仅可查看。"
                    .to_owned(),
                "结束进程前会再次校验 PID 与所有者；默认发送 SIGTERM，可选择强制 SIGKILL。"
                    .to_owned(),
            ],
        })
    }
}

fn protected(pid: u32) -> Option<MeshError> {
    if pid <= 1 {
        return Some(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "不能结束 PID 0 或 1",
        ));
    }
    if pid == std::process::id() {
        return Some(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "不能结束 MeshVia 自身进程",
        ));
    }
    None
}

#[cfg(unix)]
fn owner_of(pid: u32) -> Option<u32> {
    let output = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "uid="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

pub fn kill_process(pid: u32, force: bool) -> Result<ProcessKillResult, MeshError> {
    if let Some(error) = protected(pid) {
        return Err(error);
    }
    #[cfg(not(unix))]
    {
        let _ = force;
        return Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "当前平台不支持结束进程",
        ));
    }
    #[cfg(unix)]
    {
        let Some(owner) = owner_of(pid) else {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "进程不存在或已退出",
            ));
        };
        if owner != current_uid() {
            return Err(MeshError::with_context(
                ErrorCode::PermissionDenied,
                "只能结束当前用户拥有的进程",
            ));
        }
        let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: kill only receives a validated positive PID and a fixed signal.
        let result = unsafe { libc::kill(pid as libc::pid_t, signal) };
        if result != 0 {
            let error = std::io::Error::last_os_error();
            let code = match error.raw_os_error() {
                Some(libc::EPERM) => ErrorCode::PermissionDenied,
                Some(libc::ESRCH) => ErrorCode::InvalidConfiguration,
                _ => ErrorCode::PlatformIo,
            };
            return Err(MeshError::with_context(
                code,
                format!("结束进程 {pid} 失败：{error}"),
            ));
        }
        let signal_name = if force { "SIGKILL" } else { "SIGTERM" };
        Ok(ProcessKillResult {
            pid,
            signal: signal_name.to_owned(),
            detail: format!("已向进程 {pid} 发送 {signal_name}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "  101     1     0 root     Ss    0.0  0.1  2048 /sbin/launchd\n  202    101   501 alice S    1.5  2.0 40960 /Applications/Safari.app/Contents/MacOS/Safari --flag\n  303    101   501 alice R    9.9  1.0  1024 sleep 30\n";

    #[test]
    fn parses_process_rows_and_protection_flags() {
        let processes = parse_processes(SAMPLE, 202, 501);
        assert_eq!(processes.len(), 3);
        let safari = processes.iter().find(|p| p.pid == 202).unwrap();
        assert_eq!(safari.name, "Safari");
        assert!(safari.is_self);
        assert!(!safari.killable);
        assert_eq!(
            safari.command,
            "/Applications/Safari.app/Contents/MacOS/Safari --flag"
        );
        let sleep = processes.iter().find(|p| p.pid == 303).unwrap();
        assert_eq!(sleep.name, "sleep");
        assert!(sleep.killable);
        assert_eq!(sleep.memory_bytes, 1024 * 1024);
        let root = processes.iter().find(|p| p.pid == 101).unwrap();
        assert!(!root.killable);
    }

    #[test]
    fn protected_pids_and_other_owners_are_refused() {
        assert!(protected(0).is_some());
        assert!(protected(1).is_some());
        assert!(protected(std::process::id()).is_some());
        assert!(protected(424242).is_none());
        assert!(kill_process(1, false).is_err());
        assert!(kill_process(std::process::id(), false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn kills_a_child_process_owned_by_the_current_user() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        let result = kill_process(pid, false).expect("signal child");
        assert_eq!(result.signal, "SIGTERM");
        let _ = child.wait();
        assert!(
            kill_process(pid, false).is_err(),
            "exited pid must be refused"
        );
    }

    #[test]
    fn lists_real_processes_on_this_host() {
        if cfg!(unix) {
            let snapshot = list_processes().expect("list processes");
            assert!(snapshot.total > 0);
            assert!(snapshot
                .processes
                .iter()
                .any(|process| process.pid == std::process::id() && process.is_self));
        }
    }
}
