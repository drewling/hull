use crate::StoreError;
use rusqlite::{Connection, TransactionBehavior};

pub(super) fn migrate_project_list(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 19 {
        return Ok(());
    }
    if version != 18 {
        return Err(StoreError::MalformedRecord);
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "ALTER TABLE projects ADD COLUMN root TEXT;
         ALTER TABLE projects ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0 CHECK(sort_order >= 0);
         ALTER TABLE projects ADD COLUMN archived_at TEXT;
         UPDATE projects
            SET sort_order=(
                SELECT COUNT(*)
                  FROM projects AS earlier
                 WHERE (earlier.created_at IS NOT NULL
                        AND (projects.created_at IS NULL OR earlier.created_at < projects.created_at))
                    OR (earlier.created_at IS projects.created_at AND earlier.id < projects.id)
            );
         CREATE INDEX projects_by_archive_order ON projects(archived_at, sort_order, id);
         PRAGMA user_version=19;",
    )?;
    transaction.commit()?;
    Ok(())
}

pub(super) fn migrate_work_execution_inputs(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 20 {
        return Ok(());
    }
    if version != 19 {
        return Err(StoreError::MalformedRecord);
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE work_execution_inputs(
             task_id TEXT PRIMARY KEY REFERENCES tasks(id),
             project_id TEXT NOT NULL REFERENCES projects(id),
             revision INTEGER NOT NULL CHECK(revision > 0),
             artifact_json TEXT NOT NULL
         );
         PRAGMA user_version=20;",
    )?;
    transaction.commit()?;
    Ok(())
}
