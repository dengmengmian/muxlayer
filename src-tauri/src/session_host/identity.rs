use std::fs;
use std::path::Path;

use rusqlite::{params, Connection};
use uuid::Uuid;

use crate::errors::AppError;

const FILE_NAME: &str = "session-host-device-id";

pub fn device_id(conn: &Connection, data_dir: &Path) -> Result<String, AppError> {
    let from_file = read_file(data_dir);
    let from_db = read_db(conn)?;
    let id = match (from_file, from_db) {
        (Some(file_id), _) => file_id,
        (None, Some(db_id)) => db_id,
        (None, None) => Uuid::new_v4().to_string(),
    };
    write_db(conn, &id)?;
    if !data_dir.as_os_str().is_empty() {
        write_file(data_dir, &id)?;
    }
    Ok(id)
}

fn read_db(conn: &Connection) -> Result<Option<String>, AppError> {
    let mut stmt = conn.prepare("SELECT device_id FROM session_host_device WHERE id = 1")?;
    let mut rows = stmt.query([])?;
    if let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if id.is_empty() {
            return Ok(None);
        }
        return Ok(Some(id));
    }
    Ok(None)
}

fn write_db(conn: &Connection, id: &str) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO session_host_device (id, device_id, created_at)
         VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET device_id = excluded.device_id",
        params![id, chrono::Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

fn read_file(data_dir: &Path) -> Option<String> {
    if data_dir.as_os_str().is_empty() {
        return None;
    }
    let text = fs::read_to_string(data_dir.join(FILE_NAME)).ok()?;
    let id = text.trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

fn write_file(data_dir: &Path, id: &str) -> Result<(), AppError> {
    if !data_dir.exists() {
        return Ok(());
    }
    let path = data_dir.join(FILE_NAME);
    fs::write(&path, format!("{id}\n"))
        .map_err(|err| AppError::internal(format!("write device id: {err}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}
