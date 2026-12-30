//! Persistent Agent Gateway CLI path overrides.
//!
//! The Desktop app and the headless Agent Service must observe the same paths.
//! The Desktop app's own SQLite file is the Model Gateway database, so these
//! settings live in the **CLI data directory** database (`~/.muxlayer` by
//! default). `agentgate-serve agent-service` reads them before discovering
//! Codex / Claude Code, which makes a Desktop-saved path effective for
//! MCP-auto-started services too.

use std::path::{Path, PathBuf};

use super::protocol::{AgentError, ErrorCode};

pub const CODEX_BIN_KEY: &str = "agent_gateway.codex_bin";
pub const CLAUDE_BIN_KEY: &str = "agent_gateway.claude_bin";
/// R0 动态路径键：`agent_gateway.agent.<agent-id>.bin`。旧 key 仍可读，映射到规范 ID。
pub const AGENT_BIN_PREFIX: &str = "agent_gateway.agent.";
pub const AGENT_BIN_SUFFIX: &str = ".bin";

pub fn agent_bin_key(agent_id: &str) -> String {
    format!("{AGENT_BIN_PREFIX}{agent_id}{AGENT_BIN_SUFFIX}")
}

/// 读取所有显式路径覆盖：规范 Agent ID → 绝对路径。旧版 codex/claude key 作为兼容映射。
pub fn load_agent_overrides(
    db_dir: &Path,
) -> Result<std::collections::HashMap<String, PathBuf>, AgentError> {
    let mut overrides = std::collections::HashMap::new();
    if !db_dir.join("agentgate.db").is_file() {
        return Ok(overrides);
    }
    let pool = open_pool(db_dir)?;
    let conn = pool
        .get()
        .map_err(|error| storage_error(format!("cannot acquire settings connection: {error}")))?;
    let mut stmt = conn
        .prepare("SELECT key, value FROM app_settings WHERE key LIKE ?1")
        .map_err(|error| storage_error(format!("cannot list agent paths: {error}")))?;
    let rows = stmt
        .query_map([format!("{AGENT_BIN_PREFIX}%")], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| storage_error(format!("cannot query agent paths: {error}")))?;
    for row in rows {
        let (key, value) =
            row.map_err(|error| storage_error(format!("cannot read agent path: {error}")))?;
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = key.strip_prefix(AGENT_BIN_PREFIX) {
            if let Some(agent_id) = rest.strip_suffix(AGENT_BIN_SUFFIX) {
                if !agent_id.is_empty() {
                    overrides.insert(agent_id.to_string(), PathBuf::from(trimmed));
                }
            }
        }
    }
    drop(stmt);
    let legacy = AgentPaths {
        codex_bin: read_path(&conn, CODEX_BIN_KEY)?,
        claude_bin: read_path(&conn, CLAUDE_BIN_KEY)?,
    };
    // 旧 key 只在没有新 key 时生效（兼容历史用户配置）。
    if let Some(path) = legacy.codex_bin {
        overrides.entry("codex".into()).or_insert(path);
    }
    if let Some(path) = legacy.claude_bin {
        overrides.entry("claude-code".into()).or_insert(path);
    }
    Ok(overrides)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentPaths {
    pub codex_bin: Option<PathBuf>,
    pub claude_bin: Option<PathBuf>,
}

fn storage_error(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Storage, message)
}

fn open_pool(db_dir: &Path) -> Result<crate::storage::db::DbPool, AgentError> {
    crate::storage::db::init_database(&db_dir.to_path_buf())
        .map_err(|error| storage_error(format!("cannot open Agent Gateway settings: {error}")))
}

fn read_path(conn: &rusqlite::Connection, key: &str) -> Result<Option<PathBuf>, AgentError> {
    let value = crate::storage::app_settings::get(conn, key)
        .map_err(|error| storage_error(format!("cannot read {key}: {error}")))?;
    Ok(value
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from))
}

/// Load configured CLI overrides. Missing keys mean automatic discovery.
pub fn load(db_dir: &Path) -> Result<AgentPaths, AgentError> {
    // Reading status must not create a CLI database just because the Desktop
    // page was opened before agentgate-serve was installed.
    if !db_dir.join("agentgate.db").is_file() {
        return Ok(AgentPaths::default());
    }
    let pool = open_pool(db_dir)?;
    let conn = pool
        .get()
        .map_err(|error| storage_error(format!("cannot acquire settings connection: {error}")))?;
    Ok(AgentPaths {
        codex_bin: read_path(&conn, CODEX_BIN_KEY)?,
        claude_bin: read_path(&conn, CLAUDE_BIN_KEY)?,
    })
}

/// Save (or clear with `None`) one CLI override. The value must be absolute;
/// validation against the real executable happens in the Desktop command
/// before this function is called.
pub fn set_bin(db_dir: &Path, key: &str, value: Option<&Path>) -> Result<(), AgentError> {
    if key != CODEX_BIN_KEY && key != CLAUDE_BIN_KEY {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "unsupported Agent Gateway path setting",
        ));
    }
    let pool = open_pool(db_dir)?;
    let conn = pool
        .get()
        .map_err(|error| storage_error(format!("cannot acquire settings connection: {error}")))?;
    match value {
        Some(path) => {
            if !path.is_absolute() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "Agent CLI path must be absolute",
                ));
            }
            crate::storage::app_settings::set(&conn, key, &path.to_string_lossy())
                .map_err(|error| storage_error(format!("cannot save {key}: {error}")))
        }
        None => crate::storage::app_settings::set(&conn, key, "")
            .map_err(|error| storage_error(format!("cannot clear {key}: {error}"))),
    }
}

/// 保存/清除某个 Agent 的显式可执行路径（动态键）。值必须为绝对路径。
pub fn set_agent_bin(
    db_dir: &Path,
    agent_id: &str,
    value: Option<&Path>,
) -> Result<(), AgentError> {
    if agent_id.is_empty()
        || !agent_id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
    {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "invalid agent id for path setting",
        ));
    }
    let pool = open_pool(db_dir)?;
    let conn = pool
        .get()
        .map_err(|error| storage_error(format!("cannot acquire settings connection: {error}")))?;
    let key = agent_bin_key(agent_id);
    match value {
        Some(path) => {
            if !path.is_absolute() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "Agent CLI path must be absolute",
                ));
            }
            crate::storage::app_settings::set(&conn, &key, &path.to_string_lossy())
                .map_err(|error| storage_error(format!("cannot save {key}: {error}")))
        }
        None => crate::storage::app_settings::set(&conn, &key, "")
            .map_err(|error| storage_error(format!("cannot clear {key}: {error}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "agentgate_settings_{name}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn paths_round_trip_and_clear() {
        let dir = temp_dir("round_trip");
        assert_eq!(load(&dir).unwrap(), AgentPaths::default());
        let codex = PathBuf::from("/opt/homebrew/bin/codex");
        let claude = PathBuf::from("/Users/me/.local/bin/claude");
        set_bin(&dir, CODEX_BIN_KEY, Some(&codex)).unwrap();
        set_bin(&dir, CLAUDE_BIN_KEY, Some(&claude)).unwrap();
        assert_eq!(
            load(&dir).unwrap(),
            AgentPaths {
                codex_bin: Some(codex),
                claude_bin: Some(claude)
            }
        );
        set_bin(&dir, CODEX_BIN_KEY, None).unwrap();
        assert_eq!(load(&dir).unwrap().codex_bin, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relative_paths_are_rejected() {
        let dir = temp_dir("relative");
        let error = set_bin(&dir, CODEX_BIN_KEY, Some(Path::new("codex"))).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let dir = temp_dir("key");
        let error = set_bin(&dir, "some.other.key", None).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        let _ = std::fs::remove_dir_all(dir);
    }
}
