//! Bounded external command runner (cargo metadata / git read-only probes).
//!
//! No shell, explicit environment only, hard timeout, capped output capture
//! (readers drain the pipes after the cap so a chatty child cannot deadlock).

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

static COMMANDS_EXECUTED: AtomicU64 = AtomicU64::new(0);
static PROCESS_SEQ: AtomicU64 = AtomicU64::new(0);

/// Structured context attached to external command records. Contains no raw
/// user paths, command arguments or environment variables.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProcessContext {
    pub scan_id: Option<String>,
    pub job_id: Option<String>,
    pub phase: String,
    pub reason: String,
    pub project_id: Option<String>,
    pub repository_id: Option<String>,
    pub rule_id: Option<String>,
    pub cache_status: Option<String>,
}

/// One observed external command start/end record. Only the program basename
/// is stored (never argv/env/paths); callers supply anonymous stable ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProcessRecord {
    pub seq: u64,
    pub scan_id: Option<String>,
    pub job_id: Option<String>,
    pub consumer: String,
    pub phase: String,
    pub program: String,
    pub reason: String,
    pub project_id: Option<String>,
    pub repository_id: Option<String>,
    pub rule_id: Option<String>,
    pub cache_status: Option<String>,
    pub start_time_ms: i64,
    pub elapsed_ms: u64,
    pub exit_status: Option<i32>,
    pub cancelled: bool,
    pub timed_out: bool,
    pub spawn_error: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProcessProgramSummary {
    pub count: u64,
    pub elapsed_ms: u64,
    pub max_elapsed_ms: u64,
    pub timed_out: u64,
    pub cancelled: u64,
    pub spawn_errors: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProcessSummary {
    pub total: u64,
    pub total_elapsed_ms: u64,
    pub timed_out: u64,
    pub cancelled: u64,
    pub spawn_errors: u64,
    pub programs: BTreeMap<String, ProcessProgramSummary>,
    pub phases: BTreeMap<String, u64>,
    pub reasons: BTreeMap<String, u64>,
}

thread_local! {
    static PROCESS_CONTEXT: RefCell<ProcessContext> = RefCell::new(ProcessContext::default());
}

fn process_records() -> &'static Mutex<VecDeque<ProcessRecord>> {
    static RECORDS: OnceLock<Mutex<VecDeque<ProcessRecord>>> = OnceLock::new();
    RECORDS.get_or_init(|| Mutex::new(VecDeque::new()))
}

const MAX_PROCESS_RECORDS: usize = 4096;

pub fn capture_context() -> ProcessContext {
    PROCESS_CONTEXT.with(|c| c.borrow().clone())
}

pub fn set_process_context(ctx: ProcessContext) -> ProcessContext {
    PROCESS_CONTEXT.with(|c| std::mem::replace(&mut *c.borrow_mut(), ctx))
}

pub fn clear_process_context() {
    PROCESS_CONTEXT.with(|c| *c.borrow_mut() = ProcessContext::default());
}

/// Restores the previous thread-local process context on drop.
pub struct ProcessContextGuard {
    prev: ProcessContext,
}

impl ProcessContextGuard {
    pub fn new(ctx: ProcessContext) -> Self {
        let prev = set_process_context(ctx);
        Self { prev }
    }
}

impl Drop for ProcessContextGuard {
    fn drop(&mut self) {
        set_process_context(self.prev.clone());
    }
}

pub fn with_process_context<R>(ctx: ProcessContext, f: impl FnOnce() -> R) -> R {
    let prev = set_process_context(ctx);
    let out = f();
    set_process_context(prev);
    out
}

/// Set individual context fields while executing `f` (restores previous).
pub fn with_process_fields<R>(
    reason: &str,
    project_id: Option<String>,
    repository_id: Option<String>,
    rule_id: Option<String>,
    f: impl FnOnce() -> R,
) -> R {
    let mut ctx = capture_context();
    if !reason.is_empty() {
        ctx.reason = reason.to_string();
    }
    if project_id.is_some() {
        ctx.project_id = project_id;
    }
    if repository_id.is_some() {
        ctx.repository_id = repository_id;
    }
    if rule_id.is_some() {
        ctx.rule_id = rule_id;
    }
    let prev = set_process_context(ctx);
    let out = f();
    set_process_context(prev);
    out
}

pub fn with_reason<R>(reason: &str, f: impl FnOnce() -> R) -> R {
    with_process_fields(reason, None, None, None, f)
}

/// Stable anonymous id for a project/repository path (never exposes the path).
pub fn anonymous_id(prefix: &str, value: &str) -> String {
    format!("{prefix}-{}", crate::util::fnv1a_hex(&[value]))
}

fn program_basename(program: &OsStr) -> String {
    let text = program.to_string_lossy();
    let lower = text.to_ascii_lowercase();
    std::path::Path::new(&lower)
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches(".exe").to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "other".to_string())
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn record_process_event(
    program: &str,
    start_wall_ms: i64,
    elapsed_ms: u64,
    exit_status: Option<i32>,
    cancelled: bool,
    timed_out: bool,
    spawn_error: bool,
) {
    let ctx = capture_context();
    let seq = PROCESS_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let record = ProcessRecord {
        seq,
        scan_id: ctx.scan_id,
        job_id: ctx.job_id,
        consumer: crate::access::current_consumer().key().to_string(),
        phase: ctx.phase,
        program: program.to_string(),
        reason: ctx.reason,
        project_id: ctx.project_id,
        repository_id: ctx.repository_id,
        rule_id: ctx.rule_id,
        cache_status: ctx.cache_status,
        start_time_ms: start_wall_ms,
        elapsed_ms,
        exit_status,
        cancelled,
        timed_out,
        spawn_error,
    };
    if let Ok(mut q) = process_records().lock() {
        if q.len() >= MAX_PROCESS_RECORDS {
            q.pop_front();
        }
        q.push_back(record);
    }
}

pub fn process_records_snapshot() -> Vec<ProcessRecord> {
    process_records()
        .lock()
        .map(|q| q.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn reset_process_records() {
    if let Ok(mut q) = process_records().lock() {
        q.clear();
    }
}

pub fn process_summary() -> ProcessSummary {
    let mut out = ProcessSummary::default();
    let Ok(q) = process_records().lock() else {
        return out;
    };
    for r in q.iter() {
        out.total += 1;
        out.total_elapsed_ms = out.total_elapsed_ms.saturating_add(r.elapsed_ms);
        if r.timed_out {
            out.timed_out += 1;
        }
        if r.cancelled {
            out.cancelled += 1;
        }
        if r.spawn_error {
            out.spawn_errors += 1;
        }
        let entry = out.programs.entry(r.program.clone()).or_default();
        entry.count += 1;
        entry.elapsed_ms = entry.elapsed_ms.saturating_add(r.elapsed_ms);
        entry.max_elapsed_ms = entry.max_elapsed_ms.max(r.elapsed_ms);
        if r.timed_out {
            entry.timed_out += 1;
        }
        if r.cancelled {
            entry.cancelled += 1;
        }
        if r.spawn_error {
            entry.spawn_errors += 1;
        }
        if !r.phase.is_empty() {
            *out.phases.entry(r.phase.clone()).or_insert(0) += 1;
        }
        if !r.reason.is_empty() {
            *out.reasons.entry(r.reason.clone()).or_insert(0) += 1;
        }
    }
    out
}

/// Monotonic count of external commands spawned by this process (all cleanup
/// probes and official commands go through `run_command_cancellable`).
pub fn commands_executed() -> u64 {
    COMMANDS_EXECUTED.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Default)]
pub struct CmdOutput {
    pub status: Option<i32>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub spawn_error: Option<String>,
    /// True when stdout or stderr exceeded the capture cap and bytes were
    /// dropped. Truncated output is never considered a successful probe.
    pub truncated: bool,
}

impl CmdOutput {
    pub fn ok(&self) -> bool {
        !self.timed_out
            && !self.cancelled
            && !self.truncated
            && self.spawn_error.is_none()
            && self.status == Some(0)
    }

    pub fn stdout_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stdout).to_string()
    }

    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr).to_string()
    }
}

fn spawn_reader<R: Read + Send + 'static>(
    mut reader: R,
    cap: usize,
) -> (Receiver<Vec<u8>>, Arc<AtomicBool>) {
    let (tx, rx) = mpsc::channel();
    let truncated = Arc::new(AtomicBool::new(false));
    let truncated_flag = truncated.clone();
    thread::spawn(move || {
        let mut sent = 0usize;
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if sent < cap {
                        let take = (cap - sent).min(n);
                        if take < n {
                            truncated_flag.store(true, Ordering::Relaxed);
                        }
                        if tx.send(buf[..take].to_vec()).is_err() {
                            break;
                        }
                        sent += take;
                    } else {
                        // Keep draining so the child never blocks on a full pipe.
                        truncated_flag.store(true, Ordering::Relaxed);
                    }
                }
                Err(_) => break,
            }
        }
    });
    (rx, truncated)
}

/// Collect already-captured chunks without waiting forever for a pipe that
/// some escaped descendant might still hold open.
fn collect_reader(rx: Option<Receiver<Vec<u8>>>, grace: Duration) -> Vec<u8> {
    let Some(rx) = rx else {
        return Vec::new();
    };
    let deadline = Instant::now() + grace;
    let mut out = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(chunk) => out.extend_from_slice(&chunk),
            Err(_) => break,
        }
    }
    out
}

#[cfg(unix)]
fn kill_own_process_group(child: &mut std::process::Child) {
    // Only the child created by this invocation and its descendants are
    // signalled: the child is in its own process group whose id equals its
    // pid. Unrelated user processes are never matched.
    if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(not(unix))]
fn kill_own_process_group(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub fn run_command(
    program: &OsStr,
    args: &[OsString],
    cwd: Option<&Path>,
    env: &[(OsString, OsString)],
    timeout: Duration,
    max_output: usize,
) -> CmdOutput {
    run_command_cancellable(program, args, cwd, env, timeout, max_output, None)
}

/// Bounded external command runner that also observes a caller-owned
/// cancellation flag. Only the child created by this invocation is killed;
/// cancellation never matches other user cargo/git/node processes.
pub fn run_command_cancellable(
    program: &OsStr,
    args: &[OsString],
    cwd: Option<&Path>,
    env: &[(OsString, OsString)],
    timeout: Duration,
    max_output: usize,
    cancel: Option<&dyn Fn() -> bool>,
) -> CmdOutput {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (key, value) in env {
        cmd.env(key, value);
    }
    // Set the child's process group in the child before exec (safe
    // CommandExt API). Forked grandchildren therefore stay in the same group
    // and are reaped on timeout/cancel; no post-spawn setpgid race.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    COMMANDS_EXECUTED.fetch_add(1, Ordering::Relaxed);
    let program_name = program_basename(program);
    crate::access::record_process(&program.to_string_lossy());
    let start_wall_ms = now_epoch_ms();
    let wall_start = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            record_process_event(
                &program_name,
                start_wall_ms,
                wall_start.elapsed().as_millis() as u64,
                None,
                false,
                false,
                true,
            );
            return CmdOutput {
                spawn_error: Some(e.to_string()),
                ..Default::default()
            };
        }
    };
    let (stdout_reader, stdout_truncated) = match child.stdout.take() {
        Some(p) => {
            let (rx, f) = spawn_reader(p, max_output);
            (Some(rx), Some(f))
        }
        None => (None, None),
    };
    let (stderr_reader, stderr_truncated) = match child.stderr.take() {
        Some(p) => {
            let (rx, f) = spawn_reader(p, max_output);
            (Some(rx), Some(f))
        }
        None => (None, None),
    };
    let start = Instant::now();
    let mut timed_out = false;
    let mut cancelled = false;
    let mut status: Option<i32> = None;
    loop {
        match child.try_wait() {
            Ok(Some(done)) => {
                status = done.code();
                break;
            }
            Ok(None) => {
                if cancel.map(|f| f()).unwrap_or(false) {
                    kill_own_process_group(&mut child);
                    cancelled = true;
                    break;
                }
                if start.elapsed() >= timeout {
                    kill_own_process_group(&mut child);
                    timed_out = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                kill_own_process_group(&mut child);
                record_process_event(
                    &program_name,
                    start_wall_ms,
                    wall_start.elapsed().as_millis() as u64,
                    None,
                    cancelled,
                    timed_out,
                    true,
                );
                return CmdOutput {
                    spawn_error: Some(e.to_string()),
                    timed_out,
                    cancelled,
                    ..Default::default()
                };
            }
        }
    }
    let grace = Duration::from_millis(800);
    let stdout = collect_reader(stdout_reader, grace);
    let stderr = collect_reader(stderr_reader, grace);
    let truncated = stdout_truncated
        .as_ref()
        .map(|f| f.load(Ordering::Relaxed))
        .unwrap_or(false)
        || stderr_truncated
            .as_ref()
            .map(|f| f.load(Ordering::Relaxed))
            .unwrap_or(false);
    record_process_event(
        &program_name,
        start_wall_ms,
        wall_start.elapsed().as_millis() as u64,
        status,
        cancelled,
        timed_out,
        false,
    );
    CmdOutput {
        status,
        timed_out,
        cancelled,
        stdout,
        stderr,
        spawn_error: None,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn env_of(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn oversized_output_is_flagged_truncated_and_not_ok() {
        let out = run_command(
            OsStr::new("/bin/sh"),
            &[
                OsString::from("-c"),
                OsString::from("yes 0123456789 | head -c 5000"),
            ],
            None,
            &env_of(&[("PATH", "/usr/bin:/bin")]),
            Duration::from_secs(5),
            100,
        );
        assert_eq!(out.status, Some(0));
        assert!(out.truncated);
        assert!(!out.ok());
        assert_eq!(out.stdout.len(), 100);
        let small = run_command(
            OsStr::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from("printf ok")],
            None,
            &env_of(&[("PATH", "/usr/bin:/bin")]),
            Duration::from_secs(5),
            100,
        );
        assert!(!small.truncated);
        assert!(small.ok());
    }

    #[test]
    fn times_out_and_kills_child() {
        let out = run_command(
            OsStr::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from("sleep 5")],
            None,
            &env_of(&[("PATH", "/usr/bin:/bin")]),
            Duration::from_millis(150),
            1024,
        );
        assert!(out.timed_out);
        assert!(!out.ok());
    }

    #[test]
    fn timeout_reaps_grandchildren_holding_stdout_pipe() {
        let start = Instant::now();
        let out = run_command(
            OsStr::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from("sleep 3 & wait")],
            None,
            &env_of(&[("PATH", "/usr/bin:/bin")]),
            Duration::from_millis(150),
            1024,
        );
        let elapsed = start.elapsed();
        assert!(out.timed_out);
        assert!(
            elapsed < Duration::from_secs(2),
            "grandchild kept pipe open for {elapsed:?}"
        );
    }

    #[test]
    fn timeout_kills_grandchild_before_it_can_write_a_marker() {
        let tmp = tempfile::TempDir::new().unwrap();
        let marker = tmp.path().join("grandchild-ran");
        let script = format!("(sleep 1; echo ran > \"{}\" ) & wait", marker.display());
        let out = run_command(
            OsStr::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from(script)],
            None,
            &env_of(&[("PATH", "/usr/bin:/bin")]),
            Duration::from_millis(150),
            1024,
        );
        assert!(out.timed_out);
        std::thread::sleep(Duration::from_millis(1300));
        assert!(
            !marker.exists(),
            "grandchild survived process-group kill and wrote its marker"
        );
    }

    #[test]
    fn caps_output_without_deadlocking() {
        let out = run_command(
            OsStr::new("/bin/sh"),
            &[
                OsString::from("-c"),
                OsString::from("yes x | head -c 200000"),
            ],
            None,
            &env_of(&[("PATH", "/usr/bin:/bin")]),
            Duration::from_secs(5),
            1024,
        );
        // Output beyond the cap is drained without deadlocking the child, but
        // the result is flagged truncated and never treated as a valid probe.
        assert!(out.truncated, "{out:?}");
        assert!(!out.ok(), "{out:?}");
        assert_eq!(out.stdout.len(), 1024);
    }

    #[test]
    fn cancel_kills_own_child_promptly() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let flag = Arc::new(AtomicBool::new(false));
        let flag2 = flag.clone();
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(120));
            flag2.store(true, Ordering::Relaxed);
        });
        let start = Instant::now();
        let out = run_command_cancellable(
            OsStr::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from("sleep 5")],
            None,
            &env_of(&[("PATH", "/usr/bin:/bin")]),
            Duration::from_secs(10),
            1024,
            Some(&|| flag.load(Ordering::Relaxed)),
        );
        let elapsed = start.elapsed();
        handle.join().unwrap();
        assert!(out.cancelled);
        assert!(!out.ok());
        assert!(elapsed < Duration::from_secs(2), "cancel took {elapsed:?}");
    }

    #[test]
    fn clears_inherited_environment_and_sets_explicit_only() {
        let out = run_command(
            OsStr::new("/usr/bin/env"),
            &[],
            None,
            &env_of(&[("PATH", "/usr/bin:/bin"), ("ONLY_THIS", "yes")]),
            Duration::from_secs(5),
            64 * 1024,
        );
        let text = out.stdout_lossy();
        assert_eq!(out.status, Some(0));
        assert!(text.contains("ONLY_THIS=yes"));
        assert!(!text.contains("HOME="));
    }
}
