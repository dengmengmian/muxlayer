//! 发现 CodeLeveler Runtime。
//!
//! socket 文件在，只能说明路径还在。在线与否以 RuntimeInfo 的协议应答为准。
//! 自定义 socket 只来自显式配置，探测失败就保持失败。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use specta::Type;

use super::leveler_client;
use super::leveler_wire::{tagged, WireError};

pub const NO_WORKSPACE: &str = "no-workspace";

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct RuntimeProbe {
    pub socket: String,
    pub workspace: String,
    pub online: bool,
    pub runtime_id: String,
    pub pid: u32,
    pub version: String,
    pub config_fingerprint: String,
    pub accepting_work: bool,
    pub active_turns: u32,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomSocket {
    pub socket: String,
    pub workspace: String,
}

pub fn path_hash(path: &str) -> String {
    let digest = Sha256::digest(path.as_bytes());
    digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn leveler_home() -> PathBuf {
    if let Some(home) = std::env::var_os("LEVELER_HOME") {
        return PathBuf::from(home);
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".leveler"))
        .unwrap_or_else(|| PathBuf::from(".leveler"))
}

pub fn socket_for_hash(home: &Path, hash: &str) -> PathBuf {
    home.join("run")
        .join("sockets")
        .join(format!("{hash}.sock"))
}

pub fn candidate_hashes(namespace: &str, project: &str) -> Vec<String> {
    let mut hashes = Vec::new();
    if namespace.rsplit(':').next() == Some(NO_WORKSPACE) {
        hashes.push(path_hash(NO_WORKSPACE));
    }
    if let Some(slug) = namespace.rsplit(':').next() {
        if let Some(hash) = slug.rsplit('-').next() {
            if hash.len() == 16 && hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
                hashes.push(hash.to_string());
            }
        }
    }
    if !project.is_empty() {
        hashes.push(path_hash(project));
        if let Ok(canonical) = fs::canonicalize(project) {
            hashes.push(path_hash(&canonical.to_string_lossy()));
        }
    }
    hashes.sort();
    hashes.dedup();
    hashes
}

#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn load_custom(path: &Path) -> Result<Vec<CustomSocket>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    serde_json::from_str(&text).map_err(|err| err.to_string())
}

#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn store_custom(path: &Path, sockets: &[CustomSocket]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let body = serde_json::to_vec_pretty(sockets).map_err(|err| err.to_string())?;
    fs::write(path, body).map_err(|err| err.to_string())
}

pub fn probe(home: &Path, custom: &[CustomSocket], timeout: Duration) -> Vec<RuntimeProbe> {
    let mut planned = Vec::new();
    let sockets = home.join("run").join("sockets");
    if let Ok(entries) = fs::read_dir(&sockets) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("sock") {
                continue;
            }
            planned.push((path, String::new()));
        }
    }
    for item in custom {
        planned.push((PathBuf::from(&item.socket), item.workspace.clone()));
    }
    planned.sort_by(|left, right| left.0.cmp(&right.0));
    planned.dedup_by(|left, right| left.0 == right.0);
    planned
        .into_iter()
        .map(|(path, workspace)| probe_one(&path, &workspace, timeout))
        .collect()
}

pub fn probe_one(path: &Path, workspace: &str, timeout: Duration) -> RuntimeProbe {
    let mut probe = RuntimeProbe {
        socket: path.display().to_string(),
        workspace: workspace.to_string(),
        online: false,
        runtime_id: String::new(),
        pid: 0,
        version: String::new(),
        config_fingerprint: String::new(),
        accepting_work: false,
        active_turns: 0,
        error: String::new(),
    };
    if !path.exists() {
        probe.error = "socket is not present".into();
        return probe;
    }
    match leveler_client::call(path, timeout, &tagged("runtime_info", None)) {
        Ok(body) => fill_info(&mut probe, &body),
        Err(err) => {
            probe.online = false;
            probe.error = explain_connect_error(&err);
        }
    }
    probe
}

fn fill_info(probe: &mut RuntimeProbe, body: &Value) {
    let empty = json!({});
    let info = body.get("body").unwrap_or(&empty);
    let runtime_id = info
        .get("runtime_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if runtime_id.is_empty() {
        probe.error = "runtime_info did not include runtime_id".into();
        return;
    }
    probe.online = true;
    probe.runtime_id = runtime_id;
    probe.pid = info.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
    probe.version = info
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    probe.config_fingerprint = info
        .get("config_fingerprint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    probe.accepting_work = info
        .pointer("/health/accepting_work")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    probe.active_turns = info
        .pointer("/health/active_turns")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
}

pub fn matches_probe(namespace: &str, project: &str, probe: &RuntimeProbe) -> bool {
    if !probe.workspace.is_empty() && (probe.workspace == project || probe.workspace == namespace) {
        return true;
    }
    let file_hash = Path::new(&probe.socket)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    candidate_hashes(namespace, project)
        .iter()
        .any(|hash| hash == file_hash)
}

pub fn explain_connect_error(err: &WireError) -> String {
    err.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_host::leveler_client::script::{Reply, Script};
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn path_hash_matches_codeleveler_socket_names() {
        assert_eq!(path_hash("no-workspace"), "8fd0cf4052a59498");
        assert_eq!(path_hash("/tmp/muxlayer-phase2-a"), "7ea02aa70c10e65d");
        assert_ne!(path_hash("/tmp/a"), path_hash("/tmp/b"));
    }

    #[test]
    fn project_hashes_do_not_cross() {
        let left = candidate_hashes("/home/leveler:-repo-aaaaaaaaaaaaaaaa", "/tmp/a");
        let right = candidate_hashes("/home/leveler:-repo-bbbbbbbbbbbbbbbb", "/tmp/b");
        assert!(left.iter().any(|hash| hash == "aaaaaaaaaaaaaaaa"));
        assert!(right.iter().any(|hash| hash == "bbbbbbbbbbbbbbbb"));
        assert!(!left.iter().any(|hash| hash == "bbbbbbbbbbbbbbbb"));
    }

    #[test]
    fn no_workspace_uses_the_fixed_hash() {
        let hashes = candidate_hashes("/home/leveler:no-workspace", "");
        assert_eq!(hashes, vec![path_hash("no-workspace")]);
    }

    #[test]
    fn a_socket_file_without_a_protocol_answer_is_offline() {
        let dir = std::env::temp_dir().join(format!("muxlayer-p2-dead-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let socket = dir
            .join("run")
            .join("sockets")
            .join("abcdefabcdefabcd.sock");
        fs::create_dir_all(socket.parent().unwrap()).unwrap();
        fs::write(&socket, b"").unwrap();
        let found = probe(&dir, &[], Duration::from_millis(200));
        assert_eq!(found.len(), 1);
        assert!(!found[0].online);
        assert!(!found[0].error.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn protocol_runtime_info_is_required_to_mark_online() {
        let script = Script::spawn(|_| {
            Reply::Json(json!({
                "type": "runtime_info",
                "body": {
                    "runtime_id": "rt-1",
                    "pid": 42,
                    "version": "1.0.27",
                    "config_fingerprint": "cfg",
                    "health": {"accepting_work": true, "active_turns": 1}
                }
            }))
        });
        let probe = probe_one(script.path(), "/tmp/project", Duration::from_secs(2));
        assert!(probe.online);
        assert_eq!(probe.runtime_id, "rt-1");
        assert_eq!(probe.pid, 42);
        assert_eq!(probe.active_turns, 1);
        assert_eq!(probe.config_fingerprint, "cfg");
    }

    #[test]
    fn custom_socket_failure_stays_failed() {
        let missing = Path::new("/tmp/muxlayer-p2-custom-missing.sock");
        let probe = probe_one(missing, "/tmp/custom", Duration::from_millis(200));
        assert!(!probe.online);
        assert!(probe.error.contains("not present") || !probe.error.is_empty());
    }
}
