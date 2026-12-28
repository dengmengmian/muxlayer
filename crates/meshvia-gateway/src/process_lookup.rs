//! Best-effort process identification for local ingress connections.
//!
//! macOS does not expose a portable, unsafe-free API for "which process owns
//! this TCP source port" from a user-space Tauri app. `lsof` plus `ps` is a
//! bounded, read-only observation. A missing name is reported as unknown; it
//! is never guessed from a destination or a rule.

#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::sync::Semaphore;

#[cfg(not(target_os = "macos"))]
use crate::connections::NoProcessLookup;
use crate::connections::{LocalProcess, ProcessLookup};

const LOOKUP_TIMEOUT: Duration = Duration::from_millis(900);
const CACHE_TTL: Duration = Duration::from_secs(3);

pub fn default_process_lookup() -> Arc<dyn ProcessLookup> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(MacProcessLookup::new())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(NoProcessLookup)
    }
}

#[cfg(target_os = "macos")]
pub struct MacProcessLookup {
    permits: Arc<Semaphore>,
    cache: StdMutex<HashMap<u16, CachedName>>,
}

#[cfg(target_os = "macos")]
struct CachedName {
    at: Instant,
    process: Option<LocalProcess>,
}

#[cfg(target_os = "macos")]
impl Default for MacProcessLookup {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "macos")]
impl MacProcessLookup {
    pub fn new() -> Self {
        Self {
            // Identification is additive metadata. Never let a slow lsof delay
            // or starve data-plane work.
            permits: Arc::new(Semaphore::new(2)),
            cache: StdMutex::new(HashMap::new()),
        }
    }

    fn cached(&self, port: u16) -> Option<Option<LocalProcess>> {
        let cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache
            .get(&port)
            .filter(|entry| entry.at.elapsed() < CACHE_TTL)
            .map(|entry| entry.process.clone())
    }

    fn remember(&self, port: u16, process: Option<LocalProcess>) {
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.len() >= 256 {
            cache.retain(|_, entry| entry.at.elapsed() < CACHE_TTL);
            if cache.len() >= 256 {
                cache.clear();
            }
        }
        cache.insert(
            port,
            CachedName {
                at: Instant::now(),
                process,
            },
        );
    }
}

#[cfg(target_os = "macos")]
#[async_trait]
impl ProcessLookup for MacProcessLookup {
    async fn lookup(&self, source: SocketAddr) -> Option<LocalProcess> {
        if !source.ip().is_loopback() || source.port() == 0 {
            return None;
        }
        let port = source.port();
        if let Some(cached) = self.cached(port) {
            return cached;
        }
        let permit = self.permits.clone().try_acquire_owned().ok()?;
        let process = lookup_port(port, std::process::id()).await;
        drop(permit);
        self.remember(port, process.clone());
        process
    }
}

#[cfg(target_os = "macos")]
async fn lookup_port(port: u16, self_pid: u32) -> Option<LocalProcess> {
    let output = tokio::time::timeout(
        LOOKUP_TIMEOUT,
        tokio::process::Command::new("lsof")
            .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:ESTABLISHED", "-Fpc"])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let pid = parse_lsof_pid(&text, self_pid)?;
    let output = tokio::time::timeout(
        LOOKUP_TIMEOUT,
        tokio::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let name = process_name(&path)?;
    let app_label = outer_app_label(&path);
    let executable_path = path.starts_with('/').then(|| path.clone());
    Some(LocalProcess {
        pid,
        name,
        app_label,
        executable_path,
    })
}

/// Parse `lsof -Fpc` records and return the first process that is not MeshVia.
#[cfg(target_os = "macos")]
fn parse_lsof_pid(text: &str, self_pid: u32) -> Option<u32> {
    for line in text.lines() {
        let Some(value) = line.strip_prefix('p') else {
            continue;
        };
        let Ok(pid) = value.trim().parse::<u32>() else {
            continue;
        };
        if pid != self_pid {
            return Some(pid);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn process_name(path: &str) -> Option<String> {
    let name = std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned());
    sanitize_label(&name)
}

/// Display label of the outermost `.app` bundle containing `path`. Nested
/// helpers (`Foo.app/Contents/Resources/Helper.app/...`) belong to `Foo`.
#[cfg(target_os = "macos")]
fn outer_app_label(path: &str) -> Option<String> {
    let mut outermost: Option<&std::path::Path> = None;
    for ancestor in std::path::Path::new(path).ancestors() {
        if ancestor
            .extension()
            .is_some_and(|extension| extension == "app")
        {
            outermost = Some(ancestor);
        }
    }
    let stem = outermost?.file_stem()?.to_string_lossy();
    sanitize_label(&stem)
}

#[cfg(target_os = "macos")]
fn sanitize_label(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().any(char::is_control) || value.chars().count() > 128 {
        None
    } else {
        Some(value.to_owned())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn parses_lsof_records_and_skips_the_ingress_process() {
        let text = "p999\ncmeshvia-client\np1234\ncSafari\n";
        assert_eq!(parse_lsof_pid(text, 999), Some(1234));
        assert_eq!(parse_lsof_pid(text, 1234), Some(999));
        assert_eq!(parse_lsof_pid("garbage", 1), None);
        assert_eq!(parse_lsof_pid("", 1), None);
    }

    #[test]
    fn takes_the_basename_of_the_process_command() {
        assert_eq!(
            process_name("/Applications/Safari.app/Contents/MacOS/Safari"),
            Some("Safari".to_owned())
        );
        assert_eq!(process_name(""), None);
    }

    #[test]
    fn nested_helpers_belong_to_the_outer_application() {
        assert_eq!(
            outer_app_label(
                "/Applications/ChatGPT.app/Contents/Resources/Spot.app/Contents/MacOS/Spot"
            ),
            Some("ChatGPT".to_owned())
        );
        assert_eq!(
            outer_app_label("/Applications/ChatGPT.app/Contents/Frameworks/Codex Framework.framework/Versions/1/Helpers/Codex (Aperitif).app/Contents/MacOS/Codex (Aperitif)"),
            Some("ChatGPT".to_owned())
        );
        assert_eq!(
            outer_app_label("/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper"),
            Some("Google Chrome".to_owned())
        );
        assert_eq!(outer_app_label("/usr/bin/curl"), None);
    }
}
