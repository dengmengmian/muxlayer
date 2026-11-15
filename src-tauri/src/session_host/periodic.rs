use std::path::PathBuf;
use std::time::Duration;

const STARTUP_DELAY: Duration = Duration::from_secs(3);
const INTERVAL: Duration = Duration::from_secs(30);

pub fn spawn(db: crate::storage::db::DbPool, data_dir: PathBuf) {
    crate::runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        loop {
            let task_db = db.clone();
            let task_dir = data_dir.clone();
            match tokio::task::spawn_blocking(move || {
                let conn = task_db.get().map_err(|err| err.to_string())?;
                super::scan::scan(&conn, &task_dir).map_err(|err| err.to_string())
            })
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("[session-host] scan failed: {error}"),
                Err(error) => eprintln!("[session-host] scan task failed: {error}"),
            }
            tokio::time::sleep(INTERVAL).await;
        }
    });
}
