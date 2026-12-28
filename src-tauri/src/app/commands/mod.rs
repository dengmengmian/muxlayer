use crate::errors::AppError;

pub mod agent_gateway;
#[cfg(feature = "desktop")]
pub mod cleanup;
pub mod clients;
pub mod clipboard;
pub mod config;
pub mod diagnostics;
pub mod gateway;
pub mod gateway_manager;
pub mod instructions_skills;
pub mod lines;
pub mod logs;
pub mod network;
pub mod pet;
pub mod pricing;
pub mod providers;
pub mod route_profiles;
pub mod sessions;
pub mod window;

pub use agent_gateway::*;
#[cfg(feature = "desktop")]
pub use cleanup::*;
pub use clients::*;
pub use clipboard::*;
pub use config::*;
pub use diagnostics::*;
pub use gateway::*;
pub use gateway_manager::*;
pub use instructions_skills::*;
pub use lines::*;
pub use logs::*;
pub use network::*;
pub use pet::*;
pub use pricing::*;
pub use providers::*;
pub use route_profiles::*;
pub use sessions::*;
pub use window::*;

pub(crate) use crate::tools::client_change::with_config_backup;

/// 在 blocking 线程池执行同步 I/O(读写客户端配置、spawn 子进程、sleep、阻塞 HTTP)。
/// Tauri v2 的同步 `#[tauri::command]` 跑在主线程,慢 I/O 会冻结整个 UI。
pub(super) async fn run_blocking<T, F>(f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::internal(format!("blocking task failed: {e}")))?
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use r2d2::Pool;
    use r2d2_sqlite::SqliteConnectionManager;

    use super::*;
    use crate::app::state::AppState;
    use crate::storage;
    use crate::test_utils::{cleanup, setup_temp_home, FS_LOCK};

    fn test_state() -> AppState {
        let manager = SqliteConnectionManager::memory();
        let pool = Pool::builder().max_size(1).build(manager).unwrap();
        {
            let conn = pool.get().unwrap();
            crate::storage::migrations::run_migrations(&conn).unwrap();
        }
        AppState {
            db: pool,
            gateway_runtime: Arc::new(Mutex::new(
                crate::models::gateway::GatewayRuntimeState::default(),
            )),
            wake: crate::wake::WakeManager::new(),
            pet_click_through: Arc::new(Mutex::new(false)),
        }
    }

    /// 旧实现:备份失败只打一行日志,照样改用户的文件。
    #[test]
    fn nothing_is_changed_when_the_backup_cannot_be_saved() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let state = test_state();
        state
            .db
            .get()
            .unwrap()
            .execute_batch("DROP TABLE client_apply_history")
            .unwrap();
        let mut has_run = false;
        let err = with_config_backup(
            &state.db,
            "codex",
            "apply",
            vec![("config.toml", temp.join("config.toml"))],
            "apply",
            || {
                has_run = true;
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(err.code, crate::errors::codes::CLIENT_BACKUP_FAILED);
        assert!(!has_run);
        cleanup(&temp);
    }

    #[test]
    fn config_backup_is_recorded_before_the_change_and_dropped_when_it_fails() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let state = test_state();
        let cfg_path = temp.join("test-config.toml");
        std::fs::write(&cfg_path, "model_provider = \"openai\"\n").unwrap();

        let run = |change: fn() -> Result<(), AppError>| {
            with_config_backup(
                &state.db,
                "codex",
                "apply",
                vec![("config.toml", cfg_path.clone())],
                "apply test config",
                change,
            )
        };
        run(|| Ok(())).unwrap();
        assert!(run(|| Err(AppError::validation("nope"))).is_err());

        let conn = state.db.get().unwrap();
        let history = storage::apply_history::list(&conn, "codex").unwrap();
        assert_eq!(history.len(), 1, "失败的改动不留记录");
        assert_eq!(history[0].action, "apply");
        assert!(history[0].is_initial);
        cleanup(&temp);
    }
}
