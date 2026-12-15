use rusqlite::{params, Connection};

use crate::errors::AppError;
use crate::models::pet::{PetSettings, UpdatePetSettingsInput};

pub fn get(conn: &Connection) -> Result<PetSettings, AppError> {
    conn.query_row(
        "SELECT pet_type, visible, pos_x, pos_y, proactive_enabled FROM pet_settings WHERE id = 1",
        [],
        |row| {
            Ok(PetSettings {
                pet_type: row.get(0)?,
                visible: row.get(1)?,
                pos_x: row.get(2)?,
                pos_y: row.get(3)?,
                // 空值是加这一列之前就有的行。那时没有开关、宠物一直会主动说话,按原样保留。
                proactive_enabled: row.get::<_, Option<bool>>(4)?.unwrap_or(true),
            })
        },
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => AppError::internal("Pet settings not initialized"),
        other => AppError::database(other),
    })
}

pub fn update(conn: &Connection, input: UpdatePetSettingsInput) -> Result<PetSettings, AppError> {
    let existing = get(conn)?;

    let pet_type = input.pet_type.unwrap_or(existing.pet_type);
    let visible = input.visible.unwrap_or(existing.visible);
    let pos_x = input.pos_x.unwrap_or(existing.pos_x);
    let pos_y = input.pos_y.unwrap_or(existing.pos_y);

    conn.execute(
        "UPDATE pet_settings SET pet_type=?1, visible=?2, pos_x=?3, pos_y=?4,
            proactive_enabled=COALESCE(?5, proactive_enabled) WHERE id = 1",
        params![&pet_type, visible, pos_x, pos_y, input.proactive_enabled],
    )?;

    get(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        conn
    }

    #[test]
    fn test_get_default() {
        let conn = setup_db();
        let settings = get(&conn).unwrap();
        assert_eq!(settings.pet_type, "robot");
        assert!(!settings.visible);
        assert!(!settings.proactive_enabled);
    }

    #[test]
    fn test_update_partial() {
        let conn = setup_db();
        let original = get(&conn).unwrap();
        let updated = update(
            &conn,
            UpdatePetSettingsInput {
                pet_type: Some("dog".into()),
                visible: None,
                pos_x: None,
                pos_y: None,
                proactive_enabled: None,
            },
        )
        .unwrap();
        assert_eq!(updated.pet_type, "dog");
        assert_eq!(updated.visible, original.visible);
        assert_eq!(updated.pos_x, original.pos_x);
    }

    #[test]
    fn test_update_all_fields() {
        let conn = setup_db();
        let updated = update(
            &conn,
            UpdatePetSettingsInput {
                pet_type: Some("cat".into()),
                visible: Some(false),
                pos_x: Some(123.0),
                pos_y: Some(456.0),
                proactive_enabled: Some(true),
            },
        )
        .unwrap();
        assert_eq!(updated.pet_type, "cat");
        assert!(!updated.visible);
        assert_eq!(updated.pos_x, 123.0);
        assert_eq!(updated.pos_y, 456.0);
        assert!(updated.proactive_enabled);
    }

    /// 老用户升级:没有这个开关的行照旧会主动说话、照旧显示,改别的设置也不会动它。
    #[test]
    fn an_existing_pet_keeps_behaving_as_before_after_upgrading() {
        let conn = setup_db();
        conn.execute_batch(
            "ALTER TABLE pet_settings DROP COLUMN proactive_enabled;
             UPDATE pet_settings SET pet_type = 'fox', visible = 1;",
        )
        .unwrap();
        crate::storage::migrations::run_migrations(&conn).unwrap();
        let settings = get(&conn).unwrap();
        assert_eq!(settings.pet_type, "fox");
        assert!(settings.visible);
        assert!(settings.proactive_enabled);
        let moved = UpdatePetSettingsInput {
            pos_x: Some(1.0),
            ..Default::default()
        };
        assert!(update(&conn, moved).unwrap().proactive_enabled);
        let silenced = UpdatePetSettingsInput {
            proactive_enabled: Some(false),
            ..Default::default()
        };
        assert!(!update(&conn, silenced).unwrap().proactive_enabled);
        crate::storage::migrations::run_migrations(&conn).unwrap();
        assert!(!get(&conn).unwrap().proactive_enabled);
    }
}
