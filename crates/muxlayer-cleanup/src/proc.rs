//! Bounded external command runner (cargo metadata / git read-only probes).
//!
//! No shell, explicit environment only, hard timeout, capped output capture
//! (readers drain the pipes after the cap so a chatty child cannot deadlock).

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

static COMMANDS_EXECUTED: AtomicU64 = AtomicU64::new(0);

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
    crate::access::record_process(&program.to_string_lossy());
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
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
