use super::StoreError;
use rusqlite::{Connection, TransactionBehavior};

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > super::CURRENT_SCHEMA_VERSION {
        return Err(StoreError::MalformedRecord);
    }
    if version >= 36 {
        return Ok(());
    }
    if version != 35 {
        return Err(StoreError::MalformedRecord);
    }

    let runs_table_exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='runs')",
        [],
        |row| row.get(0),
    )?;
    let current_attempt_column_exists = if runs_table_exists {
        connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('runs') WHERE name='current_attempt_id')",
            [],
            |row| row.get::<_, bool>(0),
        )?
    } else {
        false
    };

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    if !runs_table_exists {
        transaction.pragma_update(None, "user_version", 36)?;
        transaction.commit()?;
        return Ok(());
    }
    if !current_attempt_column_exists {
        transaction.execute_batch("ALTER TABLE runs ADD COLUMN current_attempt_id TEXT;")?;
    }
    transaction.execute_batch(
        "UPDATE runs
            SET current_attempt_id=(
                SELECT attempt_id FROM attempts
                 WHERE attempts.run_id=runs.id AND attempts.state='running'
                 ORDER BY rowid DESC LIMIT 1
            )
          WHERE state='running'
            AND (SELECT COUNT(*) FROM attempts
                  WHERE attempts.run_id=runs.id AND attempts.state='running')=1;
         UPDATE runs
            SET current_attempt_id=(
                SELECT attempt_id FROM attempts
                 WHERE attempts.run_id=runs.id AND attempts.state='interrupted'
                 ORDER BY rowid DESC LIMIT 1
            )
          WHERE state='running' AND current_attempt_id IS NULL
            AND (SELECT COUNT(*) FROM attempts
                  WHERE attempts.run_id=runs.id AND attempts.state='running')=0
            AND (SELECT COUNT(*) FROM attempts
                  WHERE attempts.run_id=runs.id AND attempts.state='interrupted')=1;
         PRAGMA user_version=36;",
    )?;
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_pins_only_unambiguous_running_attempts() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE runs(id TEXT PRIMARY KEY, state TEXT NOT NULL);
                 CREATE TABLE attempts(run_id TEXT NOT NULL, attempt_id TEXT NOT NULL, state TEXT NOT NULL);
                 INSERT INTO runs(id,state) VALUES('one','running'),('many','running'),('interrupted','running'),('stopped','completed');
                 INSERT INTO attempts(run_id,attempt_id,state) VALUES
                    ('one','attempt-one','running'),
                    ('many','attempt-a','running'),
                    ('many','attempt-b','running'),
                    ('interrupted','attempt-old','completed'),
                    ('interrupted','attempt-recovery','interrupted'),
                    ('stopped','attempt-stopped','running');
                 PRAGMA user_version=35;",
            )
            .unwrap();

        migrate(&mut connection).unwrap();

        let pinned: Option<String> = connection
            .query_row(
                "SELECT current_attempt_id FROM runs WHERE id='one'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let ambiguous: Option<String> = connection
            .query_row(
                "SELECT current_attempt_id FROM runs WHERE id='many'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let inactive: Option<String> = connection
            .query_row(
                "SELECT current_attempt_id FROM runs WHERE id='stopped'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let interrupted: Option<String> = connection
            .query_row(
                "SELECT current_attempt_id FROM runs WHERE id='interrupted'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();

        assert_eq!(pinned.as_deref(), Some("attempt-one"));
        assert_eq!(ambiguous, None);
        assert_eq!(interrupted.as_deref(), Some("attempt-recovery"));
        assert_eq!(inactive, None);
        assert_eq!(version, 36);
    }
}
