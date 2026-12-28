//! Bounded external command runner (cargo metadata / git read-only probes).
//!
//! No shell, explicit environment only, hard timeout, capped output capture
//! (readers drain the pipes after the cap so a chatty child cannot deadlock).

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct CmdOutput {
    pub status: Option<i32>,
    pub timed_out: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub spawn_error: Option<String>,
}

impl CmdOutput {
    pub fn ok(&self) -> bool {
        !self.timed_out && self.spawn_error.is_none() && self.status == Some(0)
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
) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if kept.len() < cap {
                        let take = (cap - kept.len()).min(n);
                        kept.extend_from_slice(&buf[..take]);
                    }
                }
                Err(_) => break,
            }
        }
        kept
    })
}

pub fn run_command(
    program: &OsStr,
    args: &[OsString],
    cwd: Option<&Path>,
    env: &[(OsString, OsString)],
    timeout: Duration,
    max_output: usize,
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
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            return CmdOutput {
                spawn_error: Some(e.to_string()),
                ..Default::default()
            };
        }
    };
    let stdout_reader = child.stdout.take().map(|p| spawn_reader(p, max_output));
    let stderr_reader = child.stderr.take().map(|p| spawn_reader(p, max_output));
    let start = Instant::now();
    let mut timed_out = false;
    let mut status: Option<i32> = None;
    loop {
        match child.try_wait() {
            Ok(Some(done)) => {
                status = done.code();
                break;
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                return CmdOutput {
                    spawn_error: Some(e.to_string()),
                    timed_out,
                    ..Default::default()
                };
            }
        }
    }
    let stdout = stdout_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    CmdOutput {
        status,
        timed_out,
        stdout,
        stderr,
        spawn_error: None,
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
        assert!(out.ok(), "{out:?}");
        assert_eq!(out.stdout.len(), 1024);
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
