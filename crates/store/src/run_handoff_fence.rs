use super::StoreError;
use rusqlite::{Connection, TransactionBehavior};

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > super::CURRENT_SCHEMA_VERSION {
        return Err(StoreError::MalformedRecord);
    }
    if version >= 35 {
        return Ok(());
    }
    if version != 34 {
        return Err(StoreError::MalformedRecord);
    }
    let runs_table_exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='runs')",
        [],
        |row| row.get(0),
    )?;
    let source_pin_exists = if runs_table_exists {
        connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('runs') WHERE name='source_queue_item_id')",
            [],
            |row| row.get::<_, bool>(0),
        )?
    } else {
        false
    };
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    if runs_table_exists && !source_pin_exists {
        transaction.execute_batch(
            "ALTER TABLE runs ADD COLUMN source_queue_item_id TEXT REFERENCES queue_items(id);",
        )?;
    }
    transaction.pragma_update(None, "user_version", 35)?;
    transaction.commit()?;
    Ok(())
}
