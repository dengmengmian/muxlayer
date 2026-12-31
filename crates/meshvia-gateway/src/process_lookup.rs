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
    snapshot: tokio::sync::Mutex<Option<ListenerSnapshot>>,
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
            snapshot: tokio::sync::Mutex::new(None),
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
        let permit = self.permits.try_acquire().ok()?;
        let process = tokio::time::timeout(LOOKUP_TIMEOUT, async {
            let pid = parse_lsof_pid(&list_connections(port).await?, std::process::id())?;
            processes(&pid.to_string()).await?.remove(&pid)
        })
        .await
        .ok()
        .flatten();
        drop(permit);
        self.remember(port, process.clone());
        process
    }

    async fn lookup_connection(
        &self,
        source: SocketAddr,
        listener: SocketAddr,
    ) -> Option<LocalProcess> {
        if !source.ip().is_loopback() || !listener.ip().is_loopback() {
            return None;
        }
        let requested = Instant::now();
        tokio::time::timeout(LOOKUP_TIMEOUT, async {
            let mut last = self.snapshot.lock().await;
            // Share a sample only with connections accepted before it began.
            // A later connection may already have reused the source port.
            if let Some(sample) = last
                .as_ref()
                .filter(|s| s.listener == listener && s.at >= requested)
            {
                return sample.clients.get(&source).cloned();
            }
            tokio::task::yield_now().await;
            let at = Instant::now();
            let clients = listener_clients(listener).await.unwrap_or_default();
            let process = clients.get(&source).cloned();
            *last = Some(ListenerSnapshot {
                listener,
                at,
                clients,
            });
            process
        })
        .await
        .ok()
        .flatten()
    }
}

#[cfg(target_os = "macos")]
struct ListenerSnapshot {
    listener: SocketAddr,
    at: Instant,
    clients: HashMap<SocketAddr, LocalProcess>,
}

#[cfg(target_os = "macos")]
async fn list_connections(port: u16) -> Option<String> {
    let output = tokio::process::Command::new("/usr/sbin/lsof")
        .kill_on_drop(true)
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:ESTABLISHED", "-Fpn"])
        .output()
        .await
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(target_os = "macos")]
async fn listener_clients(listener: SocketAddr) -> Option<HashMap<SocketAddr, LocalProcess>> {
    let text = list_connections(listener.port()).await?;
    let suffix = format!("->{listener}");
    let mut owners = HashMap::new();
    let mut pid = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix('p') {
            pid = value
                .parse::<u32>()
                .ok()
                .filter(|p| *p != std::process::id());
        } else if let (Some(owner), Some(source)) = (
            pid,
            line.strip_prefix('n')
                .and_then(|v| v.strip_suffix(&suffix))
                .and_then(|v| v.parse::<SocketAddr>().ok()),
        ) {
            owners
                .entry(source)
                .and_modify(|old| {
                    if *old != Some(owner) {
                        *old = None;
                    }
                })
                .or_insert(Some(owner));
        }
    }
    let ids = owners
        .values()
        .flatten()
        .collect::<std::collections::BTreeSet<_>>();
    if ids.is_empty() {
        return Some(HashMap::new());
    }
    let pids = ids
        .into_iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let paths = processes(&pids).await?;
    Some(
        owners
            .into_iter()
            .filter_map(|(source, owner)| Some((source, paths.get(&owner?)?.clone())))
            .collect(),
    )
}

#[cfg(target_os = "macos")]
async fn processes(pids: &str) -> Option<HashMap<u32, LocalProcess>> {
    let output = tokio::process::Command::new("/bin/ps")
        .kill_on_drop(true)
        .args(["-p", pids, "-o", "pid=,comm="])
        .output()
        .await
        .ok()?;
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let (pid, path) = line.trim().split_once(char::is_whitespace)?;
                let pid = pid.parse().ok()?;
                Some((pid, local_process(pid, path.trim().to_owned())?))
            })
            .collect(),
    )
}

#[cfg(target_os = "macos")]
fn local_process(pid: u32, path: String) -> Option<LocalProcess> {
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

/// Require a unique owner other than the proxy itself.
#[cfg(target_os = "macos")]
fn parse_lsof_pid(text: &str, self_pid: u32) -> Option<u32> {
    let mut owner = None;
    for line in text.lines() {
        let Some(value) = line.strip_prefix('p') else {
            continue;
        };
        let Ok(pid) = value.trim().parse::<u32>() else {
            continue;
        };
        if pid != self_pid {
            if owner.is_some_and(|old| old != pid) {
                return None;
            }
            owner = Some(pid);
        }
    }
    owner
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

    #[tokio::test]
    async fn concurrent_shared_lookups_are_independent_of_port_observation() {
        let lookup = Arc::new(MacProcessLookup::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let child = tokio::process::Command::new("/usr/bin/nc")
            .args(["127.0.0.1", &addr.port().to_string()])
            .stdin(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (_socket, source) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let _busy = lookup.permits.acquire_many(2).await.unwrap();
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..24 {
            let lookup = lookup.clone();
            tasks.spawn(async move { lookup.lookup_connection(source, addr).await });
        }
        tokio::time::timeout(LOOKUP_TIMEOUT + Duration::from_millis(200), async {
            while let Some(result) = tasks.join_next().await {
                assert_eq!(result.unwrap().map(|p| p.pid), child.id());
            }
        })
        .await
        .unwrap();
        assert!(lookup.cached(source.port()).is_none());
    }

    #[test]
    fn ambiguous_port_owners_are_not_used_for_policy_selection() {
        assert_eq!(parse_lsof_pid("p101\nca\np102\ncb\n", 999), None);
    }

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
