//! 客户端接入状态的唯一判定。
//!
//! 分开回答三件事:配置写进去了吗、写的内容和当前网关一致吗、这个客户端最近一次真实
//! 请求成功是什么时候。旧实现只看令牌前缀,换端口 / 地址 / 令牌之后仍显示「已接入」。

use rusqlite::{types::Value as SqlValue, Connection, OptionalExtension};
use serde::Serialize;

use crate::errors::AppError;
use crate::tools::client_connection::{
    ConfigReadFailure, ConfigValue, ConnectionOnDisk, GatewayTarget,
};
use crate::tools::client_files::is_local_token;
use crate::tools::client_registry::{ClientId, ClientInstall, InstallState};
use crate::tools::secret_mask;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ClientConfigState {
    NotInstalled,
    NotConnected,
    Connected,
    StaleAddress,
    StaleToken,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceField {
    BaseUrl,
    Token,
    /// 客户端没有选用 MuxLayer 这套配置。
    Selection,
}

/// 配置里某个键的当前值与应有值;令牌已脱敏。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ConfigDifference {
    pub field: DifferenceField,
    pub file: String,
    pub key: String,
    pub actual: Option<String>,
    pub expected: String,
}

/// 最近一次真实请求成功,取自请求日志。
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LastSuccess {
    Succeeded {
        request_id: String,
        /// RFC3339。
        timestamp: String,
        provider: Option<String>,
        model: Option<String>,
        /// 发生在最近一次改配置之后;否则这次成功证明不了现在的配置可用。
        is_after_last_change: bool,
    },
    /// 日志里没有这个客户端的成功请求 —— 未知,不等于失败。
    NeverObserved,
    /// 网关无法从请求里认出这个客户端 —— 未知。
    NotAttributable,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClientStatus {
    pub client: ClientId,
    pub display_name: String,
    pub state: ClientConfigState,
    pub install: ClientInstall,
    /// 磁盘上有 MuxLayer 写入的配置(不论是否仍有效)。
    pub is_config_written: bool,
    /// 客户端选用了它,且地址、令牌都与当前网关一致。
    pub matches_current_gateway: bool,
    pub differences: Vec<ConfigDifference>,
    pub base_url: Option<String>,
    pub read_failure: Option<ConfigReadFailure>,
    /// 最近一次由 MuxLayer 改动这个客户端配置的时间(RFC3339)。
    pub last_changed_at: Option<String>,
    pub last_success: LastSuccess,
}

/// 配置与当前网关的比对结果。
pub struct Assessment {
    pub state: ClientConfigState,
    pub is_config_written: bool,
    pub differences: Vec<ConfigDifference>,
}

/// 当前网关应写进客户端的地址和令牌。令牌文件还没生成时 token 为空 —— 任何旧令牌都
/// 对不上;读不出来则是错误,不能据此说客户端的令牌过期。
pub fn current_gateway(conn: &Connection) -> Result<GatewayTarget, AppError> {
    let settings = crate::storage::gateway_settings::get(conn)?;
    let token = match crate::security::local_token::read_token() {
        Ok(token) => token,
        Err(_) if !crate::security::local_token::token_path().exists() => String::new(),
        Err(e) => return Err(e),
    };
    Ok(GatewayTarget::new(&settings.host, settings.port, &token))
}

/// 两个地址是否指向同一个网关入口。
pub fn is_same_endpoint(actual: &str, target: &GatewayTarget, path: &str) -> bool {
    let (Ok(actual), Ok(expected)) = (
        reqwest::Url::parse(actual.trim()),
        reqwest::Url::parse(&target.url(path)),
    ) else {
        return false;
    };
    let is_local = |url: &reqwest::Url| {
        url.host_str()
            .is_some_and(|h| matches!(h, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]" | "[::]"))
    };
    actual.scheme() == expected.scheme()
        && actual.port_or_known_default() == expected.port_or_known_default()
        && actual.path().trim_end_matches('/') == expected.path().trim_end_matches('/')
        && (actual.host_str() == expected.host_str() || (is_local(&actual) && is_local(&expected)))
}

pub fn assess(connection: &ConnectionOnDisk, target: &GatewayTarget) -> Assessment {
    let url = connection.base_url.value.as_deref();
    let token = connection.token.value.as_deref();
    let is_url_current = url.is_some_and(|u| is_same_endpoint(u, target, connection.url_path));
    let is_config_written =
        connection.is_dedicated_slot || is_url_current || token.is_some_and(is_local_token);
    if !is_config_written {
        return Assessment {
            state: ClientConfigState::NotConnected,
            is_config_written,
            differences: Vec::new(),
        };
    }

    let difference = |field, value: &ConfigValue, expected: String| ConfigDifference {
        field,
        file: value.file.clone(),
        key: value.key.clone(),
        actual: value
            .value
            .as_deref()
            .map(|v| secret_mask::display(&value.key, v)),
        expected,
    };
    let mut differences = Vec::new();
    let unselected = connection
        .selection
        .as_ref()
        .filter(|selection| !selection.is_selected);
    if let Some(selection) = unselected {
        differences.push(difference(
            DifferenceField::Selection,
            &selection.current,
            selection.expected.clone(),
        ));
    }
    if !is_url_current {
        differences.push(difference(
            DifferenceField::BaseUrl,
            &connection.base_url,
            target.url(connection.url_path),
        ));
    }
    let is_token_current = !target.token.is_empty() && token == Some(target.token.as_str());
    if !is_token_current {
        differences.push(ConfigDifference {
            // 令牌键名不一定敏感(如 MUXLAYER_TOKEN 之外的自定义名),一律掩码。
            actual: token.map(secret_mask::mask),
            ..difference(
                DifferenceField::Token,
                &connection.token,
                secret_mask::mask(&target.token),
            )
        });
    }
    let state = if unselected.is_some() {
        ClientConfigState::NotConnected
    } else if !is_url_current {
        ClientConfigState::StaleAddress
    } else if !is_token_current {
        ClientConfigState::StaleToken
    } else {
        ClientConfigState::Connected
    };
    Assessment {
        state,
        is_config_written,
        differences,
    }
}

pub fn status(conn: &Connection, client: ClientId) -> Result<ClientStatus, AppError> {
    let target = current_gateway(conn)?;
    status_for(conn, client, &target, client.install())
}

pub fn list_statuses(conn: &Connection) -> Result<Vec<ClientStatus>, AppError> {
    let target = current_gateway(conn)?;
    crate::tools::client_registry::ALL
        .into_iter()
        .map(|client| status_for(conn, client, &target, client.install()))
        .collect()
}

fn status_for(
    conn: &Connection,
    client: ClientId,
    target: &GatewayTarget,
    install: ClientInstall,
) -> Result<ClientStatus, AppError> {
    let last_changed_at = last_changed_at(conn, client)?;
    let last_success = last_success(conn, client, last_changed_at.as_deref())?;
    // 不支持的平台上路径不可用,但程序也不存在 —— 那是没装,不是读取失败。
    let connection = match client.read_connection() {
        Err(_)
            if install.state == InstallState::NotInstalled && client.config_paths().is_empty() =>
        {
            None
        }
        other => Some(other),
    };
    let base = |state, is_config_written, differences| ClientStatus {
        client,
        display_name: client.display_name().to_string(),
        state,
        is_config_written,
        matches_current_gateway: state == ClientConfigState::Connected,
        differences,
        base_url: None,
        read_failure: None,
        install: install.clone(),
        last_changed_at: last_changed_at.clone(),
        last_success: last_success.clone(),
    };
    Ok(match connection {
        None => base(ClientConfigState::NotInstalled, false, Vec::new()),
        Some(Err(failure)) => ClientStatus {
            read_failure: Some(failure),
            ..base(ClientConfigState::Unreadable, false, Vec::new())
        },
        Some(Ok(connection)) => {
            let found = assess(&connection, target);
            let state = if !found.is_config_written && install.state == InstallState::NotInstalled {
                ClientConfigState::NotInstalled
            } else {
                found.state
            };
            ClientStatus {
                base_url: connection
                    .base_url
                    .value
                    .as_deref()
                    .map(secret_mask::mask_url),
                ..base(state, found.is_config_written, found.differences)
            }
        }
    })
}

fn last_changed_at(conn: &Connection, client: ClientId) -> Result<Option<String>, AppError> {
    Ok(conn.query_row(
        "SELECT MAX(created_at) FROM client_apply_history WHERE client_id = ?1",
        [client.as_str()],
        |row| row.get(0),
    )?)
}

fn last_success(
    conn: &Connection,
    client: ClientId,
    last_changed_at: Option<&str>,
) -> Result<LastSuccess, AppError> {
    let Some(identity) = client.log_identity() else {
        return Ok(LastSuccess::NotAttributable);
    };
    let mut filters = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();
    for name in identity.names {
        filters.push("client = ?");
        values.push((*name).to_string().into());
    }
    for prefix in identity.prefixes {
        // 用 substr 而不是 LIKE:前缀里的 `_` 在 LIKE 中是通配符。
        filters.push("substr(client, 1, ?) = ?");
        values.push((prefix.len() as i64).into());
        values.push((*prefix).to_string().into());
    }
    let sql = format!(
        "SELECT request_id, timestamp, provider, model FROM request_logs
         WHERE ({}) AND status_code BETWEEN 200 AND 299
           AND COALESCE(error_message, '') = '' AND COALESCE(source, 'gateway') = 'gateway'
         ORDER BY timestamp DESC LIMIT 1",
        filters.join(" OR ")
    );
    let found = conn
        .query_row(&sql, rusqlite::params_from_iter(values), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .optional()?;
    let parse = |t: &str| chrono::DateTime::parse_from_rfc3339(t).ok();
    Ok(match found {
        None => LastSuccess::NeverObserved,
        Some((request_id, timestamp, provider, model)) => LastSuccess::Succeeded {
            is_after_last_change: match last_changed_at {
                None => true,
                Some(changed) => parse(&timestamp)
                    .zip(parse(changed))
                    .is_some_and(|(success, changed)| success > changed),
            },
            request_id,
            timestamp,
            provider,
            model,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::local_token;
    use crate::test_utils::{cleanup, setup_temp_home, FS_LOCK};
    use crate::tools::client_registry::{ConnectOptions, ALL};

    fn database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        conn
    }

    fn installed() -> ClientInstall {
        ClientInstall {
            state: InstallState::Installed,
            program_path: None,
        }
    }

    fn connect(client: ClientId, target: &GatewayTarget) {
        if client == ClientId::ClaudeDesktop {
            let profile = crate::tools::claude_desktop::paths().unwrap().profile;
            std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
        }
        let options = ConnectOptions {
            default_model: "m".into(),
            ..Default::default()
        };
        client
            .plan_connect(target, &options)
            .unwrap()
            .commit(client.write_error_code())
            .unwrap();
    }

    fn testable() -> Vec<ClientId> {
        ALL.into_iter()
            .filter(|c| *c != ClientId::ClaudeDesktop || cfg!(target_os = "macos"))
            .collect()
    }

    /// 审计结论:只看 ag_local_ 前缀,换端口 / 令牌后仍显示已接入。逐个客户端验证。
    #[test]
    fn every_client_reports_stale_address_and_stale_token() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let conn = database();
        for client in testable() {
            let temp = setup_temp_home();
            let token = local_token::ensure_token().unwrap();
            let target = GatewayTarget::new("127.0.0.1", 9090, &token);
            let state =
                |target: &GatewayTarget| status_for(&conn, client, target, installed()).unwrap();
            assert_eq!(
                state(&target).state,
                ClientConfigState::NotConnected,
                "{client:?}"
            );
            connect(client, &target);
            let now = state(&target);
            assert_eq!(
                now.state,
                ClientConfigState::Connected,
                "{client:?} {now:?}"
            );
            assert!(now.is_config_written && now.matches_current_gateway);

            let moved = state(&GatewayTarget::new("127.0.0.1", 9191, &token));
            assert_eq!(moved.state, ClientConfigState::StaleAddress, "{client:?}");
            assert!(moved.is_config_written && !moved.matches_current_gateway);
            assert_eq!(moved.differences.len(), 1);
            assert!(moved.differences[0]
                .actual
                .as_deref()
                .unwrap()
                .contains("9090"));
            assert!(moved.differences[0].expected.contains("9191"));

            // 端口要整段比较:9090 不能和它的前缀或相邻端口混淆。
            for port in [909, 9091] {
                let near = state(&GatewayTarget::new("127.0.0.1", port, &token));
                assert_eq!(near.state, ClientConfigState::StaleAddress, "{client:?}");
            }

            let rotated = state(&GatewayTarget::new(
                "127.0.0.1",
                9090,
                "ag_local_new_token_value_0001",
            ));
            assert_eq!(rotated.state, ClientConfigState::StaleToken, "{client:?}");
            let shown = serde_json::to_string(&rotated).unwrap();
            assert!(!shown.contains(&token), "{client:?} leaks the token");
            assert!(!shown.contains("new_token_value"), "{client:?}");

            let current = client.plan_switch_to_official(None).unwrap();
            current.commit(client.restore_error_code()).unwrap();
            let official = state(&target);
            assert_eq!(
                official.state,
                ClientConfigState::NotConnected,
                "{client:?} {official:?}"
            );
            assert!(!official.is_config_written, "{client:?}");
            cleanup(&temp);
        }
    }

    #[test]
    fn unreadable_config_is_reported_without_leaking_its_content() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let conn = database();
        for client in testable() {
            let temp = setup_temp_home();
            let target = GatewayTarget::new("127.0.0.1", 9090, "ag_local_x");
            let (_, path) = client.config_paths().into_iter().next().unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "key = \"sk-super-secret\n{ [").unwrap();
            let status = status_for(&conn, client, &target, installed()).unwrap();
            assert_eq!(status.state, ClientConfigState::Unreadable, "{client:?}");
            let failure = status.read_failure.unwrap();
            assert!(!failure.message.contains("sk-super-secret"), "{client:?}");
            cleanup(&temp);
        }
    }

    #[test]
    fn written_but_not_selected_is_not_connected() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let target = GatewayTarget::new("127.0.0.1", 9090, "ag_local_token_0000000001");
        connect(ClientId::AtomCode, &target);
        let path = crate::tools::atomcode::config_path().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            text.replace(
                "default_provider = \"agentgate\"",
                "default_provider = \"kimi\"",
            ),
        )
        .unwrap();
        let status = status_for(&database(), ClientId::AtomCode, &target, installed()).unwrap();
        assert_eq!(status.state, ClientConfigState::NotConnected);
        assert!(status.is_config_written);
        assert_eq!(status.differences[0].field, DifferenceField::Selection);
        assert_eq!(status.differences[0].actual.as_deref(), Some("kimi"));
        cleanup(&temp);
    }

    #[test]
    fn endpoint_comparison_treats_loopback_names_as_equal() {
        let target = GatewayTarget::new("127.0.0.1", 9090, "t");
        assert!(is_same_endpoint(
            "http://localhost:9090/v1/",
            &target,
            "/v1"
        ));
        assert!(is_same_endpoint("http://127.0.0.1:9090", &target, ""));
        assert!(!is_same_endpoint("http://127.0.0.1:9090", &target, "/v1"));
        assert!(!is_same_endpoint(
            "http://192.168.1.2:9090/v1",
            &target,
            "/v1"
        ));
        assert!(!is_same_endpoint("not a url", &target, "/v1"));
    }

    fn log(conn: &Connection, id: &str, client: &str, at: &str, status: i64, error: Option<&str>) {
        conn.execute(
            "INSERT INTO request_logs (id, request_id, timestamp, client, status_code, error_message)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![id, at, client, status, error],
        )
        .unwrap();
    }

    #[test]
    fn last_success_comes_from_real_successful_requests_only() {
        let conn = database();
        let get = |client| last_success(&conn, client, Some("2026-01-02T00:00:00Z")).unwrap();
        assert_eq!(get(ClientId::Codex), LastSuccess::NeverObserved);
        assert_eq!(get(ClientId::CodeLeveler), LastSuccess::NotAttributable);

        log(&conn, "old", "Codex", "2026-01-01T00:00:00Z", 200, None);
        log(&conn, "failed", "Codex", "2026-01-03T00:00:00Z", 502, None);
        log(
            &conn,
            "broken",
            "Codex",
            "2026-01-03T00:00:01Z",
            200,
            Some("stream cut"),
        );
        log(
            &conn,
            "ours",
            "MuxLayer-ClientTest/1",
            "2026-01-03T00:00:02Z",
            200,
            None,
        );
        log(
            &conn,
            "near",
            "codexXcli",
            "2026-01-03T00:00:03Z",
            200,
            None,
        );
        match get(ClientId::Codex) {
            LastSuccess::Succeeded {
                request_id,
                is_after_last_change,
                ..
            } => {
                assert_eq!(request_id, "old");
                assert!(!is_after_last_change, "成功发生在改配置之前");
            }
            other => panic!("{other:?}"),
        }
        log(
            &conn,
            "real",
            "codex_cli_rs/0.9",
            "2026-01-04T00:00:00Z",
            200,
            None,
        );
        assert!(matches!(
            get(ClientId::Codex),
            LastSuccess::Succeeded { request_id, is_after_last_change: true, .. } if request_id == "real"
        ));
    }
}
