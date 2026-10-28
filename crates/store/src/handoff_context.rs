use super::StoreError;
use rusqlite::{Connection, TransactionBehavior};

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > super::CURRENT_SCHEMA_VERSION {
        return Err(StoreError::MalformedRecord);
    }
    if version >= 34 {
        return Ok(());
    }
    if version != 33 {
        return Err(StoreError::MalformedRecord);
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "ALTER TABLE queue_items ADD COLUMN handoff_context_json TEXT;
         PRAGMA user_version=34;",
    )?;
    transaction.commit()?;
    Ok(())
}
